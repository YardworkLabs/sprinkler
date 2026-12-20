# sprinkler

[![Tests](https://github.com/YardworkLabs/sprinkler/actions/workflows/ci.yml/badge.svg)](https://github.com/YardworkLabs/sprinkler/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

Community console targets for the Backyard game engine: the shells, launchers, build scripts, and tests that package a game for 3DS, PSP, Vita, Wii, GameCube, Wii U, and Switch.

[Quick start](#quick-start) · [Consoles](#supported-consoles) · [Documentation](docs/README.md) · [Contributing](#contributing)

The crates are `ember-*` and the CLI is `ember`. Sprinkler is maintained by DevYukine and Gerard Smit.

## Supported consoles

All targets are unofficial. The engine finds them through `EMBER_TARGET_PATH`.

| Console | Output | What the shell does |
|---|---|---|
| [Nintendo 3DS](docs/3ds.md) | `.3dsx`, optional `.cia` | citro2d and citro3d drawing, network, texture cooking, Azahar test runner |
| [PSP](docs/psp.md) | `EBOOT.PBP` | 2D drawing and the 3D renderer, no network |
| [PS Vita](docs/vita.md) | `.vpk` | 2D drawing and the 3D renderer, network, precompiled shaders |
| [Wii and GameCube](docs/wii-and-gamecube.md) | `boot.dol` | One shell for both, GX drawing and the 3D renderer, no network |
| [Wii U](docs/wiiu.md) | `.wuhb` | GX2 drawing and the 3D renderer, scripts compiled through wasm2c |
| [Nintendo Switch](docs/switch.md) | `.nro` | Full renderer on Mesa's OpenGL, threads, network |

## Requirements

Sprinkler builds against the Backyard engine, which is pinned as the git submodule `engine/`. The engine repository `YardworkLabs/backyard` is private, so only maintainers can build Sprinkler. Pull requests from forks get the PR title, format, and shader checks, and a maintainer runs the rest.

Maintainers also need:

- Rust, plus the pinned nightly toolchain with `rust-src` for console builds.
- The SDK of each console they build for. The console pages list them.
- A .NET 10 SDK to compile game scripts, unless a prebuilt script archive is supplied.

## Quick start

```sh
# Clone with the engine submodule (needs access to YardworkLabs/backyard)
git clone --recurse-submodules https://github.com/YardworkLabs/sprinkler.git
cd sprinkler

# Build the ember CLI from the engine and put it on PATH
cargo build --locked --manifest-path engine/Cargo.toml -p ember
export PATH="$PWD/engine/target/debug:$PATH"

# Let the build scripts reuse that binary
export EMBER="$PWD/engine/target/debug/ember"

# Let the engine find the targets
export EMBER_TARGET_PATH="$PWD/targets"

# Package a game for a console
ember package --project Game.emproj --target 3ds --out out/3ds
```

Replace `3ds` with `psp`, `vita`, `wii`, `gamecube`, `wiiu`, or `switch`. [Build a game for a console](docs/building.md) covers the shared steps and the build scripts.

## Documentation

| Guide | Contents |
|---|---|
| [Docs index](docs/README.md) | Every page, grouped by task |
| [Build a game](docs/building.md) | Shared build steps, environment variables, supported engine features |
| [Architecture](docs/architecture.md) | How a target plugs into the engine, the shared crates |
| [Development](docs/development.md) | Repository layout, checks, the engine pin, CI |
| Console pages | [3DS](docs/3ds.md), [PSP](docs/psp.md), [Vita](docs/vita.md), [Wii and GameCube](docs/wii-and-gamecube.md), [Wii U](docs/wiiu.md), [Switch](docs/switch.md) |

## Development

Run the host checks from the repository root:

```sh
cargo check --workspace --all-targets --locked && cargo test --workspace --locked
```

These run on a normal computer and need no console SDK. [Development](docs/development.md) lists every check.

## Built with

- **Rust** for the shells, the launcher program, and the shared crates.
- **C** shims for each console SDK.
- **Bash** build scripts that call each console's toolchain.

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) for the flow and [AGENTS.md](AGENTS.md) for the code rules. Use [Conventional Commits](https://www.conventionalcommits.org/) for commit subjects and pull request titles.

## License

[MIT](LICENSE).

## Acknowledgments

- [devkitPro](https://devkitpro.org/) for devkitARM, devkitPPC, devkitA64, and the 3DS, Wii, GameCube, Wii U, and Switch libraries: libctru, citro2d, citro3d, libogc, wut, libnx.
- [pspdev](https://pspdev.github.io/) for the PSP toolchain.
- [VitaSDK](https://vitasdk.org/) for the Vita toolchain.
- [open-shacc](https://github.com/git-effl/open-shacc) for compiling the Vita shaders.
- CafeGLSL for compiling the Wii U 3D shaders.
- [SDL](https://libsdl.org/) and its Wii U render driver, the source of the Wii U 2D shaders (see `targets/wiiu/shim/shaders/LICENSE.txt`).
