: "${DEVKITPRO:?set DEVKITPRO to the devkitPro root}"
export DEVKITPRO
export DEVKITPPC="${DEVKITPPC:-$DEVKITPRO/devkitPPC}"
export PATH="$DEVKITPPC/bin:$DEVKITPRO/tools/bin:$PATH"
export __CARGO_TESTS_ONLY_SRC_ROOT="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/wiiu-rust/library"
