#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'USAGE'
Compiles targets/wiiu/shim/render3d.vert and render3d.frag into render3d.gsh with CafeGLSL's glslcompiler
(1.0.0-rc1 or later; CAFEGLSL, else glslcompiler on PATH).

  tools/wiiu/shaders.sh           rewrite the committed render3d.gsh
  tools/wiiu/shaders.sh --check   fail when the committed render3d.gsh differs from what its sources compile to
USAGE
  exit "${1:-0}"
}

check=0
case "${1:-}" in
  "") ;;
  --check) check=1 ;;
  -h|--help) usage 0 ;;
  *) echo "shaders.sh: unknown argument '$1'" >&2; usage 2 ;;
esac

shim="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../targets/wiiu/shim" && pwd)"
compiler="${CAFEGLSL:-$(command -v glslcompiler || true)}"
[ -x "$compiler" ] || { echo "shaders.sh: no CafeGLSL compiler (set CAFEGLSL or put glslcompiler on PATH)" >&2; exit 1; }
out="$(mktemp "$shim/render3d.gsh.XXXXXX")"
trap 'rm -f "$out"' EXIT
"$compiler" --uniform-mode register -vs "$shim/render3d.vert" -ps "$shim/render3d.frag" -o "$out"
if [ "$check" = 1 ]; then
  cmp -s "$out" "$shim/render3d.gsh" ||
    { echo "shaders.sh: render3d.gsh is stale; run tools/wiiu/shaders.sh and commit the result" >&2; exit 1; }
  exit 0
fi
chmod 644 "$out"
mv "$out" "$shim/render3d.gsh"
