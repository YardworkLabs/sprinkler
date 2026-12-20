#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

usage() {
  cat <<'USAGE'
Builds a Nintendo Switch homebrew NRO of a Rust std binary with devkitA64 and libnx.

  tools/switch/build-std-nro.sh <cargo package dir> <bin name> [--out dir]

The binary builds in release (opt-level s, fat LTO, panic=abort) with a std built from the patched
sources of tools/switch/setup.sh, and links through devkitA64 gcc with libnx and the std shim of
targets/switch/shim/std.c. Games build with tools/switch/build-nro.sh.
A romfs/ folder next to Cargo.toml goes into the NRO. --out is where <bin name>.nro goes
(default <package dir>/out/switch). EMBER_SWITCH_TITLE and EMBER_SWITCH_AUTHOR set the NACP.
Needs DEVKITPRO (devkitA64, libnx, switch-tools) and the nightly tools/consoles.sh names, with rust-src.
USAGE
  exit "${1:-0}"
}

die() { echo "build-std-nro.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ $# -ge 2 ] || usage 2
package="$(realpath "$1")"
name="$2"
shift 2
out="$package/out/switch"
while [ $# -gt 0 ]; do
  case "$1" in
    --out) mkdir -p "${2:?--out needs a directory}"; out="$(realpath "$2")"; shift 2 ;;
    -h|--help) usage 0 ;;
    *) echo "build-std-nro.sh: unknown argument '$1'" >&2; usage 2 ;;
  esac
done
[ -f "$package/Cargo.toml" ] || die "no Cargo.toml in $package"

# shellcheck source=../consoles.sh
. "$here/../consoles.sh"
[ -n "${DEVKITPRO:-}" ] || die "DEVKITPRO is not set (devkitA64 and libnx)"
export PATH="$DEVKITPRO/devkitA64/bin:$DEVKITPRO/tools/bin:$PATH"
for tool in aarch64-none-elf-gcc aarch64-none-elf-ar elf2nro nacptool; do
  command -v "$tool" >/dev/null || die "no $tool in $DEVKITPRO/devkitA64/bin or $DEVKITPRO/tools/bin"
done
console_require_nightly
std_sources="$("$here/setup.sh")" || die "could not prepare std's sources (tools/switch/setup.sh)"

work="$out/build"
mkdir -p "$work"
cflags="-march=armv8-a+crc+crypto -mtune=cortex-a57 -mtp=soft -fPIE -ffunction-sections -fdata-sections -D__SWITCH__"
# shellcheck disable=SC2086
aarch64-none-elf-gcc $cflags -O2 -Wall -isystem "$DEVKITPRO/libnx/include" -c "$here/../../targets/switch/shim/std.c" -o "$work/std-shim.o"

export CC_aarch64_switch=aarch64-none-elf-gcc AR_aarch64_switch=aarch64-none-elf-ar
export CFLAGS_aarch64_switch="$cflags -isystem $DEVKITPRO/libnx/include"
link_args=("-specs=$DEVKITPRO/libnx/switch.specs" "-L$DEVKITPRO/libnx/lib" "$work/std-shim.o"
  "-Wl,--wrap=pthread_attr_setstacksize")
rustflags="${CARGO_ENCODED_RUSTFLAGS:-}"
for arg in "${link_args[@]}"; do rustflags="${rustflags:+$rustflags$'\x1f'}-Clink-arg=$arg"; done

step "$name: cargo +$console_nightly build --release --bin $name for aarch64-switch"
(cd "$package" && __CARGO_TESTS_ONLY_SRC_ROOT="$std_sources" CARGO_ENCODED_RUSTFLAGS="$rustflags" \
  CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_OPT_LEVEL=s \
  CARGO_PROFILE_RELEASE_PANIC=abort cargo "+$console_nightly" build --release --bin "$name" \
  --target "$here/aarch64-switch.json" -Zbuild-std=std,panic_abort -Zjson-target-spec)
target_dir="${CARGO_TARGET_DIR:-}"
[ -n "$target_dir" ] || target_dir="$(cd "$package" && cargo "+$console_nightly" metadata --format-version 1 --no-deps |
  python3 -I -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')" || die "cargo metadata failed in $package"
elf="$target_dir/aarch64-switch/release/$name.elf"
[ -f "$elf" ] || die "cargo did not produce $elf"
cp "$elf" "$work/$name.elf"

nacptool --create "${EMBER_SWITCH_TITLE:-$name}" "${EMBER_SWITCH_AUTHOR:-Ember}" "1.0.0" "$work/$name.nacp" >/dev/null
nro_args=("--nacp=$work/$name.nacp" "--icon=$DEVKITPRO/libnx/default_icon.jpg")
[ ! -d "$package/romfs" ] || nro_args+=("--romfsdir=$package/romfs")
elf2nro "$work/$name.elf" "$out/$name.nro" "${nro_args[@]}" >/dev/null
echo "==> $out/$name.nro ($(du -h "$out/$name.nro" | cut -f1))"
