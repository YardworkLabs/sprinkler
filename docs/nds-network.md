# Nintendo DS networking

This page is for contributors who work on the DS network client, the crate `ember-nds-net`.

The client is experimental. Its tests run on a PC against the pinned engine. The DS archive needs an engine whose
`ember-sync` builds without `std`, and the pinned engine has none.

`ember-nds-net` lets the experimental DS host (`tools/nds`) join the same Ember Sync servers as
the desktop, browser and 3DS builds. It runs Ember's own client (the engine's `crates/ember-sync`, built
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
| Parties, groups and the realm | No: the host registers none of these modules. |
| Predicted movement, input bursts, reading or setting latency probes | No. The slots return UNAVAILABLE, INVALID or 0. |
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
| `src/exports.rs` | `Sync_*` and `Instances_*` slots, `ember_nds_net_seed`, `ember_nds_net_socket_errors`. |
| `src/rt.rs` | `malloc`-backed global allocator and the panic handler (DS only). |
| `ember_nds_net.h` | C prototypes of everything the archive exports or needs. |
| `examples/probe.rs` | The PC harness. |

## Size and memory

Linked into the test ROM with the release profile and `--gc-sections`, without the resolver:

| Section | Bytes |
| --- | --- |
| Code and read-only data (`.text` + `.rodata`) | 146,868 (143 KiB) |
| `.data` | 148 |
| `.bss` | 145 |

By crate, `ember_sync` is 92.5 KB, this crate 25.9 KB, `core` 17.9 KB, `libm` 7.1 KB and `alloc`
2.8 KB. The largest functions are `Client::decode` (14.1 KB) and `Ws::poll` (4.4 KB).

Static memory is the module state (the schema's vector headers, the error string header,
flags, the seed, the boxed session pointer and the tap pointer) and the 128-byte panic
message.

Everything else is on the host's heap while a session runs and is freed by `Sync_Stop`:

| Buffer | Bytes | Notes |
| --- | --- | --- |
| WebSocket receive (`RX_MESSAGE + RX_SLACK`) | 20,736 | Largest server message is 20 KiB. |
| WebSocket send (`TX_LIMIT + TX_CONTROL`) | 12,544 | Allocated once, never grows. |
| Client record queue | up to one pump's records | About 17 KiB for a large tick, usually under 2 KiB. After a scene load it holds the records of every held message at once. |
| Messages held during a scene load (`SCENE_BUFFER`) | up to 131,072 and one more message | Only while a scene-guarded load runs. |
| PATCH baselines | 2 more than the size of each byte field | About 17.4 KiB for four 4 KiB fields. |
| Schema and client maps | about 2 KiB | For 1 entity type, 4 messages and 4 entities. |
| Outgoing messages | one COMMANDS message | Freed after it is framed. |

Per session, a game of that size needs about 45 KiB of heap in a normal room and about 70 KiB at worst
(estimated from the table). A scene-guarded load adds what the server sends until the scene is ready. A server message
above 20 KiB, more than 12 KiB of unsent commands, or more than 128 KiB held during a scene load ends the session with
a `DISCONNECTED` record whose text names the limit. Change the constants in `src/config.rs`.

## Use it in the DS host

`tools/nds/build.sh` builds and links this archive when `NDS_NET=1`. The build option, link
line, Wi-Fi behavior, error texts and checks are in
[Join a Sync server](nds.md#join-a-sync-server).

The archive needs three functions from its host, declared in `ember_nds_net.h`:

| Function | Contract |
| --- | --- |
| `ember_nds_net_panic(msg, len)` | Show the message and stop. Never returns. |
| `ember_nds_net_link(join)` | Request the network link and return `EMBER_NDS_NET_LINK_READY`, `_PENDING` or a negative failure code. `join` is 1 for a `Sync_Join`, which clears an earlier failure, and 0 for a later check. Never call back into the archive. |
| `ember_nds_net_millis()` | Return a millisecond clock that wraps at 32 bits. |

`Sync_Join` asks for the link before it opens a socket. While the link is pending, the session
waits and every pump asks again; the host bounds that wait. A failure becomes the session's
`DISCONNECTED` record, reason 7, with the URL and the text for the code (`link_from_code` in
`src/sys.rs`). An open connection also ends when the link reports a failure. With the `host`
feature the link is always up.

Once the link is ready, the connection and the WebSocket upgrade have 10 seconds
(`OPEN_TIMEOUT_MS`). After that the session ends with reason 7 and `the server did not answer in
time`.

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

The DS archive needs the nightly named in `tools/consoles.sh` with the `rust-src` component, and an
engine whose `ember-sync` builds without `std`:

```sh
. ../../tools/consoles.sh
cargo "+$console_nightly" build --locked -Z build-std=core,alloc --target armv5te-none-eabi --release
arm-none-eabi-size -t target/armv5te-none-eabi/release/libember_nds_net.a
```

Add `--no-default-features` to build without `gethostbyname` (IPv4 literals only). The DS
host builds it that way unless `NDS_NET_RESOLVER=1`.

## Check against a server

1. Start the server of a project that uses Sync:

   ```sh
   ember serve . --entry server --bind 127.0.0.1 --port 7778
   ```

2. Write the project's types in a schema file, as in `crates/ember-nds-net/examples/example.schema` (see
   [Schema files](#schema-files)), and print the schema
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

| Option | Use it to |
| --- | --- |
| `--schema FILE` | Register the types in a schema file |
| `--type LINE` | Add one schema line. Repeat it for more, after or instead of `--schema` |
| `--hash-only` | Print the schema hash and exit |
| `--instances` | Enable the instance protocol before the join |
| `--ready` | Answer every `SWITCH` with READY for its route |
| `--ready-delay N` | Wait N frames before READY. The default is 10 |
| `--stay N` | Run the following `--send` commands in stay N. The first stay is 1, and every `SWITCH` adds one |
| `--send NAME HEX` | Send one command: the message name and its payload in hex |
| `--send-delay N` | Wait N frames in a ready stay before its first command. The default is 30 |
| `--after N` | Keep running for N frames after the last action. The default is 120 |
| `--timeout N` | Give up after N frames. The default is 3600 |

Negative checks:

| Change | Expected |
| --- | --- |
| Edit a field's `max=` in a copy of the schema | `rec DISCONNECTED reason=2 text="the server runs a different build"` |
| Leave out `--instances` | `rec DISCONNECTED reason=1 ...` |
| Leave out `--ready` | `rec DISCONNECTED reason=10 ...` about 30 s after the switch |
| Use port 7779 (nothing listening) | `rec DISCONNECTED reason=7 text="ws://...: connect failed: ..."` |

### Schema files

A schema file holds one declaration per line. `#` starts a comment.

```text
entity NAME [relevance=everyone|owner|nearby|N] [radius=F] [flags=N] [transferable] [despawn]
message NAME command|event [rate=F] [burst=N]
field NAME KIND [max=N] [owner] [position] [mustown]
```

- List the types in the order the C# generator registers them: entities, then messages, each sorted by wire name.
- Field names are the lowerCamelCase wire names. The probe sorts them by bytes, as the generator does.
- `KIND` is one of `bool`, `u8`, `i8`, `u16`, `i16`, `u32`, `i32`, `u64`, `i64`, `f32`, `f64`, `vec2`, `vec3`, `vec4`,
  `quat`, `netid`, `peer`, `string`, and `bytes`. Write an enum as its underlying kind.
- Write a float as `bits:0x3f800000` to give its exact bits.

## Limits the server enforces

The server ends a connection when:

| Limit | Value | Reason |
| --- | --- | --- |
| WebSocket upgrade not finished | 5 s | connection lost |
| No HELLO after the upgrade | 5 s | 10 timed out |
| No READY after a switch | 30 s | 10 timed out |
| More than 128 KiB received in 2 s | | 9 sent too much |
| 50 invalid commands in 10 s | | 9 sent too much |
| More than 4 MiB unsent to this client | | 8 too slow |
| A client message above 64 KiB | | connection lost |

The server pings each client about four times a second, and the client answers from `Sync_Poll`. By default the server
keeps a silent client. A server with a ping timeout drops it with reason 10.

## Open risks for the DS link

- **errno and connect.** The socket code relies on dswifi setting newlib's `errno` (EAGAIN,
  EINPROGRESS, EALREADY, EISCONN) and on a repeated `connect` reporting EISCONN, as lwIP does.
  If it does not, the join fails at once with the errno in the `DISCONNECTED` text.
- **compiler_builtins.** Cargo's archive contains Rust's own `memcpy`, soft-float and division
  functions, which would replace devkitARM's in the whole ROM. `tools/nds/build.sh` hides them.
  Link the archive it writes, not the one in Cargo's target folder.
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
