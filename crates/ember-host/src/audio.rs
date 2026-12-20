use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ember_audio::AudioRenderer;

pub const CHANNELS: usize = 2;
pub const RING_BUFFERS: usize = 3;

pub fn pcm16(mix: &[f32], out: &mut [i16]) -> (u16, u32) {
    let (mut peak, mut sounding) = (0, 0);
    for (sample, &x) in out.iter_mut().zip(mix) {
        *sample = (x * 32767.0) as i16;
        peak = peak.max(sample.unsigned_abs());
        sounding += u32::from(*sample != 0);
    }
    (peak, sounding)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MixStats {
    pub buffers: u32,
    pub audible: u32,
    pub samples: u64,
    pub peak: u16,
    pub slowest: Duration,
}

impl std::fmt::Display for MixStats {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "{} buffers mixed, {} with sound ({} non-zero samples, loudest {}), slowest mix {} us",
            self.buffers,
            self.audible,
            self.samples,
            self.peak,
            self.slowest.as_micros()
        )
    }
}

type Render = Box<dyn FnMut(&mut [f32]) + Send>;

pub struct Mixer {
    render: Render,
    sample_rate: u32,
    mix: Vec<f32>,
    stats: MixStats,
}

impl Mixer {
    pub fn new(renderer: AudioRenderer, sample_rate: u32) -> Mixer {
        Mixer::from_fn(sample_rate, move |mix| {
            renderer.render(mix, CHANNELS);
        })
    }

    pub fn from_fn(sample_rate: u32, render: impl FnMut(&mut [f32]) + Send + 'static) -> Mixer {
        Mixer {
            render: Box::new(render),
            sample_rate,
            mix: Vec::new(),
            stats: MixStats::default(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn fill(&mut self, out: &mut [i16]) -> u16 {
        let started = Instant::now();
        self.mix.resize(out.len(), 0.0);
        (self.render)(&mut self.mix);
        let (peak, sounding) = pcm16(&self.mix, out);
        let stats = &mut self.stats;
        stats.slowest = stats.slowest.max(started.elapsed());
        stats.buffers += 1;
        stats.samples += u64::from(sounding);
        if peak > 0 {
            stats.audible += 1;
            stats.peak = stats.peak.max(peak);
        }
        peak
    }

    pub fn stats(&self) -> MixStats {
        self.stats
    }
}

pub struct Playing {
    _guard: Box<dyn Any>,
}

impl Playing {
    pub fn new(guard: impl Any) -> Playing {
        Playing {
            _guard: Box::new(guard),
        }
    }
}

pub trait Sink: Send + Sized + 'static {
    fn describe(&self) -> String;
    fn stack_size(&self) -> Option<usize> {
        None
    }
    fn on_feed_thread(&mut self) {}
    fn buffer(&mut self) -> Option<&mut [i16]>;
    fn hand(&mut self, late: bool) -> bool;
    fn finish(&mut self) -> String {
        String::new()
    }
    fn wake() {}
}

pub fn buffer_length(frames: usize, sample_rate: u32) -> Duration {
    Duration::from_secs_f64(frames as f64 / f64::from(sample_rate))
}

pub fn feed<S: Sink>(sink: S, mixer: Mixer) -> Result<Playing, String> {
    let described = sink.describe();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let mut thread = std::thread::Builder::new().name("audio".into());
    if let Some(size) = sink.stack_size() {
        thread = thread.stack_size(size);
    }
    let thread = thread
        .spawn(move || run_feed(sink, mixer, &flag))
        .map_err(|e| format!("the audio thread did not start ({e})"))?;
    log::info!("audio: {described}");
    Ok(Playing::new(Feed {
        stop,
        thread: Some(thread),
        wake: S::wake,
    }))
}

fn run_feed(mut sink: impl Sink, mut mixer: Mixer, stop: &AtomicBool) -> String {
    sink.on_feed_thread();
    let mut handed = None::<Instant>;
    while !stop.load(Ordering::Acquire) {
        let Some(out) = sink.buffer() else { break };
        let length = buffer_length(out.len() / CHANNELS, mixer.sample_rate());
        mixer.fill(out);
        let late = handed.is_some_and(|at| at.elapsed() > length);
        if !sink.hand(late) {
            break;
        }
        handed = Some(Instant::now());
    }
    format!("{}{}", mixer.stats(), sink.finish())
}

struct Feed {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<String>>,
    wake: fn(),
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        (self.wake)();
        if let Some(Ok(report)) = self.thread.take().map(JoinHandle::join) {
            log::info!("audio: {report}");
        }
    }
}

#[repr(C, align(64))]
#[derive(Clone, Copy)]
struct Line([i16; Line::SAMPLES]);

impl Line {
    const SAMPLES: usize = 32;
}

pub struct Ring {
    lines: Box<[Line]>,
    samples: usize,
    filled: usize,
}

impl Ring {
    pub fn new(frames: usize) -> Ring {
        let samples = frames * CHANNELS;
        assert!(
            samples > 0 && samples.is_multiple_of(Line::SAMPLES),
            "{frames} frames do not fill whole 64-byte lines"
        );
        Ring {
            lines: vec![Line([0; Line::SAMPLES]); samples / Line::SAMPLES * RING_BUFFERS]
                .into_boxed_slice(),
            samples,
            filled: 0,
        }
    }

    pub fn next_buffer(&mut self) -> &mut [i16] {
        let per = self.samples / Line::SAMPLES;
        let at = self.filled % RING_BUFFERS * per;
        self.filled += 1;
        let lines = &mut self.lines[at..at + per];
        // SAFETY: a Line is 32 i16 with no padding, so `per` lines are `samples` contiguous i16.
        unsafe { std::slice::from_raw_parts_mut(lines.as_mut_ptr().cast::<i16>(), self.samples) }
    }

    pub fn last_buffer(&self) -> *const i16 {
        let per = self.samples / Line::SAMPLES;
        let at = (self.filled + RING_BUFFERS - 1) % RING_BUFFERS * per;
        self.lines[at..].as_ptr().cast()
    }
}
