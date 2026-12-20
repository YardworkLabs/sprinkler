use std::ffi::c_void;

use crate::input::{PLAYERS, Pad};

#[repr(C)]
#[derive(Default)]
pub struct Input {
    pub pads: [Pad; PLAYERS],
    pub touches: u32,
    pub ids: [u32; 16],
    pub x: [u32; 16],
    pub y: [u32; 16],
}

unsafe extern "C" {
    fn esw_debug(line: *const u8, len: usize);
    pub fn esw_init() -> u32;
    pub fn esw_exit();
    #[cfg(feature = "net-http")]
    pub fn esw_sockets_init() -> u32;
    #[cfg(feature = "net-http")]
    pub fn esw_sockets_exit();
    pub fn esw_main_loop() -> bool;
    pub fn esw_docked() -> bool;
    pub fn esw_focused() -> bool;
    pub fn esw_window(width: u32, height: u32) -> *mut c_void;
    pub fn esw_input_init();
    pub fn esw_input(out: *mut Input);
    pub fn esw_audio_open(sample_rate: *mut u32, channels: *mut u32) -> u32;
    pub fn esw_audio_output(pcm: *const i16, bytes: u32) -> u32;
    pub fn esw_audio_close();
    pub fn esw_heap_free() -> u64;
    fn getrandom(buf: *mut c_void, len: usize, flags: u32) -> isize;
}

pub fn fill_random(dest: &mut [u8]) -> Result<(), ::getrandom::Error> {
    // SAFETY: the shim's getrandom fills all `len` bytes of `dest` from the kernel's generator.
    unsafe { getrandom(dest.as_mut_ptr().cast(), dest.len(), 0) };
    Ok(())
}

#[unsafe(no_mangle)]
unsafe extern "Rust" fn __getrandom_v03_custom(
    dest: *mut u8,
    len: usize,
) -> Result<(), getrandom03::Error> {
    // SAFETY: getrandom 0.3 and 0.4 pass a writable buffer of `len` bytes.
    unsafe { getrandom(dest.cast(), len, 0) };
    Ok(())
}

pub fn debug(line: &str) {
    // SAFETY: svcOutputDebugString reads `len` bytes of `line`.
    unsafe { esw_debug(line.as_ptr(), line.len()) };
}
