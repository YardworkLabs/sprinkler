#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
engine="${EMBER_ROOT:-$root/engine}"

usage() {
  cat <<'USAGE'
tools/psp/build-eboot.sh --script /abs/Name.a --project path/Game.ember|Game.emproj|dir
                         [--assets dir | --no-assets] [--features list] [--render3d | --no-render3d]
                         [--heap-kb N] [--runtime-kb N] [--stack-kb N] [--out dir]
USAGE
  exit "${1:-0}"
}

script=""
project=""
assets_arg=default
features_arg=default
render3d=auto
out="$root/out/psp"
while [ $# -gt 0 ]; do
  case "$1" in
    --script) script="$(realpath "${2:?--script needs a path}")"; shift 2 ;;
    --project) project="$(realpath "${2:?--project needs a path}")"; shift 2 ;;
    --assets) assets_arg="$(realpath "${2:?--assets needs a directory}")"; shift 2 ;;
    --no-assets) assets_arg=""; shift ;;
    --features) features_arg="${2?--features needs a list}"; shift 2 ;;
    --render3d) render3d=1; shift ;;
    --no-render3d) render3d=0; shift ;;
    --heap-kb) export EMBER_PSP_HEAP_KB="${2:?--heap-kb needs a size}"; shift 2 ;;
    --runtime-kb) export EMBER_PSP_RUNTIME_KB="${2:?--runtime-kb needs a size}"; shift 2 ;;
    --stack-kb) export EMBER_PSP_STACK_KB="${2:?--stack-kb needs a size}"; shift 2 ;;
    --out) mkdir -p "${2:?--out needs a directory}"; out="$(realpath "$2")"; shift 2 ;;
    -h|--help) usage 0 ;;
    *) echo "build-eboot.sh: unknown argument '$1'" >&2; usage 2 ;;
  esac
done

# shellcheck source=../../engine/tools/env.sh
. "$engine/tools/env.sh"
# shellcheck source=../consoles.sh
. "$root/tools/consoles.sh"
export EMBER_TARGET_PLATFORM=psp

die() { echo "build-eboot.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ -n "$script" ] || die "--script is required (the game's linked script archive, Name.a)"
[ -n "$project" ] || die "--project is required (an .ember or .emproj, or its directory)"
[ -f "$script" ] || die "no script archive $script"
name="$(basename "$script" .a)"
[ -f "$(dirname "$script")/$name.linkargs" ] || die "no $name.linkargs next to $script"
[[ "$name" =~ ^[A-Za-z0-9_.-]+$ ]] || die "the script name '$name' must be letters, digits, _ . or -"
for knob in EMBER_PSP_HEAP_KB EMBER_PSP_RUNTIME_KB EMBER_PSP_STACK_KB; do
  [[ -z "${!knob:-}" || "${!knob}" =~ ^[1-9][0-9]*$ ]] || die "$knob=${!knob} is not a size in KiB"
done

[ -n "${PSP_O32:-}" ] || die "PSP_O32 is not set (the o32 sysroot)"
[ -n "${PSPDEV:-}" ] || die "PSPDEV is not set (the pspdev installation)"
export PATH="$PSP_O32/bin:$PSPDEV/bin:$PATH"
for tool in psp-o32-clang psp-o32-link psp-ar psp-fixup-imports psp-prxgen mksfoex pack-pbp; do
  command -v "$tool" >/dev/null || die "no $tool in $PSP_O32/bin or $PSPDEV/bin"
done
console_require_nightly
psp_rust="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/psp-rust"
spec="$psp_rust/mipsel-psp-o32.json"
[ -f "$spec" ] && [ "$(cat "$psp_rust/stamp" 2>/dev/null)" = "$("$root/tools/psp/build-std.sh" --stamp)" ] || "$root/tools/psp/build-std.sh" >/dev/null ||
  die "could not prepare std's sources (tools/psp/build-std.sh)"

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
features="$(console_features PSP "$features")"
supported='world|partition|components|nav|box2d|box3d'
unsupported="$(printf '%s\n' "${features//,/$'\n'}" | grep -vxE "($supported)?" | paste -sd, - || true)"
[ -z "$unsupported" ] || die "the PSP build has no $unsupported (it has ${supported//|/, })"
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

export CC_mipsel_psp_o32="$PSP_O32/bin/psp-o32-clang" CXX_mipsel_psp_o32="$PSP_O32/bin/psp-o32-clang++"
export AR_mipsel_psp_o32=psp-ar CFLAGS_mipsel_psp_o32="-I$PSP_O32/psp/sdk/include"
export __CARGO_TESTS_ONLY_SRC_ROOT="$psp_rust/library"

cargo_args=(build --locked --release -p ember-psp --no-default-features --target "$spec" -Zbuild-std=std,panic_abort -Zjson-target-spec)
[ -z "$features" ] || cargo_args+=(--features "$features")
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_PANIC=abort
step "engine: cargo +$console_nightly build -p ember-psp --no-default-features${features:+ --features $features} (release)"
(cd "$root" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" EMBER_LINKED_SCRIPT="$script" cargo "+$console_nightly" "${cargo_args[@]}")
elf="${CARGO_TARGET_DIR:-$root/target}/mipsel-psp-o32/release/ember-psp.elf"
[ -f "$elf" ] || die "cargo did not produce $elf"
cp "$elf" "$work/$name.elf"

step "EBOOT.PBP: psp-fixup-imports, psp-prxgen, mksfoex, pack-pbp"
cp "$work/$name.elf" "$work/$name.fixed.elf"
psp-fixup-imports "$work/$name.fixed.elf"
psp-prxgen "$work/$name.fixed.elf" "$work/$name.prx" >/dev/null
title="$project_label"
mksfoex -d MEMSIZE=1 "$title" "$work/PARAM.SFO"

game="$out/$name"
rm -rf "$game"
mkdir -p "$game"
pack-pbp "$game/EBOOT.PBP" "$work/PARAM.SFO" NULL NULL NULL NULL NULL "$work/$name.prx" NULL >/dev/null
if [ "${#asset_roots[@]}" -gt 0 ]; then
  python3 "$engine/tools/player-assets.py" --out "$game" "${asset_roots[@]}"
  step "assets: $(find "$game" -type f ! -name EBOOT.PBP | wc -l | tr -d ' ') file(s) from ${asset_roots[*]}"
fi
cp "$project_file" "$game/project.emproj"
[ ! -f "$work/THIRD_PARTY_NOTICES" ] || cp "$work/THIRD_PARTY_NOTICES" "$game/THIRD_PARTY_NOTICES"
step "$title"
echo "==> $game/EBOOT.PBP ($(du -h "$game/EBOOT.PBP" | cut -f1))"
