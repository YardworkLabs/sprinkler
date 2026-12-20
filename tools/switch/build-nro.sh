#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
engine="${EMBER_ROOT:-$root/engine}"
here="$root/tools/switch"

usage() {
  cat <<'USAGE'
tools/switch/build-nro.sh --script /abs/Name.a --project path/Game.ember|Game.emproj|dir
                          [--assets dir | --no-assets] [--features list] [--dump-frames list]
                          [--fixed-dt seconds]
                          [--debug] [--out dir]

--script       the game's linked script archive for the Switch, with Name.linkargs next to it; names <Name>.nro
--project      gives the engine's features (ember project features --build) and the NACP title, author and version
--assets       files packed into the RomFS at the same relative paths (default: settings.assets or assets/)
--features     replaces the project's resolved features
--dump-frames  frame numbers to save as PNGs in sdmc:/switch/<project id>/, then quit (a dump-frames file
               there does the same without a rebuild)
--fixed-dt     step every frame by this many seconds instead of the real frame time (a fixed-dt file
               in the save folder does the same), so a slow emulator run matches a headless one
--debug        dev profile instead of release
--out          output directory (default out/switch)

Needs DEVKITPRO with devkitA64, libnx, switch-mesa and switch-tools, and the tools/consoles.sh nightly with
rust-src. EMBER sets the ember binary; EMBER_SWITCH_TITLE, EMBER_SWITCH_AUTHOR, EMBER_SWITCH_VERSION and
EMBER_SWITCH_ICON (256x256 JPEG) override the NACP and the icon.
USAGE
  exit "${1:-0}"
}

script=""
project=""
assets_arg=default
features_arg=default
dump_frames=""
fixed_dt=""
release=1
out="$root/out/switch"
while [ $# -gt 0 ]; do
  case "$1" in
    --script) script="$(realpath "${2:?--script needs a path}")"; shift 2 ;;
    --project) project="$(realpath "${2:?--project needs a path}")"; shift 2 ;;
    --assets) assets_arg="$(realpath "${2:?--assets needs a directory}")"; shift 2 ;;
    --no-assets) assets_arg=""; shift ;;
    --features) features_arg="${2?--features needs a list}"; shift 2 ;;
    --dump-frames) dump_frames="${2:?--dump-frames needs a list of frame numbers}"; shift 2 ;;
    --fixed-dt) fixed_dt="${2:?--fixed-dt needs a number of seconds}"; shift 2 ;;
    --debug) release=0; shift ;;
    --out) mkdir -p "${2:?--out needs a directory}"; out="$(realpath "$2")"; shift 2 ;;
    -h|--help) usage 0 ;;
    *) echo "build-nro.sh: unknown argument '$1'" >&2; usage 2 ;;
  esac
done

# shellcheck source=../../engine/tools/env.sh
. "$engine/tools/env.sh"
# shellcheck source=../consoles.sh
. "$root/tools/consoles.sh"
export EMBER_TARGET_PLATFORM=switch

die() { echo "build-nro.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ -n "$script" ] || die "--script is required (the game's linked script archive, Name.a)"
[ -n "$project" ] || die "--project is required (an .ember or .emproj, or its directory)"
[ -f "$script" ] || die "no script archive $script"
name="$(basename "$script" .a)"
[ -f "$(dirname "$script")/$name.linkargs" ] || die "no $name.linkargs next to $script"
[[ "$name" =~ ^[A-Za-z0-9_.-]+$ ]] || die "the script name '$name' must be letters, digits, _ . or -"
[[ -z "$dump_frames" || "$dump_frames" =~ ^[0-9]+(,[0-9]+)*$ ]] || die "--dump-frames takes frame numbers separated by commas"
[[ -z "$fixed_dt" || "$fixed_dt" =~ ^[0-9]*\.?[0-9]+$ ]] || die "--fixed-dt takes a number of seconds"

export DEVKITPRO="${DEVKITPRO:-/opt/devkitpro}"
export PATH="$DEVKITPRO/devkitA64/bin:$DEVKITPRO/tools/bin:$PATH"
for tool in aarch64-none-elf-gcc aarch64-none-elf-ar elf2nro nacptool; do
  command -v "$tool" >/dev/null || die "no $tool in $DEVKITPRO/devkitA64/bin or $DEVKITPRO/tools/bin"
done
[ -f "$DEVKITPRO/portlibs/switch/lib/libEGL.a" ] || die "no Mesa in $DEVKITPRO/portlibs/switch (dkp-pacman -S switch-mesa)"
console_require_nightly
std_sources="$("$here/setup.sh")" || die "could not prepare std's sources (tools/switch/setup.sh)"
cache="$(dirname "$std_sources")"

project_show() {
  if [ -n "${EMBER:-}" ]; then "$EMBER" project show "$1"
  else (cd "$engine" && cargo run -q --locked -p ember -- project show "$1")
  fi
}
project_json="$(project_show "$project")" || die "could not read the project $project"
project_vars="$(python3 -c '
import json, shlex, sys
p = json.loads(sys.argv[1])
info = p.get("project", {})
assets = p["settings"]["assets"]
assets = [] if assets is None else [assets] if isinstance(assets, str) else assets
values = {"project_file": p["path"], "project_root": p["root"], "project_label": p["settings"]["window"]["title"],
          "project_author": ", ".join(info.get("authors") or []), "project_version": info.get("version") or ""}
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
# The Switch runs the desktop renderer, so its features stay; progressive start is a desktop shell's.
kept=""
for feature in ${features//,/ }; do
  case "$feature" in
    progressive-start) echo "warning: the Switch build leaves out progressive-start" >&2 ;;
    *) kept="${kept:+$kept,}$feature" ;;
  esac
done
features="$kept"
supported='world|partition|components|nav|box2d|box3d|net|net-http|sync|sync-transport|cloth|cortao|ssr|dynamic-gi|area-lights|fbx|pmx|obj'
unsupported="$(printf '%s\n' "${features//,/$'\n'}" | grep -vxE "($supported)?" | paste -sd, - || true)"
[ -z "$unsupported" ] || die "the Switch build has no $unsupported (it has ${supported//|/, })"
rm -f "$work/THIRD_PARTY_NOTICES"
project_features --notices --built-features "$features" --into "$work" || die "could not write the third-party notices of $project_file"

target_spec="$here/aarch64-switch.json"
flags="-march=armv8-a+crc+crypto -mtune=cortex-a57 -mtp=soft -fPIE -ffunction-sections -fdata-sections -D__SWITCH__ -isystem $DEVKITPRO/libnx/include"
export CC_aarch64_switch=aarch64-none-elf-gcc CXX_aarch64_switch=aarch64-none-elf-g++ AR_aarch64_switch=aarch64-none-elf-ar
export CFLAGS_aarch64_switch="$flags" CXXFLAGS_aarch64_switch="$flags"
# wgpu enables its GL backend by OS and knows no Horizon; getrandom 0.3 and 0.4 take their bytes from
# ember-switch (targets/switch/src/sys.rs).
export CARGO_ENCODED_RUSTFLAGS="--cfg"$'\x1f'"gles"$'\x1f'"--cfg"$'\x1f'"getrandom_backend=\"custom\""

# libc and ring with Switch support, from tools/switch/setup.sh, in a lockfile of their own.
lock="$work/Cargo.lock"
patches=(--config "resolver.lockfile-path=\"$lock\""
  --config "patch.crates-io.libc.path=\"$cache/libc\"" --config "patch.crates-io.ring.path=\"$cache/ring\"")
if [ ! "$lock" -nt "$root/Cargo.lock" ] || [ ! "$lock" -nt "$cache/stamp" ]; then
  step "libc and ring for the Switch in $lock"
  cp "$root/Cargo.lock" "$lock"
  (cd "$root" && cargo "+$console_nightly" update -q "${patches[@]}" -p libc -p ring)
fi

cargo_args=(build --locked "${patches[@]}" -p ember-switch --no-default-features --features "linked${features:+,$features}"
  --target "$target_spec" -Zbuild-std=std,panic_abort -Zjson-target-spec)
if [ "$release" = 1 ]; then
  cargo_profile=release
  cargo_args+=(--release)
  export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
  export CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_PANIC=abort
else
  cargo_profile=debug
fi
step "engine: cargo +$console_nightly build -p ember-switch --no-default-features --features linked${features:+,$features} ($cargo_profile)"
(cd "$root" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" __CARGO_TESTS_ONLY_SRC_ROOT="$std_sources" \
  EMBER_LINKED_SCRIPT="$script" cargo "+$console_nightly" "${cargo_args[@]}")
elf="${CARGO_TARGET_DIR:-$root/target}/aarch64-switch/$cargo_profile/ember-switch.elf"
[ -f "$elf" ] || die "cargo did not produce $elf"
cp "$elf" "$work/$name.elf"

romfs="$work/romfs"
rm -rf "$romfs"
mkdir -p "$romfs"
if [ "${#asset_roots[@]}" -gt 0 ]; then
  python3 "$engine/tools/player-assets.py" --out "$romfs" "${asset_roots[@]}"
  step "assets: $(find "$romfs" -type f | wc -l | tr -d ' ') file(s) from ${asset_roots[*]}"
fi
cp "$project_file" "$romfs/project.emproj"
[ ! -f "$work/THIRD_PARTY_NOTICES" ] || cp "$work/THIRD_PARTY_NOTICES" "$romfs/THIRD_PARTY_NOTICES"
[ -z "$dump_frames" ] || printf '%s\n' "$dump_frames" > "$romfs/dump-frames"
[ -z "$fixed_dt" ] || printf '%s\n' "$fixed_dt" > "$romfs/fixed-dt"

title="${EMBER_SWITCH_TITLE:-$project_label}"
author="${EMBER_SWITCH_AUTHOR:-${project_author:-Ember}}"
version="${EMBER_SWITCH_VERSION:-${project_version:-1.0.0}}"
icon="${EMBER_SWITCH_ICON:-$DEVKITPRO/libnx/default_icon.jpg}"
[ -f "$icon" ] || die "no icon $icon"
step "nacp + nro: $title $version by $author"
nacptool --create "$title" "$author" "$version" "$work/$name.nacp" >/dev/null
nro="$out/$name.nro"
elf2nro "$work/$name.elf" "$nro" --nacp="$work/$name.nacp" --icon="$icon" --romfsdir="$romfs" >/dev/null
echo "==> $nro ($(du -h "$nro" | cut -f1))"
