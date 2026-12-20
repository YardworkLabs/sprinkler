# Nintendo Switch

This page is for maintainers who package a game as Switch homebrew (`.nro`) and for contributors who change the patched `std` or `libc`. The shell is `ember-switch` in `targets/switch`, built with devkitA64 and libnx. It runs the full renderer through wgpu's OpenGL backend on Mesa, and the game's C# scripts link into one NRO. JavaScript games do not run on it, because the JavaScript runtime needs POSIX calls that newlib lacks.

## Requirements

| Need | Use it to |
|---|---|
| `DEVKITPRO` with devkitA64, libnx, `switch-mesa`, and `switch-tools` | Compile, link Mesa's EGL, and write the NACP and the NRO |
| `aarch64-none-elf-gcc`, `aarch64-none-elf-ar`, `elf2nro`, and `nacptool` | Build the ELF and package it |
| `python3` | Pack the RomFS and read project settings |

The shared requirements are in [Build a game for a console](building.md#requirements). The script stops when Mesa is missing from `$DEVKITPRO/portlibs/switch` (`dkp-pacman -S switch-mesa`).

## Build

```sh
# Writes out/switch/<Name>.nro
ember package --project Game.emproj --target switch --out out/switch
```

`<Name>` is the name of the game's script project (the csproj), not of the `.emproj`.

Or run the script directly:

```sh
tools/switch/build-nro.sh --script /abs/Game.a --project Game.emproj --out out/switch
```

| Option | Use it to |
|---|---|
| `--dump-frames <list>` | Save the listed frames as PNG files in the save folder, then quit |
| `--fixed-dt <seconds>` | Step every frame by this time instead of the real frame time, so a slow emulator run matches a headless one |
| `--debug` | Build the dev profile instead of release |

The same behavior works without a rebuild. Put a `dump-frames` file (comma-separated frame numbers) or a `fixed-dt` file (seconds) in the save folder.

Set these variables to change the NACP and the icon:

| Variable | Use it to |
|---|---|
| `EMBER_SWITCH_TITLE`, `EMBER_SWITCH_AUTHOR`, `EMBER_SWITCH_VERSION` | Override the title, author, and version. The title defaults to the project's window title, the author to the project's authors, else `Ember`, and the version to the project's version, else `1.0.0` |
| `EMBER_SWITCH_ICON` | Use a 256x256 JPEG as the icon. The default is libnx's icon |

The build passes `--cfg gles` so wgpu picks its OpenGL backend, and it patches `wgpu-hal` from the engine for a statically linked EGL (see the root `Cargo.toml`).

### Patched std, libc, and ring

The Switch builds Rust `std` from the target spec `tools/switch/aarch64-switch.json` with `-Zbuild-std`. `tools/switch/setup.sh` prepares the sources under `$EMBER_TOOLCHAINS/switch` (default `~/.cache/ember/switch`):

- `rust-src.patch` patches `std`.
- `libc.patch` patches the `libc` crate, version 0.2.191. The script stops when `std` uses another version.
- `ring.patch` patches `ring` 0.17.14, copied from the Cargo registry when it is there.

The build writes a lockfile of its own with these patches, so the repository `Cargo.lock` stays untouched.

## Run

The repository has no Switch runner. Run `<Name>.nro` on a console that runs homebrew or in a Switch emulator.

| Part | Behavior |
|---|---|
| Resolution | 1920x1080 docked and 1280x720 handheld, set from the console mode |
| Assets | The RomFS inside the NRO. Without one, the game starts with no assets and logs a warning |
| Saves | `sdmc:/switch/<folder>/`, with the GPU pipeline cache in `pipeline-cache/`. `<folder>` is the project id, else the project name, with every character other than ASCII letters, digits, `.`, `_`, and `-` replaced by `_`. It is `ember` when that leaves nothing or only dots |
| Network | The shell starts the socket service at launch. When it fails, the game runs without network |
| Frame dumps | `--dump-frames`, or a `dump-frames` file in the save folder |

## Check the patched libc

`tools/switch/check-libc.sh` compiles every item listed in `tools/switch/libc-check.txt` with devkitA64's gcc and again with rustc. It fails when the patched `libc` crate and libnx's headers disagree. Run it after you change `libc.patch`.

`tools/switch/build-std-nro.sh` builds any Rust `std` binary into an NRO with the same patched `std` and shim. Use it for checks that need no engine:

```sh
tools/switch/build-std-nro.sh <cargo package dir> <bin name> --out out/std
```

A `romfs/` folder next to the package's `Cargo.toml` goes into the NRO.

## Limits

- The target declares threads and network, and one script backend, `nativeaot-static`.
- The supported engine features are in [the shared list](building.md#engine-features-on-consoles). The Switch supports the most.
- The shell keeps its own frame loop. It follows `ember_host::run`, but it needs graphics information before init, a resize when the console docks, focus events, frame dumps, and the fixed step.

## Related

- [Architecture](architecture.md) shows how `ember package` reaches `build-nro.sh`.
- [Development](development.md) lists the host checks.
