# Architecture

This page is for contributors who need to know how a console target plugs into the engine and which crates are shared. It explains the design. For commands, see [Development](development.md).

## How the engine finds a target

A target is a folder under `targets/` with two things:

- `target.toml`, the descriptor. It names the target and states what it can do.
- `ember-target-<name>`, an executable launcher. The engine runs it to talk to the target.

The engine reads descriptors from these places, in order:

1. The built-in targets.
2. `<project>/.ember/targets`.
3. `ember/targets` in the user config folder.
4. Each folder in `EMBER_TARGET_PATH`, a list of paths split like `PATH`.
5. `targets/unofficial` in the engine checkout.

The first target with a name wins. Later ones with the same name are ignored with a warning. Setting `EMBER_TARGET_PATH` to `<sprinkler>/targets` makes all seven consoles appear as targets. Each descriptor sets `official = false` and `group = "console"`.

```mermaid
flowchart LR
    A[ember package --target psp] --> B[ember-target-psp launcher]
    B --> C[ember-target-console]
    C --> D[tools/psp/build-eboot.sh]
    D --> E[cargo build of the shell]
    D --> F[console SDK tools]
    E --> G[EBOOT.PBP]
    F --> G
```

The launcher is a short Bash file. It runs the `ember-target-<name>` binary of the `ember-target-console` crate with Cargo. That binary calls `serve` for one console, and the engine's `ember-target` crate speaks the protocol (`protocol = 1` in the descriptor).

## The descriptor

`target.toml` has four tables:

| Table | Holds |
|---|---|
| top level | `name`, `display-name`, `group`, `official`, `protocol` |
| `[engine]` | The shell crate, the Rust target triple, the pinned nightly, `build-std`, and extra features such as `linked` |
| `[scripts]` | The script backend and the runtime id the game's scripts are built for, such as `psp-mips` or `wiiu-ppc` |
| `[capabilities]` | What the engine may rely on: `render3d`, `physics`, `threads`, `net`, `max-texture-size`, `script-backends` |

The descriptors in `targets/` are the source of truth for each console's limits. `ember-target-console` includes them at build time, and a test checks them against the launchers.

## What the launcher does

`crates/ember-target-console` answers three requests from the engine:

1. **Doctor.** It lists what is missing for the console: environment variables, tools, SDK files, the pinned nightly with `rust-src`, and a .NET 10 SDK when scripts must be built. The requirements live in `Console::requirements`.
2. **Configure.** It tells the engine to build the game's scripts for the runtime id in the descriptor. When `EMBER_LINKED_SCRIPT` is set, it skips that step.
3. **Package.** It runs the console's build script with `--script`, `--project`, and `--out`, then checks that the expected output file exists. `Console::build_script` names the script, and `Console::output` names the file.

The build script does the real work. It reads the project through the `ember` CLI, resolves the engine features, drops or rejects those the shell lacks, builds the shell with `cargo +<nightly> build -Zbuild-std`, links the game's script archive, and packages the result with the console's tools.

The 3DS adds package options read from `EMBER_3DS_*` variables. See [Nintendo 3DS](3ds.md).

## The shells

Each shell is a Rust crate that builds for its console's target triple, with a `std` built from the sources patched in `tools/<console>/`.

| Shell | Console | Drawing | Notes |
|---|---|---|---|
| `ember-3ds` | 3DS | citro2d and citro3d | Cooked textures, replay input |
| `ember-psp` | PSP | sceGu | |
| `ember-vita` | Vita | GXM with precompiled shaders | |
| `ember-wii` | Wii, GameCube | GX | One crate, two target specs |
| `ember-wiiu` | Wii U | GX2 with precompiled shaders | Scripts through wasm2c |
| `ember-switch` | Switch | wgpu on Mesa OpenGL | Uses the engine's renderer |

Each shell keeps its C code in `shim/`, which wraps the SDK calls the Rust side needs. A shell supplies input, presenting, assets, storage, audio output, and drawing. The engine owns the main loop through `ember-host`, except on the Switch, where the shell keeps a loop of its own. See [Nintendo Switch](switch.md#limits).

## Shared crates

Behavior that more than one console needs belongs in a shared crate, not in a shell.

| Crate | Shared by | Holds |
|---|---|---|
| `ember-host` | All shells | Logging, assets, project loading, saves, physics, the audio mixer, pads, touch, and frame timing |
| `ember-quad2d` | 3DS, PSP, Vita, Wii, Wii U | The 2D draw list, HUD, and UI paint list as textured, blended, scissored quads, and GPU texture bookkeeping |
| `ember-mesh3d` | 3DS, PSP, Vita, Wii, Wii U | The 3D render list as a console GPU draws it: camera, culling and sorting, the lights a console has room for, and CPU skinning |
| `ember-3ds-texture` | 3DS | PICA200 texel formats and tile order, and the cooked texture files |
| `ember-wasm2c` | Wii U | The engine side of a script compiled to C by wasm2c |

The Switch does not use the quad and mesh crates because it draws with wgpu.

## Scripts

Consoles have no dynamic loading, so the game's C# scripts are compiled ahead of time into a static archive that links into the shell. The archive is `Name.a`, with `Name.linkargs` (the link arguments) and `Name.modules` (the modules the scripts use) beside it. The runtime id in the descriptor names the platform the archive is built for.

The Wii U uses a different path. Scripts compile to WebAssembly, then to C with wasm2c, and `ember-wasm2c` supplies the imports. The generator for those imports is in [Development](development.md#generated-script-imports).

## Related

- [Build a game for a console](building.md) is the user-facing view of the same flow.
- [AGENTS.md](../AGENTS.md) states where new behavior should live.
