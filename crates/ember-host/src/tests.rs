use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ember_asset::MemorySource;
use ember_core::Vec2;
use ember_platform::{GamepadAxis, GamepadButton, InputPolicy, KeyCode, TouchPhase};

use super::audio::{Ring, Sink, feed, pcm16};
use super::pad::{Fingers, Layout, Pads, Reading, Touch, byte_axis, digital_axis};
use super::*;

type Calls = Rc<RefCell<Vec<String>>>;

struct FakeHost {
    calls: Calls,
    open_for: Option<u64>,
    quit_after: Option<u64>,
    frames: u64,
    audio: bool,
    tuned: bool,
}

impl FakeHost {
    fn new(calls: &Calls) -> FakeHost {
        FakeHost {
            calls: Rc::clone(calls),
            open_for: None,
            quit_after: None,
            frames: 0,
            audio: true,
            tuned: false,
        }
    }

    fn call(&self, name: impl Into<String>) {
        self.calls.borrow_mut().push(name.into());
    }
}

impl Host for FakeHost {
    fn size(&self) -> (u32, u32) {
        (320, 240)
    }

    fn second_screen(&self) -> Option<(u32, u32)> {
        self.tuned.then_some((320, 240))
    }

    fn assets(&mut self) -> GameResult<Assets> {
        self.call("assets");
        Ok(Assets::Pack(&[]))
    }

    fn storage_dir(&mut self, project: &str) -> Option<PathBuf> {
        self.call(format!("storage {project:?}"));
        self.tuned.then(|| PathBuf::from("saves"))
    }

    fn storage_lock(&self) -> LockMode {
        if self.tuned {
            LockMode::InProcess
        } else {
            LockMode::Os
        }
    }

    fn decode_threads(&self) -> Option<usize> {
        self.tuned.then_some(1)
    }

    fn audio_config(&self) -> AudioConfig {
        AudioConfig {
            stream_threshold: if self.tuned {
                TUNED_STREAM_THRESHOLD
            } else {
                AudioConfig::default().stream_threshold
            },
            ..AudioConfig::default()
        }
    }

    fn sample_rate(&self) -> u32 {
        48_000
    }

    fn start_audio(&mut self, mixer: Mixer) -> Result<Playing, String> {
        self.call(format!("audio at {} Hz", mixer.sample_rate()));
        if self.audio {
            Ok(Playing::new(()))
        } else {
            Err("no device".into())
        }
    }

    fn running(&mut self) -> bool {
        self.call("running");
        self.open_for.is_none_or(|frames| self.frames < frames)
    }

    fn poll(&mut self, push: &mut dyn FnMut(Event)) {
        self.call("poll");
        push(Event::Key {
            code: KeyCode::Space,
            pressed: self.frames == 0,
        });
    }

    fn render(&mut self, engine: &mut Engine, frame: &FrameInfo) -> GameResult {
        self.call(format!(
            "render {} {}",
            frame.index,
            engine.input.key_down(KeyCode::Space)
        ));
        Ok(())
    }

    fn present(&mut self) {
        self.frames += 1;
        self.call("present");
    }

    fn quit_requested(&mut self) -> bool {
        self.call("quit?");
        self.quit_after.is_some_and(|frames| self.frames >= frames)
    }
}

const TUNED_STREAM_THRESHOLD: usize = 1234;

#[derive(Debug, PartialEq, Eq)]
struct Installed {
    stream_threshold: Option<usize>,
    decode_threads: Option<usize>,
    storage_lock: Option<LockMode>,
    second_screen: Option<(u32, u32)>,
}

struct ServiceProbe(Rc<RefCell<Option<Installed>>>);

impl Game for ServiceProbe {
    fn init(&mut self, engine: &mut Engine) -> GameResult {
        *self.0.borrow_mut() = Some(Installed {
            stream_threshold: engine.services.get::<Audio>().map(Audio::stream_threshold),
            decode_threads: engine
                .services
                .get::<DecodeWorkers>()
                .map(DecodeWorkers::threads),
            storage_lock: engine.services.get::<StorageSettings>().map(|s| s.lock),
            second_screen: engine
                .services
                .get::<SecondScreen>()
                .map(|s| (s.size.x as u32, s.size.y as u32)),
        });
        Ok(())
    }

    fn update(&mut self, _: &mut Engine, _: f32) {}

    fn shutdown(&mut self, _: &mut Engine) {}
}

fn installed_by(host: &mut FakeHost) -> Installed {
    let installed = Rc::default();
    run(host, || Ok(ServiceProbe(Rc::clone(&installed))));
    installed.take().expect("the game started")
}

#[test]
fn the_host_tunes_audio_decoding_storage_locking_and_the_second_screen_with_or_without_an_audio_device()
 {
    let calls = Calls::default();
    let tuned = Installed {
        stream_threshold: Some(TUNED_STREAM_THRESHOLD),
        decode_threads: Some(1),
        storage_lock: Some(LockMode::InProcess),
        second_screen: Some((320, 240)),
    };
    for audio in [true, false] {
        let mut host = FakeHost {
            quit_after: Some(1),
            audio,
            tuned: true,
            ..FakeHost::new(&calls)
        };
        assert_eq!(installed_by(&mut host), tuned, "audio device {audio}");
    }
    let mut host = FakeHost {
        quit_after: Some(1),
        ..FakeHost::new(&calls)
    };
    let untuned = Installed {
        stream_threshold: Some(AudioConfig::default().stream_threshold),
        decode_threads: None,
        storage_lock: None,
        second_screen: None,
    };
    assert_eq!(installed_by(&mut host), untuned);
}

struct FakeGame(Calls);

impl Game for FakeGame {
    fn init(&mut self, _: &mut Engine) -> GameResult {
        self.0.borrow_mut().push("init".into());
        Ok(())
    }

    fn update(&mut self, _: &mut Engine, _: f32) {
        self.0.borrow_mut().push("update".into());
    }

    fn shutdown(&mut self, _: &mut Engine) {
        self.0.borrow_mut().push("shutdown".into());
    }
}

#[test]
fn each_frame_polls_updates_renders_presents_then_asks_to_quit() {
    let calls = Calls::default();
    let mut host = FakeHost {
        quit_after: Some(2),
        ..FakeHost::new(&calls)
    };
    let game = FakeGame(Rc::clone(&calls));
    assert_eq!(run(&mut host, || Ok(game)), Exit::Quit { frames: 2 });
    let frame = |n: u64, space: bool| {
        [
            "running".to_string(),
            "poll".into(),
            "update".into(),
            format!("render {n} {space}"),
            "present".into(),
            "quit?".into(),
        ]
    };
    let mut expected: Vec<String> = ["assets", "storage \"\"", "audio at 48000 Hz", "init"]
        .map(String::from)
        .into();
    expected.extend(frame(0, true));
    expected.extend(frame(1, false));
    expected.push("shutdown".into());
    assert_eq!(*calls.borrow(), expected);
}

#[test]
fn a_host_that_stops_running_closes_the_game_before_its_next_frame() {
    let calls = Calls::default();
    let mut host = FakeHost {
        open_for: Some(1),
        audio: false,
        ..FakeHost::new(&calls)
    };
    let exit = run(&mut host, || Ok(FakeGame(Rc::clone(&calls))));
    assert_eq!(exit, Exit::Closed { frames: 1 });
    assert!(!exit.by_game() && exit.code() == 0);
    assert_eq!(
        calls.borrow().iter().rev().take(3).collect::<Vec<_>>(),
        ["shutdown", "running", "quit?"]
    );
}

#[test]
fn a_game_that_fails_to_load_fails_the_run_without_a_frame() {
    let calls = Calls::default();
    let mut host = FakeHost::new(&calls);
    let exit = run::<_, FakeGame>(&mut host, || Err("no script".into()));
    assert_eq!((exit, exit.code(), exit.by_game()), (Exit::Failed, 1, true));
    assert!(!calls.borrow().iter().any(|c| c == "poll"));
}

#[test]
fn the_project_sets_the_loop_and_names_the_save_folder() {
    let assets = MemorySource::new();
    let fallback = project(&assets);
    assert_eq!(
        (
            fallback.name.as_str(),
            fallback.config.input_policy,
            fallback.physics
        ),
        ("", InputPolicy::default(), None)
    );
    assets.insert(
        PROJECT_ASSET,
        br#"{ "version": 1, "project": { "name": "My Game" }, "engine": { "physics": "basic" }, "settings": { "input": { "touchMouse": true } } }"#.to_vec(),
    );
    let parsed = project(&assets);
    assert_eq!(
        (parsed.name.as_str(), parsed.physics),
        ("My Game", Some(PhysicsBackend::Basic))
    );
    assert!(parsed.config.input_policy.touch_mouse);
    assets.insert(
        PROJECT_ASSET,
        br#"{ "version": 1, "project": { "name": "My Game", "id": "com.example.game" } }"#.to_vec(),
    );
    assert_eq!(project(&assets).name, "com.example.game");
    assert_eq!(
        storage_dir("saves:/root", "My Game"),
        PathBuf::from("saves:/root/My_Game")
    );
    assert_eq!(
        storage_dir("saves:/root", "com.example.game"),
        PathBuf::from("saves:/root/com.example.game")
    );
    assert_eq!(
        storage_dir("saves:/root", ""),
        PathBuf::from("saves:/root/ember")
    );
    assert_eq!(
        storage_dir("saves:/root", ".."),
        PathBuf::from("saves:/root/ember")
    );
}

#[test]
fn a_frame_limit_is_a_count() {
    assert_eq!(frame_limit("LIMIT", None).unwrap(), None);
    assert_eq!(frame_limit("LIMIT", Some("30")).unwrap(), Some(30));
    assert_eq!(
        frame_limit("LIMIT", Some("lots")).unwrap_err().to_string(),
        "LIMIT=lots is not a frame count"
    );
}

#[cfg(feature = "box3d")]
#[test]
fn box3d_runs_only_when_picked() {
    for (physics, box3d) in [
        (PhysicsBackend::Basic, false),
        (PhysicsBackend::Box3d, true),
    ] {
        let mut engine = Engine::new();
        install_physics(&mut engine, physics);
        assert_eq!(
            engine
                .services
                .get::<ember_collision::CollisionBackend>()
                .is_some(),
            box3d,
            "{physics:?}"
        );
    }
}

#[test]
fn the_mix_becomes_signed_16_bit_samples() {
    let mut out = [7; 5];
    assert_eq!(pcm16(&[0.0, 1.0, -1.0, 0.5, -0.25], &mut out), (32767, 4));
    assert_eq!(out, [0, 32767, -32767, 16383, -8191]);
    assert_eq!(pcm16(&[0.0; 4], &mut out[..4]), (0, 0));
    assert_eq!(pcm16(&[2.0, -2.0], &mut out[..2]), (32768, 2));
    assert_eq!(out[..2], [32767, -32768]);
}

#[test]
fn the_mixer_counts_what_it_fills() {
    let mut mixer = Mixer::from_fn(48_000, |mix| {
        mix.fill(0.0);
        mix[1] = -0.5;
    });
    let mut out = [1i16; 8];
    assert_eq!(mixer.fill(&mut out), 16383);
    assert_eq!(out, [0, -16383, 0, 0, 0, 0, 0, 0]);
    let stats = mixer.stats();
    assert_eq!(
        (stats.buffers, stats.audible, stats.samples, stats.peak),
        (1, 1, 1, 16383)
    );
}

#[test]
fn ring_buffers_are_64_byte_aligned_and_take_turns() {
    let mut ring = Ring::new(16);
    let mut starts = Vec::new();
    for turn in 0..4 {
        let buffer = ring.next_buffer();
        assert_eq!(buffer.len(), 32);
        assert_eq!(buffer.as_ptr() as usize % 64, 0);
        buffer.fill(turn);
        let start = buffer.as_ptr();
        starts.push(start);
        assert_eq!(ring.last_buffer(), start);
    }
    assert_eq!(starts[0], starts[3]);
    assert!(starts[0] != starts[1] && starts[1] != starts[2]);
}

struct CountingSink {
    out: Vec<i16>,
    handed: Arc<Mutex<Vec<i16>>>,
    limit: usize,
}

static WAKES: AtomicUsize = AtomicUsize::new(0);

impl Sink for CountingSink {
    fn describe(&self) -> String {
        "a test sink".into()
    }

    fn buffer(&mut self) -> Option<&mut [i16]> {
        (self.handed.lock().unwrap().len() < self.limit * 32).then_some(&mut self.out[..])
    }

    fn hand(&mut self, _late: bool) -> bool {
        self.handed.lock().unwrap().extend_from_slice(&self.out);
        true
    }

    fn finish(&mut self) -> String {
        "; finished".into()
    }

    fn wake() {
        WAKES.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn the_feed_thread_hands_mixed_buffers_until_the_sink_has_no_room() {
    let handed = Arc::new(Mutex::new(Vec::new()));
    let sink = CountingSink {
        out: vec![0; 32],
        handed: Arc::clone(&handed),
        limit: 3,
    };
    let playing = feed(sink, Mixer::from_fn(48_000, |mix| mix.fill(0.25))).unwrap();
    while handed.lock().unwrap().len() < 96 {
        std::thread::yield_now();
    }
    drop(playing);
    assert_eq!(WAKES.load(Ordering::Relaxed), 1);
    assert_eq!(*handed.lock().unwrap(), vec![8191; 96]);
}

static PSP_LIKE: Layout = Layout {
    name: "Test Pad",
    vendor_id: 0x054c,
    product_id: 0,
    capabilities: 0,
    buttons: &[
        (0x1, GamepadButton::South),
        (0x2, GamepadButton::Start),
        (0x4, GamepadButton::DpadUp),
    ],
    axes: &[GamepadAxis::LeftX, GamepadAxis::LeftY],
};

static OTHER: Layout = Layout {
    name: "Other Pad",
    vendor_id: 0x057e,
    product_id: 7,
    capabilities: 0,
    buttons: &[(0x1, GamepadButton::East)],
    axes: &[GamepadAxis::LeftTrigger],
};

fn scan<const N: usize>(pads: &mut Pads<N>, now: [Reading; N]) -> Vec<Event> {
    let mut events = Vec::new();
    pads.events(&now, |e| events.push(e));
    events
}

#[test]
fn a_pad_connects_on_its_first_reading_then_reports_changes_by_table_order() {
    let mut pads = Pads::<1>::default();
    let rest = Reading::new(&PSP_LIKE, 0, &[byte_axis(128), -byte_axis(128)]);
    let events = scan(&mut pads, [rest]);
    assert!(
        matches!(&events[..], [Event::GamepadConnected { device: 0, vendor_id: 0x054c, rumble: false, name, .. }] if name == "Test Pad"),
        "{events:?}"
    );
    assert!(scan(&mut pads, [rest]).is_empty());
    let held = Reading::new(&PSP_LIKE, 0x4 | 0x1, &[byte_axis(255), -byte_axis(0)]);
    assert_eq!(
        scan(&mut pads, [held]),
        [
            Event::GamepadButton {
                device: 0,
                button: GamepadButton::South,
                pressed: true
            },
            Event::GamepadButton {
                device: 0,
                button: GamepadButton::DpadUp,
                pressed: true
            },
            Event::GamepadAxis {
                device: 0,
                axis: GamepadAxis::LeftX,
                value: 1.0
            },
            Event::GamepadAxis {
                device: 0,
                axis: GamepadAxis::LeftY,
                value: 1.0
            },
        ]
    );
    assert_eq!(
        scan(
            &mut pads,
            [Reading {
                buttons: 0x4,
                ..held
            }]
        ),
        [Event::GamepadButton {
            device: 0,
            button: GamepadButton::South,
            pressed: false
        }]
    );
}

#[test]
fn a_new_layout_reconnects_the_device_with_nothing_held() {
    let mut pads = Pads::<2>::default();
    scan(
        &mut pads,
        [
            Reading::new(&PSP_LIKE, 0x1, &[0.0, 0.0]),
            Reading::default(),
        ],
    );
    let events = scan(
        &mut pads,
        [
            Reading::new(&OTHER, 0x1, &[0.5]),
            Reading::new(&PSP_LIKE, 0, &[0.0, 0.0]),
        ],
    );
    assert_eq!(events[0], Event::GamepadDisconnected { device: 0 });
    assert!(
        matches!(
            &events[1],
            Event::GamepadConnected {
                device: 0,
                product_id: 7,
                ..
            }
        ),
        "{events:?}"
    );
    assert_eq!(
        events[2..4],
        [
            Event::GamepadButton {
                device: 0,
                button: GamepadButton::East,
                pressed: true
            },
            Event::GamepadAxis {
                device: 0,
                axis: GamepadAxis::LeftTrigger,
                value: 0.5
            }
        ]
    );
    assert!(
        matches!(&events[4..], [Event::GamepadConnected { device: 1, .. }]),
        "{events:?}"
    );
    assert_eq!(
        scan(
            &mut pads,
            [Reading::default(), Reading::new(&PSP_LIKE, 0, &[0.0, 0.0])]
        ),
        [Event::GamepadDisconnected { device: 0 }]
    );
}

#[test]
fn digital_axes_read_plus_minus_minus() {
    assert_eq!(
        [
            digital_axis(0b01, 0b01, 0b10),
            digital_axis(0b10, 0b01, 0b10),
            digital_axis(0b11, 0b01, 0b10),
            digital_axis(0b1, 0b1, 0)
        ],
        [1.0, -1.0, 0.0, 1.0]
    );
    assert_eq!(
        [byte_axis(0), byte_axis(128), byte_axis(255)],
        [-1.0, 0.0, 1.0]
    );
}

#[test]
fn one_touch_starts_moves_and_ends_where_it_was() {
    let mut touch = Touch::default();
    let mut events = Vec::new();
    for now in [
        Some(Vec2::new(1.0, 2.0)),
        Some(Vec2::new(1.0, 2.0)),
        Some(Vec2::new(3.0, 2.0)),
        None,
        None,
    ] {
        touch.events(5, now, |e| events.push(e));
    }
    assert_eq!(
        events,
        [
            Event::Touch {
                id: 5,
                phase: TouchPhase::Started,
                position: Vec2::new(1.0, 2.0)
            },
            Event::Touch {
                id: 5,
                phase: TouchPhase::Moved,
                position: Vec2::new(3.0, 2.0)
            },
            Event::Touch {
                id: 5,
                phase: TouchPhase::Ended,
                position: Vec2::new(3.0, 2.0)
            },
        ]
    );
}

#[test]
fn fingers_end_before_others_start_or_move() {
    let mut fingers = Fingers::default();
    let mut scan = |now: &[(u64, Vec2)]| {
        let mut events = Vec::new();
        fingers.events(now, |e| events.push(e));
        events
    };
    let (a, b) = ((3, Vec2::new(50.0, 100.0)), (4, Vec2::new(959.0, 543.0)));
    assert_eq!(
        scan(&[a]),
        [Event::Touch {
            id: 3,
            phase: TouchPhase::Started,
            position: a.1
        }]
    );
    assert!(scan(&[a]).is_empty());
    let moved = (3, Vec2::new(51.0, 100.0));
    assert_eq!(
        scan(&[moved, b]),
        [
            Event::Touch {
                id: 3,
                phase: TouchPhase::Moved,
                position: moved.1
            },
            Event::Touch {
                id: 4,
                phase: TouchPhase::Started,
                position: b.1
            }
        ]
    );
    assert_eq!(
        scan(&[b]),
        [Event::Touch {
            id: 3,
            phase: TouchPhase::Ended,
            position: moved.1
        }]
    );
}

#[test]
fn frame_lists_skip_what_is_not_a_number() {
    assert_eq!(dump::frame_list("60, 120,x,"), [60, 120]);
    assert!(dump::frame_list("").is_empty());
}

#[test]
fn tga_rows_are_bgra_top_first() {
    let pixels = [
        [0x11, 0x22, 0x33],
        [0x55, 0x66, 0x77],
        [0xaa, 0, 0],
        [0xbb, 0, 0],
    ];
    let out = dump::tga(2, 2, |x, y| pixels[y * 2 + x]);
    assert_eq!(&out[12..18], &[2, 0, 2, 0, 32, 0x28]);
    assert_eq!(
        &out[18..],
        &[
            0x33, 0x22, 0x11, 255, 0x77, 0x66, 0x55, 255, 0, 0, 0xaa, 255, 0, 0, 0xbb, 255
        ]
    );
}

#[cfg(feature = "seek-lz4")]
#[test]
fn a_block_dir_reads_its_block_files_as_logical_bytes_and_a_plain_dir_as_stored() {
    let dir = std::env::temp_dir().join(format!("ember-host-block-dir-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut stored = b"EMBLZ4B1".to_vec();
    stored.extend(64u32.to_le_bytes());
    stored.extend(20u32.to_le_bytes());
    stored.extend(31u32.to_le_bytes());
    stored.extend([0x1f, 9, 1, 0, 39, 0x50, 1, 2, 3, 4, 5]);
    std::fs::write(dir.join("level.dat"), &stored).unwrap();
    let mut logical = vec![9; 59];
    logical.extend([1, 2, 3, 4, 5]);

    let blocks = Assets::BlockDir(dir.clone(), ember_asset::BlockFiles::new(&["dat"])).open();
    let plain = Assets::Dir(dir.clone()).open();
    let (from_blocks, from_plain) = (blocks.read("level.dat"), plain.read("level.dat"));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(from_blocks.unwrap(), logical);
    assert_eq!(from_plain.unwrap(), stored);
}
