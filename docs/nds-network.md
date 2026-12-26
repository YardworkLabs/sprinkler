# Nintendo DS networking

The DS code is experimental and is not a target of `ember package`. The host reads version 18 of the engine's
interface (`tools/nds/tables.py` checks it) and has to be updated before it builds against the pinned engine. The
network client needs an engine whose `ember-sync` builds without `std`.

`ember-nds-net` lets the experimental DS host (`tools/nds`) join the same Ember Sync servers as
the desktop, browser and 3DS builds. It runs Ember's own client (`crates/ember-sync`, built
without `std`) behind a small `ws://` WebSocket client on dswifi's BSD sockets, and exports the
`sync` and `instances` module slots as C functions for the host's module tables.

The C# game code is unchanged: the records it flushes and polls are the engine's.

## What it supports

| Feature | DS |
| --- | --- |
| `ws://` URLs, IPv4 literal or host name | Yes. A literal never calls the resolver. |
| `wss://` | No. `Sync_Join` returns UNAVAILABLE. |
| Entities, commands, events, PATCH baselines, ownership | Yes, through `ember_sync::Client`. |
| Instances: switch, READY, route tags, scene-guarded loading | Yes. |
| Parties | No: the instances table has no party slots on this host. |
| Motion types (position/rotation/velocity flags) | Refused at registration: they need the World module. |
| Serving, game transports, hot reload, instance hosting | No. The slots return UNAVAILABLE, INVALID, 0 or false. |
| Project network settings | Not applied. A project with them hashes differently and the server refuses with reason 2. |

## Module map

| File | Contents |
| --- | --- |
| `src/config.rs` | Every buffer size and per-call work bound. |
| `src/sys.rs` | Sockets: dswifi 2.1 externs on the DS, `std::net` with the `host` feature. The host's link state and its failure texts. |
| `src/sha1.rs` | SHA-1 and base64 for the handshake. |
| `src/ws.rs` | The WebSocket client: URL, HTTP upgrade, frames, ping/pong, close. |
| `src/service.rs` | The client half of `ember-script`'s `sync.rs` and `instances.rs`. |
| `src/exports.rs` | `Sync_*` and `Instances_*` slots, `ember_nds_net_pump`, `ember_nds_net_seed`. |
| `src/rt.rs` | `malloc`-backed global allocator and the panic handler (DS only). |
| `ember_nds_net.h` | C prototypes of everything the archive exports or needs. |
| `examples/probe.rs` | The PC harness. |

## Size and memory

Measured on rustc 1.98.0-nightly (2026-06-28), release profile, linked with `--gc-sections`
against the slots:

| Section | Bytes |
| --- | --- |
| Code and read-only data (`.text` + `.rodata`) | 142,244 (139 KiB) |
| `.data` | 148 |
| `.bss` | 148 |

By crate, `ember_sync` is 56.6 KB, `core` 27.9 KB, `alloc` 20.5 KB, this crate 15.2 KB and
`compiler_builtins` 5 KB. The largest functions are `Client::decode` (9.2 KB) and `Ws::poll`
(4.1 KB).

Static memory is the module state (the schema's vector headers, the error string header,
flags, the seed, the boxed session pointer and the tap pointer) and the 128-byte panic
message.

Everything else is on the host's heap while a session runs and is freed by `Sync_Stop`:

| Buffer | Bytes | Notes |
| --- | --- | --- |
| WebSocket receive (`RX_MESSAGE + RX_SLACK`) | 20,736 | Largest server message is 20 KiB. |
| WebSocket send (`TX_LIMIT + TX_CONTROL`) | 12,544 | Allocated once, never grows. |
| Client record queue | up to one pump's records | About 17 KiB for a large tick, usually under 2 KiB. |
| PATCH baselines | 2 more than the size of each byte field | About 17.4 KiB for four 4 KiB fields. |
| Schema and client maps | about 2 KiB | For 1 entity type, 4 messages and 4 entities. |
| Outgoing messages | one COMMANDS message | Freed after it is framed. |

Per session, a game of that size needs about 45 KiB of heap in a normal room and about 70 KiB at worst
(estimated from the table, not measured on hardware). A server message
above 20 KiB, or more than 12 KiB of unsent commands, ends the session with a
`DISCONNECTED` record whose text names the limit. Change the constants in `src/config.rs`.

## Use it in the DS host

`tools/nds/build.sh` builds and links this archive when `NDS_NET=1`. The build option, link
line, Wi-Fi behavior, error texts and checks are in
[Join a Sync server](nds.md#join-a-sync-server).

The archive needs two functions from its host, declared in `ember_nds_net.h`:

| Function | Contract |
| --- | --- |
| `ember_nds_net_panic(msg, len)` | Show the message and stop. Never returns. |
| `ember_nds_net_link()` | Request the network link and return `EMBER_NDS_NET_LINK_READY`, `_PENDING` or a negative failure code. Never block for long and never call back into the archive. |

`Sync_Join` asks for the link before it opens a socket. While the link is pending, the session
waits and every pump asks again; the host bounds that wait. A failure becomes the session's
`DISCONNECTED` record, reason 7, with the URL and the text for the code (`link_from_code` in
`src/sys.rs`). An open connection also ends when the link reports a failure. With the `host`
feature the link is always up.

The script pumps the socket from `Sync_Poll`, once per frame, and sends commands from
`Sync_Flush` and READY from `Instances_Ready` immediately. `ember_nds_net_seed` mixes entropy
into the WebSocket key and masks; the DS host calls it every frame while no session runs.
`ember_nds_net_socket_errors` reports failed socket calls for the host's diagnostics.

## Build and check

Run these from `crates/ember-nds-net` unless noted.

Unit tests and the harness on a PC (stable Rust):

```sh
cargo test --features host
```

The DS archive needs a nightly with the `rust-src` component. It has been built with
rustc 1.98.0-nightly (2026-06-28); `tools/consoles.sh` pins `nightly-2026-12-15` for the other
consoles, but that toolchain has not been tried here.

```sh
cargo +nightly build -Z build-std=core,alloc --target armv5te-none-eabi --release
arm-none-eabi-size -t target/armv5te-none-eabi/release/libember_nds_net.a
```

Add `--no-default-features` to build without `gethostbyname` (IPv4 literals only). The DS
host builds it that way unless `NDS_NET_RESOLVER=1`.

## Check against a server

1. Start the server of a project that uses Sync:

   ```sh
   ember serve . --entry server --bind 127.0.0.1 --port 7778
   ```

2. Write the project's types in a schema file, as in `crates/ember-nds-net/examples/example.schema`, and print the schema
   hash. The probe registers through the exported slots and stops if `ember-sync` registered directly gives a
   different hash:

   ```sh
   cargo run --features host --example probe -- --schema examples/example.schema --hash-only
   ```

3. Join and send a command. The payload is the message's fields in hex:

   ```sh
   cargo run --features host --example probe -- ws://127.0.0.1:7778/ \
       --schema examples/example.schema --instances --ready --stay 1 --send chat 02006869
   ```

The probe prints the schema hash, every record it receives and every message it sends. It ends with
`shadow records agree` and `shadow output agrees` when the exported functions matched `ember_sync::Client`.

The server sends SWITCH and the new WELCOME back to back. The client queues a `RESET` record for the SWITCH and
replaces it with `SWITCH` when the WELCOME is decoded in the same pump, as the engine does. A `RESET` line before
`SWITCH` is also correct: it means the two messages arrived in different pumps.

The exit status is 0 on success, 2 if a `DISCONNECTED` record arrived and 1 on any mismatch or timeout.

Negative checks:

| Change | Expected |
| --- | --- |
| Edit a field's `max=` in a copy of the schema | `rec DISCONNECTED reason=2 text="the server runs a different build"` |
| Leave out `--instances` | `rec DISCONNECTED reason=1 ...` |
| Leave out `--ready` | `rec DISCONNECTED reason=10 ...` about 30 s after the switch |
| Use port 7779 (nothing listening) | `rec DISCONNECTED reason=7 text="ws://...: connect failed: ..."` |

## Limits the server enforces

The client makes no timing assumptions of its own. The server ends a connection when:

| Limit | Value | Reason |
| --- | --- | --- |
| WebSocket upgrade not finished | 5 s | connection lost |
| No HELLO after the upgrade | 5 s | 10 timed out |
| No READY after a switch | 30 s | 10 timed out |
| More than 128 KiB received in 2 s | | 9 sent too much |
| 50 invalid commands in 10 s | | 9 sent too much |
| More than 4 MiB unsent to this client | | 8 too slow |
| A client message above 64 KiB | | connection lost |

The server sends no pings and has no idle timeout.

## Open risks for the DS link

- **errno and connect.** The socket code relies on dswifi setting newlib's `errno` (EAGAIN,
  EINPROGRESS, EALREADY, EISCONN) and on a repeated `connect` reporting EISCONN, as lwIP does.
  If it does not, the join fails at once with the errno in the `DISCONNECTED` text.
- **compiler_builtins and libgcc.** The archive contains Rust's `compiler_builtins`
  (`__aeabi_*` soft-float and division helpers). Link it before `-lgcc`; a duplicate symbol
  error means both definitions were pulled in.
- **Several Rust archives.** A second Rust staticlib in the same link duplicates `core` and
  `alloc` symbols. Build all Rust code into one archive if that happens.
- **NativeAOT.** The exported names are `Sync_*`, `Instances_*` and `ember_nds_net_*`, and the
  archive needs `malloc`, `memalign`, `realloc`, `free`, `__errno` and the dswifi functions.
  None clash with the NativeAOT runtime's `Rh*` symbols, but check the map file.
- **ARM and Thumb.** `armv5te-none-eabi` emits A32 code with interworking, like the host's
  `-marm`. `thumbv5te-none-eabi` would be smaller and still interwork.
- **Atomics.** rustc's `armv5te-none-eabi` has no atomics at all (max atomic width 0).
  `ember-sync` keeps its scene generation counter in a plain cell there, which is sound only
  while one thread drives the client. Do not call the slots from an interrupt handler.
- **Heap.** Out of memory panics through `ember_nds_net_panic`. The record queue and
  baselines are growable vectors, so a long session can fragment newlib's heap.
- **Blocking lookup.** `gethostbyname` blocks the frame during a join to a host name, which is
  why the DS host leaves the resolver out by default.
