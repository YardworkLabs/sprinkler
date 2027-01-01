# Development

This page is for contributors who change Sprinkler. It covers the repository layout, the checks, the engine pin, the generator, and CI. For the flow of a change, read [CONTRIBUTING.md](../CONTRIBUTING.md).

## Requirements

- A checkout with the `engine/` submodule. It points at the private repository `YardworkLabs/backyard`, so only maintainers can fetch it.
- Rust 1.100.1 for the host checks, the version CI uses (`RUST_TOOLCHAIN` in `.github/workflows/ci.yml`, matching the engine). The workspace uses edition 2024.
- The nightly named in `tools/consoles.sh` with `rust-src`, only when you build for a console. See [Build a game for a console](building.md).

## Repository layout

| Path | Holds |
|---|---|
| `targets/<console>/` | The target descriptor `target.toml`, the launcher `ember-target-<console>`, and for most consoles the shell crate (`Cargo.toml`, `build.rs`, `src/`, C `shim/`). `targets/gamecube/` has only a descriptor and a launcher, because it reuses the Wii shell |
| `tools/<console>/` | The build scripts, the patches for `std` and `libc`, the target specs, and the shader scripts |
| `tools/consoles.sh` | The pinned nightly name, the `rust-src` check, the feature filter, and the helpers that read and package the project |
| `crates/ember-target-console` | The launcher program every target runs, and the console requirement checks |
| `crates/ember-host` | The runtime that device shells build on |
| `crates/ember-quad2d` | The 2D draw list as quads, for shells without wgpu |
| `crates/ember-mesh3d` | The 3D render list as a console GPU draws it, for shells without wgpu |
| `crates/ember-3ds-texture` | The 3DS texture format and the `ember-3ds-cook` tool |
| `crates/ember-wasm2c` | The engine side of a script compiled to C by wasm2c, for the Wii U |
| `crates/ember-wasm2c-gen` | The generator for the wasm2c imports |
| `tools/nds/` | The experimental DS host in C, its asset cooker, and its test ROM. See [Nintendo DS](nds.md) |
| `crates/ember-nds-net` | The DS network client. See [Nintendo DS networking](nds-network.md) |
| `engine/` | The pinned engine submodule. Never edit it here |
| `twine-gen.toml` | The configuration of the generator |
| `docs/` | These pages |

The workspace lists the console shells and `crates/*` as members. It excludes `engine/` and `crates/ember-nds-net`, which is its own workspace with its own `Cargo.lock`.

## Host checks

The host checks run on a normal computer and need no console SDK. Run them from the repository root:

```sh
cargo fmt --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo run --locked -p ember-wasm2c-gen -- --check
```

Use `cargo fmt --check` and never `cargo fmt --all`. The `--all` flag also formats the engine submodule.

The console shells declare features that a normal build leaves off. Test and lint each shell with its features too:

| Crate | Features |
|---|---|
| `ember-3ds` | `render3d,box3d,replay` |
| `ember-vita` | `render3d,box3d` |
| `ember-psp` | `render3d,box3d` |
| `ember-wii` | `render3d,box3d` |
| `ember-wiiu` | `render3d` |

`ember-wiiu` also has `box3d`, and `ember-switch` has features of its own. The host checks leave them off. The console builds turn them on, see [CI](#ci).

```sh
cargo test --locked -p ember-3ds --features render3d,box3d,replay
cargo clippy --locked -p ember-3ds --all-targets --features render3d,box3d,replay -- -D warnings
```

Repeat both commands for each row. The workspace commands skip the DS network client, so check it on its own:

```sh
cargo fmt --check --manifest-path crates/ember-nds-net/Cargo.toml
cargo test --manifest-path crates/ember-nds-net/Cargo.toml --locked --features host
cargo clippy --manifest-path crates/ember-nds-net/Cargo.toml --locked --all-targets --features host -- -D warnings
```

When a change touches shader sources, also run:

```sh
tools/vita/shaders.sh --check
tools/wiiu/shaders.sh --check
```

These two need extra tools. See [Vita](vita.md#compile-the-3d-shaders) and [Wii U](wiiu.md#compile-the-3d-shaders).

Console builds are not part of the host checks. They need the console SDK, so run the build for the console you changed and say so in the pull request.

## The engine pin

`engine/` is a git submodule of `YardworkLabs/backyard`. The workspace takes its engine crates from `engine/crates/*` and the `wgpu-hal` patch from `engine/third_party/wgpu-hal`. The commit that the submodule points at is the pin.

To bump the pin:

1. Check out the new engine commit inside the submodule, update its nested submodules, then stage it from the repository root. The commit must exist on `YardworkLabs/backyard`, because CI checks the engine out shallowly:

   ```sh
   git -C engine fetch origin
   git -C engine checkout <commit>
   git -C engine submodule update --init --recursive
   git add engine
   ```

2. Build once without `--locked` so both lock files follow the engine's dependencies, and commit them with the pin:

   ```sh
   cargo build --workspace --all-targets
   cargo check --manifest-path crates/ember-nds-net/Cargo.toml --features host
   ```

3. Check the wasm2c imports. When the check fails, regenerate them and commit the result:

   ```sh
   cargo run --locked -p ember-wasm2c-gen -- --check
   cargo run -p ember-wasm2c-gen
   ```

4. Run every host check above. Fix the shells and shared crates for any engine API change.
5. Open the pull request with the bump plus the fixes it needs, nothing else, titled like `chore(engine): bump the engine pin`.

If the engine gains a private submodule that its build needs, add it to the submodule steps in `.github/actions/engine/action.yml`.

Keep a bump out of feature pull requests, so a failing check points at one cause. A change the engine needs goes to the engine repository first, then comes here as a bump.

## Generated script imports

`crates/ember-wasm2c/src/imports.g.rs` is generated. `ember-wasm2c-gen` reads the engine's interface description (`engine/crates/ember-abi/api/*.idl`) and the settings in `engine/twine-gen.toml` and `twine-gen.toml`, then writes the Rust imports that a wasm2c script calls.

```sh
# Write the file
cargo run --locked -p ember-wasm2c-gen

# Fail when the committed file is stale
cargo run --locked -p ember-wasm2c-gen -- --check
```

Never edit the generated file by hand. Change the interface description in the engine repository and bump the pin, or change `twine-gen.toml`, then run the generator.

## Environment variables

| Variable | Use it to |
|---|---|
| `EMBER_TARGET_PATH` | Point the engine at `<sprinkler>/targets` |
| `EMBER_ROOT` | Make the scripts run `cargo`, `env.sh`, `player-assets.py`, and `player-project.sh` from another engine checkout than `engine/`. The shells always compile against `engine/` |
| `EMBER_TOOLCHAINS` | Choose where patched `std` sources and tool caches live. The default is `~/.cache/ember` |

The other variables are per console and are on the console pages.

## CI

The workflow `CI` is `.github/workflows/ci.yml`. It runs on pull requests to `main`, on pushes to `main`, and by hand.

| Job | Runs |
|---|---|
| `PR title` | Checks the pull request title is a Conventional Commit |
| `Cargo fmt` | `cargo fmt --check` for the workspace and the DS network client, or `rustfmt --check` over the same files for a pull request from a fork |
| `Shaders` | `tools/vita/shaders.sh --check` and `tools/wiiu/shaders.sh --check` |
| `Cargo check` | `cargo check --workspace --all-targets` |
| `Cargo test` | `cargo test --workspace`, each shell's tests with its features, the DS network client's tests, and the wasm2c import check |
| `Cargo clippy` | `cargo clippy --workspace --all-targets -D warnings`, each shell with its features, and the DS network client |
| `Console (3DS)`, `Console (PSP)`, `Console (Vita)`, `Console (Switch)`, `Console (Wii)`, `Console (GameCube)`, `Console (Wii U)` | A shell build in the console's SDK image |
| `Console (DS)` | The DS host and its test ROM in the devkitARM image |

Host jobs use Rust 1.100.1. Console jobs use the nightly from `tools/consoles.sh`.

Every console job except `Console (DS)` builds the shell twice in release, once with no features and once with the features below. The 3DS, PSP, Vita, and Switch build the library against a stand-in script archive. The Wii, GameCube, and Wii U link the full ELF and convert it.

| Console | Features of the second build |
|---|---|
| 3DS | `render3d,box3d,replay,net,sync,groups,parties,realm,indexed-textures,animation-lz4` |
| PSP | `render3d,box3d` |
| Vita | `render3d,box3d` |
| Switch | `linked,box3d,net` |
| Wii, GameCube | `render3d,box3d` |
| Wii U | `render3d,box3d` |

`Console (DS)` builds the test ROM once for each `NDS_SCENE` mode at both frame rates, with `NDS_NET=0`. It does not run the ROM. Open it in an emulator as [Nintendo DS](nds.md) describes.

Run one console job locally with the console's SDK installed:

```sh
tools/ci/console.sh 3ds|psp|vita|switch|wii|gamecube|wiiu|nds
```

It needs what the console's build script needs (`DEVKITPRO`, `VITASDK`, or `PSPDEV` and `PSP_O32`) and the nightly with `rust-src`.

### Pull requests from forks

Jobs that need the engine fetch it with deploy keys. A pull request from a fork gets no keys, so `PR title`, `Cargo fmt`, and `Shaders` run, `Cargo check`, `Cargo test`, and `Cargo clippy` are skipped, and the console checks stay pending. Before merge, a maintainer runs CI for that commit from a branch in this repository.

### Updates

Dependabot updates the workflow's actions weekly. Bump these by hand:

- The image tags in the console matrix.
- The runtimelab commit that supplies the PSP scripts.
- The CafeGLSL version and its sha256 in the `Shaders` job.

## Tests

- Tests are fast and run on the host. They do not need a console, an emulator, or a game.
- Fixtures are synthetic and built in memory or in a temporary folder.
- Never commit console SDK files, keys, firmware, or copyrighted assets.
- The test in `crates/ember-target-console/tests/descriptors.rs` checks that each folder in `targets/` holds a valid descriptor and an executable launcher that the engine discovers through `EMBER_TARGET_PATH`. Add a console and it checks the new one too.

## Related

- [Architecture](architecture.md) explains how a target plugs into the engine.
- [AGENTS.md](../AGENTS.md) holds the code rules.
