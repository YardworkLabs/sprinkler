use std::alloc::{Layout, alloc, dealloc};

const BUFFER: usize = 0x10_0000;

unsafe extern "C" {
    fn socInit(context_addr: *mut u32, context_size: u32) -> i32;
    fn socExit() -> i32;
}

pub struct Sockets(*mut u8);

impl Sockets {
    pub fn start() -> Option<Self> {
        let layout = layout();
        // SAFETY: a non-zero size.
        let buffer = unsafe { alloc(layout) };
        if buffer.is_null() {
            log::error!("net: no memory for the socket service's buffer");
            return None;
        }
        // SAFETY: a 0x1000-aligned buffer of BUFFER bytes that nothing else uses until socExit.
        let result = unsafe { socInit(buffer.cast(), BUFFER as u32) };
        if result < 0 {
            log::error!("net: socInit failed ({result:#010x})");
            // SAFETY: allocated above with this layout; the service did not take it.
            unsafe { dealloc(buffer, layout) };
            return None;
        }
        Some(Self(buffer))
    }
}

impl Drop for Sockets {
    fn drop(&mut self) {
        // SAFETY: the service started in `start`.
        let result = unsafe { socExit() };
        if result < 0 {
            log::error!("net: socExit failed ({result:#010x}), leaking its buffer");
            return;
        }
        // SAFETY: allocated in `start` with this layout; socExit gave it back to the app.
        unsafe { dealloc(self.0, layout()) };
    }
}

fn layout() -> Layout {
    Layout::from_size_align(BUFFER, 0x1000).expect("a valid layout")
}
