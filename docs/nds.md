# Nintendo DS

This page is for contributors who work on the DS host. It covers the test ROM, the 3D scene modes, networking and
linking a script library.

The DS code is experimental and is not a target of `ember package`. The host implements version 20 of the engine's
interface, the version of the pinned engine. `tools/nds/tables.py` stops the build when the engine has another one.
The network client needs an engine whose `ember-sync` builds without `std`. The pinned engine has none, so build with
`NDS_NET=0`, the default.

Use a Linux shell with devkitARM, libnds, libfat, Calico and ndstool on PATH.
Set DEVKITPRO to the SDK root. Install Python 3.10 or later and Pillow.
Run these commands from the repository root. The host reads the generated
bindings in `engine/`, which must be the engine that produced the managed library.
Set `NDS_HALF_RATE=1` when building the driver to present every other
VBlank (about 30 updates per second). Updates that miss the second
VBlank present at the next opportunity. The default waits one VBlank.

```sh
out=$(mktemp -d)
bash tools/nds/build.sh "$out" --test
echo "$out/test.nds"
```

Open the printed path in a DS emulator. The top screen should show a red
and green test strip. The lower screen prints `DS host test 0` on success,
then the elapsed clock ticks for 100 cached 49 by 16 pixel draws. Divide
by the printed frequency and by 100 for seconds per draw. This excludes
cold tile reads, screen clearing, VBlank and script execution.

## Render a 3D scene

Set `NDS_SCENE=1` when building the driver to use the DS geometry engine.
Use `NDS_SCENE=software` to compare with the ARM9 rasterizer. Both register
the optional Scene module. Leave the variable unset for a HUD-only
cartridge.

```sh
out=$(mktemp -d)
NDS_SCENE=1 bash tools/nds/build.sh "$out" --test
# Run the same tests with live 3D and a transparent HUD
NDS_SCENE=direct bash tools/nds/build.sh "$out" --test
```

In the emulator, check for a red and green rectangle over a blue rectangle
and test result 0. Divide the reported scene ticks by the clock frequency
and by ten for the average time to draw four triangles with depth testing.
This includes screen capture on hardware or clearing depth in software.
The test also checks visibility through a parent, texture upload, frame
swaps, handle disposal and single-pixel strokes under minification.

Set a camera before drawing. Finish scene updates before the first top-screen
HUD batch, which renders the scene behind it. Lower-screen batches can run
earlier. Without a top-screen HUD, rendering runs at the end of the update.
The bitmap path alternates between VRAM A and D at VBlank. C serves the lower LCD.
During scene preparation, a lower-screen-only update keeps the preceding
top image if the camera is inactive. A newly submitted scene replaces it.

The hardware path accepts the existing float mesh streams. Upload converts
positions to signed 16-bit coordinates with a power-of-two mesh scale and UVs
to 16.16 fixed point. The CPU composes the matrices per mesh. The DS transforms
and clips vertices, samples textures and tests depth. Display capture copies
3D output into the back buffer before the software HUD draws over it
in mode `1`. With `NDS_SCENE=direct`, BG0 displays the live geometry and
BG3 displays a transparent RGB555 HUD. Submit an isolated main batch of up
to 372 static quads to reuse unchanged pixels on each page. Changed quads
invalidate their old and new bounds. Large atlas layers use the tile
directory to exclude transparent regions and stream visible tiles without
evicting cached glyphs. Dynamic textures require a redraw.
Direct mode times submission only. The standalone test also captures
geometry for pixel checks outside the timed loop.
Banks E through H cache source tiles. Bank I retains a single lower-screen
batch of up to 186 quads so identical static controls can reuse their pixels.

In direct mode without active geometry, bank B can cache a large first
image and display it on BG2 behind the HUD. A horizontal pan can reuse
the overlapping pixels by DMA when both images have the same snapped
width. Foreground blends still sample the backdrop. Activating the camera
returns bank B to the geometry engine and invalidates cached texture pages.

Keep scene textures within 32 pages and 128 KiB per frame. Each mesh uses
its UV bounds rounded to powers of two. Group nearby UVs to preserve detail.
Direct RGB555 pages fit 16,384 texels. A shared indexed sheet can fit
32,768 texels at the same byte cost. The host reduces larger crops to fit.
Small pages reuse stale slots above the first 32 KiB when possible,
leaving an aligned span available for a large surface later in the pass.
Hardware submission stops at 2,048 polygons. A quad counts once and
uses four vertices. Clipping and the 6,144-vertex limit can reduce the
usable budget further.

A flat, indexed ground rectangle uses a single hardware quad in
perspective. Keep UVs on the page boundaries for tiled ground. The
renderer adjusts the sample position on axes that span a full page.
An upright cutout moves only its first sample inward to keep the opposite
edge inside its own atlas rectangle. Orthographic UI coordinates stay
unchanged. Parts sharing a full sheet can reuse its binding in the same
pass. Cropped and reduced pages still require a lookup per mesh.

In direct mode with GPU quads, B and D each retain 32 scene pages.
Attach upcoming meshes to a hidden node to let the half-rate renderer
stage a cooked page in spare frame time. Small crops of an active texture
can join the current scene. A different scene can occupy the idle bank.
Both banks share the last 16 KiB of E. Each 16-colour palette uses
32 bytes and each 256-colour palette uses 512 bytes. Updates to a visible
bank wait for the display list swap at VBlank, along with their palettes.
Meshes contained in one aligned 32 by 32 cell share bank A with quads.
For soft shadows use an untextured mesh with vertex colours. A small
A5I3 texture interpolates the vertex opacity. Material and node opacity
also apply to textured geometry. Texture cutouts still use one-bit alpha.

Pass linear RGB values for material, vertex and HUD tints. The host converts
these to sRGB before packing RGB555. Supply textures in sRGB and opacity
as linear coverage. For example, use `Color.FromSrgb` for a display colour.

Watch `sprite_upload_line` for the latest scanline reached by an upload and
`sprite_overruns` for transfers outside lines 192 through 213. Split large
updates across frames if this counter increases. `sprite_peak_staged`
measures the maximum queued geometry bytes. `sprite_spills` counts temporary
RAM allocations when a geometry upload cannot fit in H.

Keep the scene within 256 nodes, 256 meshes and 64 materials. A mesh can
have up to 65,535 vertices and 196,605 indices. Dynamic RGBA textures
occupy two bytes per pixel in main RAM after upload. Destroy unused
resources explicitly. Node disposal removes attachments and descendants
but leaves shared resources alive. Monitor `ember_scene_failed` for resource
exhaustion and `ember_scene_frames`, `ember_triangles` and `ember_scene_ticks`
for render work. Hardware counts submitted polygons before clipping.

Measure completed updates against elapsed display refreshes. Compare
successive screen images separately to check animation. A refresh can show
a repeated image or a new 3D layer while the script is still running.

In direct mode `ember_presented` counts completed top-screen page flips and
sprite lists committed at VBlank. Held pages do not advance it. The
`ember_plane_frames` counter counts flips with BG2 active. Two successive
frames can have identical pixels, for example when waiting for input.

Subtract cumulative counter values at two completed updates and divide tick deltas
by the update count and clock frequency. The following counters overlap.

| Counter | Timed work |
| --- | --- |
| `ember_ticks` | Whole update including rendering, excluding the initial VBlank wait |
| `ember_scene_ticks` | Scene submission and rendering |
| `ember_texture_ticks` | Hardware texture selection and uploads inside the scene pass |
| `ember_capture_ticks` | Geometry flush and LCD capture inside the scene pass |
| `ember_upload_ticks` | Mesh creation and stream updates |
| `ember_bg_ticks` | Backdrop creation and DMA inside HUD time |
| `ember_input_ticks` | Most recent delay from first latched press to script input snapshot, excluding display time |
| `ember_preparation_ticks` | From first preparation step to end of update, including any later rendering |
| `ember_late_ticks` | Cumulative work beyond 1/30 second per update, excluding waits |
| `ember_hud_ticks` | Top-screen and mixed HUD batches |
| `ember_sub_ticks` | Lower-screen-only batches including reuse checks |

The software path uses affine UVs and drops triangles crossing the near
or far plane. Neither path implements lighting, programmable shaders,
transparent sorting or the entire Scene ABI.

## Join a Sync server

Set `NDS_NET=1` to link Ember's Sync client
([`crates/ember-nds-net`](nds-network.md)) and
register the `sync` and `instances` modules. Leave it unset for a game
without them: the default build has no network code, needs no Rust and
the two modules stay absent.

Prerequisites, on top of the ones above:

| Need | Check |
| --- | --- |
| An engine whose `ember-sync` has a `std` feature to turn off | `grep '^std = ' engine/crates/ember-sync/Cargo.toml` |
| rustup and cargo on PATH | `rustup --version` |
| The nightly named in `tools/consoles.sh`, with `rust-src` | See [Build a game for a console](building.md#requirements) |

The build stops with a message naming the missing piece.

```sh
out=$(mktemp -d)
NDS_NET=1 bash tools/nds/build.sh "$out" --test
```

The build runs `cargo build --locked -Z build-std=core,alloc --target
armv5te-none-eabi --release` in the crate with that nightly, copies
`libember_nds_net.a` to the output directory and adds every member of it
to `ember-nds.a`. It first hides the symbols that newlib and libgcc also
define, listed in `devkitarm-symbols.txt`. Rust's `memcpy` writes short
copies byte by byte, and VRAM ignores byte writes, so the host needs
newlib's.
The test also writes `test.map` and prints the size of `test.elf`.
In the emulator, expect `DS host test 0` and `Sync linked, 9 Wi-Fi
failures`. The nine failures are scripted: the test drives the
Wi-Fi state machine with a simulated radio and checks each Wi-Fi error below,
the timeouts, the idle shutdown, the shutdown at quit, the module tables
and that `Sync_Stop` can be called twice. It never turns the radio on.

### Link a game with networking

`NDS_DRIVER` from an `NDS_NET=1` build already contains the Sync client.
A link script that builds the ARM9 binary itself needs these additions:

| Addition | Value |
| --- | --- |
| Compile defines | None by hand: `tables.py` writes `NDS_NET` (and `NDS_NET_NO_RESOLVER`) into `missing.h` |
| Include path for `host.c` | `-I crates/ember-nds-net` |
| Libraries, in this order | `ember-nds.a -ldswifi9 -lnds9 -lcalico_ds9 -lc -lgcc` |
| ARM7 binary | calico's `ds7_maine.elf`, or another that starts calico's wireless server |

Keep the driver archive first. Use the `libember_nds_net.a` from the
output directory when you link it separately, and put it before
`-ldswifi9`. All of it can stay resident in main RAM; none of it needs
banking.

### Host names

The default build accepts IPv4 literals only, such as
`ws://192.168.1.20:7778/`. dswifi's resolver blocks the frame for the
whole lookup, and its cache costs 23 KiB of RAM even when unused.
Set `NDS_NET_RESOLVER=1` to accept host names anyway. A link error
`multiple definition of sgIP_DNS_Init` means something else in the link
uses the resolver: build with `NDS_NET_RESOLVER=1`.

### Wi-Fi

The host owns the radio. The game needs no settings screen.

1. The first `Sync_Join` turns the radio on and connects with the
   connections saved in the console's firmware. Set one up in the
   Nintendo Wi-Fi Connection settings of any DS game that has them.
2. Until the link is up, the session waits. The script keeps polling as
   usual and sees no records.
3. Once the DS has an address, the client opens the socket and the
   usual `connected` record follows.
4. If the link fails, the session's first record is `disconnected` with
   reason 7 (connection lost) and one of the texts below, after the URL.
5. `Sync_Stop` ends the session. The radio turns off after 10 seconds
   without a session, so a game can stop and join again without
   reconnecting.
6. When the game quits while the DS is connected, the host waits 250 ms so
   that the server gets the goodbye, then turns the radio off.

| Text | Cause | When |
| --- | --- | --- |
| `no saved Wi-Fi connection: ...` | No connection is saved in the firmware | At the join |
| `access point not found` | No saved access point answered the scan | Up to 20 s after the join |
| `the access point refused the connection: ...` | An access point was found but association failed. Usually a wrong WEP key or a WPA network | Up to 20 s |
| `no address: the access point gave no DHCP lease` | Associated, but DHCP did not answer | 15 s after association |
| `the Wi-Fi radio did not start` | The wireless driver did not start or accept the request | Up to 5 s |
| `the Wi-Fi connection was lost` | The association dropped during a session | When it drops |

A Wi-Fi failure turns the radio off. The next `Sync_Join` tries again.

With the link up, a server that does not finish the connection and the
WebSocket upgrade in 10 seconds ends the session with reason 7 and `the
server did not answer in time`. The radio stays on for the next join.

Limits:

- DS mode joins open or WEP access points over 802.11b. WPA needs a DSi
  in DSi mode, which the host does not support.
- `ws://` only. `wss://` returns UNAVAILABLE because there is no TLS.
- Turning the radio on waits once for the ARM7 wireless server, and each
  join reads the saved connections from firmware (a few milliseconds).
  An ARM7 binary without calico's wireless server blocks the first join
  forever. `ember_net_state` stays 1.

### Memory

| What | Bytes | When |
| --- | --- | --- |
| Sync client code and data | about 147,200 | Resident with `NDS_NET=1` |
| dswifi code, at most | 30,806 (34,901 with the resolver) | Resident |
| dswifi static data, at most | 10,465 (34,197 with the resolver) | Resident |
| calico wireless thread stack and state | about 2,300 | Resident |
| Wireless packet heap | 35,968 | Allocated at the first join, kept until power off |
| Sync session buffers | 45 to 70 KiB for a small game | While a session runs, freed by `Sync_Stop` |
| dswifi socket buffers | not measured | While a socket is open |

The dswifi figures are the whole archive minus the resolver; the link
drops more. Read the linked sizes from `test.map`. The host's heap
reservation is unchanged; everything allocated comes from the newlib heap.

### Diagnostics

Read these from emulator or console memory with the matching ELF.

| Variable | Meaning |
| --- | --- |
| `ember_net_state` | 0 off, 1 starting the driver, 2 waiting for the radio, 3 connecting, 4 connected, 5 failed |
| `ember_net_status` | Latest `wfcGetStatus`: 0 disconnected, 1 scanning, 2 connecting, 3 DHCP, 4 connected |
| `ember_net_code` | Latest failure code (`EMBER_NDS_NET_LINK_*` in `ember_nds_net.h`) |
| `ember_net_text` | Latest Wi-Fi message, also printed while the console is visible |
| `ember_net_joins`, `ember_net_failures` | Radio starts and failures |
| `ember_net_assoc_ticks` | Ticks from the join to an address, last time |
| `ember_net_socket_errors`, `ember_net_last_errno` | Failed socket calls and the latest errno |
| `ember_net_card_reads`, `ember_net_card_ticks`, `ember_net_card_peak` | Card reads while the radio is on, their total ticks and the longest |
| `ember_net_card_frames` | Frames with a card read while the radio was on |
| `ember_net_pump_in_read` | Times the client asked for the link from inside a card read. Must stay 0 |
| `ember_net_panics` | Client panics. The message is in `ember_first_error` and on screen |

Card reads and Wi-Fi share the ARM7 link. Compare `ember_net_card_peak`
with the same route offline to see contention. Card reads count when they
go through `nitroromReadFile` in the host; overlay loads by the runtime
do not.

The client runs only from the script's `Sync_Poll`, `Sync_Flush` and
`Instances_*` calls on the main thread. Never call them from an interrupt
or from inside a card read.

### Check a join in melonDS or on a DS

This needs a running server and a saved Wi-Fi connection.

1. Start a Sync server on a PC that the DS can reach:

   ```sh
   ember serve <project> --entry server --bind 0.0.0.0 --port 7778
   ```

2. Build `join.nds` with the PC's address as the DS will see it:

   ```sh
   out=$(mktemp -d)
   NDS_NET=1 NDS_NET_JOIN=ws://192.168.1.20:7778/ bash tools/nds/build.sh "$out" --test
   echo "$out/join.nds"
   ```

3. Run it. The lower screen shows, in order:

   | Line | Meaning |
   | --- | --- |
   | `Joining ws://...` | The join started |
   | `Wi-Fi: starting`, `Wi-Fi: connecting, N saved connections` | The radio is on |
   | `Wi-Fi: connected as A.B.C.D` | Associated, with a DHCP address |
   | `DISCONNECTED reason=2` and `the server runs a different build` | The WebSocket opened and the server answered the HELLO. The test ROM registers no types, so a game server refuses it. This is the expected end |
   | `Stopped. Radio off in 10 s`, then `Radio off.` and counters | The idle shutdown |

   A Wi-Fi failure shows `DISCONNECTED reason=7` with a text from the
   table above. `connect failed (errno N)` means the DS has an address
   but cannot reach the server.

In melonDS:

- Run in DS mode, not DSi mode.
- In the Wi-Fi settings, pick indirect mode (built-in network stack) or
  direct mode (a network adapter, needs libpcap or Npcap).
- melonDS offers its own access point, `melonAP`. With melonDS's built-in
  firmware the connection to it should already be saved. With a dumped
  firmware, save a connection to `melonAP` in a DS game's Wi-Fi settings.
- In indirect mode the PC is not at its LAN address. Use the gateway of
  the address printed by `Wi-Fi: connected as` (often `10.0.2.2`). In
  direct mode use the PC's LAN address.

On a DS:

- Save a connection to an open or WEP access point that allows 802.11b,
  using a DS game's Nintendo Wi-Fi Connection settings. A DSi or 3DS
  keeps DS-mode connections in slots 1 to 3.
- Boot `join.nds` from a flashcart with the stock `ds7_maine.elf` the
  build packs.
- Use the PC's LAN address and allow port 7778 in its firewall.

## Link a script library

### Animated HUD batches

For animated full-screen layers, pass an optional JSON file as the last
argument to `cook.py SOURCE TARGET CONFIG`. Use the direct driver. A wide
quad from a background atlas enables orthographic drawing for an isolated
top-screen batch without an active camera. Dynamic textures and unsupported
blend flags use the bitmap path.

```json
{
  "backgrounds": ["sky.png"],
  "textures": ["clouds.png"],
  "hints": [{"at": ["sky.png", 0, 0], "warm": [{"clouds.png": [0, 1]}]}]
}
```

Name up to 31 distinct sheets. ETP2 backgrounds and ETP3 auxiliary sheets
retain the ETP1 tile data and add a directory of 32 × 32 texture pages.
Each page uses indexed or direct RGB555 pixels. Bank E stores palettes.
Sprite-only scenes can use all 384 KiB in A, B and D. F and G store
lookup tables. H queues up to 32 KiB of uploads. Ordinary batches use
up to 26 KiB so palette and command transfers can finish during blanking.
Slots referenced by the previous list only change at the final swap.

Supply up to ten ordered hints. Each starts when a background quad uses
the specified source origin in pixels. List the upcoming pages in priority
order, numbered from zero in row-major order. Hints only preload textures.
Missing pages are read on demand. The first cue restarts the sequence.
Rebuild the driver and NitroFS together when changing formats.

Read `sprite_shown` every VBlank to measure submitted lists that reached
the display boundary. In half-rate mode `sprite_late` counts extra refreshes
and `sprite_longest` records the longest interval. Check `sprite_overflow`
for fallback and compare actual LCD images to verify motion.

Stage game files in a separate directory. Use a fresh destination for each cook.
To omit unused top-level directories, add an `excludeDirectories` array
to the atlas configuration, for example `"excludeDirectories": ["audio"]`
for a build without an audio backend. Nested folders with the same name
are unaffected. The cooker rejects excluded sprite atlases.

The cooker follows directory links. Supply an acyclic tree and keep outputs
outside it. PNG paths stay the same. By default their contents become ETP1 tiles.
For sheets with 16 to 4,096 tiles the cooker appends two coverage bits per
tile and an ETC1 footer. The last 32 KiB of bank C retains up to 32 such
maps. Old sheets work without occlusion culling. Cook the asset again
after any change to the tile data or transparency.
An ETP4 geometry sheet can store an opaque, aligned 128 by 64 rectangle
as one 4-bit indexed page. Its 32 source tiles refer to that page using
the high bit of the tile address and a tile number in the low five bits.
Ordinary reads decode the same texels through the palette. Edge tiles
and transparent pages keep their separate data. Rebuild the driver and
the cooked ROM together when changing this format.

Other files are copied verbatim. Keep the final cartridge within the emulator's
ROM size limit.

```sh
python3 tools/nds/cook.py "$staged_assets" "$out/rom"
export NDS_DRIVER="$out/ember-nds.a"
export NDS_NITROFS="$out/rom"
```

Pass these variables to the RuntimeLab DS library linker with your compiled
ARM9 objects. The driver exports `package_smoke_run` and expects the package
entry point to initialize the console and tick clock. Link any application
P/Invoke adapters separately. The managed library must export
`ember_script_abi_version`, `ember_script_init`, `ember_script_update` and
`ember_script_shutdown`. The built-in test does not require RuntimeLab.

The driver calls two optional functions when the link defines them:

| Function | Called |
| --- | --- |
| `void nds_prefetch(unsigned ticks)` | After each update, with the clock ticks left in the frame budget (14 ms, or 30 ms with `NDS_HALF_RATE=1`) |
| `void RhNdsIdleGc(unsigned idle)` | After each direct-mode update that draws the top screen with GPU quads at half rate. `idle` is 1 when the update took less than 15.2 ms |

## Limits

This is a diagnostic backend. It maps NitroFS to the romfs device, reads
buttons and touch, provides time, completes texture requests and draws
axis-aligned HUD batches on both screens. Physical button edges accumulate
at VBlank until the next script update. A short tap can report both press
and release in that update. Repeated edges of the same kind coalesce.
Touch is sampled once per update. Texture alpha is one bit.
The software renderer and HUD-only builds use VRAM B for 256 tiles.
The host can register 160 sheets per
run, with no eviction of sheet descriptors. Each sheet retains its NitroFS
file ID and texture descriptor. Requests complete synchronously
and draw order is sorted within each HUD batch. Rotated quads,
sound playback and persistent storage are unsupported. Networking needs
`NDS_NET=1` (see [Join a Sync server](#join-a-sync-server)). The
audio backend reports suspended and allocates no voices. The lower screen
maps to gamepad slot 0, finger 0. Scene preparation shares one step count
and elapsed time budget per update. A budgeted batch can always start
one job. Once an update has used 23 ms, leave subsequent jobs for the
next frame. A job already running can finish later than this cutoff.

An unsupported call in a registered table stops the loop. Look up
`ember_missing` in the matching build's `missing.txt`. Unregistered modules
stay absent. Read `ember_phase` for ABI check (1), initialization (2),
update (3), completed update (4) or shutdown (5). Use differences in
`ember_frames` and `ember_ticks` for completed updates and CPU time including
HUD work. Time is measured in Calico ticks, excluding the VBlank wait.
`ember_init_ticks` is set only when initialization returns, including errors.
The managed host catches script exceptions. Check `ember_errors`,
`ember_first_error_frame` and `ember_first_error` before interpreting the
update count as successful gameplay. A script that calls `Game.Quit` with
a nonzero status returns that code to the package host. The driver prints
the first logged error when it switches back from HUD mode to the console.
