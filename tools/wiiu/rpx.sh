#!/usr/bin/env bash
set -euo pipefail
: "${DEVKITPRO:?set DEVKITPRO to the devkitPro root}"
bin="${DEVKITPPC:-$DEVKITPRO/devkitPPC}/bin"
tmp="$(mktemp -t wiiu-rpx.XXXXXX)"
trap 'rm -f "$tmp"' EXIT
"$bin/powerpc-eabi-objcopy" -R .note.GNU-stack "$1" "$tmp"
"$DEVKITPRO/tools/bin/elf2rpl" "$tmp" "$2"
