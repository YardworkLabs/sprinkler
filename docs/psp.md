# PSP

This page is for maintainers who package a game as a PSP `EBOOT.PBP`. The shell is `ember-psp` in `targets/psp`. It draws through sceGu at 480x272, and the game's scripts link into the executable.

## Requirements

| Need | Use it to |
|---|---|
| `PSPDEV`, the pspdev installation | Provide `psp-ar`, `psp-fixup-imports`, `psp-prxgen`, `mksfoex`, and `pack-pbp` |
| `PSP_O32`, an o32 sysroot | Provide `psp-o32-clang` and `psp-o32-link`, the compiler and linker for the o32 ABI. pspdev does not ship it |

The o32 sysroot comes from the PSP scripts of [GerardSmit/runtimelab](https://github.com/GerardSmit/runtimelab) (branch `feature/NativeAOT-LLVM`, folder `eng/embedded/psp/`). Build it with `eng/embedded/psp/build-o32-sysroot.sh <sysroot>`, then set `PSP_O32` to that folder. CI runs `eng/embedded/psp/ci-setup.sh` at the commit pinned in `.github/workflows/ci.yml`.

The script adds `$PSP_O32/bin` and `$PSPDEV/bin` to `PATH` itself. The shared requirements are in [Build a game for a console](building.md#requirements). The PSP has no prebuilt Rust `std`, so the build prepares one on first use: `tools/psp/build-std.sh` patches the `libc` crate (`tools/psp/libc.patch`), builds a small unwind stub, and writes the target spec `mipsel-psp-o32.json` under `$EMBER_TOOLCHAINS/psp-rust` (default `~/.cache/ember/psp-rust`). It repeats the step when the nightly, the sysroot, or those files change. The patch targets `libc` 0.2.191 and the script stops when `std` uses another version.

## Build

```sh
# Writes out/psp/<Name>/EBOOT.PBP
ember package --project Game.emproj --target psp --out out/psp
```

`<Name>` is the name of the game's script project (the csproj), not of the `.emproj`.

Or run the script directly:

```sh
tools/psp/build-eboot.sh --script /abs/Game.a --project Game.emproj --out out/psp
```

The output folder `<out>/<Name>/` holds `EBOOT.PBP`, the game's assets at their relative paths, `project.emproj`, and `THIRD_PARTY_NOTICES`.

| Option | Use it to |
|---|---|
| `--heap-kb <N>` | Set the heap size in KiB (`EMBER_PSP_HEAP_KB`) |
| `--runtime-kb <N>` | Set the script runtime block in KiB (`EMBER_PSP_RUNTIME_KB`) |
| `--stack-kb <N>` | Set the main stack in KiB (`EMBER_PSP_STACK_KB`) |

The three sizes must be whole numbers of KiB.

## Run

The repository has no PSP runner. Run `<Name>/EBOOT.PBP` on a console that runs homebrew or in a PSP emulator. Saves go under `ms0:/PSP/SAVEDATA`.

## Limits

- Texture sides are capped at 512 pixels (`max-texture-size` in `targets/psp/target.toml`).
- The target has no network and no threads. It declares one script backend, `nativeaot-static`.
- Only `world`, `partition`, `components`, `nav`, `box2d`, and `box3d` are supported engine features.

## Related

- [Build a game for a console](building.md) lists the variables every script reads.
- [Architecture](architecture.md) shows how `ember package` reaches `build-eboot.sh`.
