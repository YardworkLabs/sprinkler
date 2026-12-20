#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../consoles.sh
. "$here/../consoles.sh"

die() { echo "build-std.sh: $*" >&2; exit 1; }

[ -n "${PSP_O32:-}" ] || die "PSP_O32 is not set (the o32 sysroot)"
O32="$(cd "$PSP_O32" && pwd -P)"
stamp() {
  { echo "$console_nightly"; echo "$O32"; cat "$here/build-std.sh" "$here/libc.patch" "$here/unwind-stub.c"; } | sha256sum | cut -d' ' -f1
}
if [ "${1:-}" = --stamp ]; then
  stamp
  exit 0
fi
[ -n "${PSPDEV:-}" ] || die "PSPDEV is not set (the pspdev installation)"
SYS="$O32/psp"
for file in bin/psp-o32-clang bin/psp-o32-link psp/lib/o32-prx.specs psp/sdk/lib/linkfile.prx psp/sdk/lib/prxexports.o; do
  [ -e "$O32/$file" ] || die "no $file in $O32 (build the sysroot with eng/embedded/psp/build-o32-sysroot.sh from GerardSmit/runtimelab)"
done
export PATH="$PSPDEV/bin:$PATH"
command -v psp-ar >/dev/null || die "no psp-ar in $PSPDEV/bin"

ver=0.2.191
console_require_nightly
lib="$(rustc "+$console_nightly" --print sysroot)/lib/rustlib/src/rust/library"
grep -A1 '^name = "libc"$' "$lib/Cargo.lock" | grep -q "\"$ver\"" ||
  die "libc.patch is for libc $ver; std in $lib uses another version"

R="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/psp-rust"
rm -rf "$R"
mkdir -p "$R/library" "$R/lib"
for e in "$lib"/* "$lib"/.cargo; do ln -s "$e" "$R/library/$(basename "$e")"; done
rm "$R/library/Cargo.toml" "$R/library/Cargo.lock"
cp "$lib/Cargo.toml" "$lib/Cargo.lock" "$R/library/"
printf "libc = { path = '%s' }\n" "$R/libc" >> "$R/library/Cargo.toml"
cp -R "$lib/vendor/libc-$ver" "$R/libc"
patch -s -d "$R/libc" -p1 < "$here/libc.patch"

"$O32/bin/psp-o32-clang" -O2 -Wall -Wno-unused-parameter -c "$here/unwind-stub.c" -o "$R/lib/unwind-stub.o"
psp-ar rcs "$R/lib/libunwind_stub.a" "$R/lib/unwind-stub.o"
rm "$R/lib/unwind-stub.o"

cat > "$R/mipsel-psp-o32.json" <<EOF
{
  "arch": "mips",
  "cpu": "mips2",
  "features": "+single-float,+noabicalls",
  "llvm-target": "mipsel-sony-psp",
  "llvm-abiname": "o32",
  "llvm-args": ["-mno-check-zero-division"],
  "data-layout": "e-m:m-p:32:32-i8:8:32-i16:16:32-i64:64-n32-S64",
  "target-endian": "little",
  "target-pointer-width": 32,
  "target-c-int-width": 32,
  "os": "vita",
  "env": "newlib",
  "vendor": "sony",
  "target-family": ["unix"],
  "relocation-model": "static",
  "executables": true,
  "dynamic-linking": false,
  "exe-suffix": ".elf",
  "has-thread-local": false,
  "max-atomic-width": 64,
  "atomic-cas": true,
  "panic-strategy": "abort",
  "crt-objects-fallback": "false",
  "no-default-libraries": false,
  "linker": "$O32/bin/psp-o32-link",
  "linker-flavor": "gnu-cc",
  "pre-link-args": {
    "gnu-cc": [
      "-specs=$SYS/lib/o32-prx.specs",
      "-Wl,-q",
      "-Wl,-T,$SYS/sdk/lib/linkfile.prx",
      "-Wl,-zmax-page-size=128",
      "$SYS/sdk/lib/prxexports.o"
    ]
  },
  "post-link-args": { "gnu-cc": ["-L$R/lib", "-lunwind_stub"] },
  "metadata": {
    "description": "PSP with the o32 ABI on pspdev newlib",
    "std": true,
    "tier": 3,
    "standard_library_support": { "default": ["core", "alloc", "std"], "supported": ["core", "alloc", "std"] }
  }
}
EOF
stamp > "$R/stamp"
echo "std for the PSP in $R"
