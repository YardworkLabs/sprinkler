//! The DS runtime glue: heap allocations go to the host's newlib `malloc`, and a panic hands its
//! message to the host, which decides how to show it and never returns.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::fmt::Write;
use core::panic::PanicInfo;

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn memalign(align: usize, size: usize) -> *mut c_void;
    fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
    /// Provided by the host: shows `len` bytes of UTF-8 at `msg` and stops.
    fn ember_nds_net_panic(msg: *const u8, len: usize) -> !;
}

/// newlib's `malloc` returns 8-byte aligned blocks on ARM.
const MALLOC_ALIGN: usize = 8;

struct Malloc;

unsafe impl GlobalAlloc for Malloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: plain libc allocation; a null result is reported by the caller.
        unsafe {
            if layout.align() <= MALLOC_ALIGN {
                malloc(layout.size()).cast()
            } else {
                memalign(layout.align(), layout.size()).cast()
            }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from malloc, memalign or realloc.
        unsafe { free(ptr.cast()) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if layout.align() <= MALLOC_ALIGN {
            // SAFETY: `ptr` came from malloc; realloc keeps malloc's alignment.
            return unsafe { realloc(ptr.cast(), new_size).cast() };
        }
        // SAFETY: the default reallocation through alloc and dealloc above.
        unsafe {
            let new = self.alloc(Layout::from_size_align_unchecked(new_size, layout.align()));
            if !new.is_null() {
                core::ptr::copy_nonoverlapping(ptr, new, layout.size().min(new_size));
                self.dealloc(ptr, layout);
            }
            new
        }
    }
}

#[global_allocator]
static ALLOCATOR: Malloc = Malloc;

/// The panic message buffer: 128 bytes of static memory, written once.
struct Buffer {
    bytes: [u8; 128],
    len: usize,
}

impl Write for Buffer {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let n = s.len().min(self.bytes.len() - self.len);
        self.bytes[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

struct Message(UnsafeCell<Buffer>);

// SAFETY: written only by the panic handler, which never returns, on the single thread.
unsafe impl Sync for Message {}

static MESSAGE: Message = Message(UnsafeCell::new(Buffer {
    bytes: [0; 128],
    len: 0,
}));

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    // SAFETY: see `Message`.
    let out = unsafe { &mut *MESSAGE.0.get() };
    out.len = 0;
    let _ = write!(out, "ember-nds-net: {}", info.message());
    if let Some(at) = info.location() {
        let _ = write!(out, " at {}:{}", at.file(), at.line());
    }
    let mut len = out.len;
    while len > 0 && core::str::from_utf8(&out.bytes[..len]).is_err() {
        len -= 1;
    }
    // SAFETY: the host's handler takes the bytes and never returns.
    unsafe { ember_nds_net_panic(out.bytes.as_ptr(), len) }
}
