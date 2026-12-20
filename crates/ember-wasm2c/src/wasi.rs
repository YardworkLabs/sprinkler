use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::Memory;

pub const ESUCCESS: u32 = 0;
pub const EBADF: u32 = 8;
pub const EFAULT: u32 = 21;
pub const EINVAL: u32 = 28;
pub const ENOSYS: u32 = 52;
pub const ESPIPE: u32 = 70;

const LINE_MAX: usize = 1024;

pub fn environ_sizes_get(mem: Memory, count: u32, size: u32) -> u32 {
    if !mem.contains(count, 4) || !mem.contains(size, 4) {
        return EFAULT;
    }
    mem.set(count, 0u32);
    mem.set(size, 0u32);
    ESUCCESS
}

pub fn clock_time_get(mem: Memory, id: u32, out: u32) -> u32 {
    static START: OnceLock<Instant> = OnceLock::new();
    let ns = match id {
        0 => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |t| t.as_nanos() as u64),
        1..=3 => START.get_or_init(Instant::now).elapsed().as_nanos() as u64,
        _ => return EINVAL,
    };
    if !mem.contains(out, 8) {
        return EFAULT;
    }
    mem.set(out, ns);
    ESUCCESS
}

pub fn random_get(mem: Memory, buf: u32, len: u32) -> u32 {
    static STATE: AtomicU64 = AtomicU64::new(0);
    if !mem.contains(buf, u64::from(len)) {
        return EFAULT;
    }
    let mut s = STATE.load(Ordering::Relaxed);
    if s == 0 {
        s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x9E37_79B9, |t| t.as_nanos() as u64)
            | 1;
    }
    for i in 0..len {
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        mem.set(buf + i, (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8);
    }
    STATE.store(s, Ordering::Relaxed);
    ESUCCESS
}

pub fn fd_write(mem: Memory, fd: u32, iovs: u32, n: u32, nwritten: u32) -> u32 {
    static LINES: Mutex<[Vec<u8>; 2]> = Mutex::new([Vec::new(), Vec::new()]);
    let Some(stream) = fd.checked_sub(1).filter(|&s| s < 2) else {
        return EBADF;
    };
    if !mem.contains(iovs, u64::from(n) * 8) || !mem.contains(nwritten, 4) {
        return EFAULT;
    }
    let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
    let line = &mut lines[stream as usize];
    let mut total = 0u32;
    for k in 0..n {
        let (p, len) = (
            mem.get::<u32>(iovs + 8 * k),
            mem.get::<u32>(iovs + 8 * k + 4),
        );
        let Some(bytes) = i32::try_from(len).ok().and_then(|len| mem.bytes(p, len)) else {
            return EFAULT;
        };
        for b in bytes {
            if b != b'\n' {
                line.push(b);
            }
            if b == b'\n' || line.len() == LINE_MAX {
                let text = String::from_utf8_lossy(line);
                if stream == 0 {
                    log::info!(target: "script", "{text}");
                } else {
                    log::warn!(target: "script", "{text}");
                }
                line.clear();
            }
        }
        total = total.wrapping_add(len);
    }
    mem.set(nwritten, total);
    ESUCCESS
}

pub fn fd_fdstat_get(mem: Memory, fd: u32, out: u32) -> u32 {
    if fd > 2 {
        return EBADF;
    }
    if !mem.contains(out, 24) {
        return EFAULT;
    }
    mem.set(out, 2u8);
    mem.set(out + 2, 0u16);
    mem.set(out + 8, u64::MAX);
    mem.set(out + 16, u64::MAX);
    ESUCCESS
}

#[doc(hidden)]
#[macro_export]
macro_rules! wasi {
    () => {
        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_environ_sizes_get")]
        extern "C" fn wasi_environ_sizes_get(
            _: *mut ::core::ffi::c_void,
            count: u32,
            size: u32,
        ) -> u32 {
            $crate::wasi::environ_sizes_get($crate::rt::memory(), count, size)
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_environ_get")]
        extern "C" fn wasi_environ_get(
            _: *mut ::core::ffi::c_void,
            _environ: u32,
            _buf: u32,
        ) -> u32 {
            $crate::wasi::ESUCCESS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_clock_time_get")]
        extern "C" fn wasi_clock_time_get(
            _: *mut ::core::ffi::c_void,
            id: u32,
            _precision: u64,
            out: u32,
        ) -> u32 {
            $crate::wasi::clock_time_get($crate::rt::memory(), id, out)
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_random_get")]
        extern "C" fn wasi_random_get(_: *mut ::core::ffi::c_void, buf: u32, len: u32) -> u32 {
            $crate::wasi::random_get($crate::rt::memory(), buf, len)
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_write")]
        extern "C" fn wasi_fd_write(
            _: *mut ::core::ffi::c_void,
            fd: u32,
            iovs: u32,
            n: u32,
            nwritten: u32,
        ) -> u32 {
            $crate::wasi::fd_write($crate::rt::memory(), fd, iovs, n, nwritten)
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_fdstat_get")]
        extern "C" fn wasi_fd_fdstat_get(_: *mut ::core::ffi::c_void, fd: u32, out: u32) -> u32 {
            $crate::wasi::fd_fdstat_get($crate::rt::memory(), fd, out)
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_close")]
        extern "C" fn wasi_fd_close(_: *mut ::core::ffi::c_void, fd: u32) -> u32 {
            if fd <= 2 {
                $crate::wasi::ESUCCESS
            } else {
                $crate::wasi::EBADF
            }
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_seek")]
        extern "C" fn wasi_fd_seek(
            _: *mut ::core::ffi::c_void,
            fd: u32,
            _offset: u64,
            _whence: u32,
            _out: u32,
        ) -> u32 {
            if fd <= 2 {
                $crate::wasi::ESPIPE
            } else {
                $crate::wasi::EBADF
            }
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_prestat_get")]
        extern "C" fn wasi_fd_prestat_get(_: *mut ::core::ffi::c_void, _fd: u32, _out: u32) -> u32 {
            $crate::wasi::EBADF
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_prestat_dir_name")]
        extern "C" fn wasi_fd_prestat_dir_name(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _path: u32,
            _len: u32,
        ) -> u32 {
            $crate::wasi::EBADF
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_advise")]
        extern "C" fn wasi_fd_advise(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _offset: u64,
            _len: u64,
            _advice: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_fdstat_set_flags")]
        extern "C" fn wasi_fd_fdstat_set_flags(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _flags: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_filestat_get")]
        extern "C" fn wasi_fd_filestat_get(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _out: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_pread")]
        extern "C" fn wasi_fd_pread(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _iovs: u32,
            _n: u32,
            _offset: u64,
            _out: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_read")]
        extern "C" fn wasi_fd_read(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _iovs: u32,
            _n: u32,
            _out: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_fd_readdir")]
        extern "C" fn wasi_fd_readdir(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _buf: u32,
            _len: u32,
            _cookie: u64,
            _out: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_path_filestat_get")]
        extern "C" fn wasi_path_filestat_get(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _flags: u32,
            _path: u32,
            _len: u32,
            _out: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_path_open")]
        #[allow(clippy::too_many_arguments)]
        extern "C" fn wasi_path_open(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _dirflags: u32,
            _path: u32,
            _len: u32,
            _oflags: u32,
            _rights: u64,
            _inheriting: u64,
            _fdflags: u32,
            _out: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_path_readlink")]
        extern "C" fn wasi_path_readlink(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _path: u32,
            _len: u32,
            _buf: u32,
            _buf_len: u32,
            _out: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_path_unlink_file")]
        extern "C" fn wasi_path_unlink_file(
            _: *mut ::core::ffi::c_void,
            _fd: u32,
            _path: u32,
            _len: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_poll_oneoff")]
        extern "C" fn wasi_poll_oneoff(
            _: *mut ::core::ffi::c_void,
            _in: u32,
            _out: u32,
            _n: u32,
            _events: u32,
        ) -> u32 {
            $crate::wasi::ENOSYS
        }

        #[unsafe(export_name = "w2c_wasi__snapshot__preview1_sched_yield")]
        extern "C" fn wasi_sched_yield(_: *mut ::core::ffi::c_void) -> u32 {
            $crate::wasi::ESUCCESS
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_memory(len: usize, f: impl FnOnce(Memory, &dyn Fn() -> Vec<u8>)) {
        let mut buf = vec![0u8; len];
        let ptr = buf.as_mut_ptr();
        // SAFETY: `buf` outlives `f`, and the read-back closure only runs between accesses.
        let mem = unsafe { Memory::new(ptr.add(len), len as u64) };
        let wasm = move || {
            // SAFETY: as above.
            let native = unsafe { std::slice::from_raw_parts(ptr, len) };
            native.iter().rev().copied().collect()
        };
        f(mem, &wasm);
    }

    #[test]
    fn fdstat_describes_stdio_little_endian() {
        with_memory(64, |mem, wasm| {
            assert_eq!(fd_fdstat_get(mem, 1, 8), ESUCCESS);
            let w = wasm();
            assert_eq!(w[8], 2);
            assert_eq!(w[16..32], [0xff; 16]);
            assert_eq!(fd_fdstat_get(mem, 3, 8), EBADF);
            assert_eq!(fd_fdstat_get(mem, 1, 48), EFAULT);
        });
    }

    #[test]
    fn fd_write_counts_every_iovec() {
        with_memory(64, |mem, wasm| {
            mem.set_bytes(32, b"hi\nthere");
            mem.set(0, 32u32);
            mem.set(4, 3u32);
            mem.set(8, 35u32);
            mem.set(12, 5u32);
            assert_eq!(fd_write(mem, 1, 0, 2, 16), ESUCCESS);
            assert_eq!(wasm()[16..20], 8u32.to_le_bytes());
            assert_eq!(fd_write(mem, 3, 0, 2, 16), EBADF);
            mem.set(12, 64u32);
            assert_eq!(fd_write(mem, 2, 0, 2, 16), EFAULT);
        });
    }

    #[test]
    fn clocks_write_nanoseconds() {
        with_memory(16, |mem, wasm| {
            assert_eq!(clock_time_get(mem, 0, 0), ESUCCESS);
            let realtime = u64::from_le_bytes(wasm()[..8].try_into().unwrap());
            assert!(realtime > 1_600_000_000 * 1_000_000_000);
            assert_eq!(clock_time_get(mem, 1, 8), ESUCCESS);
            assert_eq!(clock_time_get(mem, 4, 8), EINVAL);
            assert_eq!(clock_time_get(mem, 1, 9), EFAULT);
        });
    }
}
