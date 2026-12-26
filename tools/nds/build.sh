#!/usr/bin/env bash
set -euo pipefail
: "${DEVKITPRO:?set DEVKITPRO}"
export PATH="$DEVKITPRO/devkitARM/bin:$PATH"
source_dir=$(cd "$(dirname "$0")" && pwd)
mkdir -p "${1:?pass an output directory}"
cd "$1"
fail() { echo "build.sh: $*" >&2; exit 1; }

build_net() {
    local crate toolchain=${NDS_RUST_TOOLCHAIN:-nightly} target=armv5te-none-eabi sysroot targets
    local features=(--no-default-features)
    crate=$(cd "$source_dir/../../crates/ember-nds-net" && pwd)
    if [[ ${NDS_NET_RESOLVER:-0} == 1 ]]; then features=(); fi
    command -v rustup >/dev/null ||
        fail "NDS_NET=1 needs rustup and cargo on PATH (https://rustup.rs); build with NDS_NET=0 to leave networking out"
    command -v cargo >/dev/null || fail "NDS_NET=1 needs cargo on PATH"
    rustup run "$toolchain" rustc --version >/dev/null 2>&1 ||
        fail "the Rust toolchain '$toolchain' is not installed: rustup toolchain install $toolchain --component rust-src (or set NDS_RUST_TOOLCHAIN)"
    targets=$(rustup run "$toolchain" rustc --print target-list | tr -d '\r')
    grep -qx "$target" <<<"$targets" ||
        fail "rustc '$toolchain' does not know the $target target; set NDS_RUST_TOOLCHAIN to a newer nightly"
    sysroot=$(rustup run "$toolchain" rustc --print sysroot | tr -d '\r')
    if command -v cygpath >/dev/null; then sysroot=$(cygpath -u "$sysroot"); fi
    [[ -d "$sysroot/lib/rustlib/src/rust/library/core" ]] ||
        fail "the toolchain '$toolchain' lacks rust-src, which -Z build-std needs: rustup component add rust-src --toolchain $toolchain"
    (cd "$crate" && cargo "+$toolchain" build -Z build-std=core,alloc --target "$target" --release ${features[@]+"${features[@]}"}) ||
        fail "the Rust build in $crate failed (see the cargo output above)"
    cp "${CARGO_TARGET_DIR:-$crate/target}/$target/release/libember_nds_net.a" libember_nds_net.a
    net_include=$crate
}

python3 "$source_dir/tables.py" > tables.h
flags=(-mcpu=arm946e-s -mfloat-abi=soft -marm -specs="$DEVKITPRO/calico/share/ds9.specs"
       -Os -ffunction-sections -fdata-sections -DDS -D__NDS__ -DARM9 -Wall -Werror
       -I. -I"$DEVKITPRO/libnds/include" -I"$DEVKITPRO/calico/include")
if [[ ${NDS_HALF_RATE:-0} == 1 ]]; then flags+=(-DNDS_HALF_RATE); fi
net_libs=()
if [[ ${NDS_NET:-0} == 1 ]]; then
    build_net
    flags+=(-I"$net_include")
    net_libs=(libember_nds_net.a -ldswifi9)
fi
arm-none-eabi-gcc "${flags[@]}" -c "$source_dir/host.c" -o ember-nds.o
rm -f ember-nds.a
if [[ ${NDS_NET:-0} == 1 ]]; then
    printf 'create ember-nds.a\naddmod ember-nds.o\naddlib libember_nds_net.a\nsave\nend\n' | arm-none-eabi-ar -M
    arm-none-eabi-ranlib ember-nds.a
else
    arm-none-eabi-ar rcs ember-nds.a ember-nds.o
fi
if [[ ${2:-} == --test ]]; then
    mkdir -p test-rom
    python3 "$source_dir/test_cook.py" test-rom
    map=()
    if [[ ${NDS_NET:-0} == 1 ]]; then map=(-Wl,-Map=test.map); fi
    arm-none-eabi-gcc "${flags[@]}" "$source_dir/test_host.c" -Wl,--gc-sections ${map[@]+"${map[@]}"} \
        -L"$DEVKITPRO/libnds/lib" -L"$DEVKITPRO/calico/lib" ${net_libs[@]+"${net_libs[@]}"} \
        -lfat -lnds9 -lcalico_ds9 -lm -o test.elf
    if [[ ${NDS_NET:-0} == 1 ]]; then arm-none-eabi-size test.elf; fi
    ndstool -c test.nds -9 test.elf -7 "$DEVKITPRO/calico/bin/ds7_maine.elf" -d test-rom
    if [[ -n ${NDS_NET_JOIN:-} ]]; then
        [[ ${NDS_NET:-0} == 1 ]] || fail "NDS_NET_JOIN needs NDS_NET=1"
        [[ $NDS_NET_JOIN != *[\"\\]* ]] || fail "NDS_NET_JOIN must not contain quotes or backslashes"
        arm-none-eabi-gcc "${flags[@]}" "-DNDS_NET_JOIN=\"$NDS_NET_JOIN\"" "$source_dir/test_host.c" -Wl,--gc-sections \
            -L"$DEVKITPRO/libnds/lib" -L"$DEVKITPRO/calico/lib" "${net_libs[@]}" \
            -lfat -lnds9 -lcalico_ds9 -lm -o join.elf
        ndstool -c join.nds -9 join.elf -7 "$DEVKITPRO/calico/bin/ds7_maine.elf" -d test-rom
    fi
fi
