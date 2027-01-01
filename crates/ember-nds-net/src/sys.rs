use alloc::format;
use alloc::string::String;

pub enum Link {
    Ready,
    Pending,
    Failed(String),
}

pub fn link_from_code(code: i32) -> Link {
    match code {
        0 => Link::Ready,
        1 => Link::Pending,
        -1 => Link::Failed(String::from(
            "no saved Wi-Fi connection: set one up in the Nintendo Wi-Fi Connection settings of a DS game",
        )),
        -2 => Link::Failed(String::from("access point not found")),
        -3 => Link::Failed(String::from(
            "the access point refused the connection: check the WEP key; DS mode cannot join WPA networks",
        )),
        -4 => Link::Failed(String::from(
            "no address: the access point gave no DHCP lease",
        )),
        -5 => Link::Failed(String::from("the Wi-Fi radio did not start")),
        -6 => Link::Failed(String::from("the Wi-Fi connection was lost")),
        code => Link::Failed(format!("the Wi-Fi link failed (code {code})")),
    }
}

pub enum Io {
    Done(usize),
    Again,
    Eof,
    Failed(String),
}

pub enum Progress {
    Connected,
    Pending,
    Failed(String),
}

pub fn parse_ipv4(host: &str) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    let mut parts = host.split('.');
    for slot in &mut out {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let value: u32 = part.bytes().fold(0, |v, b| v * 10 + u32::from(b - b'0'));
        *slot = u8::try_from(value).ok()?;
    }
    parts.next().is_none().then_some(out)
}

#[cfg(not(feature = "host"))]
pub use ds::*;
#[cfg(feature = "host")]
pub use host::*;

#[cfg(not(feature = "host"))]
mod ds {
    use super::{Io, Link, Progress, link_from_code, parse_ipv4};
    use alloc::format;
    use alloc::string::String;
    use core::cell::UnsafeCell;
    #[cfg(feature = "resolver")]
    use core::ffi::c_char;
    use core::ffi::{c_int, c_void};

    struct Stats(UnsafeCell<(u32, i32)>);

    // SAFETY: the DS host calls this crate from one thread only.
    unsafe impl Sync for Stats {}

    static STATS: Stats = Stats(UnsafeCell::new((0, 0)));

    fn note_error(errno: i32) {
        // SAFETY: single-threaded, non-reentrant use (see `Stats`).
        let stats = unsafe { &mut *STATS.0.get() };
        stats.0 = stats.0.wrapping_add(1);
        stats.1 = errno;
    }

    pub fn errors() -> (u32, i32) {
        // SAFETY: single-threaded, non-reentrant use (see `Stats`).
        unsafe { *STATS.0.get() }
    }

    const AF_INET: u8 = 2;
    const SOCK_STREAM: c_int = 1;
    const IPPROTO_TCP: c_int = 6;
    const FIONBIO: c_int = 1;
    const EINTR: c_int = 4;
    const EAGAIN: c_int = 11;
    const EINPROGRESS: c_int = 119;
    const EALREADY: c_int = 120;
    const EISCONN: c_int = 127;

    #[repr(C)]
    struct SockAddrIn {
        sin_family: u8,
        sin_port: u16,
        sin_addr: u32,
        sin_zero: [u8; 8],
    }

    #[cfg(feature = "resolver")]
    #[repr(C)]
    #[allow(dead_code)]
    struct HostEnt {
        h_name: *mut c_char,
        h_aliases: *mut *mut c_char,
        h_addrtype: c_int,
        h_length: c_int,
        h_addr_list: *mut *mut c_char,
    }

    unsafe extern "C" {
        fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
        fn closesocket(socket: c_int) -> c_int;
        fn connect(socket: c_int, addr: *const SockAddrIn, addr_len: u32) -> c_int;
        fn send(socket: c_int, data: *const c_void, length: usize, flags: c_int) -> isize;
        fn recv(socket: c_int, data: *mut c_void, length: usize, flags: c_int) -> isize;
        fn ioctl(fd: c_int, request: c_int, ...) -> c_int;
        #[cfg(feature = "resolver")]
        fn gethostbyname(name: *const c_char) -> *mut HostEnt;
        fn __errno() -> *mut c_int;
        fn ember_nds_net_link(join: u32) -> i32;
        fn ember_nds_net_millis() -> u32;
    }

    pub fn link(join: bool) -> Link {
        // SAFETY: a plain host call; it never calls back into this crate.
        link_from_code(unsafe { ember_nds_net_link(u32::from(join)) })
    }

    pub fn millis() -> u32 {
        // SAFETY: a plain host call; it never calls back into this crate.
        unsafe { ember_nds_net_millis() }
    }

    fn errno() -> c_int {
        // SAFETY: newlib returns the calling thread's errno slot, which is always valid.
        unsafe { *__errno() }
    }

    fn describe(what: &str, e: c_int) -> String {
        note_error(e);
        format!("{what} failed (errno {e})")
    }

    pub fn resolve(host: &str) -> Result<[u8; 4], String> {
        if let Some(addr) = parse_ipv4(host) {
            return Ok(addr);
        }
        resolve_name(host)
    }

    #[cfg(feature = "resolver")]
    fn resolve_name(host: &str) -> Result<[u8; 4], String> {
        let mut name = [0u8; 256];
        if host.len() >= name.len() || host.bytes().any(|b| b == 0) {
            return Err(String::from("the host name is too long"));
        }
        name[..host.len()].copy_from_slice(host.as_bytes());
        // SAFETY: `name` is NUL-terminated. dswifi returns a static hostent or null.
        let entry = unsafe { gethostbyname(name.as_ptr().cast()) };
        // SAFETY: a non-null hostent from gethostbyname has valid fields until the next call.
        unsafe {
            if entry.is_null()
                || (*entry).h_length != 4
                || (*entry).h_addr_list.is_null()
                || (*(*entry).h_addr_list).is_null()
            {
                return Err(format!("could not resolve {host}"));
            }
            let first = *(*entry).h_addr_list as *const u8;
            Ok([*first, *first.add(1), *first.add(2), *first.add(3)])
        }
    }

    #[cfg(not(feature = "resolver"))]
    fn resolve_name(host: &str) -> Result<[u8; 4], String> {
        Err(format!(
            "{host} is not an IPv4 address and this build has no resolver"
        ))
    }

    pub struct Socket {
        fd: c_int,
        addr: SockAddrIn,
    }

    impl Socket {
        pub fn connect(addr: [u8; 4], port: u16) -> Result<(Socket, Progress), String> {
            // SAFETY: plain BSD calls on a descriptor this function owns.
            let fd = unsafe { socket(c_int::from(AF_INET), SOCK_STREAM, IPPROTO_TCP) };
            if fd < 0 {
                return Err(describe("socket", errno()));
            }
            let s = Socket {
                fd,
                addr: SockAddrIn {
                    sin_family: AF_INET,
                    sin_port: port.to_be(),
                    sin_addr: u32::from_ne_bytes(addr),
                    sin_zero: [0; 8],
                },
            };
            let mut one: c_int = 1;
            // SAFETY: FIONBIO takes a pointer to an int flag.
            if unsafe { ioctl(fd, FIONBIO, &mut one as *mut c_int) } < 0 {
                return Err(describe("ioctl(FIONBIO)", errno()));
            }
            let progress = s.attempt();
            match progress {
                Progress::Failed(e) => Err(e),
                p => Ok((s, p)),
            }
        }

        fn attempt(&self) -> Progress {
            // SAFETY: `addr` is a valid sockaddr_in for the whole call.
            let r = unsafe {
                connect(
                    self.fd,
                    &self.addr,
                    core::mem::size_of::<SockAddrIn>() as u32,
                )
            };
            if r == 0 {
                return Progress::Connected;
            }
            match errno() {
                EISCONN => Progress::Connected,
                EINPROGRESS | EALREADY | EAGAIN | EINTR => Progress::Pending,
                e => Progress::Failed(describe("connect", e)),
            }
        }

        pub fn poll_connect(&mut self) -> Progress {
            self.attempt()
        }

        pub fn send(&mut self, data: &[u8]) -> Io {
            // SAFETY: `data` is valid for `data.len()` bytes.
            let n = unsafe { send(self.fd, data.as_ptr().cast(), data.len(), 0) };
            if n >= 0 {
                return if n == 0 {
                    Io::Again
                } else {
                    Io::Done(n as usize)
                };
            }
            match errno() {
                EAGAIN | EINTR => Io::Again,
                e => Io::Failed(describe("send", e)),
            }
        }

        pub fn recv(&mut self, buf: &mut [u8]) -> Io {
            // SAFETY: `buf` is valid for writes of `buf.len()` bytes.
            let n = unsafe { recv(self.fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n > 0 {
                return Io::Done(n as usize);
            }
            if n == 0 {
                return Io::Eof;
            }
            match errno() {
                EAGAIN | EINTR => Io::Again,
                e => Io::Failed(describe("recv", e)),
            }
        }
    }

    impl Drop for Socket {
        fn drop(&mut self) {
            // SAFETY: the descriptor is owned and closed once.
            unsafe { closesocket(self.fd) };
        }
    }
}

#[cfg(feature = "host")]
mod host {
    use super::{Io, Link, Progress, link_from_code, parse_ipv4};
    use std::cell::Cell;
    use std::io::{ErrorKind, Read, Write};
    use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
    use std::sync::LazyLock;
    use std::time::{Duration, Instant};

    static START: LazyLock<Instant> = LazyLock::new(Instant::now);

    thread_local! {
        static LINK: Cell<i32> = const { Cell::new(0) };
        static SKIPPED: Cell<u32> = const { Cell::new(0) };
        static STATS: Cell<(u32, i32)> = const { Cell::new((0, 0)) };
        static STALL_CONNECT: Cell<bool> = const { Cell::new(false) };
    }

    fn note_error(errno: i32) {
        STATS.with(|s| s.set((s.get().0.wrapping_add(1), errno)));
    }

    pub fn errors() -> (u32, i32) {
        STATS.with(Cell::get)
    }

    pub fn stall_connect(stall: bool) {
        STALL_CONNECT.with(|s| s.set(stall));
    }

    fn connect_progress() -> Progress {
        if STALL_CONNECT.with(Cell::get) {
            Progress::Pending
        } else {
            Progress::Connected
        }
    }

    pub fn link(_join: bool) -> Link {
        link_from_code(LINK.with(Cell::get))
    }

    pub fn millis() -> u32 {
        (START.elapsed().as_millis() as u32).wrapping_add(SKIPPED.with(Cell::get))
    }

    pub fn skip_millis(ms: u32) {
        SKIPPED.with(|s| s.set(s.get().wrapping_add(ms)));
    }

    pub fn set_link_code(code: i32) {
        LINK.with(|l| l.set(code));
    }

    fn failed(what: &str, e: &std::io::Error) -> String {
        note_error(e.raw_os_error().unwrap_or(-1));
        format!("{what} failed: {e}")
    }

    pub fn resolve(host: &str) -> Result<[u8; 4], String> {
        if let Some(addr) = parse_ipv4(host) {
            return Ok(addr);
        }
        let addrs = (host, 0)
            .to_socket_addrs()
            .map_err(|e| format!("could not resolve {host}: {e}"))?;
        addrs
            .filter_map(|a| match a {
                SocketAddr::V4(v4) => Some(v4.ip().octets()),
                SocketAddr::V6(_) => None,
            })
            .next()
            .ok_or_else(|| format!("{host} has no IPv4 address"))
    }

    pub struct Socket {
        stream: TcpStream,
    }

    impl Socket {
        pub fn connect(addr: [u8; 4], port: u16) -> Result<(Socket, Progress), String> {
            let target = SocketAddr::from((addr, port));
            let stream = TcpStream::connect_timeout(&target, Duration::from_secs(10))
                .map_err(|e| failed("connect", &e))?;
            stream
                .set_nonblocking(true)
                .map_err(|e| failed("set_nonblocking", &e))?;
            let _ = stream.set_nodelay(true);
            Ok((Socket { stream }, connect_progress()))
        }

        pub fn poll_connect(&mut self) -> Progress {
            connect_progress()
        }

        pub fn send(&mut self, data: &[u8]) -> Io {
            match self.stream.write(data) {
                Ok(0) => Io::Again,
                Ok(n) => Io::Done(n),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    Io::Again
                }
                Err(e) => Io::Failed(failed("send", &e)),
            }
        }

        pub fn recv(&mut self, buf: &mut [u8]) -> Io {
            match self.stream.read(buf) {
                Ok(0) => Io::Eof,
                Ok(n) => Io::Done(n),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    Io::Again
                }
                Err(e) => Io::Failed(failed("recv", &e)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_ipv4;

    #[test]
    fn ipv4_literals() {
        assert_eq!(parse_ipv4("192.168.1.20"), Some([192, 168, 1, 20]));
        assert_eq!(parse_ipv4("0.0.0.255"), Some([0, 0, 0, 255]));
        for name in [
            "",
            "1.2.3",
            "1.2.3.4.5",
            "1.2.3.256",
            "1..2.3",
            "1.2.3.+4",
            "host",
        ] {
            assert_eq!(parse_ipv4(name), None, "{name}");
        }
    }
}
