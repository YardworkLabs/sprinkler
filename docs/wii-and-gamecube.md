# Wii and GameCube

This page is for maintainers who package a game as a Wii or GameCube `boot.dol`. One shell, `ember-wii` in `targets/wii`, serves both consoles. The `wii` and `gamecube` targets differ in their Rust target spec, script runtime id, and memory defaults.

## Requirements

| Need | Use it to |
|---|---|
| `DEVKITPRO` with devkitPPC and libogc | Compile the shell and link it |
| `powerpc-eabi-gcc`, `powerpc-eabi-ar`, and `elf2dol` in `$DEVKITPPC/bin` or `$DEVKITPRO/tools/bin` | Build the ELF and convert it to a DOL |

`DEVKITPPC` defaults to `$DEVKITPRO/devkitPPC`. The shared requirements are in [Build a game for a console](building.md#requirements). Both consoles build `std` from patched sources. `tools/wii/setup.sh` prepares them under `$EMBER_TOOLCHAINS/wii` (default `~/.cache/ember/wii`) with `tools/wii/rust-src.patch` and `tools/wii/libc.patch`. The patch targets `libc` 0.2.191, and the script stops when `std` uses another version.

## Build

```sh
# Wii: writes out/wii/<Name>/boot.dol and meta.xml
ember package --project Game.emproj --target wii --out out/wii

# GameCube: writes out/gamecube/<Name>/boot.dol
ember package --project Game.emproj --target gamecube --out out/gamecube
```

`<Name>` is the name of the game's script project (the csproj), not of the `.emproj`.

Or run the script directly. Add `--gamecube` for the GameCube, and build the script archive for the matching runtime id (`wii-ppc` or `gc-ppc`):

```sh
tools/wii/build-dol.sh --script /abs/Game.a --project Game.emproj
tools/wii/build-dol.sh --gamecube --script /abs/Game.a --project Game.emproj
```

The script checks the runtime id in `Game.linkargs` and stops when it does not match the console.

| Option | Use it to | Wii default | GameCube default |
|---|---|---|---|
| `--stack-kb <N>` | Set the main thread's stack (`EMBER_WII_STACK_KB`) | 1024 | 256 |
| `--fifo-kb <N>` | Set the GX command FIFO (`EMBER_WII_FIFO_KB`) | 256 | 64 |
| `--runtime-kb <N>` | Set the script runtime block, at least 5120 (`EMBER_WII_RUNTIME_KB`) | 8192 | 6144 |

The assets and the project file go into a pack that the build compiles into the DOL, so the output folder holds no asset files. The Wii build also writes `meta.xml` with the project title. Set `EMBER_WII_MAX_FRAMES=<n>` for the build to end the game after n frames, which helps in automated runs.

The GameCube build optimizes for size (`opt-level` z with `optimize_for_size`). The Wii build uses `opt-level` s.

## Run

The repository has no runner for these consoles. Run `boot.dol` on a console that runs homebrew or in a Wii or GameCube emulator.

## Limits

- Texture sides are capped at 1024 pixels (`max-texture-size` in the target descriptors).
- Neither target has network or threads. Each declares one script backend, `nativeaot-static`.
- Only `world`, `partition`, `components`, `nav`, `box2d`, and `box3d` are supported engine features.

## Related

- [Architecture](architecture.md) shows how `ember package` reaches `build-dol.sh`.
- [Wii U](wiiu.md) shares the PowerPC toolchain but uses a different shell.
