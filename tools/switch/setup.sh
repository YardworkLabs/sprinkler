#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=../consoles.sh
. "$here/../consoles.sh"
cache="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/switch"
libc_version=0.2.191
ring_version=0.17.14

die() { echo "setup.sh: $*" >&2; exit 1; }
sha() { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi; }

console_require_nightly
lib="$(rustc "+$console_nightly" --print sysroot)/lib/rustlib/src/rust/library"
grep -A1 '^name = "libc"$' "$lib/Cargo.lock" | grep -q "\"$libc_version\"" ||
  die "libc.patch is for libc $libc_version; std in $lib uses another version"

# The engine's ring, for patch.crates-io. Scripts that never build the engine do not need it.
ring="$(find "${CARGO_HOME:-$HOME/.cargo}/registry/src" -maxdepth 2 -type d -name "ring-$ring_version" 2>/dev/null | head -n 1)"

stamp="$( { rustc "+$console_nightly" -vV; cat "$here/libc.patch" "$here/rust-src.patch" "$here/ring.patch"; } | sha | cut -d' ' -f1)"
if [ "$(cat "$cache/stamp" 2>/dev/null)" != "$stamp" ] || { [ -n "$ring" ] && [ ! -d "$cache/ring" ]; }; then
  rm -rf "$cache/library" "$cache/libc" "$cache/ring" "$cache/stamp"
  mkdir -p "$cache/library"
  for entry in "$lib"/* "$lib"/.cargo; do [ -e "$entry" ] || continue; ln -s "$entry" "$cache/library/$(basename "$entry")"; done
  # Copies, not links: the patch must not write into the toolchain.
  rm "$cache/library/Cargo.toml" "$cache/library/Cargo.lock" "$cache/library/std"
  cp "$lib/Cargo.toml" "$lib/Cargo.lock" "$cache/library/"
  cp -R "$lib/std" "$cache/library/std"
  patch -s -d "$cache/library" -p1 < "$here/rust-src.patch" || die "rust-src.patch does not apply to $lib"
  cp -R "$lib/vendor/libc-$libc_version" "$cache/libc"
  patch -s -d "$cache/libc" -p1 < "$here/libc.patch" || die "libc.patch does not apply to libc $libc_version"
  if [ -n "$ring" ]; then
    cp -R "$ring" "$cache/ring"
    patch -s -d "$cache/ring" -p1 < "$here/ring.patch" || die "ring.patch does not apply to ring $ring_version"
  fi
  echo "$stamp" > "$cache/stamp"
fi
echo "$cache/library"
