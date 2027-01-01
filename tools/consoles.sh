console_nightly=nightly-2026-12-15
console_network_features='net|net-http|sync|sync-transport|groups|instances|parties|realm'

project_show() {
  if [ -n "${EMBER:-}" ]; then "$EMBER" project show "$@"
  else (cd "$engine" && cargo run -q --locked -p ember -- project show "$@")
  fi
}

console_copy_project() {
  . "$engine/tools/player-project.sh"
  copy_player_project "$@"
}

console_require_nightly() {
  local sysroot
  sysroot="$(rustc "+$console_nightly" --print sysroot 2>/dev/null)" ||
    { echo "no $console_nightly toolchain (rustup toolchain install $console_nightly --component rust-src)" >&2; exit 1; }
  [ -d "$sysroot/lib/rustlib/src/rust/library" ] ||
    { echo "$console_nightly has no rust-src (rustup component add rust-src --toolchain $console_nightly)" >&2; exit 1; }
}

console_features() {
  local console="$1" kept="" feature
  for feature in ${2//,/ }; do
    case "$feature" in
      cortao | ssr | dynamic-gi | area-lights | progressive-start)
        echo "warning: the $console build leaves out $feature, a feature of the desktop renderer" >&2 ;;
      *) kept="${kept:+$kept,}$feature" ;;
    esac
  done
  echo "$kept"
}
