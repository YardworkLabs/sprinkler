//! The client half of the engine's `sync` and `instances` script modules
//! (`crates/ember-script/src/modules/sync.rs`, `modules/instances.rs`): schema registration,
//! join, the per-frame pump of the WebSocket into `ember_sync::Client`, flush, poll, stop and
//! `last_error`. Everything runs on the caller's thread; no call blocks except the name lookup
//! of a join to a host name.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::UnsafeCell;

use ember_sync::{
    Audience, Client, EntityDef, EntityOptions, FieldDef, Kind, MessageDef, MessageKind,
    OnOwnerLost, PolicyOverrides, Relevance, Schema,
};

use crate::sys::{self, Link};
use crate::ws::{ConnectError, Event, Ws};

pub const RESULT_OK: u32 = 0;
pub const RESULT_BUSY: u32 = 1;
pub const RESULT_INVALID: u32 = 2;
pub const RESULT_UNAVAILABLE: u32 = 3;
pub const ROLE_NONE: u32 = 0;
pub const ROLE_CLIENT: u32 = 2;

const FIELD_OWNER_ONLY: u32 = 1;
const FIELD_POSITION: u32 = 2;
const FIELD_MUST_OWN: u32 = 4;
const ENTITY_MOTION: u32 = 1 | 2 | 4;
const ENTITY_TRANSFERABLE: u32 = 8;
const ENTITY_DESPAWN_ON_OWNER_LOST: u32 = 16;
const SHIFT_HIT: u32 = 5;
const SHIFT_MOVEMENT: u32 = 8;
const SHIFT_PHYSICS: u32 = 11;
const DATAGRAM_OFFER: u8 = 8;

/// `SyncField` of the ABI: 16 bytes, align 4.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SyncField {
    pub kind: u32,
    pub flags: u32,
    pub max_len: u32,
    pub reserved: u32,
}

/// What the PC harness can observe of a session: the WebSocket traffic as the client sees it.
pub enum Tap<'a> {
    Opened,
    In(&'a [u8]),
    Text,
    Closed(u16, &'a str),
    Out(&'a [u8]),
}

pub struct Service {
    schema: Schema,
    last_error: String,
    instance_client: bool,
    instance_scenes: bool,
    seed: u64,
    session: Option<Box<Session>>,
    tap: Option<fn(Tap<'_>)>,
}

pub struct Session {
    pub client: Client,
    ws: Option<Ws>,
    /// Set by the first `poll` of a frame and cleared when a `poll` returns nothing: the
    /// engine polls until empty once per frame, so the socket is pumped once per frame.
    pumped: bool,
}

struct Global(UnsafeCell<Option<Service>>);

// SAFETY: the DS host and the harness call this module from one thread only.
unsafe impl Sync for Global {}

static SERVICE: Global = Global(UnsafeCell::new(None));

/// The module state. The ABI functions are called from one thread and never re-entrantly.
pub fn service() -> &'static mut Service {
    // SAFETY: single-threaded, non-reentrant use (see `Global`); no other reference is alive
    // across calls.
    let slot = unsafe { &mut *SERVICE.0.get() };
    slot.get_or_insert_with(Service::new)
}

fn text<'a>(bytes: &'a [u8], what: &str) -> Result<&'a str, String> {
    core::str::from_utf8(bytes).map_err(|_| format!("{what} is not UTF-8"))
}

/// `ember_sync_schema::fields_of`.
fn fields_of(ty: &str, fields: &[SyncField], names: &[u8]) -> Result<Vec<FieldDef>, String> {
    let names = text(names, &format!("{ty}: field names"))?;
    let names: Vec<&str> = if names.is_empty() {
        Vec::new()
    } else {
        names.split('\n').collect()
    };
    if names.len() != fields.len() {
        return Err(format!(
            "{ty}: {} fields but {} names",
            fields.len(),
            names.len()
        ));
    }
    fields
        .iter()
        .zip(names)
        .map(|(f, name)| {
            let kind = Kind::from_u32(f.kind)
                .ok_or_else(|| format!("{ty}.{name}: unknown kind {}", f.kind))?;
            if f.flags & !(FIELD_OWNER_ONLY | FIELD_POSITION | FIELD_MUST_OWN) != 0 {
                return Err(format!("{ty}.{name}: unknown flags {:#x}", f.flags));
            }
            Ok(FieldDef {
                name: name.to_string(),
                kind,
                audience: if f.flags & FIELD_OWNER_ONLY != 0 {
                    Audience::Owner
                } else {
                    Audience::Everyone
                },
                max_len: f.max_len,
                position: f.flags & FIELD_POSITION != 0,
                must_own: f.flags & FIELD_MUST_OWN != 0,
            })
        })
        .collect()
}

impl Default for Service {
    fn default() -> Service {
        Service::new()
    }
}

impl Service {
    pub fn new() -> Service {
        Service {
            schema: Schema::new(),
            last_error: String::new(),
            instance_client: false,
            instance_scenes: false,
            seed: 0x6a09_e667_f3bc_c909,
            session: None,
            tap: None,
        }
    }

    pub fn fail(&mut self, message: impl Into<String>) {
        self.last_error = message.into();
    }

    pub fn last_error(&self) -> &str {
        &self.last_error
    }

    pub fn set_tap(&mut self, tap: Option<fn(Tap<'_>)>) {
        self.tap = tap;
    }

    pub fn mix_seed(&mut self, entropy: u64) {
        self.seed = (self.seed ^ entropy)
            .rotate_left(23)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    pub fn session(&mut self) -> Option<&mut Session> {
        self.session.as_deref_mut()
    }

    pub fn has_session(&self) -> bool {
        self.session.is_some()
    }

    /// The hash the client sends in HELLO, from the types registered so far.
    pub fn schema_hash(&self) -> u64 {
        let mut schema = self.schema.clone();
        schema.close()
    }

    /// `ember_sync_schema::Registry::entity`. Motion types are refused: they need the World
    /// module, which the DS host does not have.
    #[allow(clippy::too_many_arguments)]
    pub fn register_entity(
        &mut self,
        name: &[u8],
        relevance: u32,
        radius: f32,
        fields: &[SyncField],
        names: &[u8],
        flags: u32,
        quantization: f32,
    ) -> u32 {
        let policy = (7 << SHIFT_HIT) | (7 << SHIFT_MOVEMENT) | (3 << SHIFT_PHYSICS);
        let known = ENTITY_MOTION | ENTITY_TRANSFERABLE | ENTITY_DESPAWN_ON_OWNER_LOST | policy;
        if flags & !known != 0 || (flags & ENTITY_MOTION == 0 && quantization != 0.) {
            self.fail("invalid entity flags or quantization");
            return u32::MAX;
        }
        if flags & ENTITY_MOTION != 0 {
            self.fail(format!(
                "{}: motion types need the World module, which the DS host does not have",
                String::from_utf8_lossy(name)
            ));
            return u32::MAX;
        }
        let options = EntityOptions {
            policy: PolicyOverrides {
                hit_authority: ((flags >> SHIFT_HIT) & 7) as u8,
                movement: ((flags >> SHIFT_MOVEMENT) & 7) as u8,
                physics: ((flags >> SHIFT_PHYSICS) & 3) as u8,
            },
            transferable: flags & ENTITY_TRANSFERABLE != 0,
            on_owner_lost: if flags & ENTITY_DESPAWN_ON_OWNER_LOST != 0 {
                OnOwnerLost::Despawn
            } else {
                OnOwnerLost::Release
            },
            motion: None,
        };
        let def = (|| {
            let name = text(name, "the type name")?;
            let relevance = match relevance {
                0 => Relevance::Everyone,
                1 => Relevance::Owner,
                2 => Relevance::Nearby,
                r => return Err(format!("{name}: unknown relevance {r}")),
            };
            Ok(EntityDef {
                name: name.to_string(),
                relevance,
                radius,
                fields: fields_of(name, fields, names)?,
            })
        })();
        match def.and_then(|d| {
            self.schema
                .register_entity_with(d, options)
                .map_err(|e| e.to_string())
        }) {
            Ok(i) => i,
            Err(e) => {
                self.fail(e);
                u32::MAX
            }
        }
    }

    /// `ember_sync_schema::Registry::message`.
    pub fn register_message(
        &mut self,
        name: &[u8],
        kind: u32,
        per_second: f32,
        burst: u32,
        fields: &[SyncField],
        names: &[u8],
    ) -> u32 {
        let def = (|| {
            let name = text(name, "the type name")?;
            let kind = match kind {
                0 => MessageKind::Command,
                1 => MessageKind::Event,
                k => return Err(format!("{name}: unknown message kind {k}")),
            };
            Ok(MessageDef {
                name: name.to_string(),
                kind,
                per_second,
                burst,
                fields: fields_of(name, fields, names)?,
            })
        })();
        match def.and_then(|d| self.schema.register_message(d).map_err(|e| e.to_string())) {
            Ok(i) => i,
            Err(e) => {
                self.fail(e);
                u32::MAX
            }
        }
    }

    /// `SyncHost::join`: a bad URL is INVALID and opens no session; a network failure opens a
    /// session whose first record is DISCONNECTED (connection lost, with the cause as its text),
    /// as when the engine's socket fails after `join` returned. While the host is still bringing
    /// its link up (`sys::link` pending, e.g. the DS associating with an access point), the
    /// session waits and each pump asks again; the host bounds that wait.
    pub fn join(&mut self, url: &[u8]) -> u32 {
        if self.session.is_some() {
            self.fail("a sync session is running already");
            return RESULT_BUSY;
        }
        let url = match text(url, "the URL") {
            Ok(u) => u.trim(),
            Err(e) => {
                self.fail(e);
                return RESULT_INVALID;
            }
        };
        self.mix_seed(url.len() as u64);
        let mut ws = match Ws::new(url, self.seed) {
            Ok(ws) => ws,
            Err(ConnectError::Url(e)) => {
                self.fail(e);
                return RESULT_INVALID;
            }
            Err(ConnectError::Tls) => {
                self.fail(format!(
                    "{url}: wss:// needs TLS, which the DS client lacks"
                ));
                return RESULT_UNAVAILABLE;
            }
        };
        let failure = match sys::link() {
            Link::Ready => ws.open().err(),
            Link::Pending => None,
            Link::Failed(e) => Some(e),
        };
        let ws = match failure {
            None => Some(ws),
            Some(e) => {
                self.fail(format!("{url}: {e}"));
                None
            }
        };
        let mut client = Client::new(self.schema.clone());
        if self.instance_client {
            client.enable_instances();
        }
        if self.instance_scenes {
            client.enable_instance_scenes();
        }
        self.schema.close();
        if ws.is_none() {
            client.closed(1006, &self.last_error);
        }
        self.session = Some(Box::new(Session {
            client,
            ws,
            pumped: false,
        }));
        RESULT_OK
    }

    /// `SyncHost::stop`: tells the server with a close frame and drops the session without a
    /// DISCONNECTED record, like the engine.
    pub fn stop(&mut self) {
        if let Some(session) = self.session.take()
            && let Some(ws) = session.ws
        {
            ws.shutdown();
        }
    }

    pub fn role(&self) -> u32 {
        if self.session.is_some() {
            ROLE_CLIENT
        } else {
            ROLE_NONE
        }
    }

    /// `SyncService::flush_records`, then sends the commands at once (the engine sends them
    /// after the frame's update, which is when the script flushes).
    pub fn flush(&mut self, records: &[u8]) -> u32 {
        let tap = self.tap;
        match self.session.as_deref_mut() {
            None => ember_sync::records::split(records).count() as u32,
            Some(s) => {
                let skipped = s.client.flush(records);
                s.send_output(tap);
                skipped
            }
        }
    }

    pub fn poll(&mut self, out: &mut [u8]) -> u32 {
        let tap = self.tap;
        let Some(s) = self.session.as_deref_mut() else {
            return 0;
        };
        if !s.pumped {
            s.pumped = true;
            s.pump(tap);
        }
        let n = s.client.poll(out) as u32;
        if n == 0 && s.client.poll_need() == 0 {
            s.pumped = false;
        }
        n
    }

    pub fn poll_need(&self) -> u32 {
        self.session
            .as_deref()
            .map_or(0, |s| s.client.poll_need() as u32)
    }

    /// Pumps the socket outside the script's poll, for a host that wants to keep the connection
    /// moving while the script is busy (loading, menus).
    pub fn pump(&mut self) {
        let tap = self.tap;
        if let Some(s) = self.session.as_deref_mut() {
            s.pump(tap);
        }
    }

    pub fn enable_instances(&mut self) -> bool {
        if self.session.is_some() {
            return false;
        }
        self.instance_client = true;
        true
    }

    pub fn configure_scenes(&mut self, enabled: u32) -> bool {
        if self.session.is_some() || enabled > 1 {
            return false;
        }
        self.instance_scenes = enabled != 0;
        true
    }

    /// The instances module's `client()`: a client session with the instance protocol.
    pub fn instance_client(&mut self) -> Option<&mut Session> {
        self.session
            .as_deref_mut()
            .filter(|s| s.client.route().is_some())
    }

    /// Runs `f` on the instance client and sends whatever it queued (READY, a close).
    pub fn with_instance_client(&mut self, f: impl FnOnce(&mut Client) -> bool) -> bool {
        let tap = self.tap;
        let Some(s) = self.instance_client() else {
            return false;
        };
        let ok = f(&mut s.client);
        s.send_output(tap);
        ok
    }
}

impl Session {
    /// One frame of `SyncService::pump` for a client: socket events into the client, then its
    /// output to the socket.
    fn pump(&mut self, tap: Option<fn(Tap<'_>)>) {
        let Some(ws) = self.ws.as_mut() else { return };
        let client = &mut self.client;
        ws.poll(&mut |event| {
            match event {
                Event::Open => {
                    if let Some(t) = tap {
                        t(Tap::Opened);
                    }
                    client.opened();
                }
                Event::Binary(data) => {
                    if let Some(t) = tap {
                        t(Tap::In(data));
                    }
                    if data.first() != Some(&DATAGRAM_OFFER) {
                        client.received(data);
                    }
                }
                Event::Text => {
                    if let Some(t) = tap {
                        t(Tap::Text);
                    }
                    client.received(&[]);
                }
                Event::Closed(code, reason) => {
                    if let Some(t) = tap {
                        t(Tap::Closed(code, reason));
                    }
                    client.closed(code, reason);
                }
            }
            !client.backlogged()
        });
        self.send_output(tap);
    }

    /// `send_client_output`: queued messages to the socket, then the close the client asked for.
    fn send_output(&mut self, tap: Option<fn(Tap<'_>)>) {
        let Some(ws) = self.ws.as_mut() else {
            self.client.drain_output(|_| {});
            return;
        };
        let mut full = false;
        self.client.drain_output(|msg| {
            if let Some(t) = tap {
                t(Tap::Out(msg));
            }
            if !full && ws.is_open() && ws.send(msg).is_err() {
                full = true;
            }
        });
        if let Some(reason) = self.client.take_close() {
            ws.close(reason.close_code(), reason.text());
        }
        let failed = match ws.flush() {
            Ok(()) if full => Some(format!(
                "the send buffer is full ({} bytes, TX_LIMIT)",
                crate::config::TX_LIMIT
            )),
            Ok(()) => None,
            Err(e) => Some(e),
        };
        if let Some(why) = failed {
            if let Some(t) = tap {
                t(Tap::Closed(1006, &why));
            }
            self.ws = None;
            self.client.closed(1006, &why);
        }
    }
}

#[cfg(all(test, feature = "host"))]
mod tests {
    use super::*;
    use ember_sync::records::{poll, split};

    /// Polls once and returns the DISCONNECTED records' reason and text.
    fn disconnects(s: &mut Service) -> Vec<(u8, String)> {
        let mut buf = [0u8; 1024];
        let n = s.poll(&mut buf) as usize;
        split(&buf[..n])
            .map(|r| r.expect("a whole record"))
            .filter(|(op, _)| *op == poll::DISCONNECTED)
            .map(|(_, body)| {
                assert!(body[1] < 0x80, "texts here are shorter than 128 bytes");
                (
                    body[0],
                    String::from_utf8(body[2..2 + body[1] as usize].to_vec()).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn join_waits_for_the_link() {
        sys::set_link_code(1);
        let mut s = Service::new();
        assert_eq!(s.join(b"ws://127.0.0.1:1/"), RESULT_OK);
        assert_eq!(s.role(), ROLE_CLIENT);
        assert!(disconnects(&mut s).is_empty());
        assert!(disconnects(&mut s).is_empty());
        sys::set_link_code(-2);
        let got = disconnects(&mut s);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].0, 7, "connection lost");
        assert_eq!(got[0].1, "ws://127.0.0.1:1/: access point not found");
        assert!(disconnects(&mut s).is_empty());
        s.stop();
        s.stop();
        assert_eq!(s.role(), ROLE_NONE);
        sys::set_link_code(0);
    }

    #[test]
    fn join_reports_a_failed_link_at_once() {
        sys::set_link_code(-1);
        let mut s = Service::new();
        assert_eq!(s.join(b"ws://127.0.0.1:1/"), RESULT_OK);
        assert!(
            s.last_error()
                .starts_with("ws://127.0.0.1:1/: no saved Wi-Fi connection"),
            "{}",
            s.last_error()
        );
        let got = disconnects(&mut s);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].1.contains("no saved Wi-Fi connection"));
        s.stop();
        assert_eq!(s.join(b"wss://example.org/"), RESULT_UNAVAILABLE);
        assert_eq!(s.join(b"http://example.org/"), RESULT_INVALID);
        assert_eq!(s.role(), ROLE_NONE);
        sys::set_link_code(0);
    }

    #[test]
    fn link_codes_have_distinct_texts() {
        let texts: Vec<String> = (-7..=-1)
            .map(|c| match sys::link_from_code(c) {
                Link::Failed(t) => t,
                _ => panic!("code {c} is a failure"),
            })
            .collect();
        for (i, a) in texts.iter().enumerate() {
            assert!(texts[i + 1..].iter().all(|b| a != b), "{a}");
        }
        assert!(matches!(sys::link_from_code(0), Link::Ready));
        assert!(matches!(sys::link_from_code(1), Link::Pending));
    }
}
