# Nintendo 3DS

This page is for maintainers who package a game as a 3DS `.3dsx` or `.cia` and test it in Azahar. The shell is `ember-3ds` in `targets/3ds`. It draws with citro2d and citro3d, and the game's scripts link into the executable.

## Requirements

| Need | Use it to |
|---|---|
| `DEVKITPRO` with devkitARM, libctru, citro2d, citro3d (`dkp-pacman -S 3ds-dev`) | Compile the shell and link it. `DEVKITARM` defaults to `$DEVKITPRO/devkitARM` |
| `smdhtool` and `3dsxtool` in `$DEVKITPRO/tools/bin` | Write the icon data and the `.3dsx` |
| `makerom` and `bannertool` (only for `--cia`) in `EMBER_3DS_TOOLS`, `$DEVKITPRO/tools/bin`, or `PATH` | Build the installable `.cia` |
| Azahar and Perl (only for the runner) | Run a build and save its logs on Linux or macOS |
| `swiftc` and Screen Recording permission for the terminal | Capture screenshots or time taps on macOS |

The shared requirements are in [Build a game for a console](building.md#requirements).

## Build

Package through the engine:

```sh
# Writes out/3ds/<Name>.3dsx
ember package --project Game.emproj --target 3ds --out out/3ds
```

`<Name>` is the name of the game's script project (the csproj), not of the `.emproj`.

Or run the script with options the engine does not forward:

```sh
tools/3ds/build-3dsx.sh --script /abs/Game.a --project Game.emproj --out out/3ds
```

The build sets `EMBER_TARGET_PLATFORM=3ds` so the engine reads the project's 3DS settings. The package includes only the [supported features](building.md#engine-features-on-consoles) the project selects.

| Option | Use it to |
|---|---|
| `--cia` | Also build `<Name>.cia`. The project id sets its unique ID |
| `--memory <mode>` | Choose the app memory mode: `64MB` (default), `72MB`, `80MB`, `96MB` for an Old 3DS, or `124MB`, `178MB` for a New 3DS (804 MHz CPU and L2 cache, and the crates that draw compile at opt-level 2) |
| `--heap <MiB>` | Set the libctru heap. The default is 16 |
| `--linear <MiB>` | Set the linear heap for GPU textures and audio. The default is 8 |
| `--cook "<options>"`, `--no-cook` | Cook the RomFS assets, or pack them as supplied |
| `--replay` | Replay button presses from `sdmc:/3ds/ember-input.txt` at start. For test builds only |
| `--debug` | Build the dev profile instead of release |

The heap and linear sizes together must stay below the memory mode in MiB. The script stops with a message when they do not.

In a memory mode above `64MB`, the app stops with a message when the system gives it less memory. A game that sizes its own heaps can replace that check:

```c
bool e3ds_app_memory_too_small(void);
```

It first runs before the heaps exist, so it must not allocate. It runs again at startup. Return true to stop.

Draws flagged `NoCull` that are out of view are not drawn. Their textures and meshes are written in slices, about 3 ms a frame. A frame that runs late begins the next one without waiting for another refresh.

A mesh of 4,096 or more vertices without a skin or morph targets keeps its vertices only on the GPU once it is uploaded. That can happen before it is first seen. From then on, script calls that need the vertices log a warning and fail:

- Reading, cloning or updating the mesh, and recomputing its normals.
- Making a mesh or hull collider, cloth or a toon outline from it.
- Transforming, subdividing or partitioning it, or baking a pose.

`Mesh.Info` still works, but counts no vertices. Make colliders and copies before you put the mesh in the scene. To change it later, create a new mesh and destroy the old one.

### Cooking assets

`--cook` runs `ember-3ds-cook` (from the `ember-3ds-texture` crate) over a staged copy of the assets. Textures become a header plus a `.pica` file of GPU texels. `.bin` and `.dat` files become seekable 32 KiB LZ4 blocks, and `--no-lz4` keeps them as they are. List every option with:

```sh
cargo run --locked -p ember-3ds-texture --features cook -- --help
```

### Environment variables

| Variable | Use it to |
|---|---|
| `EMBER_3DS_COOK` | Give the `--cook` options when neither cook flag is passed, so `ember package` cooks too |
| `EMBER_3DS_TEXTURE_BUDGET_KIB` | Cap resident image textures. Set it for the build |
| `EMBER_3DS_16BIT_IMAGES=1` | Upload images that are not cooked in 16 bits: RGB565 when opaque, RGBA5551 for cut-outs, RGBA4 for soft alpha. Halves their memory and loses color precision. The default is RGBA8. Set it for the build |
| `CARGO_PROFILE_RELEASE_OPT_LEVEL` | Set the opt-level of the release build. The default is `s` |
| `EMBER_3DS_TITLE`, `EMBER_3DS_AUTHOR` | Override the title and author in the SMDH |
| `EMBER_3DS_ICON` | Use a 48x48 PNG as the icon |
| `EMBER_3DS_TOOLS` | Name the folder with `makerom` and `bannertool` |
| `EMBER_3DS_CIA=1`, `EMBER_3DS_REPLAY=1` | Pass `--cia` or `--replay` through `ember package`. Only `1` and `0` are valid |
| `EMBER_3DS_MEMORY`, `EMBER_3DS_HEAP_MIB`, `EMBER_3DS_LINEAR_MIB` | Pass `--memory`, `--heap`, and `--linear` through `ember package` |

## Run

`tools/3ds/run-azahar.sh` boots a `.3dsx` or `.cia` in Azahar on Linux or macOS. Run it with `--interactive` to play until you close Azahar. A timed run saves both screens as PNG files on macOS.

```sh
tools/3ds/run-azahar.sh --locate
tools/3ds/run-azahar.sh --interactive out/3ds/Game.3dsx
tools/3ds/run-azahar.sh --seconds 10 out/3ds/Game.3dsx
```

The runner starts Azahar from a fresh user directory with a copy of your Azahar config, so your own settings and saves stay untouched. It installs a `.cia` into that directory first.

The 3DS target's `run` request opens the first package archive in interactive mode. Omit the device or set it to `azahar`. The target's `doctor` reports a missing emulator. You can still build packages without it.

The runner checks `--azahar`, then `$AZAHAR`, then `azahar` on `PATH`. If none is set, it looks in `/Applications` and `~/Applications` for `Azahar.app` on macOS. On Linux it tries `~/.local/bin/azahar`, `~/Applications/azahar.AppImage`, then `/opt/azahar/azahar`.

| Option | Use it to |
|---|---|
| `--interactive` | Play until Azahar closes. Omit `--seconds` and `--shots` |
| `--seconds <N>` | Run for at least 2 whole seconds. The default is 10. Timing starts at launch on Linux and at the first frame on macOS |
| `--shots "<T1 T2>"` | Capture at these whole seconds before the end of the run (macOS only). The default is N/2 and N-1 |
| `--keys "<T:BUTTON>"` | Press buttons, for example `"8:start 10:a 12:cdown/1.5"`. The game needs a replay build |
| `--taps "<T:X,Y>"` | Touch pixel X,Y of the 320x240 bottom screen T seconds after launch on Linux or the first frame on macOS |
| `--new-3ds` | Boot as a New 3DS. The default is an Old 3DS |
| `--console-speed` | Run at about the console's CPU and GPU speed, to judge frame and load times |
| `--cpu-clock <N>` | Set Azahar's CPU clock to N percent, from 5 to 400. It overrides the clock of `--console-speed` |
| `--out <dir>` | Choose the output folder. The default is `out/3ds/azahar/<game name>` |
| `--keep-user` | Keep Azahar's config and SD card in `<out>/user` |
| `--azahar <path>` | Point at the Azahar binary or the macOS app |
| `--locate` | Print the binary path without starting Azahar. No game is needed |

Azahar's default speed does not match a console. It counts no cache misses, so it is faster than an Old 3DS. It ignores the 804 MHz mode, so it is slower than a New 3DS. `--console-speed` sets the CPU clock to 40 % for an Old 3DS and 120 % for a New 3DS, and turns on Azahar's 3DS GPU timings. The percentages are estimates, so confirm timings on a console.

Output in `<out>`:

- `<T>s-top.png` (400x240) and `<T>s-bottom.png` (320x240) for each shot.
- `debug.txt` with the game's debug log lines.
- `azahar.log` with Azahar's whole log.

Every 600 frames the game log reports the memory held by image textures and its peak, and the budget when one is set. It also reports update, draw and GPU times and the frames that miss a refresh. A frame that takes at least three refreshes, and three times the recent pace, gets its own `hitch:` line. Time suspended in the HOME menu does not count.

On hardware, audio needs the DSP firmware at `sdmc:/3ds/dspfirm.cdc`. Saves go under `sdmc:/3ds`, and assets are read from `romfs:/`.

## Read assets from a script

The shell exports these functions, so a linked script can read a file under `romfs:/` at any offset. Cooked block files read as their original bytes.

```c
void *e3ds_asset_open(const char *name, int64_t *length);
ptrdiff_t e3ds_asset_read_at(void *handle, int64_t offset, uint8_t *dst, size_t count);
void e3ds_asset_close(void *handle);
```

`name` is a relative UTF-8 path without `..`, `:` or `\`. `e3ds_asset_open` returns null when it cannot open the file, and otherwise stores the file's size in `length`. `e3ds_asset_read_at` returns the number of bytes read, which can be less than `count`, or -1 on an error. Use a handle from one thread at a time. The caller closes every handle it opens, once.

## Limits

- Texture sides are capped at 1024 pixels (`max-texture-size` in `targets/3ds/target.toml`).
- The target declares no threads and one script backend, `nativeaot-static`.
- The 3D renderer needs the `render3d` feature. The script turns it on when `Name.modules` lists `render3d`.
- Engine features outside the [supported list](building.md#engine-features-on-consoles) stop the build.

## Related

- [Architecture](architecture.md) shows how `ember package` reaches `build-3dsx.sh`.
- [Development](development.md) lists the host checks, including the `ember-3ds` feature runs.
