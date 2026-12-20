#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../consoles.sh
. "$here/../consoles.sh"
ver=0.2.191
console_require_nightly
lib="$(rustc "+$console_nightly" --print sysroot)/lib/rustlib/src/rust/library"
grep -A1 '^name = "libc"$' "$lib/Cargo.lock" | grep -q "\"$ver\"" ||
  { echo "libc.patch is for libc $ver; std in $lib uses another version" >&2; exit 1; }

R="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/wiiu-rust"
rm -rf "$R"
mkdir -p "$R/library"
for e in "$lib"/* "$lib"/.cargo; do ln -s "$e" "$R/library/$(basename "$e")"; done
rm "$R/library/Cargo.toml" "$R/library/Cargo.lock"
cp "$lib/Cargo.toml" "$lib/Cargo.lock" "$R/library/"
printf "libc = { path = '%s' }\n" "$R/libc" >> "$R/library/Cargo.toml"
cp -R "$lib/vendor/libc-$ver" "$R/libc"
patch -s -d "$R/libc" -p1 < "$here/libc.patch"
rm "$R/library/std"
cp -R "$lib/std" "$R/library/std"
patch -s -d "$R/library" -p1 < "$here/std.patch"
echo "std overlay in $R"
