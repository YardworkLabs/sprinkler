use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::{HOST_API, Memory, SCRATCH_LEN};

const ID_LIMIT: f64 = 9_007_199_254_740_992.0;

static STOPPED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn twine_wasm2c_memory(end: *mut *mut u8, size: *mut u64);
    fn twine_wasm2c_out(leaves: u32, values: *const f64);
}

pub fn memory() -> Memory {
    let (mut end, mut size) = (std::ptr::null_mut(), 0);
    // SAFETY: the glue reports the instance's memory, which lives for the program.
    unsafe {
        twine_wasm2c_memory(&mut end, &mut size);
        Memory::new(end, size)
    }
}

pub unsafe fn trapped(message: *const c_char) {
    // SAFETY: the caller's contract.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    log::error!(target: "ember_wasm2c", "the script stopped: {message}");
    STOPPED.store(true, Ordering::Release);
}

pub fn stopped() -> bool {
    STOPPED.load(Ordering::Acquire)
}

pub fn out_sink(values: &[f64]) {
    // SAFETY: `values` is valid for its length; the glue ignores a count the script exports no sink for.
    unsafe { twine_wasm2c_out(values.len() as u32, values.as_ptr()) }
}

pub fn handle_from_js(id: f64) -> Option<u64> {
    (id.fract() == 0.0 && (1.0..ID_LIMIT).contains(&id)).then_some(id as u64)
}

pub fn nullable_handle_from_js(id: f64) -> Option<u64> {
    if id == 0.0 {
        Some(0)
    } else {
        handle_from_js(id)
    }
}

pub fn u64_from_js(v: f64) -> Option<u64> {
    (v.fract() == 0.0 && (0.0..ID_LIMIT).contains(&v)).then_some(v as u64)
}

pub fn handle_to_js(import: &str, raw: u64) -> f64 {
    if raw as f64 >= ID_LIMIT {
        log::error!(target: "ember_wasm2c", "{import}: handle {raw:#x} does not fit an f64; returning 0");
        return 0.0;
    }
    raw as f64
}

pub fn span_ptr<T>(span: &[T]) -> *const T {
    if span.is_empty() {
        std::ptr::null()
    } else {
        span.as_ptr()
    }
}

static SCRATCH: AtomicU32 = AtomicU32::new(0);

pub fn register_scratch(addr: u32, len: i32) {
    if addr == 0
        || !addr.is_multiple_of(8)
        || !usize::try_from(len).is_ok_and(|len| len >= SCRATCH_LEN)
    {
        log::error!(target: "ember_wasm2c", "bad scratch block {addr:#x}/{len}");
        return;
    }
    SCRATCH.store(addr, Ordering::Relaxed);
}

pub fn scratch(mem: Memory) -> Option<Scratch> {
    let addr = SCRATCH.load(Ordering::Relaxed);
    (addr != 0 && mem.contains(addr, SCRATCH_LEN as u64 * 8)).then_some(Scratch { mem, addr })
}

pub struct Scratch {
    mem: Memory,
    addr: u32,
}

impl Scratch {
    pub fn get(&self, slot: u32) -> f64 {
        self.mem.get(self.addr + slot * 8)
    }

    pub fn set(&self, slot: u32, value: f64) {
        self.mem.set(self.addr + slot * 8, value);
    }
}

pub fn module_mask() -> i32 {
    HOST_API
        .slots()
        .iter()
        .enumerate()
        .filter(|(_, header)| !header.is_null())
        .fold(0, |mask, (i, _)| mask | 1 << i)
}

pub fn module_version(slot: i32) -> i32 {
    let Some(header) = usize::try_from(slot)
        .ok()
        .and_then(|slot| HOST_API.slots().get(slot).copied())
    else {
        return 0;
    };
    // SAFETY: HOST_API slots are null or point to 'static tables, each starting with its header.
    unsafe { header.as_ref() }.map_or(0, |header| header.version as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trap_stops_the_script_for_good() {
        assert!(!stopped());
        // SAFETY: a NUL-terminated string.
        unsafe { trapped(c"out of bounds memory access".as_ptr()) };
        assert!(stopped());
    }
}
