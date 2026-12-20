# Wii U

This page is for maintainers who package a game as a Wii U `.wuhb` bundle and for contributors who change the Wii U shaders or the script glue. The shell is `ember-wiiu` in `targets/wiiu`. Unlike the other consoles, it runs game scripts that are compiled to C by wasm2c.

## Requirements

| Need | Use it to |
|---|---|
| `DEVKITPRO` with devkitPPC and wut | Compile the shell, and provide `elf2rpl` and `wuhbtool` |
| `powerpc-eabi-gcc`, `powerpc-eabi-ar`, and `powerpc-eabi-objcopy` | Build the ELF and strip a note section for the RPX |
| `$DEVKITPRO/wut/include` | Build against wut's headers |
| CafeGLSL's `glslcompiler`, 1.0.0-rc1 or later (only for shaders) | Compile the 3D shaders |

The shared requirements are in [Build a game for a console](building.md#requirements). The Wii U builds `std` from an overlay of patched sources. `tools/wiiu/setup.sh` writes it to `$EMBER_TOOLCHAINS/wiiu-rust` (default `~/.cache/ember/wiiu-rust`) from `tools/wiiu/std.patch` and `tools/wiiu/libc.patch`, and the build script runs it when the overlay is missing. The patch targets `libc` 0.2.191.

## Build

```sh
# Writes out/wiiu/<Name>.wuhb
ember package --project Game.emproj --target wiiu --out out/wiiu
```

`<Name>` is the name of the game's script project (the csproj), not of the `.emproj`.

Or run the script directly. The script archive must be a wasm2c archive built for the runtime id `wiiu-ppc`:

```sh
tools/wiiu/build-wuhb.sh --script /abs/Game.a --project Game.emproj --out out/wiiu
```

| Option | Use it to |
|---|---|
| `--dump-frames <list>` | Write the listed frames, for example `60,120`, as TGA files to `sd:/ember-frames/` |

Set `EMBER_WIIU_MAX_FRAMES=<n>` for the build to end the game after n frames. Set `EMBER_WIIU_ICON` to a 128x128 PNG to use it as the menu icon.

The build turns the ELF into an RPX with `tools/wiiu/rpx.sh`, then bundles it with the game's files at `/vol/content`, `project.emproj`, and `THIRD_PARTY_NOTICES`. Saves go to `fs:/vol/external01/wiiu/saves`.

## Compile the 3D shaders

The 3D renderer ships a precompiled shader pack, `targets/wiiu/shim/render3d.gsh`, built from `render3d.vert` and `render3d.frag` in the same folder. Rebuild it after you change either source:

```sh
tools/wiiu/shaders.sh
```

Check that the committed file matches its sources:

```sh
tools/wiiu/shaders.sh --check
```

Set `CAFEGLSL` to the compiler binary, or put `glslcompiler` on `PATH`.

The 2D shaders in `targets/wiiu/shim/shaders` are not built here. They come from SDL's Wii U render driver, and `LICENSE.txt` in that folder names the source.

## Generated script imports

Wii U scripts reach the engine through `ember-wasm2c`, whose imports are generated from the engine's interface description. After an engine pin bump, regenerate them. See [the generator](development.md#generated-script-imports).

## Run

The repository has no Wii U runner. Run the `.wuhb` on a console that runs homebrew or in a Wii U emulator.

## Limits

- Texture sides are capped at 2048 pixels (`max-texture-size` in `targets/wiiu/target.toml`).
- The target has no network and no threads. Its only script backend is `wasm2c`.
- Only `world`, `partition`, `components`, `nav`, `box2d`, and `box3d` are supported engine features.

## Related

- [Architecture](architecture.md) shows the shared crates, including `ember-wasm2c`.
- [Wii and GameCube](wii-and-gamecube.md) covers the other PowerPC consoles.
