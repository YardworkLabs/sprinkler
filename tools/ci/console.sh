#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

usage() {
  cat <<'USAGE'
Builds a console shell for its console the way tools/<console>/build-*.sh does, without a game: once with no
features and once with the features its code switches on, in release at opt-level s without LTO.

  tools/ci/console.sh 3ds|psp|vita|switch|wii|gamecube|wiiu|nds

The 3DS, PSP, Vita and Switch link the game's C# script into the executable, so they build the library against an
empty script archive. The Wii, GameCube and Wii U link without a script: they build the ELF and convert it. The DS has
no shell: it builds the host's test ROM in every scene mode and frame rate, without networking.
Needs what the console's build script needs (DEVKITPRO, VITASDK, or PSPDEV and PSP_O32) and the tools/consoles.sh
nightly with rust-src.
USAGE
  exit "${1:-0}"
}

case "${1:-}" in
  3ds | psp | vita | switch | wii | gamecube | wiiu | nds) console="$1" ;;
  -h | --help) usage 0 ;;
  *) usage 2 ;;
esac

# shellcheck source=../consoles.sh
. "$root/tools/consoles.sh"

die() { echo "console.sh: $*" >&2; exit 1; }
step() { echo "==> $*"; }

console_require_nightly
target_dir="${CARGO_TARGET_DIR:-$root/target}"
work="$target_dir/ci/$console"
mkdir -p "$work"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_PANIC=abort

# Only rewritten when missing, so that the build scripts that watch it do not run again.
script="$work/Stub.a"
[ -f "$script" ] || printf '!<arch>\n' >"$script"
[ -f "$work/Stub.linkargs" ] || : >"$work/Stub.linkargs"

# build <features> <cargo arguments>: one build with no features and one with these.
build() {
  local features="$1" leg
  shift
  for leg in "" "$features"; do
    step "cargo +$console_nightly build $*${leg:+ --features $leg}"
    (cd "$root" && CARGO_TARGET_DIR="$target_dir" cargo "+$console_nightly" build --locked --release \
      --no-default-features ${leg:+--features "$leg"} "$@")
  done
}

case "$console" in
  3ds)
    : "${DEVKITPRO:?set DEVKITPRO to the devkitPro folder with devkitARM and libctru}"
    export DEVKITARM="${DEVKITARM:-$DEVKITPRO/devkitARM}"
    export PATH="$DEVKITARM/bin:$DEVKITPRO/tools/bin:$PATH"
    spec="$work/armv6k-nintendo-3ds.json"
    rustc "+$console_nightly" -Z unstable-options --print target-spec-json --target armv6k-nintendo-3ds |
      python3 -c 'import json, sys; s = json.load(sys.stdin); s["max-atomic-width"] = 64; json.dump(s, sys.stdout, indent=2)' >"$spec.new"
    if cmp -s "$spec.new" "$spec"; then rm "$spec.new"; else mv "$spec.new" "$spec"; fi
    export CC_armv6k_nintendo_3ds="$DEVKITARM/bin/arm-none-eabi-gcc" AR_armv6k_nintendo_3ds="$DEVKITARM/bin/arm-none-eabi-ar"
    export CFLAGS_armv6k_nintendo_3ds="-march=armv6k -mtune=mpcore -mfloat-abi=hard -mtp=soft -mword-relocations -D__3DS__ -Wno-incompatible-pointer-types"
    EMBER_LINKED_SCRIPT="$script" build render3d,box3d,replay,net,sync,groups,parties,realm,indexed-textures,animation-lz4 \
      -p ember-3ds --lib --target "$spec" -Zjson-target-spec -Zbuild-std=std,panic_abort
    ;;
  psp)
    : "${PSP_O32:?set PSP_O32 to the o32 sysroot}" "${PSPDEV:?set PSPDEV to the pspdev installation}"
    export PATH="$PSP_O32/bin:$PSPDEV/bin:$PATH"
    psp_rust="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/psp-rust"
    [ "$(cat "$psp_rust/stamp" 2>/dev/null)" = "$("$root/tools/psp/build-std.sh" --stamp)" ] ||
      "$root/tools/psp/build-std.sh" >/dev/null || die "could not prepare std's sources (tools/psp/build-std.sh)"
    export CC_mipsel_psp_o32="$PSP_O32/bin/psp-o32-clang" CXX_mipsel_psp_o32="$PSP_O32/bin/psp-o32-clang++"
    export AR_mipsel_psp_o32=psp-ar CFLAGS_mipsel_psp_o32="-I$PSP_O32/psp/sdk/include"
    EMBER_LINKED_SCRIPT="$script" __CARGO_TESTS_ONLY_SRC_ROOT="$psp_rust/library" build render3d,box3d \
      -p ember-psp --lib --target "$psp_rust/mipsel-psp-o32.json" -Zjson-target-spec -Zbuild-std=std,panic_abort
    ;;
  vita)
    export VITASDK="${VITASDK:-/usr/local/vitasdk}"
    export PATH="$VITASDK/bin:$PATH"
    export CC_armv7_sony_vita_newlibeabihf="$VITASDK/bin/arm-vita-eabi-gcc" AR_armv7_sony_vita_newlibeabihf="$VITASDK/bin/arm-vita-eabi-ar"
    export CFLAGS_armv7_sony_vita_newlibeabihf="-mcpu=cortex-a9 -mfpu=neon -mfloat-abi=hard -mthumb -Wno-incompatible-pointer-types"
    EMBER_LINKED_SCRIPT="$script" build render3d,box3d \
      -p ember-vita --lib --target armv7-sony-vita-newlibeabihf -Zbuild-std=std,panic_abort
    ;;
  switch)
    export DEVKITPRO="${DEVKITPRO:-/opt/devkitpro}"
    export PATH="$DEVKITPRO/devkitA64/bin:$DEVKITPRO/tools/bin:$PATH"
    [ -f "$DEVKITPRO/portlibs/switch/lib/libEGL.a" ] || die "no Mesa in $DEVKITPRO/portlibs/switch (dkp-pacman -S switch-mesa)"
    # setup.sh patches the engine's ring from the registry, so the sources must be there first.
    (cd "$root" && cargo "+$console_nightly" fetch --locked)
    std_sources="$("$root/tools/switch/setup.sh")" || die "could not prepare std's sources (tools/switch/setup.sh)"
    cache="$(dirname "$std_sources")"
    flags="-march=armv8-a+crc+crypto -mtune=cortex-a57 -mtp=soft -fPIE -ffunction-sections -fdata-sections -D__SWITCH__ -isystem $DEVKITPRO/libnx/include"
    export CC_aarch64_switch=aarch64-none-elf-gcc CXX_aarch64_switch=aarch64-none-elf-g++ AR_aarch64_switch=aarch64-none-elf-ar
    export CFLAGS_aarch64_switch="$flags" CXXFLAGS_aarch64_switch="$flags"
    export CARGO_ENCODED_RUSTFLAGS="--cfg"$'\x1f'"gles"$'\x1f'"--cfg"$'\x1f'"getrandom_backend=\"custom\""
    lock="$work/Cargo.lock"
    patches=(--config "resolver.lockfile-path=\"$lock\""
      --config "patch.crates-io.libc.path=\"$cache/libc\"" --config "patch.crates-io.ring.path=\"$cache/ring\"")
    cp "$root/Cargo.lock" "$lock"
    (cd "$root" && cargo "+$console_nightly" update -q "${patches[@]}" -p libc -p ring)
    EMBER_LINKED_SCRIPT="$script" __CARGO_TESTS_ONLY_SRC_ROOT="$std_sources" build linked,box3d,net \
      "${patches[@]}" -p ember-switch --lib --target "$root/tools/switch/aarch64-switch.json" -Zjson-target-spec -Zbuild-std=std,panic_abort
    ;;
  wii | gamecube)
    : "${DEVKITPRO:?set DEVKITPRO to the devkitPro folder with devkitPPC and libogc}"
    export DEVKITPPC="${DEVKITPPC:-$DEVKITPRO/devkitPPC}"
    export PATH="$DEVKITPPC/bin:$DEVKITPRO/tools/bin:$PATH"
    std_sources="$("$root/tools/wii/setup.sh")" || die "could not prepare std's sources (tools/wii/setup.sh)"
    if [ "$console" = wii ]; then
      spec=ppc-wii machine=-mrvl std_features=()
    else
      spec=ppc-gc machine=-mogc std_features=(-Zbuild-std-features=optimize_for_size)
      export CARGO_PROFILE_RELEASE_OPT_LEVEL=z
    fi
    export "CC_${spec//-/_}=powerpc-eabi-gcc" "AR_${spec//-/_}=powerpc-eabi-ar"
    export "CFLAGS_${spec//-/_}=$machine -mcpu=750 -meabi -mhard-float -ffunction-sections -fdata-sections"
    __CARGO_TESTS_ONLY_SRC_ROOT="$std_sources" build render3d,box3d \
      -p ember-wii --bin ember-wii --target "$root/tools/wii/$spec.json" -Zjson-target-spec -Zbuild-std=std,panic_abort \
      ${std_features[@]+"${std_features[@]}"}
    elf2dol "$target_dir/$spec/release/ember-wii.elf" "$work/boot.dol" >/dev/null
    step "$work/boot.dol"
    ;;
  wiiu)
    # shellcheck source=../wiiu/env.sh
    . "$root/tools/wiiu/env.sh"
    [ -d "$__CARGO_TESTS_ONLY_SRC_ROOT/std" ] || "$root/tools/wiiu/setup.sh" >/dev/null ||
      die "could not prepare std's sources (tools/wiiu/setup.sh)"
    export CC_ppc_wiiu=powerpc-eabi-gcc AR_ppc_wiiu=powerpc-eabi-ar
    export CFLAGS_ppc_wiiu="-mcpu=750 -meabi -mhard-float -ffunction-sections -fdata-sections -fno-PIC"
    build render3d,box3d \
      -p ember-wiiu --bin ember-wiiu --target "$root/tools/wiiu/ppc-wiiu.json" -Zjson-target-spec -Zbuild-std=std,panic_abort
    "$root/tools/wiiu/rpx.sh" "$target_dir/ppc-wiiu/release/ember-wiiu.elf" "$work/ember-wiiu.rpx"
    step "$work/ember-wiiu.rpx"
    ;;
  nds)
    : "${DEVKITPRO:?set DEVKITPRO to the devkitPro folder with devkitARM, libnds and calico}"
    python3 -c 'import PIL' 2>/dev/null || die "no Pillow for python3 (install python3-pil or pip install pillow)"
    export PATH="$DEVKITPRO/tools/bin:$PATH"
    for scene in 0 1 software direct; do
      for half_rate in 0 1; do
        step "tools/nds/build.sh --test with NDS_SCENE=$scene NDS_HALF_RATE=$half_rate"
        NDS_SCENE="$scene" NDS_HALF_RATE="$half_rate" "$root/tools/nds/build.sh" "$work/$scene-$half_rate" --test
      done
    done
    ;;
esac
