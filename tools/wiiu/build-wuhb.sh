#!/usr/bin/env bash
export EMBER_TARGET_PLATFORM=wiiu
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
engine="${EMBER_ROOT:-$root/engine}"

usage() {
  cat <<'USAGE'
Builds a Wii U homebrew bundle (.wuhb) of an Ember game with devkitPPC and wut.

  tools/wiiu/build-wuhb.sh --script /abs/Name.a --project path/Game.ember|Game.emproj|dir
                           [--assets dir | --no-assets] [--features list] [--render3d | --no-render3d]
                           [--dump-frames list] [--out dir]

--script     the game's linked script: a wasm2c script archive built for wiiu-ppc, with Name.linkargs next to it.
             It names the output, <Name>.wuhb.
--project    gives the engine's features (ember project features --build) and the app's title
             (settings.window.title, else project.name); it ships in the bundle as project.emproj. EMBER (an ember
             binary) reads it, else cargo run -p ember.
--features   replaces the resolved features.
--render3d   puts the 3D renderer in; by default it is in when Name.modules has a render3d line.
--no-render3d leaves it out.
--dump-frames writes the listed frames (for example 60,120) as TGA files to sd:/ember-frames/.
             EMBER_WIIU_MAX_FRAMES=<n> ends the game after n frames.
--assets     the files under it go into the bundle's /vol/content at the same relative paths (default:
             settings.assets, else the assets/ folder next to the project file).
--out        where <Name>.wuhb goes (default out/wiiu; the ELF and the RPX in its build/).

Needs DEVKITPRO (devkitPPC and wut, with elf2rpl and wuhbtool) and the nightly tools/consoles.sh names, with
rust-src. EMBER_WIIU_ICON (a 128x128 PNG) becomes the menu icon.
USAGE
  exit "${1:-0}"
}

script=""
project=""
assets_arg=default
features_arg=default
render3d=auto
dump_frames=""
out="$root/out/wiiu"
while [ $# -gt 0 ]; do
  case "$1" in
    --script) script="$(realpath "${2:?--script needs a path}")"; shift 2 ;;
    --project) project="$(realpath "${2:?--project needs a path}")"; shift 2 ;;
    --assets) assets_arg="$(realpath "${2:?--assets needs a directory}")"; shift 2 ;;
    --no-assets) assets_arg=""; shift ;;
    --features) features_arg="${2?--features needs a list}"; shift 2 ;;
    --render3d) render3d=1; shift ;;
    --no-render3d) render3d=0; shift ;;
    --dump-frames) dump_frames="${2:?--dump-frames needs a list of frame numbers}"; shift 2 ;;
    --out) mkdir -p "${2:?--out needs a directory}"; out="$(realpath "$2")"; shift 2 ;;
    -h|--help) usage 0 ;;
    *) echo "build-wuhb.sh: unknown argument '$1'" >&2; usage 2 ;;
  esac
done

# shellcheck source=../../engine/tools/env.sh
. "$engine/tools/env.sh"
# shellcheck source=../consoles.sh
. "$root/tools/consoles.sh"

die() { echo "build-wuhb.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ -n "$script" ] || die "--script is required (the game's linked script archive, Name.a)"
[ -n "$project" ] || die "--project is required (an .ember or .emproj, or its directory)"
[ -f "$script" ] || die "no script archive $script"
name="$(basename "$script" .a)"
[ -f "$(dirname "$script")/$name.linkargs" ] || die "no $name.linkargs next to $script"
[[ "$name" =~ ^[A-Za-z0-9_.-]+$ ]] || die "the script name '$name' must be letters, digits, _ . or -"
[[ -z "$dump_frames" || "$dump_frames" =~ ^[0-9]+(,[0-9]+)*$ ]] || die "--dump-frames takes frame numbers separated by commas"
[[ -z "${EMBER_WIIU_MAX_FRAMES:-}" || "$EMBER_WIIU_MAX_FRAMES" =~ ^[1-9][0-9]*$ ]] ||
  die "EMBER_WIIU_MAX_FRAMES=$EMBER_WIIU_MAX_FRAMES is not a positive number"

# shellcheck source=env.sh
. "$root/tools/wiiu/env.sh"
for tool in powerpc-eabi-gcc powerpc-eabi-ar powerpc-eabi-objcopy elf2rpl wuhbtool; do
  command -v "$tool" >/dev/null || die "no $tool in $DEVKITPPC/bin or $DEVKITPRO/tools/bin"
done
[ -d "$DEVKITPRO/wut/include" ] || die "no wut in $DEVKITPRO/wut"
console_require_nightly
[ -d "$__CARGO_TESTS_ONLY_SRC_ROOT/std" ] || "$root/tools/wiiu/setup.sh" >/dev/null || die "could not prepare std's sources (tools/wiiu/setup.sh)"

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
features="$(console_features "Wii U" "$features")"
supported='world|partition|components|nav|box2d|box3d'
unsupported="$(printf '%s\n' "${features//,/$'\n'}" | grep -vxE "($supported)?" | paste -sd, - || true)"
[ -z "$unsupported" ] || die "the Wii U build has no $unsupported (it has ${supported//|/, })"
rm -f "$work/THIRD_PARTY_NOTICES"
project_features --notices --built-features "$features" --into "$work" || die "could not write the third-party notices of $project_file"
if [ "$render3d" = auto ]; then
  render3d=0
  if [ -f "$modules" ] && grep -q $'^render3d\t' "$modules"; then
    render3d=1
    step "3D renderer: the scripts use the 3D scene ($name.modules)"
  fi
fi
[ "$render3d" = 0 ] || features="${features:+$features,}render3d"

export CC_ppc_wiiu=powerpc-eabi-gcc AR_ppc_wiiu=powerpc-eabi-ar
export CFLAGS_ppc_wiiu="-mcpu=750 -meabi -mhard-float -ffunction-sections -fdata-sections -fno-PIC"
export EMBER_WIIU_DUMP_FRAMES="$dump_frames"
target_dir="${CARGO_TARGET_DIR:-$root/target}"
cargo_args=(build --locked --release -p ember-wiiu --bin ember-wiiu --no-default-features --features "linked${features:+,$features}"
  --target "$root/tools/wiiu/ppc-wiiu.json" -Zbuild-std=std,panic_abort -Zjson-target-spec)
step "engine: cargo +$console_nightly build -p ember-wiiu --no-default-features --features linked${features:+,$features} (release)"
(cd "$root" && CARGO_TARGET_DIR="$target_dir" EMBER_LINKED_SCRIPT="$script" CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_PANIC=abort cargo "+$console_nightly" "${cargo_args[@]}")
elf="$target_dir/ppc-wiiu/release/ember-wiiu.elf"
[ -f "$elf" ] || die "cargo did not produce $elf"
cp "$elf" "$work/$name.elf"
"$root/tools/wiiu/rpx.sh" "$work/$name.elf" "$work/$name.rpx"

content="$work/content"
rm -rf "$content"
mkdir -p "$content"
if [ "${#asset_roots[@]}" -gt 0 ]; then
  python3 "$engine/tools/player-assets.py" --out "$content" "${asset_roots[@]}"
  step "assets: $(find "$content" -type f | wc -l | tr -d ' ') file(s) from ${asset_roots[*]}"
fi
cp "$project_file" "$content/project.emproj"
[ ! -f "$work/THIRD_PARTY_NOTICES" ] || cp "$work/THIRD_PARTY_NOTICES" "$content/THIRD_PARTY_NOTICES"
bundle=(--content="$content" --name="$project_label" --short-name="$project_label")
if [ -n "${EMBER_WIIU_ICON:-}" ]; then
  [ -f "$EMBER_WIIU_ICON" ] || die "no icon $EMBER_WIIU_ICON"
  bundle+=(--icon="$EMBER_WIIU_ICON")
fi
wuhb="$out/$name.wuhb"
rm -f "$wuhb"
step "wuhb: $project_label"
wuhbtool "$work/$name.rpx" "$wuhb" "${bundle[@]}" >/dev/null
echo "==> $wuhb ($(du -h "$wuhb" | cut -f1))"
