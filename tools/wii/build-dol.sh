#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
engine="${EMBER_ROOT:-$root/engine}"

usage() {
  cat <<'USAGE'
Builds a Wii or GameCube homebrew boot.dol of an Ember game with devkitPPC and libogc.

  tools/wii/build-dol.sh --script /abs/Name.a --project path/Game.ember|Game.emproj|dir
                         [--gamecube] [--assets dir | --no-assets] [--features list]
                         [--render3d | --no-render3d] [--stack-kb N] [--fifo-kb N] [--runtime-kb N] [--out dir]

--script     the game's linked script: a script archive built for wii-ppc (gc-ppc with --gamecube), with
             Name.linkargs next to it. It names the game's folder, <out>/<Name>.
--gamecube   builds for the GameCube instead of the Wii, from the same shell.
--project    gives the engine's features (ember project features --build) and the game's title
             (settings.window.title, else project.name). EMBER (an ember binary) reads it, else cargo run -p ember.
--features   replaces the resolved features.
--render3d   puts the 3D renderer in; by default it is in when Name.modules has a render3d line.
--no-render3d leaves it out.
--stack-kb   the main thread's stack (Wii 1024, GameCube 256); also EMBER_WII_STACK_KB.
--fifo-kb    GX's command FIFO (Wii 256, GameCube 64); also EMBER_WII_FIFO_KB.
--runtime-kb the script runtime's block (Wii 8192, GameCube 6144, at least 5120); also EMBER_WII_RUNTIME_KB.
--assets     the files under it and the project file go into a pack compiled into the DOL (default:
             settings.assets, else the assets/ folder next to the project file).
--out        where <Name>/boot.dol goes (default out/wii or out/gamecube; the ELF and the pack in its build/).

EMBER_WII_MAX_FRAMES=<n> ends the game after n frames. Needs DEVKITPRO (devkitPPC and libogc, with elf2dol) and the
nightly tools/consoles.sh names, with rust-src.
USAGE
  exit "${1:-0}"
}

script=""
project=""
console=wii
assets_arg=default
features_arg=default
render3d=auto
out=""
while [ $# -gt 0 ]; do
  case "$1" in
    --script) script="$(realpath "${2:?--script needs a path}")"; shift 2 ;;
    --project) project="$(realpath "${2:?--project needs a path}")"; shift 2 ;;
    --gamecube) console=gamecube; shift ;;
    --assets) assets_arg="$(realpath "${2:?--assets needs a directory}")"; shift 2 ;;
    --no-assets) assets_arg=""; shift ;;
    --features) features_arg="${2?--features needs a list}"; shift 2 ;;
    --render3d) render3d=1; shift ;;
    --no-render3d) render3d=0; shift ;;
    --stack-kb) export EMBER_WII_STACK_KB="${2:?--stack-kb needs a size}"; shift 2 ;;
    --fifo-kb) export EMBER_WII_FIFO_KB="${2:?--fifo-kb needs a size}"; shift 2 ;;
    --runtime-kb) export EMBER_WII_RUNTIME_KB="${2:?--runtime-kb needs a size}"; shift 2 ;;
    --out) mkdir -p "${2:?--out needs a directory}"; out="$(realpath "$2")"; shift 2 ;;
    -h|--help) usage 0 ;;
    *) echo "build-dol.sh: unknown argument '$1'" >&2; usage 2 ;;
  esac
done

# shellcheck source=../../engine/tools/env.sh
. "$engine/tools/env.sh"
# shellcheck source=../consoles.sh
. "$root/tools/consoles.sh"

case "$console" in
  wii) label=Wii spec=ppc-wii rid=wii-ppc machine=-mrvl opt_level=s std_features=() ;;
  gamecube) label=GameCube spec=ppc-gc rid=gc-ppc machine=-mogc opt_level=z std_features=(-Zbuild-std-features=optimize_for_size) ;;
esac
export EMBER_TARGET_PLATFORM="$console"
out="${out:-$root/out/$console}"

die() { echo "build-dol.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ -n "$script" ] || die "--script is required (the game's linked script archive, Name.a)"
[ -n "$project" ] || die "--project is required (an .ember or .emproj, or its directory)"
[ -f "$script" ] || die "no script archive $script"
name="$(basename "$script" .a)"
[ -f "$(dirname "$script")/$name.linkargs" ] || die "no $name.linkargs next to $script"
[[ "$name" =~ ^[A-Za-z0-9_.-]+$ ]] || die "the script name '$name' must be letters, digits, _ . or -"
grep -q "^# rid=$rid " "$(dirname "$script")/$name.linkargs" || die "$script is not built for $rid (ember-scriptc --rid $rid)"
for knob in EMBER_WII_STACK_KB EMBER_WII_FIFO_KB EMBER_WII_RUNTIME_KB EMBER_WII_MAX_FRAMES; do
  [[ -z "${!knob:-}" || "${!knob}" =~ ^[1-9][0-9]*$ ]] || die "$knob=${!knob} is not a positive number"
done

[ -n "${DEVKITPRO:-}" ] || die "DEVKITPRO is not set (devkitPPC and libogc)"
export DEVKITPPC="${DEVKITPPC:-$DEVKITPRO/devkitPPC}"
export PATH="$DEVKITPPC/bin:$DEVKITPRO/tools/bin:$PATH"
for tool in powerpc-eabi-gcc powerpc-eabi-ar elf2dol; do
  command -v "$tool" >/dev/null || die "no $tool in $DEVKITPPC/bin or $DEVKITPRO/tools/bin"
done
console_require_nightly
std_sources="$("$root/tools/wii/setup.sh")" || die "could not prepare std's sources (tools/wii/setup.sh)"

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
values = {"project_file": p["path"], "project_root": p["root"], "project_label": p["settings"]["window"]["title"]}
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
features="$(console_features "$label" "$features")"
supported='world|partition|components|nav|box2d|box3d'
unsupported="$(printf '%s\n' "${features//,/$'\n'}" | grep -vxE "($supported)?" | paste -sd, - || true)"
[ -z "$unsupported" ] || die "the $label build has no $unsupported (it has ${supported//|/, })"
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

pack="$work/$name.empak"
rm -rf "$work/project" "$pack"
mkdir -p "$work/project"
cp "$project_file" "$work/project/project.emproj"
(cd "$engine" && cargo run -q --locked --release -p ember-pack -- create --player "$pack" "$work/project" ${asset_roots[@]+"${asset_roots[@]}"}) ||
  die "could not pack the assets"
step "pack: $(du -h "$pack" | cut -f1) from ${asset_roots[*]+${asset_roots[*]}}"

target="${spec//-/_}"
export "CC_$target=powerpc-eabi-gcc" "AR_$target=powerpc-eabi-ar"
export "CFLAGS_$target=$machine -mcpu=750 -meabi -mhard-float -ffunction-sections -fdata-sections"
target_dir="${CARGO_TARGET_DIR:-$root/target}"
cargo_args=(build --locked --release -p ember-wii --bin ember-wii --no-default-features --features "linked${features:+,$features}"
  --target "$root/tools/wii/$spec.json" -Zbuild-std=std,panic_abort ${std_features[@]+"${std_features[@]}"} -Zjson-target-spec)
step "engine: cargo +$console_nightly build -p ember-wii --no-default-features --features linked${features:+,$features} for $spec (release)"
(cd "$root" && CARGO_TARGET_DIR="$target_dir" EMBER_LINKED_SCRIPT="$script" EMBER_WII_PACK="$pack" __CARGO_TESTS_ONLY_SRC_ROOT="$std_sources" \
  CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_OPT_LEVEL="$opt_level" \
  CARGO_PROFILE_RELEASE_PANIC=abort cargo "+$console_nightly" "${cargo_args[@]}")
elf="$target_dir/$spec/release/ember-wii.elf"
[ -f "$elf" ] || die "cargo did not produce $elf"
cp "$elf" "$work/$name.elf"

game="$out/$name"
rm -rf "$game"
mkdir -p "$game"
elf2dol "$work/$name.elf" "$game/boot.dol" >/dev/null
title="$project_label"
[ "$console" = gamecube ] || python3 -c '
import sys
from xml.sax.saxutils import escape
print(f"""<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<app version="1">
  <name>{escape(sys.argv[1])}</name>
  <short_description>{escape(sys.argv[1])}</short_description>
</app>""")' "$title" > "$game/meta.xml"
[ ! -f "$work/THIRD_PARTY_NOTICES" ] || cp "$work/THIRD_PARTY_NOTICES" "$game/THIRD_PARTY_NOTICES"
step "$title"
echo "==> $game/boot.dol ($(du -h "$game/boot.dol" | cut -f1))"
