//! PC conformance harness: drives the exported DS slots (`Sync_*`, `Instances_*`) against a
//! real `ember serve --instances` server, prints the schema hash and every record, and checks the
//! glue against `ember_sync::Client` fed with the same traffic in the same process.
//!
//! ```text
//! cargo run --features host --example probe -- ws://127.0.0.1:7778/ --schema examples/example.schema \
//!     --instances --ready --stay 1 --send enter 0010000102030405060708090a0b0c0d0e0f0001000000 \
//!     --stay 2 --send act 08011a000000000000
//! ```
//!
//! Options:
//!   --schema FILE        types to register (see examples/example.schema)
//!   --type LINE          one schema line; repeatable, after or instead of --schema
//!   --hash-only          print the schema hash and exit
//!   --instances          enable the instance protocol before joining
//!   --ready              answer every SWITCH with READY for its route
//!   --ready-delay N      frames to wait before READY (default 10)
//!   --stay N             the following --send commands run in stay N (1 = after CONNECTED,
//!                        +1 per SWITCH)
//!   --send NAME HEX      flush one command record: message NAME, payload bytes in hex
//!   --send-delay N       frames to wait in a ready stay before its first command (default 30)
//!   --after N            frames to keep running after the last action (default 120)
//!   --timeout N          give up after N frames (default 3600, one minute)
//!
//! Exit status: 0 when the run completed and the shadow client agreed, 1 on a mismatch, usage
//! error or timeout, 2 when the session ended with a DISCONNECTED record.

use std::process::ExitCode;
use std::sync::Mutex;
use std::time::Duration;

use ember_nds_net::ember_sync::{
    self, Audience, Client, EntityDef, EntityOptions, FieldDef, Kind, MessageDef, MessageKind,
    OnOwnerLost, PolicyOverrides, Relevance, Schema,
};
use ember_nds_net::exports::*;
use ember_nds_net::service::{SyncField, Tap, service};

enum Tapped {
    Opened,
    In(Vec<u8>),
    Text,
    Closed(u16, String),
    Out(Vec<u8>),
}

static TAPPED: Mutex<Vec<Tapped>> = Mutex::new(Vec::new());

fn tap(t: Tap<'_>) {
    let t = match t {
        Tap::Opened => Tapped::Opened,
        Tap::In(d) => Tapped::In(d.to_vec()),
        Tap::Text => Tapped::Text,
        Tap::Closed(c, r) => Tapped::Closed(c, r.to_owned()),
        Tap::Out(d) => Tapped::Out(d.to_vec()),
    };
    TAPPED.lock().unwrap().push(t);
}

struct Field {
    name: String,
    kind: u32,
    flags: u32,
    max_len: u32,
}

struct Type {
    entity: bool,
    name: String,
    relevance: u32,
    radius: f32,
    flags: u32,
    kind: u32,
    rate: f32,
    burst: u32,
    fields: Vec<Field>,
}

fn float(v: &str) -> Result<f32, String> {
    match v.strip_prefix("bits:0x") {
        Some(hex) => u32::from_str_radix(hex, 16)
            .map(f32::from_bits)
            .map_err(|e| format!("{v}: {e}")),
        None => v.parse().map_err(|e| format!("{v}: {e}")),
    }
}

fn int(v: &str) -> Result<u32, String> {
    match v.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => v.parse(),
    }
    .map_err(|e| format!("{v}: {e}"))
}

fn kind(name: &str) -> Result<u32, String> {
    const KINDS: [&str; 19] = [
        "bool", "u8", "i8", "u16", "i16", "u32", "i32", "u64", "i64", "f32", "f64", "vec2", "vec3",
        "vec4", "quat", "netid", "peer", "string", "bytes",
    ];
    KINDS
        .iter()
        .position(|k| *k == name)
        .map(|i| i as u32 + 1)
        .ok_or_else(|| format!("unknown kind {name}"))
}

fn parse_line(types: &mut Vec<Type>, line: &str) -> Result<(), String> {
    let line = line.split('#').next().unwrap_or("").trim();
    let mut words = line.split_whitespace();
    let Some(head) = words.next() else {
        return Ok(());
    };
    let name = words
        .next()
        .ok_or_else(|| format!("`{line}`: missing name"))?
        .to_owned();
    let rest: Vec<&str> = words.collect();
    let option = |key: &str| {
        rest.iter()
            .find_map(|w| w.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
    };
    let has = |word: &str| rest.contains(&word);
    match head {
        "entity" => {
            let relevance = match option("relevance").unwrap_or("everyone") {
                "everyone" => 0,
                "owner" => 1,
                "nearby" => 2,
                n => int(n)?,
            };
            let mut flags = option("flags").map(int).transpose()?.unwrap_or(0);
            if has("transferable") {
                flags |= 8;
            }
            if has("despawn") {
                flags |= 16;
            }
            let radius = option("radius").map(float).transpose()?.unwrap_or(0.);
            types.push(Type {
                entity: true,
                name,
                relevance,
                radius,
                flags,
                kind: 0,
                rate: 0.,
                burst: 0,
                fields: Vec::new(),
            });
        }
        "message" => {
            let kind = if has("command") {
                0
            } else if has("event") {
                1
            } else {
                return Err(format!("`{line}`: say command or event"));
            };
            let rate = option("rate").map(float).transpose()?.unwrap_or(0.);
            let burst = option("burst").map(int).transpose()?.unwrap_or(0);
            types.push(Type {
                entity: false,
                name,
                relevance: 0,
                radius: 0.,
                flags: 0,
                kind,
                rate,
                burst,
                fields: Vec::new(),
            });
        }
        "field" => {
            let ty = types
                .last_mut()
                .ok_or_else(|| format!("`{line}`: a field before any type"))?;
            let kind = kind(
                rest.first()
                    .ok_or_else(|| format!("`{line}`: missing kind"))?,
            )?;
            let flags = u32::from(has("owner"))
                | u32::from(has("position")) << 1
                | u32::from(has("mustown")) << 2;
            let max_len = option("max").map(int).transpose()?.unwrap_or(0);
            ty.fields.push(Field {
                name,
                kind,
                flags,
                max_len,
            });
        }
        other => return Err(format!("`{line}`: unknown directive {other}")),
    }
    Ok(())
}

/// Registers through the exported slots, exactly as the C# runtime does on the DS, and builds
/// the same schema directly with ember-sync for the shadow client.
fn register(types: &mut [Type]) -> Result<Schema, String> {
    let mut shadow = Schema::new();
    for t in types.iter_mut() {
        t.fields
            .sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
        let names = t
            .fields
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let raw: Vec<SyncField> = t
            .fields
            .iter()
            .map(|f| SyncField {
                kind: f.kind,
                flags: f.flags,
                max_len: f.max_len,
                reserved: 0,
            })
            .collect();
        // SAFETY: the spans are valid for the call.
        let index = unsafe {
            if t.entity {
                Sync_RegisterEntityEx(
                    t.name.as_ptr(),
                    t.name.len(),
                    t.relevance,
                    t.radius,
                    raw.as_ptr(),
                    raw.len() as u32,
                    names.as_ptr(),
                    names.len(),
                    t.flags,
                    0.,
                )
            } else {
                Sync_RegisterMessage(
                    t.name.as_ptr(),
                    t.name.len(),
                    t.kind,
                    t.rate,
                    t.burst,
                    raw.as_ptr(),
                    raw.len() as u32,
                    names.as_ptr(),
                    names.len(),
                )
            }
        };
        if index == u32::MAX {
            return Err(format!(
                "registering {}: {}",
                t.name,
                service().last_error()
            ));
        }
        let fields = t
            .fields
            .iter()
            .map(|f| FieldDef {
                name: f.name.clone(),
                kind: Kind::from_u32(f.kind).unwrap(),
                audience: if f.flags & 1 != 0 {
                    Audience::Owner
                } else {
                    Audience::Everyone
                },
                max_len: f.max_len,
                position: f.flags & 2 != 0,
                must_own: f.flags & 4 != 0,
            })
            .collect();
        let result = if t.entity {
            let relevance =
                [Relevance::Everyone, Relevance::Owner, Relevance::Nearby][t.relevance as usize];
            let options = EntityOptions {
                policy: PolicyOverrides {
                    hit_authority: ((t.flags >> 5) & 7) as u8,
                    movement: ((t.flags >> 8) & 7) as u8,
                    physics: ((t.flags >> 11) & 3) as u8,
                },
                transferable: t.flags & 8 != 0,
                on_owner_lost: if t.flags & 16 != 0 {
                    OnOwnerLost::Despawn
                } else {
                    OnOwnerLost::Release
                },
                motion: None,
            };
            shadow.register_entity_with(
                EntityDef {
                    name: t.name.clone(),
                    relevance,
                    radius: t.radius,
                    fields,
                },
                options,
            )
        } else {
            let kind = if t.kind == 0 {
                MessageKind::Command
            } else {
                MessageKind::Event
            };
            shadow.register_message(MessageDef {
                name: t.name.clone(),
                kind,
                per_second: t.rate,
                burst: t.burst,
                fields,
            })
        };
        match result {
            Ok(i) if i == index => {}
            other => {
                return Err(format!(
                    "{}: the slot returned index {index}, ember-sync {other:?}",
                    t.name
                ));
            }
        }
    }
    Ok(shadow)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Result<Vec<u8>, String> {
    if s.len() % 2 != 0 {
        return Err(format!("{s}: odd number of hex digits"));
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| format!("{s}: {e}")))
        .collect()
}

fn escape(bytes: &[u8]) -> String {
    let mut out = String::new();
    for &b in bytes {
        if (0x20..0x7f).contains(&b) && b != b'"' && b != b'\\' {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

fn u32le(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}

fn u64le(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

/// One record in a stable text form.
fn describe(op: u8, body: &[u8]) -> String {
    let fallback = || format!("OP{op} body={}", hex(body));
    let text = match (op, body.len()) {
        (1, 4) => format!("CONNECTED peer={}", u32le(body)),
        (2, n) if n >= 2 => {
            let mut r = ember_sync::codec::Reader::new(&body[1..]);
            match r.length(0, u32::MAX).and_then(|len| r.bytes(len)) {
                Ok(text) if r.is_empty() => {
                    format!("DISCONNECTED reason={} text=\"{}\"", body[0], escape(text))
                }
                _ => fallback(),
            }
        }
        (5, 8) => format!("TICK tick={}", u64le(body)),
        (6, n) if n >= 12 => format!(
            "SPAWN id={} type={} owner={} values={}",
            u32le(body),
            u32le(&body[4..]),
            u32le(&body[8..]),
            hex(&body[12..])
        ),
        (7, n) if n >= 12 => format!(
            "UPDATE id={} mask=0x{:016x} values={}",
            u32le(body),
            u64le(&body[4..]),
            hex(&body[12..])
        ),
        (8, n) if n >= 4 => format!("EVENT type={} values={}", u32le(body), hex(&body[4..])),
        (9, 4) => format!("DESPAWN id={}", u32le(body)),
        (10, 0) => "TICK_END".to_owned(),
        (12, 12) => format!(
            "OWNER id={} owner={} parent={}",
            u32le(body),
            u32le(&body[4..]),
            u32le(&body[8..])
        ),
        (16, 14) => format!(
            "SWITCH peer={} instance=0x{:016x} route={}",
            u32le(body),
            u64le(&body[4..]),
            u16::from_le_bytes([body[12], body[13]])
        ),
        (17, 0) => "RESET".to_owned(),
        _ => fallback(),
    };
    format!("rec {text}")
}

struct Send {
    stay: u32,
    reg: u32,
    name: String,
    payload: Vec<u8>,
}

struct Options {
    url: String,
    types: Vec<Type>,
    hash_only: bool,
    instances: bool,
    ready: bool,
    ready_delay: u32,
    sends: Vec<Send>,
    send_delay: u32,
    after: u32,
    timeout: u32,
}

fn options() -> Result<Options, String> {
    let mut args = std::env::args().skip(1);
    let mut o = Options {
        url: String::new(),
        types: Vec::new(),
        hash_only: false,
        instances: false,
        ready: false,
        ready_delay: 10,
        sends: Vec::new(),
        send_delay: 30,
        after: 120,
        timeout: 3600,
    };
    let mut stay = 1;
    let mut pending: Vec<(u32, String, String)> = Vec::new();
    let value = |args: &mut std::iter::Skip<std::env::Args>, what: &str| {
        args.next().ok_or_else(|| format!("{what} needs a value"))
    };
    while let Some(a) = args.next() {
        match a.as_str() {
            "--schema" => {
                let path = value(&mut args, "--schema")?;
                let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
                for line in text.lines() {
                    parse_line(&mut o.types, line)?;
                }
            }
            "--type" => parse_line(&mut o.types, &value(&mut args, "--type")?)?,
            "--hash-only" => o.hash_only = true,
            "--instances" => o.instances = true,
            "--ready" => o.ready = true,
            "--ready-delay" => o.ready_delay = int(&value(&mut args, "--ready-delay")?)?,
            "--stay" => stay = int(&value(&mut args, "--stay")?)?,
            "--send" => {
                let name = value(&mut args, "--send")?;
                let payload = value(&mut args, "--send")?;
                pending.push((stay, name, payload));
            }
            "--send-delay" => o.send_delay = int(&value(&mut args, "--send-delay")?)?,
            "--after" => o.after = int(&value(&mut args, "--after")?)?,
            "--timeout" => o.timeout = int(&value(&mut args, "--timeout")?)?,
            url if !url.starts_with("--") && o.url.is_empty() => o.url = url.to_owned(),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let messages: Vec<&Type> = o.types.iter().filter(|t| !t.entity).collect();
    for (stay, name, payload) in pending {
        let reg = messages
            .iter()
            .position(|t| t.name == name)
            .ok_or_else(|| format!("--send {name}: no such message"))? as u32;
        o.sends.push(Send {
            stay,
            reg,
            name,
            payload: unhex(&payload)?,
        });
    }
    if o.url.is_empty() && !o.hash_only {
        return Err(String::from(
            "usage: probe ws://HOST:PORT/ --schema FILE [options]",
        ));
    }
    Ok(o)
}

fn main() -> ExitCode {
    let mut o = match options() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("probe: {e}");
            return ExitCode::from(1);
        }
    };
    let shadow_schema = match register(&mut o.types) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("probe: {e}");
            return ExitCode::from(1);
        }
    };
    let hash = service().schema_hash();
    let shadow_hash = shadow_schema.clone().close();
    println!("hash 0x{hash:016x}");
    if hash != shadow_hash {
        eprintln!(
            "probe: the slots registered hash 0x{hash:016x}, ember-sync 0x{shadow_hash:016x}"
        );
        return ExitCode::from(1);
    }
    if o.hash_only {
        return ExitCode::SUCCESS;
    }
    service().set_tap(Some(tap));
    service().mix_seed(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    );
    let mut shadow = Client::new(shadow_schema);
    if o.instances {
        assert_eq!(Instances_Enable(), 1);
        shadow.enable_instances();
    }
    // SAFETY: the URL span is valid for the call.
    let joined = unsafe { Sync_Join(o.url.as_ptr(), o.url.len()) };
    if joined != 0 {
        eprintln!("probe: join returned {joined}: {}", service().last_error());
        return ExitCode::from(1);
    }

    let mut glue_records = Vec::new();
    let mut shadow_records = Vec::new();
    let mut glue_out: Vec<Vec<u8>> = Vec::new();
    let mut shadow_out: Vec<Vec<u8>> = Vec::new();
    let mut buf = vec![0u8; 64 << 10];
    let (mut stay, mut stay_frames, mut ready_route, mut next_send) =
        (0u32, 0u32, None::<(u32, u32)>, 0usize);
    let (mut idle, mut disconnected, mut finished) = (0u32, false, false);
    for _frame in 0..o.timeout {
        loop {
            // SAFETY: `buf` is writable for its length.
            let n = unsafe { Sync_Poll(buf.as_mut_ptr(), buf.len() as u32) } as usize;
            if n == 0 {
                break;
            }
            glue_records.extend_from_slice(&buf[..n]);
            for rec in ember_sync::records::split(&buf[..n]) {
                let Ok((op, body)) = rec else { continue };
                println!("{}", describe(op, body));
                match op {
                    1 => (stay, stay_frames) = (1, 0),
                    16 => {
                        (stay, stay_frames) = (stay + 1, 0);
                        ready_route = o.ready.then(|| {
                            (
                                u32::from(u16::from_le_bytes([body[12], body[13]])),
                                o.ready_delay,
                            )
                        });
                    }
                    2 => disconnected = true,
                    _ => {}
                }
            }
        }
        for t in TAPPED.lock().unwrap().drain(..) {
            match t {
                Tapped::Opened => {
                    println!("ws open");
                    shadow.opened();
                }
                Tapped::In(d) => {
                    if d.first() != Some(&8) {
                        shadow.received(&d);
                    }
                }
                Tapped::Text => shadow.received(&[]),
                Tapped::Closed(code, reason) => {
                    println!("ws closed {code} \"{}\"", escape(reason.as_bytes()));
                    shadow.closed(code, &reason);
                }
                Tapped::Out(d) => {
                    println!("out {}", hex(&d));
                    glue_out.push(d);
                }
            }
        }
        shadow_out.extend(shadow.take_output());
        let _ = shadow.take_close();
        shadow.poll_into(&mut shadow_records);
        if disconnected {
            break;
        }
        stay_frames += 1;
        if let Some((route, wait)) = ready_route {
            if wait == 0 {
                let ok = Instances_Ready(route);
                let shadow_ok = shadow.ready(route);
                shadow_out.extend(shadow.take_output());
                println!("ready route={route} ok={ok}");
                if (ok == 1) != shadow_ok {
                    eprintln!("probe: ready disagrees with ember-sync ({shadow_ok})");
                }
                ready_route = None;
                stay_frames = 0;
            } else {
                ready_route = Some((route, wait - 1));
            }
        }
        if let Some(send) = o.sends.get(next_send)
            && send.stay == stay
            && (Instances_IsReady() == 1 || !o.instances)
            && stay_frames >= o.send_delay
        {
            let mut record = vec![7u8];
            record.extend_from_slice(&(4 + send.payload.len() as u32).to_le_bytes());
            record.extend_from_slice(&send.reg.to_le_bytes());
            record.extend_from_slice(&send.payload);
            // SAFETY: the record span is valid for the call.
            let skipped = unsafe { Sync_Flush(record.as_ptr(), record.len() as u32) };
            let shadow_skipped = shadow.flush(&record);
            shadow_out.extend(shadow.take_output());
            println!("flush {} skipped={skipped}", send.name);
            if skipped != shadow_skipped {
                eprintln!("probe: flush skipped {skipped}, ember-sync {shadow_skipped}");
            }
            next_send += 1;
            idle = 0;
        }
        if next_send == o.sends.len() && ready_route.is_none() && stay > 0 {
            idle += 1;
            if idle >= o.after {
                finished = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    Sync_Stop();
    println!("stopped");

    let mut status = if disconnected {
        ExitCode::from(2)
    } else if finished {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    };
    if !disconnected && !finished {
        eprintln!("probe: timed out after {} frames", o.timeout);
    }
    if glue_records == shadow_records {
        println!("shadow records agree ({} bytes)", glue_records.len());
    } else {
        let at = glue_records
            .iter()
            .zip(&shadow_records)
            .position(|(a, b)| a != b)
            .unwrap_or(glue_records.len().min(shadow_records.len()));
        eprintln!(
            "probe: records differ from ember-sync at byte {at} ({} vs {} bytes)",
            glue_records.len(),
            shadow_records.len()
        );
        status = ExitCode::from(1);
    }
    if glue_out == shadow_out {
        println!("shadow output agrees ({} messages)", glue_out.len());
    } else {
        eprintln!(
            "probe: sent messages differ from ember-sync ({} vs {})",
            glue_out.len(),
            shadow_out.len()
        );
        status = ExitCode::from(1);
    }
    status
}
