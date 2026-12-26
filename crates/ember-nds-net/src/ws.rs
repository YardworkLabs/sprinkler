//! A minimal WebSocket client (RFC 6455) for Sync: `ws://` only, no extensions or subprotocols.
//! Non-blocking and polled: `poll` does a bounded amount of socket work and reports events
//! through a callback. One buffer holds the received message being assembled at its start and
//! the unparsed socket bytes behind it; it never grows.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::config::{MAX_MESSAGES, MAX_RECV_CALLS, RX_MESSAGE, RX_SLACK, TX_CONTROL, TX_LIMIT};
use crate::sha1::{accept_for, base64};
use crate::sys::{self, Io, Link, Progress, Socket};

/// What `poll` reports. A `Closed` event comes once; `code` and `reason` are what the engine's
/// network layer reports: the server's close frame, 1005 for a close frame without a code, or
/// 1006 with a description of the local failure.
pub enum Event<'a> {
    Open,
    Binary(&'a [u8]),
    Text,
    Closed(u16, &'a str),
}

pub enum ConnectError {
    /// Not a `ws://host[:port][/path]` URL.
    Url(String),
    /// `wss://`: this client has no TLS.
    Tls,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Checked and ready to open; waiting for the host's network link (`sys::link`).
    Waiting,
    Connecting,
    Handshake,
    Open,
    /// A close frame was received and answered; the answer is being flushed.
    Closing,
    Closed,
}

enum Parsed {
    Need,
    Message,
    Close { code: u16, at: usize, len: usize },
    Fail(&'static str, u16),
}

pub struct Ws {
    url: String,
    host: String,
    port: u16,
    /// The HTTP upgrade request until `open` moves it into the send buffer.
    request: String,
    sock: Option<Socket>,
    state: State,
    accept: [u8; 28],
    rng: u64,
    rx: Vec<u8>,
    msg_len: usize,
    raw_off: usize,
    raw_end: usize,
    frame_left: usize,
    in_frame: bool,
    frame_fin: bool,
    in_message: bool,
    text: bool,
    tx: Vec<u8>,
    tx_head: usize,
    close_sent: bool,
    reported: bool,
}

pub struct Url<'a> {
    pub host: &'a str,
    pub port: u16,
    /// Path and query, without the fragment; empty means `/`.
    pub target: &'a str,
}

pub fn parse_url(url: &str) -> Result<Url<'_>, ConnectError> {
    let lower = |n: usize| url.get(..n).map(str::to_ascii_lowercase);
    if lower(6).as_deref() == Some("wss://") {
        return Err(ConnectError::Tls);
    }
    if lower(5).as_deref() != Some("ws://") {
        return Err(ConnectError::Url(format!(
            "{url}: the URL must start with ws:// (wss:// needs TLS, which the DS client lacks)"
        )));
    }
    let rest = url.get(5..).unwrap_or("").split('#').next().unwrap_or("");
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, target) = rest.split_at_checked(end).unwrap_or((rest, ""));
    if authority.starts_with('[') {
        return Err(ConnectError::Url(format!(
            "{url}: IPv6 addresses are not supported"
        )));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => {
            let port = port.parse::<u16>().ok().filter(|&p| p != 0);
            (
                host,
                port.ok_or_else(|| ConnectError::Url(format!("{url}: invalid port")))?,
            )
        }
        None => (authority, 80),
    };
    if host.is_empty() || host.len() > 253 || url.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err(ConnectError::Url(format!(
            "{url}: missing host, or spaces or control characters"
        )));
    }
    Ok(Url { host, port, target })
}

impl Ws {
    /// Checks the URL and prepares the upgrade request without touching the network. `open`
    /// connects; until then the connection is `Waiting` and `poll` opens it once the host's
    /// link is up.
    pub fn new(url: &str, seed: u64) -> Result<Ws, ConnectError> {
        let parsed = parse_url(url)?;
        let mut ws = Ws {
            url: String::from(url),
            host: String::from(parsed.host),
            port: parsed.port,
            request: String::new(),
            sock: None,
            state: State::Waiting,
            accept: [0; 28],
            rng: seed,
            rx: Vec::new(),
            msg_len: 0,
            raw_off: 0,
            raw_end: 0,
            frame_left: 0,
            in_frame: false,
            frame_fin: false,
            in_message: false,
            text: false,
            tx: Vec::new(),
            tx_head: 0,
            close_sent: false,
            reported: false,
        };
        let mut nonce = [0u8; 16];
        nonce[..8].copy_from_slice(&ws.random().to_le_bytes());
        nonce[8..].copy_from_slice(&ws.random().to_le_bytes());
        let mut key = [0u8; 24];
        base64(&nonce, &mut key);
        ws.accept = accept_for(&key);
        let key = core::str::from_utf8(&key).unwrap_or("");
        let target = if parsed.target.is_empty() || parsed.target.starts_with('?') {
            format!("/{}", parsed.target)
        } else {
            String::from(parsed.target)
        };
        let host = if parsed.port == 80 {
            String::from(parsed.host)
        } else {
            format!("{}:{}", parsed.host, parsed.port)
        };
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        if request.len() > TX_LIMIT {
            return Err(ConnectError::Url(format!("{url}: the URL is too long")));
        }
        ws.request = request;
        Ok(ws)
    }

    /// Resolves the host (an IPv4 literal never calls the resolver), opens a non-blocking socket
    /// and starts connecting. The HTTP upgrade request waits in the send buffer.
    pub fn open(&mut self) -> Result<(), String> {
        if self.state != State::Waiting {
            return Ok(());
        }
        let addr = sys::resolve(&self.host)?;
        let (sock, progress) = Socket::connect(addr, self.port)?;
        self.rx = vec![0; RX_MESSAGE + RX_SLACK];
        self.tx = Vec::with_capacity(TX_LIMIT + TX_CONTROL);
        self.tx.extend_from_slice(self.request.as_bytes());
        self.request = String::new();
        self.sock = Some(sock);
        self.state = if matches!(progress, Progress::Connected) {
            State::Handshake
        } else {
            State::Connecting
        };
        Ok(())
    }

    fn random(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn is_open(&self) -> bool {
        self.state == State::Open && !self.close_sent
    }

    /// Advances the connection by a bounded amount of work. `on` returns false to leave the
    /// remaining messages for the next call.
    pub fn poll(&mut self, on: &mut dyn FnMut(Event<'_>) -> bool) {
        if self.state == State::Waiting {
            match sys::link() {
                Link::Pending => return,
                Link::Failed(e) => return self.fail_link(&e, on),
                Link::Ready => {
                    if let Err(e) = self.open() {
                        return self.fail_link(&e, on);
                    }
                }
            }
        } else if self.sock.is_some()
            && let Link::Failed(e) = sys::link()
        {
            return self.fail_link(&e, on);
        }
        if self.state == State::Connecting {
            let Some(sock) = self.sock.as_mut() else {
                return;
            };
            match sock.poll_connect() {
                Progress::Pending => return,
                Progress::Failed(e) => return self.fail(&e, 0, on),
                Progress::Connected => self.state = State::Handshake,
            }
        }
        if self.state == State::Handshake && !self.handshake(on) {
            return;
        }
        if self.state == State::Closing {
            let _ = self.flush_tx();
            if self.tx_head == self.tx.len() || self.sock.is_none() {
                self.drop_socket();
            }
            return;
        }
        if self.state != State::Open {
            return;
        }
        if let Err(e) = self.flush_tx() {
            return self.fail(&e, 0, on);
        }
        let mut messages = 0;
        for _ in 0..MAX_RECV_CALLS {
            loop {
                match self.parse() {
                    Parsed::Need => break,
                    Parsed::Message => {
                        let n = self.msg_len;
                        let keep = if self.text {
                            on(Event::Text)
                        } else {
                            on(Event::Binary(&self.rx[..n]))
                        };
                        self.consume_message();
                        messages += 1;
                        if !keep || messages >= MAX_MESSAGES || self.state != State::Open {
                            return;
                        }
                    }
                    Parsed::Close { code, at, len } => {
                        if !self.close_sent {
                            let echo = if code == 1005 {
                                [0u8; 2]
                            } else {
                                code.to_be_bytes()
                            };
                            let _ =
                                self.push_frame(8, &echo[..if code == 1005 { 0 } else { 2 }], true);
                            self.close_sent = true;
                        }
                        self.state = State::Closing;
                        let _ = self.flush_tx();
                        if !self.reported {
                            self.reported = true;
                            let reason = core::str::from_utf8(&self.rx[at..at + len]).unwrap_or("");
                            on(Event::Closed(code, reason));
                        }
                        if self.tx_head == self.tx.len() {
                            self.drop_socket();
                        }
                        return;
                    }
                    Parsed::Fail(why, code) => return self.fail(why, code, on),
                }
            }
            if self.raw_off > self.msg_len {
                self.rx
                    .copy_within(self.raw_off..self.raw_end, self.msg_len);
                self.raw_end -= self.raw_off - self.msg_len;
                self.raw_off = self.msg_len;
            }
            if self.raw_end == self.rx.len() {
                return self.fail("the receive buffer is full", 1009, on);
            }
            let Some(sock) = self.sock.as_mut() else {
                return;
            };
            match sock.recv(&mut self.rx[self.raw_end..]) {
                Io::Done(n) => self.raw_end += n,
                Io::Again => return,
                Io::Eof => {
                    return self.fail(
                        "the server closed the connection without a close frame",
                        0,
                        on,
                    );
                }
                Io::Failed(e) => return self.fail(&e, 0, on),
            }
        }
    }

    /// Sends the upgrade request and checks the 101 response. True once the connection is open.
    fn handshake(&mut self, on: &mut dyn FnMut(Event<'_>) -> bool) -> bool {
        if let Err(e) = self.flush_tx() {
            self.fail(&e, 0, on);
            return false;
        }
        if self.tx_head != self.tx.len() {
            return false;
        }
        if self.raw_end == self.rx.len() {
            self.fail(
                "the upgrade response does not fit the receive buffer",
                0,
                on,
            );
            return false;
        }
        let Some(sock) = self.sock.as_mut() else {
            return false;
        };
        let from = self.raw_end.saturating_sub(3);
        match sock.recv(&mut self.rx[self.raw_end..]) {
            Io::Done(n) => self.raw_end += n,
            Io::Again => return false,
            Io::Eof => {
                self.fail("the server closed the connection during the upgrade", 0, on);
                return false;
            }
            Io::Failed(e) => {
                self.fail(&e, 0, on);
                return false;
            }
        }
        let Some(end) = self.rx[from..self.raw_end]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| from + p)
        else {
            if self.raw_end == self.rx.len() {
                self.fail(
                    "the upgrade response does not fit the receive buffer",
                    0,
                    on,
                );
            }
            return false;
        };
        if let Err(why) = check_response(&self.rx[..end], &self.accept) {
            self.fail(&why, 0, on);
            return false;
        }
        let rest = end + 4;
        self.rx.copy_within(rest..self.raw_end, 0);
        self.raw_end -= rest;
        self.raw_off = 0;
        self.msg_len = 0;
        self.state = State::Open;
        on(Event::Open);
        true
    }

    /// Parses buffered frames. Data payloads move down behind the message assembled at the
    /// start of the buffer, so a fragmented message ends up contiguous.
    fn parse(&mut self) -> Parsed {
        loop {
            if self.in_frame {
                let n = (self.raw_end - self.raw_off).min(self.frame_left);
                if n > 0 {
                    self.rx
                        .copy_within(self.raw_off..self.raw_off + n, self.msg_len);
                    self.msg_len += n;
                    self.raw_off += n;
                    self.frame_left -= n;
                }
                if self.raw_off == self.raw_end {
                    self.raw_off = self.msg_len;
                    self.raw_end = self.msg_len;
                }
                if self.frame_left > 0 {
                    return Parsed::Need;
                }
                self.in_frame = false;
                if self.frame_fin {
                    self.in_message = false;
                    return Parsed::Message;
                }
                continue;
            }
            let avail = self.raw_end - self.raw_off;
            if avail < 2 {
                return Parsed::Need;
            }
            let h = &self.rx[self.raw_off..self.raw_end];
            let fin = h[0] & 0x80 != 0;
            let op = h[0] & 0x0f;
            if h[0] & 0x70 != 0 {
                return Parsed::Fail(
                    "the server set reserved frame bits; no extension was negotiated",
                    1002,
                );
            }
            if h[1] & 0x80 != 0 {
                return Parsed::Fail("the server sent a masked frame", 1002);
            }
            let (header, len) = match h[1] & 0x7f {
                126 if avail >= 4 => (4, u64::from(u16::from_be_bytes([h[2], h[3]]))),
                127 if avail >= 10 => (
                    10,
                    u64::from_be_bytes([h[2], h[3], h[4], h[5], h[6], h[7], h[8], h[9]]),
                ),
                126 | 127 => return Parsed::Need,
                n => (2, u64::from(n)),
            };
            if len >> 63 != 0 {
                return Parsed::Fail("a frame length with the top bit set", 1002);
            }
            if op >= 8 {
                if !fin || len > 125 {
                    return Parsed::Fail("a fragmented or oversized control frame", 1002);
                }
                let len = len as usize;
                if avail - header < len {
                    return Parsed::Need;
                }
                let at = self.raw_off + header;
                self.raw_off = at + len;
                if self.raw_off == self.raw_end {
                    self.raw_off = self.msg_len;
                    self.raw_end = self.msg_len;
                }
                match op {
                    8 => {
                        if len == 1 {
                            return Parsed::Fail("a close frame with a 1-byte payload", 1002);
                        }
                        if len == 0 {
                            return Parsed::Close {
                                code: 1005,
                                at,
                                len: 0,
                            };
                        }
                        if core::str::from_utf8(&self.rx[at + 2..at + len]).is_err() {
                            return Parsed::Fail("the close reason is not UTF-8", 1007);
                        }
                        return Parsed::Close {
                            code: u16::from_be_bytes([self.rx[at], self.rx[at + 1]]),
                            at: at + 2,
                            len: len - 2,
                        };
                    }
                    9 => {
                        if !self.close_sent {
                            let mut payload = [0u8; 125];
                            payload[..len].copy_from_slice(&self.rx[at..at + len]);
                            let _ = self.push_frame(10, &payload[..len], true);
                        }
                    }
                    10 => {}
                    _ => return Parsed::Fail("an unknown control opcode", 1002),
                }
                continue;
            }
            match op {
                0 if !self.in_message => {
                    return Parsed::Fail("a continuation frame outside a message", 1002);
                }
                1 | 2 if self.in_message => {
                    return Parsed::Fail("a new message inside a fragmented message", 1002);
                }
                0..=2 => {}
                _ => return Parsed::Fail("an unknown data opcode", 1002),
            }
            if len > (RX_MESSAGE - self.msg_len) as u64 {
                return Parsed::Fail(
                    "a server message is larger than the DS receive buffer (RX_MESSAGE)",
                    1009,
                );
            }
            self.raw_off += header;
            self.in_frame = true;
            self.frame_left = len as usize;
            self.frame_fin = fin;
            if op != 0 {
                self.in_message = true;
                self.text = op == 1;
            }
        }
    }

    fn consume_message(&mut self) {
        let rest = self.raw_end - self.raw_off;
        self.rx.copy_within(self.raw_off..self.raw_end, 0);
        self.raw_off = 0;
        self.raw_end = rest;
        self.msg_len = 0;
        self.text = false;
    }

    /// Frames and masks one message. Data frames must fit `TX_LIMIT`; control frames may use the
    /// extra `TX_CONTROL` bytes.
    fn push_frame(&mut self, opcode: u8, payload: &[u8], control: bool) -> Result<(), ()> {
        if self.tx_head > 0 {
            self.tx.drain(..self.tx_head);
            self.tx_head = 0;
        }
        let limit = if control {
            TX_LIMIT + TX_CONTROL
        } else {
            TX_LIMIT
        };
        if self.tx.len() + 14 + payload.len() > limit {
            return Err(());
        }
        self.tx.push(0x80 | opcode);
        match payload.len() {
            n if n < 126 => self.tx.push(0x80 | n as u8),
            n if n <= 0xffff => {
                self.tx.push(0x80 | 126);
                self.tx.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                self.tx.push(0x80 | 127);
                self.tx.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        let key = (self.random() as u32).to_le_bytes();
        self.tx.extend_from_slice(&key);
        self.tx
            .extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i & 3]));
        Ok(())
    }

    /// Queues one binary message. Err when the send buffer is full or the connection is not open.
    pub fn send(&mut self, payload: &[u8]) -> Result<(), ()> {
        if !self.is_open() {
            return Err(());
        }
        self.push_frame(2, payload, false)
    }

    /// Starts the closing handshake; the server's answer is reported as a `Closed` event.
    pub fn close(&mut self, code: u16, reason: &str) {
        if self.close_sent || !matches!(self.state, State::Open) {
            return;
        }
        let mut payload = [0u8; 125];
        let reason = &reason.as_bytes()[..reason.len().min(123)];
        payload[..2].copy_from_slice(&code.to_be_bytes());
        payload[2..2 + reason.len()].copy_from_slice(reason);
        let _ = self.push_frame(8, &payload[..2 + reason.len()], true);
        self.close_sent = true;
    }

    /// Hands queued bytes to the socket without blocking.
    pub fn flush(&mut self) -> Result<(), String> {
        if matches!(
            self.state,
            State::Waiting | State::Connecting | State::Closed
        ) {
            return Ok(());
        }
        self.flush_tx()
    }

    fn flush_tx(&mut self) -> Result<(), String> {
        let Some(sock) = self.sock.as_mut() else {
            return Ok(());
        };
        while self.tx_head < self.tx.len() {
            match sock.send(&self.tx[self.tx_head..]) {
                Io::Done(n) => self.tx_head += n,
                Io::Again => return Ok(()),
                Io::Eof => return Err(String::from("send failed: the connection is closed")),
                Io::Failed(e) => return Err(e),
            }
        }
        self.tx.clear();
        self.tx_head = 0;
        Ok(())
    }

    /// Ends the connection after a local failure or a protocol violation by the server: sends a
    /// close frame with `code` if the connection is open, drops the socket and reports
    /// `Closed(1006, why)` unless a close was reported already.
    fn fail(&mut self, why: &str, code: u16, on: &mut dyn FnMut(Event<'_>) -> bool) {
        if self.state == State::Open && code != 0 && !self.close_sent {
            if self.push_frame(8, &code.to_be_bytes(), true).is_ok() {
                let _ = self.flush_tx();
            }
            self.close_sent = true;
        }
        self.drop_socket();
        if !self.reported {
            self.reported = true;
            on(Event::Closed(1006, why));
        }
    }

    /// A failure of the link or of opening the socket, named after the URL like a failed join.
    fn fail_link(&mut self, why: &str, on: &mut dyn FnMut(Event<'_>) -> bool) {
        let why = format!("{}: {why}", self.url);
        self.fail(&why, 0, on);
    }

    fn drop_socket(&mut self) {
        self.request = String::new();
        self.sock = None;
        self.state = State::Closed;
        self.rx = Vec::new();
        self.tx = Vec::new();
        self.tx_head = 0;
        self.msg_len = 0;
        self.raw_off = 0;
        self.raw_end = 0;
    }

    /// For `Sync_Stop`: sends a close frame if possible, tries once to hand it to the socket and
    /// closes the socket without waiting for the server.
    pub fn shutdown(mut self) {
        self.close(1000, "");
        let _ = self.flush_tx();
    }
}

fn header_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let (n, v) = line.split_once(':')?;
    n.trim().eq_ignore_ascii_case(name).then(|| v.trim())
}

/// Checks the HTTP response to the upgrade request (status line and headers, without the final
/// blank line).
fn check_response(head: &[u8], accept: &[u8; 28]) -> Result<(), String> {
    let head =
        core::str::from_utf8(head).map_err(|_| String::from("the upgrade response is not text"))?;
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap_or("");
    let mut words = status.split(' ');
    let version = words.next().unwrap_or("");
    let code = words.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(format!("the server did not answer with HTTP: {status:.60}"));
    }
    if code != "101" {
        return Err(format!(
            "the server refused the WebSocket upgrade: {status:.60}"
        ));
    }
    let (mut upgrade, mut connection, mut accepted) = (false, false, false);
    for line in lines {
        if let Some(v) = header_value(line, "upgrade") {
            upgrade = v.eq_ignore_ascii_case("websocket");
        } else if let Some(v) = header_value(line, "connection") {
            connection = v
                .split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("upgrade"));
        } else if let Some(v) = header_value(line, "sec-websocket-accept") {
            if v.as_bytes() != accept {
                return Err(String::from("Sec-WebSocket-Accept does not match the key"));
            }
            accepted = true;
        } else if header_value(line, "sec-websocket-protocol").is_some()
            || header_value(line, "sec-websocket-extensions").is_some()
        {
            return Err(String::from(
                "the server chose a subprotocol or extension that was not offered",
            ));
        }
    }
    if !(upgrade && connection && accepted) {
        return Err(String::from(
            "the upgrade response lacks Upgrade, Connection or Sec-WebSocket-Accept",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = parse_url("ws://127.0.0.1:7778/").ok().unwrap();
        assert_eq!((u.host, u.port, u.target), ("127.0.0.1", 7778, "/"));
        let u = parse_url("WS://example.org?room=1#x").ok().unwrap();
        assert_eq!((u.host, u.port, u.target), ("example.org", 80, "?room=1"));
        assert!(matches!(
            parse_url("wss://example.org/"),
            Err(ConnectError::Tls)
        ));
        assert!(matches!(
            parse_url("http://example.org/"),
            Err(ConnectError::Url(_))
        ));
        assert!(matches!(
            parse_url("ws://host:0/"),
            Err(ConnectError::Url(_))
        ));
        assert!(matches!(
            parse_url("ws://[::1]:80/"),
            Err(ConnectError::Url(_))
        ));
    }

    #[test]
    fn responses() {
        let accept = accept_for(b"dGhlIHNhbXBsZSBub25jZQ==");
        let ok = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=";
        assert!(check_response(ok, &accept).is_ok());
        let wrong = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: AAAALMBiTxaQ9kYGzzhZRbK+xOo=";
        assert!(check_response(wrong, &accept).is_err());
        assert!(check_response(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0", &accept).is_err());
    }
}
