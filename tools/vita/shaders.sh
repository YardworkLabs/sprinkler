#!/usr/bin/env bash
set -euo pipefail

mode=write
case "${1:-}" in
	"") ;;
	--check) mode=check ;;
	*) echo "usage: tools/vita/shaders.sh [--check]" >&2; exit 2 ;;
esac

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
shim="$root/targets/vita/shim"
patches="$root/tools/vita/open-shacc"
shacc_repo=https://github.com/git-effl/open-shacc
shacc_rev=905724ed412b2c107ef2904a6d79022bc0d42340

build_compiler() {
	local patch_files=("$patches"/*.patch)
	[ -e "${patch_files[0]}" ] || { echo "shaders.sh: no open-shacc patches in $patches" >&2; exit 1; }
	local stamp
	stamp="$shacc_rev-$(cat "${patch_files[@]}" | sha256sum | cut -c1-16)"
	local dir="${OPEN_SHACC_CACHE:-${CARGO_TARGET_DIR:-$root/target}/open-shacc}/$stamp"
	if [ ! -x "$dir/build/open-shacc-cli" ]; then
		rm -rf "$dir"
		mkdir -p "$dir"
		git -C "$dir" init -q src
		git -C "$dir/src" fetch -q --depth 1 "$shacc_repo" "$shacc_rev"
		git -C "$dir/src" checkout -q FETCH_HEAD
		git -C "$dir/src" apply "${patch_files[@]}"
		cmake -S "$dir/src" -B "$dir/build" -DCMAKE_BUILD_TYPE=Release -DOPEN_SHACC_BUILD_SHARED=OFF -DOPEN_SHACC_BUILD_TESTS=OFF >/dev/null
		cmake --build "$dir/build" --target open-shacc-cli -j >/dev/null
	fi
	echo "$dir/build/open-shacc-cli"
}

compiler="${OPEN_SHACC:-$(build_compiler)}"
[ -x "$compiler" ] || { echo "shaders.sh: $compiler is not executable" >&2; exit 1; }
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

compile() {
	"$compiler" "$1" -o "$work/$2" > "$work/log" 2>&1 || { cat "$work/log" >&2; exit 1; }
	local counts temps constants
	counts="$(sed -n 's/.*Allocated registers: \([0-9]*\) temps, \([0-9]*\) constants.*/\1 \2/p' "$work/log")"
	[ -n "$counts" ] || { echo "shaders.sh: the compiler printed no register counts for $2" >&2; exit 1; }
	read -r temps constants <<<"$counts"
	if [ "$temps" -gt 80 ] || [ "$constants" -gt 124 ]; then
		echo "shaders.sh: $2 needs $temps temporaries (80 at most) and $constants uniform registers (124 at most)" >&2
		exit 1
	fi
}

compile "$shim/render3d_v.cg" render3d_v.gxp
for tone in 0 1 2 3; do
	{ echo "#define TONE_MAP $tone"; cat "$shim/render3d_f.cg"; } > "$work/render3d_f$tone.cg"
	compile "$work/render3d_f$tone.cg" "render3d_f$tone.gxp"
done

if [ "$mode" = check ]; then
	stale=0
	for gxp in "$work"/*.gxp; do
		cmp -s "$gxp" "$shim/$(basename "$gxp")" || { echo "shaders.sh: targets/vita/shim/$(basename "$gxp") differs from its source" >&2; stale=1; }
	done
	exit "$stale"
fi
for gxp in "$work"/*.gxp; do
	chmod 644 "$gxp"
	mv "$gxp" "$shim/"
done
