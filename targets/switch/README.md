# Nintendo Switch

This page is for developers who build an Ember game as Switch homebrew. The target is unofficial and lives
here, outside the platforms in [PLATFORMS.md](../../engine/docs/PLATFORMS.md).

`ember-switch` is the shell for devkitA64 and libnx. It runs the full renderer and links the game's C#
script into one NRO. It has no JavaScript backend, because Lumen needs POSIX calls that newlib lacks.

## Requirements

| Need | Use it to |
|---|---|
| `DEVKITPRO` with devkitA64, libnx, `switch-mesa` and `switch-tools` | compile, link Mesa's EGL, write the NACP and the NRO |
| The nightly `tools/consoles.sh` names, with `rust-src` | build Rust std for the Switch |
| `EMBER_SWITCH_SDK` and `EMBER_SWITCH_ILC` (or `--switch-sdk` and `--switch-ilc`) | compile the C# scripts with Twine's NativeAOT-LLVM SDK for `switch-arm64` |
| `python3` | pack the RomFS |

The SDK's System.Native has no file IO, so `System.IO.File` and `Environment.WorkingSet` do not link.
Games read their files through `Assets` and save through `Storage`.

## Build

`ember package` compiles the scripts and builds the NRO in one step. It compiles the scripts with the
project's `build.configuration`, which defaults to Debug, and Debug scripts do not link on the Switch:
they pull in EventPipe and file calls that the SDK lacks. Give the project a Switch layer that builds
Release:

```json
"platforms": { "switch": { "build": { "configuration": "Release" } } }
```

```sh
# Writes out/switch/Game.nro
ember package --project Game.emproj --target switch --out out/switch
```

The same build by hand, for options such as frame dumps:

```sh
export DEVKITPRO=/opt/devkitpro EMBER_SWITCH_SDK=/abs/sdk/switch EMBER_SWITCH_ILC=/abs/ilc
# Bounce.a and Bounce.linkargs for the Switch
ember-scriptc build engine/examples/bounce -n Bounce --native-lib static -c Release --rid switch-arm64 -o /abs/out --modules auto
# Writes out/switch/Bounce.nro
tools/switch/build-nro.sh --script /abs/out/Bounce.a --project engine/examples/bounce
```

`tools/switch/build-nro.sh --help` lists the options.

## On the Switch

| Part | On the Switch |
|---|---|
| Rust target | `tools/switch/aarch64-switch.json` with `-Zbuild-std`. `tools/switch/setup.sh` patches std (its libc, and the core count from the process core mask) and ring for it |
| Renderer | wgpu's GL backend on Mesa's nouveau driver (OpenGL 4.3 core), EGL linked statically. The build passes `--cfg gles`, since wgpu picks its GL backend by OS. The swapchain is sRGB in its renderbuffer, because Mesa's EGL has no `EGL_KHR_gl_colorspace`. The GPU counts as integrated, so `graphicsQuality: "auto"` gives Medium |
| Resolution | 1920x1080 docked, 1280x720 handheld. The shell resizes when the console docks or undocks |
| Input | Players 1 to 8 connect and disconnect as gamepad devices 0 to 7, and handheld mode counts as player 1. The engine has four gamepad slots, so scripts see the first four pads that connect. Buttons map by position: B is South, A East, Y West, X North. ZL and ZR are the trigger axes, Minus and Plus are Select and Start, SL and SR are the paddles. The touch screen gives touches |
| Audio | `audout` at 48 kHz stereo |
| Saves | `sdmc:/switch/<project id>/`, with the GPU pipeline cache in `pipeline-cache/` |
| Network | `socketInitializeDefault` at start, when the build has `net-http` |
| Frame dumps | `--dump-frames 60,120`, or the same list in a `dump-frames` file in the save folder. The shell writes `frame-N.png` there and quits after the last one |
| Fixed step | `--fixed-dt 0.0166667`, or a `fixed-dt` file (seconds) in the save folder. Every frame steps by that time instead of the real frame time, so a slow emulator run matches a headless one |

## Checking std

`tools/switch/check-libc.sh` compiles every item in `tools/switch/libc-check.txt` with devkitA64's gcc and
with rustc, and fails when the patched libc and libnx's headers disagree. `tools/switch/build-std-nro.sh`
builds any Rust std binary into an NRO with the same std and shim, for checks that need no engine.

## Why the shell has its own loop

The shell uses `ember-host` for logging, assets, the project, saves, physics, the audio mixer, pads,
touch and frame timing. It keeps its own frame loop, modeled on `ember_host::run`, because that loop sizes
the window once at scale 1 and has no place for what the full renderer needs: graphics info before init,
the rendered size, a resize when the console docks, focus events with a clock reset on resume, frame
dumps and the fixed step.
