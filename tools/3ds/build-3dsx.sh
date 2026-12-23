#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
engine="${EMBER_ROOT:-$root/engine}"

usage() {
  cat <<'USAGE'
tools/3ds/build-3dsx.sh --script /abs/Name.a --project path/Game.ember|Game.emproj|dir
                        [--assets dir | --no-assets] [--features list] [--render3d | --no-render3d]
                        [--cook "options" | --no-cook] [--debug] [--out dir]
                        [--cia] [--memory 64MB] [--heap MiB] [--linear MiB] [--replay]

--script     the game's linked script archive for armv6k, with Name.linkargs next to it; names <Name>.3dsx
--project    gives the engine's features (ember project features --build) and the SMDH title
--assets     files packed into the RomFS at the same relative paths (default: settings.assets or assets/)
--features   replaces the project's resolved features
--render3d   force the 3D renderer in (default: when Name.modules lists render3d); --no-render3d leaves it out
--cook       cook the RomFS staging copy with ember-3ds-cook and these options, e.g.
             "--indexed --indexed-limit 32 --page sprites/*.png": textures become a header plus a
             .pica file of GPU texels, .bin and .dat files become seekable 32 KiB LZ4 blocks
             (--no-lz4 keeps them as they are), --animation PATH groups the frames its PATH.frames
             lists; cargo run --locked -p ember-3ds-texture --features cook -- --help lists them all
--no-cook    pack assets as supplied (default unless EMBER_3DS_COOK is set)
--debug      dev profile instead of release
--out        output directory (default out/3ds)
--cia        also build an installable <Name>.cia with makerom and bannertool; the project id gives its unique ID
--memory     the app memory mode, default 64MB: 64MB 72MB 80MB 96MB run on an Old 3DS, 124MB 178MB need a New 3DS
             (and turn on its 804 MHz CPU and L2 cache, and compile the crates that draw for speed); a game started
             with less app memory stops with a message
--heap       libctru heap in MiB (default 16); the GC gets what the heaps leave of the memory mode
--linear     linear heap in MiB for GPU textures and audio (default 8)
--replay     replay and delete the button presses in sdmc:/3ds/ember-input.txt at start (tools/3ds/run-azahar.sh --keys);
             for test builds only

Needs DEVKITPRO with devkitARM, libctru, citro2d and citro3d, and the tools/consoles.sh nightly with rust-src.
CARGO_PROFILE_RELEASE_OPT_LEVEL sets the release build's opt-level (default s).
EMBER_3DS_COOK gives --cook options when neither flag is passed, so ember package --target 3ds cooks too. EMBER_3DS_TEXTURE_BUDGET_KIB, set for the build, caps resident image textures. EMBER_3DS_16BIT_IMAGES=1, set for the build, uploads images that are not cooked in 16 bits. EMBER sets the ember binary; EMBER_3DS_TITLE, EMBER_3DS_AUTHOR and EMBER_3DS_ICON (48x48 PNG) override the SMDH.
--cia needs makerom and bannertool in EMBER_3DS_TOOLS, $DEVKITPRO/tools/bin or PATH. ember package --target 3ds passes
--cia, --replay, --memory, --heap and --linear from EMBER_3DS_CIA=1, EMBER_3DS_REPLAY=1, EMBER_3DS_MEMORY, EMBER_3DS_HEAP_MIB
and EMBER_3DS_LINEAR_MIB.
USAGE
  exit "${1:-0}"
}

draw_crates=(ember-3ds ember-3ds-texture ember-quad2d ember-mesh3d ember-core ember-gfx ember-scene glam)
script=""
project=""
assets_arg=default
features_arg=default
render3d=auto
cook="${EMBER_3DS_COOK:-none}"
release=1
cia=0
replay=0
memory=64MB
heap=16
linear=8
out="$root/out/3ds"
while [ $# -gt 0 ]; do
  case "$1" in
    --script) script="$(realpath "${2:?--script needs a path}")"; shift 2 ;;
    --project) project="$(realpath "${2:?--project needs a path}")"; shift 2 ;;
    --assets) assets_arg="$(realpath "${2:?--assets needs a directory}")"; shift 2 ;;
    --no-assets) assets_arg=""; shift ;;
    --features) features_arg="${2?--features needs a list}"; shift 2 ;;
    --render3d) render3d=1; shift ;;
    --no-render3d) render3d=0; shift ;;
    --cook) cook="${2?--cook needs options}"; shift 2 ;;
    --no-cook) cook=none; shift ;;
    --debug) release=0; shift ;;
    --cia) cia=1; shift ;;
    --replay) replay=1; shift ;;
    --memory) memory="${2:?--memory needs a mode}"; shift 2 ;;
    --heap) heap="${2:?--heap needs MiB}"; shift 2 ;;
    --linear) linear="${2:?--linear needs MiB}"; shift 2 ;;
    --out) mkdir -p "${2:?--out needs a directory}"; out="$(realpath "$2")"; shift 2 ;;
    -h|--help) usage 0 ;;
    *) echo "build-3dsx.sh: unknown argument '$1'" >&2; usage 2 ;;
  esac
done

# shellcheck source=../../engine/tools/env.sh
. "$engine/tools/env.sh"
# shellcheck source=../consoles.sh
. "$root/tools/consoles.sh"

die() { echo "build-3dsx.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

case "$memory" in
  64MB | 72MB | 80MB | 96MB) system_mode="$memory"; system_mode_ext=Legacy; cpu=268MHz; l2=false ;;
  124MB | 178MB) system_mode=64MB; system_mode_ext="$memory"; cpu=804MHz; l2=true ;;
  *) die "--memory: '$memory' is not 64MB, 72MB, 80MB, 96MB, 124MB or 178MB" ;;
esac
for heap_arg in "--heap:$heap" "--linear:$linear"; do
  [[ "${heap_arg#*:}" =~ ^[1-9][0-9]{0,2}$ ]] && [ "${heap_arg#*:}" -lt 178 ] ||
    die "${heap_arg%%:*}: '${heap_arg#*:}' is not a whole number of MiB from 1 to 177"
done
[ $((heap + linear)) -lt "${memory%MB}" ] ||
  die "--heap $heap and --linear $linear take $((heap + linear)) MiB, which leaves nothing of the $memory memory mode for the code and the GC"

[ -n "$script" ] || die "--script is required (the game's linked script archive, Name.a)"
[ -n "$project" ] || die "--project is required (an .ember or .emproj, or its directory)"
[ -f "$script" ] || die "no script archive $script"
name="$(basename "$script" .a)"
[ -f "$(dirname "$script")/$name.linkargs" ] || die "no $name.linkargs next to $script"
[[ "$name" =~ ^[A-Za-z0-9_.-]+$ ]] || die "the script name '$name' must be letters, digits, _ . or -"

[ -n "${DEVKITPRO:-}" ] || die "DEVKITPRO is not set (the devkitPro folder with devkitARM and libctru)"
export DEVKITARM="${DEVKITARM:-$DEVKITPRO/devkitARM}"
[ -x "$DEVKITARM/bin/arm-none-eabi-gcc" ] || die "no devkitARM in $DEVKITARM"
for lib in libctru libcitro2d libcitro3d; do
  [ -f "$DEVKITPRO/libctru/lib/$lib.a" ] || die "no $lib in $DEVKITPRO/libctru/lib (dkp-pacman -S 3ds-dev)"
done
export PATH="$DEVKITARM/bin:$DEVKITPRO/tools/bin:$PATH"
command -v smdhtool >/dev/null && command -v 3dsxtool >/dev/null || die "no smdhtool or 3dsxtool in $DEVKITPRO/tools/bin"
if [ "$cia" = 1 ]; then
  [ -z "${EMBER_3DS_TOOLS:-}" ] || export PATH="$EMBER_3DS_TOOLS:$PATH"
  for tool in makerom bannertool; do
    command -v "$tool" >/dev/null || die "--cia: no $tool in ${EMBER_3DS_TOOLS:+$EMBER_3DS_TOOLS, }$DEVKITPRO/tools/bin or PATH"
  done
fi
console_require_nightly

project_show() {
  if [ -n "${EMBER:-}" ]; then "$EMBER" project show "$1"
  else (cd "$engine" && cargo run -q --locked -p ember -- project show "$1")
  fi
}
project_json="$(project_show "$project")" || die "could not read the project $project"
project_vars="$(python3 -c '
import json, shlex, sys
p = json.loads(sys.argv[1])
assets = p["settings"]["assets"]
assets = [] if assets is None else [assets] if isinstance(assets, str) else assets
values = {"project_file": p["path"], "project_root": p["root"], "project_label": p["settings"]["window"]["title"],
          "project_id": p.get("project", {}).get("id") or p["settings"]["window"]["title"]}
for k, v in values.items():
    print(f"{k}={shlex.quote(v)}")
print("project_assets=(" + " ".join(shlex.quote(a) for a in assets) + ")")
' "$project_json")" || exit 1
eval "$project_vars"

case "$assets_arg" in
  default)
    if [ "${#project_assets[@]}" -gt 0 ]; then
      asset_roots=("${project_assets[@]}")
    elif [ -d "$project_root/assets" ]; then
      asset_roots=("$project_root/assets")
    else
      asset_roots=()
    fi ;;
  "") asset_roots=() ;;
  *)
    [ -d "$assets_arg" ] || die "--assets: no directory $assets_arg"
    asset_roots=("$assets_arg") ;;
esac

work="$out/build"
mkdir -p "$work"

project_features() {
  if [ -n "${EMBER:-}" ]; then "$EMBER" project features "$project_file" "$@"
  else (cd "$engine" && cargo run -q --locked -p ember-project --bin ember-features -- "$@" "$project_file")
  fi
}
modules="$(dirname "$script")/$name.modules"
if [ "$features_arg" = default ] && [ -f "$modules" ]; then
  step "engine features: ember project features --manifest $modules"
  features="$(project_features --manifest "$modules" --cargo)" || die "could not resolve the engine's features of $project_file"
elif [ "$features_arg" = default ]; then
  step "engine features: ember project features --build"
  features="$(project_features --build --cargo)" || die "could not resolve the engine's features of $project_file"
else
  features="$features_arg"
fi
features="$(console_features 3DS "$features")"
unsupported="$(printf '%s\n' "${features//,/$'\n'}" | grep -vxE '(world|partition|components|nav|box2d|box3d|net|net-http|sync|sync-transport)?' | paste -sd, - || true)"
[ -z "$unsupported" ] || die "the 3DS build has no $unsupported (it has world, partition, components, nav, box2d, box3d, net and sync)"
if [ "$cook" != none ] && [[ " $cook " != *" --no-lz4 "* ]]; then
  features="${features:+$features,}seek-lz4"
  if [[ " $cook " == *" --indexed "* ]]; then
    features="${features:+$features,}indexed-textures"
  fi
fi
case " $cook " in
  *" --animation "*) features="${features:+$features,}animation-lz4" ;;
esac
rm -f "$work/THIRD_PARTY_NOTICES"
project_features --notices --built-features "$features" --into "$work" || die "could not write the third-party notices of $project_file"
if [ "$render3d" = auto ]; then
  render3d=0
  if grep -qs $'^render3d\t' "$modules"; then
    render3d=1
    step "3D renderer: the scripts use the 3D scene ($name.modules)"
  fi
fi
[ "$render3d" = 0 ] || features="${features:+$features,}render3d"
[ "$replay" = 0 ] || features="${features:+$features,}replay"

spec="$work/armv6k-nintendo-3ds.json"
rustc "+$console_nightly" -Z unstable-options --print target-spec-json --target armv6k-nintendo-3ds |
  python3 -c 'import json, sys; s = json.load(sys.stdin); s["max-atomic-width"] = 64; json.dump(s, sys.stdout, indent=2)' >"$spec"

export CC_armv6k_nintendo_3ds="$DEVKITARM/bin/arm-none-eabi-gcc"
export AR_armv6k_nintendo_3ds="$DEVKITARM/bin/arm-none-eabi-ar"
export CFLAGS_armv6k_nintendo_3ds="-march=armv6k -mtune=mpcore -mfloat-abi=hard -mtp=soft -mword-relocations -D__3DS__ -Wno-incompatible-pointer-types"

cargo_args=(build --locked -p ember-3ds --no-default-features --target "$spec" -Zjson-target-spec -Zbuild-std=std,panic_abort)
[ -z "$features" ] || cargo_args+=(--features "$features")
if [ "$release" = 1 ]; then
  cargo_profile=release
  cargo_args+=(--release)
  export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
  export CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-s}" CARGO_PROFILE_RELEASE_PANIC=abort
  if [ "$system_mode_ext" != Legacy ]; then
    for crate in "${draw_crates[@]}"; do cargo_args+=(--config "profile.release.package.$crate.opt-level=2"); done
  fi
else
  cargo_profile=debug
fi
step "engine: cargo +$console_nightly build -p ember-3ds --no-default-features ${features:+--features $features} ($cargo_profile)"
(cd "$root" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" EMBER_LINKED_SCRIPT="$script" \
  EMBER_3DS_MEMORY="$memory" EMBER_3DS_HEAP_MIB="$heap" EMBER_3DS_LINEAR_MIB="$linear" cargo "+$console_nightly" "${cargo_args[@]}")
elf="${CARGO_TARGET_DIR:-$root/target}/armv6k-nintendo-3ds/$cargo_profile/ember-3ds.elf"
[ -f "$elf" ] || die "cargo did not produce $elf"
cp "$elf" "$work/$name.elf"
relocs="$(sed -n 's|^\(/.*\)/libRuntime\.Llvm\.a$|\1/strip-unaligned-relocs.py|p' "$(dirname "$script")/$name.linkargs")"
if [ -n "$relocs" ]; then
  [ -f "$relocs" ] || die "no $relocs, the NativeAOT-LLVM SDK of $name.linkargs"
  step "relocations: $(python3 "$relocs" "$work/$name.elf")"
fi

romfs="$work/romfs"
rm -rf "$romfs"
mkdir -p "$romfs"
if [ "${#asset_roots[@]}" -gt 0 ]; then
  python3 "$engine/tools/player-assets.py" --out "$romfs" "${asset_roots[@]}"
  step "assets: $(find "$romfs" -type f | wc -l | tr -d ' ') file(s) from ${asset_roots[*]}"
  if [ "$cook" != none ]; then
    read -ra cook_args <<<"$cook"
    cooked="$(cd "$root" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" env -u CARGO_PROFILE_RELEASE_LTO -u CARGO_PROFILE_RELEASE_CODEGEN_UNITS -u CARGO_PROFILE_RELEASE_OPT_LEVEL \
      -u CARGO_PROFILE_RELEASE_PANIC cargo run -q --locked --release -p ember-3ds-texture --features cook -- ${cook_args[@]+"${cook_args[@]}"} "$romfs")" ||
      die "ember-3ds-cook failed on $romfs"
    step "textures: $cooked"
  fi
fi
cp "$project_file" "$romfs/project.emproj"
[ ! -f "$work/THIRD_PARTY_NOTICES" ] || cp "$work/THIRD_PARTY_NOTICES" "$romfs/THIRD_PARTY_NOTICES"
step "project settings from $project_file"

title="${EMBER_3DS_TITLE:-$project_label}"
author="${EMBER_3DS_AUTHOR:-Ember}"
icon="${EMBER_3DS_ICON:-$DEVKITPRO/libctru/default_icon.png}"
[ -f "$icon" ] || die "no icon $icon"
step "smdh + 3dsx: $title"
smdhtool --create "$title" "$title" "$author" "$icon" "$work/$name.smdh"
threedsx="$out/$name.3dsx"
3dsxtool "$work/$name.elf" "$threedsx" --smdh="$work/$name.smdh" --romfs="$romfs" >/dev/null
echo "==> $threedsx ($(du -h "$threedsx" | cut -f1))"
[ "$cia" = 1 ] || exit 0

yaml_quote() { local s="${1//\\/\\\\}"; printf '"%s"' "${s//\"/\\\"}"; }
cia_work="$work/cia"
rm -rf "$cia_work"
mkdir -p "$cia_work"
cia_vars="$(python3 - "$project_id" "$title" "$cia_work" <<'PY'
import hashlib, shlex, struct, sys, wave, zlib
project_id, title, work = sys.argv[1:]
digest = hashlib.sha256(project_id.encode()).digest()
alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"
product = "".join(alphabet[b % len(alphabet)] for b in digest[4:8])
short_title = "".join(c for c in title if " " <= c <= "~").strip()[:8].rstrip() or product
print(f"cia_unique_id=0x{0x20000 + int.from_bytes(digest[:4], 'big') % 0xC0000:05X}")
print(f"cia_product={product}")
print(f"cia_title={shlex.quote(short_title)}")
w, h, px = 256, 128, bytes([0x1B, 0x1F, 0x2A])
raw = b"".join(b"\0" + px * w for _ in range(h))
def chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
open(f"{work}/banner.png", "wb").write(png)
with wave.open(f"{work}/jingle.wav", "wb") as f:
    f.setnchannels(2); f.setsampwidth(2); f.setframerate(32000)
    f.writeframes(bytes(32000 * 4))
PY
)" || die "could not derive the CIA's ids and banner"
eval "$cia_vars"
bannertool makebanner -i "$cia_work/banner.png" -a "$cia_work/jingle.wav" -o "$cia_work/banner.bnr" >/dev/null || die "bannertool failed"

cat >"$cia_work/app.rsf" <<RSF
BasicInfo:
  Title: $(yaml_quote "$cia_title")
  CompanyCode: "00"
  ProductCode: "CTR-P-$cia_product"
  ContentType: Application
  Logo: Homebrew

TitleInfo:
  Category: Application
  UniqueId: $cia_unique_id

Option:
  UseOnSD: true
  FreeProductCode: true
  MediaFootPadding: false
  EnableCrypt: false
  EnableCompress: false

AccessControlInfo:
  IdealProcessor: 0
  AffinityMask: 1
  Priority: 16
  MemoryType: Application
  SystemMode: $system_mode
  SystemModeExt: $system_mode_ext
  CpuSpeed: $cpu
  EnableL2Cache: $l2
  CoreVersion: 2
  HandleTableSize: 0x200
  DescVersion: 2
  FileSystemAccess:
    - DirectSdmc
  IORegisterMapping:
    - 1ff50000-1ff57fff
    - 1ff70000-1ff77fff
  MemoryMapping:
    - 1f000000-1f5fffff:r
  SystemCallAccess:
    ControlMemory: 1
    QueryMemory: 2
    ExitProcess: 3
    GetProcessAffinityMask: 4
    SetProcessAffinityMask: 5
    GetProcessIdealProcessor: 6
    SetProcessIdealProcessor: 7
    CreateThread: 8
    ExitThread: 9
    SleepThread: 10
    GetThreadPriority: 11
    SetThreadPriority: 12
    GetThreadAffinityMask: 13
    SetThreadAffinityMask: 14
    GetThreadIdealProcessor: 15
    SetThreadIdealProcessor: 16
    GetCurrentProcessorNumber: 17
    Run: 18
    CreateMutex: 19
    ReleaseMutex: 20
    CreateSemaphore: 21
    ReleaseSemaphore: 22
    CreateEvent: 23
    SignalEvent: 24
    ClearEvent: 25
    CreateTimer: 26
    SetTimer: 27
    CancelTimer: 28
    ClearTimer: 29
    CreateMemoryBlock: 30
    MapMemoryBlock: 31
    UnmapMemoryBlock: 32
    CreateAddressArbiter: 33
    ArbitrateAddress: 34
    CloseHandle: 35
    WaitSynchronization1: 36
    WaitSynchronizationN: 37
    DuplicateHandle: 39
    GetSystemTick: 40
    GetHandleInfo: 41
    GetSystemInfo: 42
    GetProcessInfo: 43
    GetThreadInfo: 44
    ConnectToPort: 45
    SendSyncRequest1: 46
    SendSyncRequest2: 47
    SendSyncRequest3: 48
    SendSyncRequest4: 49
    SendSyncRequest: 50
    OpenProcess: 51
    OpenThread: 52
    GetProcessId: 53
    GetProcessIdOfThread: 54
    GetThreadId: 55
    GetResourceLimit: 56
    GetResourceLimitLimitValues: 57
    GetResourceLimitCurrentValues: 58
    GetThreadContext: 59
    Break: 60
    OutputDebugString: 61
    ControlPerformanceCounter: 62
  InterruptNumbers:
  ServiceAccessControl:
    - APT:U
    - cfg:u
    - dsp::DSP
    - fs:USER
    - gsp::Gpu
    - gsp::Lcd
    - hid:USER
    - ps:ps
    - ptm:u
    - soc:U

SystemControlInfo:
  SaveDataSize: 0KB
  RemasterVersion: 0
  StackSize: 0x40000

RomFs:
  RootPath: $(yaml_quote "$romfs")
RSF
cia="$out/$name.cia"
step "cia: $cia_title ($memory, unique id $cia_unique_id, CTR-P-$cia_product)"
makerom -f cia -o "$cia" -elf "$work/$name.elf" -rsf "$cia_work/app.rsf" -icon "$work/$name.smdh" -banner "$cia_work/banner.bnr" -target t -v >"$cia_work/makerom.log" 2>&1 ||
  { cat "$cia_work/makerom.log" >&2; die "makerom failed"; }
echo "==> $cia ($(du -h "$cia" | cut -f1))"
