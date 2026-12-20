# PS Vita

This page is for maintainers who package a game as a Vita `.vpk` and for contributors who change the Vita shaders. The shell is `ember-vita` in `targets/vita`. It draws at 960x544, and the game's scripts link into the executable.

## Requirements

| Need | Use it to |
|---|---|
| VitaSDK in `VITASDK` (default `/usr/local/vitasdk`) | Provide `arm-vita-eabi-gcc`, `vita-elf-create`, `vita-make-fself`, `vita-mksfoex`, and `vita-pack-vpk` |
| `git` and network access (only with networking features) | Fetch a pinned revision of `ring` for the build |
| `git`, `cmake`, a C++ compiler, and network access (only for shaders) | Build the shader compiler |

The shared requirements are in [Build a game for a console](building.md#requirements).

## Build

```sh
# Writes out/vita/<Name>.vpk
ember package --project Game.emproj --target vita --out out/vita
```

`<Name>` is the name of the game's script project (the csproj), not of the `.emproj`.

Or run the script directly:

```sh
tools/vita/build-vpk.sh --script /abs/Game.a --project Game.emproj --out out/vita
```

| Option | Use it to |
|---|---|
| `--title-id <ID>` | Set the title id: four capital letters and five digits. The default is `EMBR00001`, or `EMBER_VITA_TITLE_ID` |
| `--dump-frames <list>` | Dump the listed frame numbers, for example `60,120` |
| `--debug` | Build the dev profile instead of release |

Set `EMBER_VITA_ICON` to a PNG to ship it as `sce_sys/icon0.png`.

When the project uses `net`, `net-http`, `sync`, `sync-transport`, `groups`, `instances`, `parties`, or `realm`, the script patches `ring` to a pinned revision from `github.com/briansmith/ring`. It writes a lockfile to `<out>/build/Cargo.lock` and leaves the repository `Cargo.lock` alone.

The VPK holds `eboot.bin`, `param.sfo`, the assets, `project.emproj`, and `THIRD_PARTY_NOTICES`. Assets are read from `app0:/` on the console and saves go to `ux0:data`.

## Compile the 3D shaders

The 3D renderer ships precompiled shaders in `targets/vita/shim`: `render3d_v.gxp` and `render3d_f0.gxp` to `render3d_f3.gxp`, one fragment shader per tone-map mode. Their sources are `render3d_v.cg` and `render3d_f.cg`. Rebuild them after you change a source:

```sh
tools/vita/shaders.sh
```

Check that the committed files match their sources:

```sh
tools/vita/shaders.sh --check
```

The script builds `open-shacc` at a pinned revision with the patches in `tools/vita/open-shacc`, then compiles each shader. The first run needs `git`, `cmake`, a C++ compiler, and network access. It caches the compiler under `$CARGO_TARGET_DIR/open-shacc` (or `target/open-shacc`). The two variables below change that:

| Variable | Use it to |
|---|---|
| `OPEN_SHACC` | Use a compiler binary you built, and skip the build |
| `OPEN_SHACC_CACHE` | Choose where the compiler build is cached |

A shader that needs more than 80 temporaries or 124 uniform registers fails the script.

## Run

The repository has no Vita runner. Install `<Name>.vpk` on a console that runs homebrew or in a Vita emulator.

## Limits

- Texture sides are capped at 2048 pixels (`max-texture-size` in `targets/vita/target.toml`).
- The target declares no threads and one script backend, `nativeaot-static`.
- The supported engine features are in [the shared list](building.md#engine-features-on-consoles).

## Related

- [Architecture](architecture.md) shows how `ember package` reaches `build-vpk.sh`.
- [Development](development.md) lists the host checks and when to run the shader check.
