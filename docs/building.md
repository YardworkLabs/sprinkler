# Build a game for a console

This page is for maintainers who package a game for a console. It covers the steps and variables every console shares. Each [console page](README.md) adds its own SDK and options.

## Requirements

| Need | Use it to |
|---|---|
| The `engine/` submodule checked out | Build the shells. Only maintainers with access to `YardworkLabs/backyard` have it |
| The `ember` CLI built from the engine | Package a game and read its project settings |
| Rust nightly `nightly-2026-12-15` with `rust-src` | Build Rust `std` for each console with `-Zbuild-std` |
| The console's SDK | Compile, link, and package. See the console page |
| A .NET 10 SDK | Compile the game's C# scripts |
| `python3` | Read project settings and pack assets in several build scripts |

Install the toolchain with:

```sh
rustup toolchain install nightly-2026-12-15 --component rust-src
```

The pinned name lives in `tools/consoles.sh`. Every script stops with a message when the toolchain or `rust-src` is missing.

A nightly bump changes these places together:

- `console_nightly` in `tools/consoles.sh`.
- `CONSOLE_NIGHTLY` in `crates/ember-target-console/src/lib.rs`.
- The `toolchain` line of every `targets/*/target.toml`. Tests enforce that all of them match.
- The `libc` 0.2.191 pins in `tools/wii/setup.sh`, `tools/wiiu/setup.sh`, `tools/switch/setup.sh`, and `tools/psp/build-std.sh`, when the new `std` uses another `libc`.

## Package a game

1. Build the `ember` CLI from the engine and put it on `PATH`:

   ```sh
   cargo build --locked --manifest-path engine/Cargo.toml -p ember
   export PATH="$PWD/engine/target/debug:$PATH"
   export EMBER="$PWD/engine/target/debug/ember"
   ```

   `ember package` does not pass `EMBER` on to the target. Export it so the build scripts use this binary instead of running `cargo run` inside the engine.

2. Point the engine at the targets:

   ```sh
   export EMBER_TARGET_PATH="$PWD/targets"
   ```

3. Package the project:

   ```sh
   ember package --project Game.emproj --target <console> --out out/<console>
   ```

   Replace `<console>` with `3ds`, `psp`, `vita`, `wii`, `gamecube`, `wiiu`, or `switch`.

The engine compiles the game's scripts for the console, then runs the console's build script from `tools/`. Each target checks its requirements first and lists anything missing.

The build scripts use `ember project show --player` to write the packaged `project.emproj`. This leaves out the top-level `server` section and server deployment arguments in run entries. It keeps the original project file intact.

| Console | Build script | Output in `--out` |
|---|---|---|
| 3DS | `tools/3ds/build-3dsx.sh` | `<Name>.3dsx`, plus `<Name>.cia` with `--cia` |
| PSP | `tools/psp/build-eboot.sh` | `<Name>/EBOOT.PBP` |
| Vita | `tools/vita/build-vpk.sh` | `<Name>.vpk` |
| Wii | `tools/wii/build-dol.sh` | `<Name>/boot.dol` and `meta.xml` |
| GameCube | `tools/wii/build-dol.sh --gamecube` | `<Name>/boot.dol` |
| Wii U | `tools/wiiu/build-wuhb.sh` | `<Name>.wuhb` |
| Switch | `tools/switch/build-nro.sh` | `<Name>.nro` |

`<Name>` is the name of the game's script project (the csproj), not of the `.emproj`.

## Run a build script by hand

Use a script directly to pass options the engine does not forward. Every script takes the same two required arguments:

```sh
tools/<console>/<build-script> --script /abs/Name.a --project Game.emproj
```

`--script` names a static script archive built for the console. `Name.linkargs` must sit next to it, and `Name.modules` is read when present. The name of the archive becomes the name of the output. `--project` takes an `.ember` or `.emproj` file, or the folder that holds one.

Options shared by the scripts:

| Option | Use it to |
|---|---|
| `--assets <dir>` | Pack another folder as the game's assets. The default is `settings.assets`, else the `assets/` folder next to the project file |
| `--no-assets` | Pack no assets |
| `--features <list>` | Replace the engine features the project resolves |
| `--render3d`, `--no-render3d` | Force the 3D renderer in or out. The default turns it on when `Name.modules` has a `render3d` line. The Switch script has neither option |
| `--out <dir>` | Choose the output folder. The default is `out/<console>` in the repository |
| `--help` | List the options of that script |

Console-specific options are on the console pages.

## Environment variables

| Variable | Use it to |
|---|---|
| `EMBER_TARGET_PATH` | Tell the engine where the targets are. Set it to `<sprinkler>/targets` |
| `EMBER_LINKED_SCRIPT` | Skip the script build and use a prebuilt `Name.a` (with `Name.linkargs` beside it). This also skips the .NET SDK check |
| `EMBER_ROOT` | Make the scripts run `cargo`, `env.sh`, `player-assets.py`, and `player-project.sh` from another engine checkout than `engine/`. The shells always compile against `engine/` |
| `EMBER` | Use a built `ember` binary in the build scripts. Without it they run `cargo run -p ember` inside the engine, and read features through `cargo run -p ember-project --bin ember-features`. Export it, because `ember package` does not pass it on |
| `EMBER_TOOLCHAINS` | Choose where patched `std` sources and tool caches live. The default is `~/.cache/ember` |
| `CARGO_TARGET_DIR` | Choose the Cargo output folder. The default is `target/` in the repository |

## Engine features on consoles

The scripts read the features a project needs from the engine, then check them against what the shell supports. A feature the shell lacks stops the build with a message that names it. Every console except the Switch drops the desktop-renderer features `cortao`, `ssr`, `dynamic-gi`, `area-lights`, and `progressive-start` with a warning instead. The Switch runs the desktop renderer, so it drops only `progressive-start`.

| Console | Supported features |
|---|---|
| 3DS, Vita | `world`, `partition`, `components`, `nav`, `box2d`, `box3d`, `net`, `net-http`, `sync`, `sync-transport`, `groups`, `instances`, `parties`, `realm` |
| PSP | `world`, `partition`, `components`, `nav`, `box2d`, `box3d` |
| Wii, GameCube, Wii U | `world`, `partition`, `components`, `nav`, `box2d`, `box3d` |
| Switch | `world`, `partition`, `components`, `nav`, `box2d`, `box3d`, `net`, `net-http`, `sync`, `sync-transport`, `cloth`, `cortao`, `ssr`, `dynamic-gi`, `area-lights`, `fbx`, `pmx`, `obj` |

On 3DS and Vita, `groups` and `instances` enable the Sync transport. Both `parties` and `realm` need `instances`. These features let a client join a server. They do not build the instance host.

Each build also copies the project's third-party notices into the package as `THIRD_PARTY_NOTICES`.

## Related

- [Architecture](architecture.md) explains how the engine calls these scripts.
- [Development](development.md) covers the host checks.
