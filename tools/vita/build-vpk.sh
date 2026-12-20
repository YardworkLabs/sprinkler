#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
engine="${EMBER_ROOT:-$root/engine}"

usage() {
  cat <<'USAGE'
tools/vita/build-vpk.sh --script /abs/Name.a --project path/Game.ember|Game.emproj|dir
                        [--assets dir | --no-assets] [--features list] [--title-id ABCD12345]
                        [--render3d | --no-render3d] [--dump-frames list] [--debug] [--out dir]
USAGE
  exit "${1:-0}"
}

script=""
project=""
assets_arg=default
features_arg=default
title_id="${EMBER_VITA_TITLE_ID:-EMBR00001}"
render3d=auto
dump_frames=""
release=1
out="$root/out/vita"
while [ $# -gt 0 ]; do
  case "$1" in
    --script) script="$(realpath "${2:?--script needs a path}")"; shift 2 ;;
    --project) project="$(realpath "${2:?--project needs a path}")"; shift 2 ;;
    --assets) assets_arg="$(realpath "${2:?--assets needs a directory}")"; shift 2 ;;
    --no-assets) assets_arg=""; shift ;;
    --features) features_arg="${2?--features needs a list}"; shift 2 ;;
    --title-id) title_id="${2:?--title-id needs an id}"; shift 2 ;;
    --render3d) render3d=1; shift ;;
    --no-render3d) render3d=0; shift ;;
    --dump-frames) dump_frames="${2:?--dump-frames needs a list of frame numbers}"; shift 2 ;;
    --debug) release=0; shift ;;
    --out) mkdir -p "${2:?--out needs a directory}"; out="$(realpath "$2")"; shift 2 ;;
    -h|--help) usage 0 ;;
    *) echo "build-vpk.sh: unknown argument '$1'" >&2; usage 2 ;;
  esac
done

# shellcheck source=../../engine/tools/env.sh
. "$engine/tools/env.sh"
# shellcheck source=../consoles.sh
. "$root/tools/consoles.sh"
export EMBER_TARGET_PLATFORM=vita

die() { echo "build-vpk.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ -n "$script" ] || die "--script is required (the game's linked script archive, Name.a)"
[ -n "$project" ] || die "--project is required (an .ember or .emproj, or its directory)"
[ -f "$script" ] || die "no script archive $script"
name="$(basename "$script" .a)"
[ -f "$(dirname "$script")/$name.linkargs" ] || die "no $name.linkargs next to $script"
[[ "$name" =~ ^[A-Za-z0-9_.-]+$ ]] || die "the script name '$name' must be letters, digits, _ . or -"
[[ "$title_id" =~ ^[A-Z]{4}[0-9]{5}$ ]] || die "the title id '$title_id' must be four capital letters and five digits"
[[ -z "$dump_frames" || "$dump_frames" =~ ^[0-9]+(,[0-9]+)*$ ]] || die "--dump-frames takes frame numbers separated by commas"

export VITASDK="${VITASDK:-/usr/local/vitasdk}"
[ -x "$VITASDK/bin/arm-vita-eabi-gcc" ] || die "no VitaSDK in $VITASDK"
export PATH="$VITASDK/bin:$PATH"
for tool in vita-elf-create vita-make-fself vita-mksfoex vita-pack-vpk; do
  command -v "$tool" >/dev/null || die "no $tool in $VITASDK/bin"
done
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
features="$(console_features Vita "$features")"
supported='world|partition|components|nav|box2d|box3d|net|net-http|sync|sync-transport'
unsupported="$(printf '%s\n' "${features//,/$'\n'}" | grep -vxE "($supported)?" | paste -sd, - || true)"
[ -z "$unsupported" ] || die "the Vita build has no $unsupported (it has ${supported//|/, })"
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

target=armv7-sony-vita-newlibeabihf
export CC_armv7_sony_vita_newlibeabihf="$VITASDK/bin/arm-vita-eabi-gcc"
export AR_armv7_sony_vita_newlibeabihf="$VITASDK/bin/arm-vita-eabi-ar"
export CFLAGS_armv7_sony_vita_newlibeabihf="-mcpu=cortex-a9 -mfpu=neon -mfloat-abi=hard -mthumb -Wno-incompatible-pointer-types"
export EMBER_VITA_DUMP_FRAMES="$dump_frames"

ring_rev=584e9f16ed70a591cc549c1caea3a9e470d5c44c
ring=()
if [[ ",$features," =~ ,(net|net-http|sync|sync-transport), ]]; then
  lock="$work/Cargo.lock"
  ring=(--config "resolver.lockfile-path=\"$lock\""
    --config 'patch.crates-io.ring.git="https://github.com/briansmith/ring"' --config "patch.crates-io.ring.rev=\"$ring_rev\"")
  if [ ! "$lock" -nt "$root/Cargo.lock" ] || ! grep -q "rev=$ring_rev" "$lock"; then
    step "ring: briansmith/ring $ring_rev in $lock"
    cp "$root/Cargo.lock" "$lock"
    (cd "$root" && cargo "+$console_nightly" update -q "${ring[@]}" -p ring)
  fi
fi

cargo_args=(build --locked "${ring[@]}" -p ember-vita --no-default-features --target "$target" -Zbuild-std=std,panic_abort)
[ -z "$features" ] || cargo_args+=(--features "$features")
if [ "$release" = 1 ]; then
  cargo_profile=release
  cargo_args+=(--release)
  export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
  export CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_PANIC=abort
else
  cargo_profile=debug
fi
step "engine: cargo +$console_nightly build -p ember-vita --no-default-features${features:+ --features $features} ($cargo_profile)"
(cd "$root" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" EMBER_LINKED_SCRIPT="$script" cargo "+$console_nightly" "${cargo_args[@]}")
elf="${CARGO_TARGET_DIR:-$root/target}/$target/$cargo_profile/ember-vita.elf"
[ -f "$elf" ] || die "cargo did not produce $elf"
cp "$elf" "$work/$name.elf"

step "eboot.bin: vita-elf-create, vita-make-fself"
vita-elf-create "$work/$name.elf" "$work/$name.velf" >/dev/null
vita-make-fself -c "$work/$name.velf" "$work/eboot.bin" >/dev/null
title="$project_label"
vita-mksfoex -s TITLE_ID="$title_id" "$title" "$work/param.sfo"

pack=(-s "$work/param.sfo" -b "$work/eboot.bin")
staged="$work/app0"
rm -rf "$staged"
mkdir -p "$staged"
if [ "${#asset_roots[@]}" -gt 0 ]; then
  python3 "$engine/tools/player-assets.py" --out "$staged" "${asset_roots[@]}"
  step "assets: $(find "$staged" -type f | wc -l | tr -d ' ') file(s) from ${asset_roots[*]}"
fi
cp "$project_file" "$staged/project.emproj"
[ ! -f "$work/THIRD_PARTY_NOTICES" ] || cp "$work/THIRD_PARTY_NOTICES" "$staged/THIRD_PARTY_NOTICES"
if [ -n "${EMBER_VITA_ICON:-}" ]; then
  [ -f "$EMBER_VITA_ICON" ] || die "no icon $EMBER_VITA_ICON"
  mkdir -p "$staged/sce_sys"
  cp "$EMBER_VITA_ICON" "$staged/sce_sys/icon0.png"
fi
while IFS= read -r file; do
  pack+=(-a "$staged/$file=$file")
done < <(cd "$staged" && find . -type f | sed 's|^\./||' | sort)
step "vpk: $title ($title_id)"
vpk="$out/$name.vpk"
rm -f "$vpk"
vita-pack-vpk "${pack[@]}" "$vpk" >/dev/null
echo "==> $vpk ($(du -h "$vpk" | cut -f1))"
