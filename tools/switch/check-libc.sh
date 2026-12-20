#!/usr/bin/env bash
# Compares the patched libc crate with libnx's headers: every item in libc-check.txt is compiled once with
# devkitA64 gcc and once with rustc for aarch64-switch.json, and the values in the two objects must match.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=../consoles.sh
. "$here/../consoles.sh"
cache="${EMBER_TOOLCHAINS:-$HOME/.cache/ember}/switch"

die() { echo "check-libc.sh: $*" >&2; exit 1; }

[ -n "${DEVKITPRO:-}" ] || die "DEVKITPRO is not set (devkitA64 and libnx)"
cc="${DEVKITPRO}/devkitA64/bin/aarch64-none-elf-gcc"
[ -x "$cc" ] || die "no $cc"
console_require_nightly
"$here/setup.sh" >/dev/null || die "could not prepare the patched libc (tools/switch/setup.sh)"

work="$cache/libc-check"
mkdir -p "$work/src"
cat > "$work/Cargo.toml" <<'TOML'
[package]
name = "libc-check"
version = "0.0.0"
edition = "2021"

[lib]
path = "src/lib.rs"

[dependencies]
libc = { path = "../libc", default-features = false }

[profile.release]
codegen-units = 1

[workspace]
TOML

run_py() { python3 -I - "$@" <<'PY'
import struct, sys

def items(path):
    for line in open(path):
        line = line.split("#", 1)[0].split()
        if line:
            yield line[0], line[1:]

def names(arg):
    rust, _, c = arg.partition(":")
    return rust, c or rust

def generate(listing, c_out, rs_out):
    c = ["#include <stddef.h>", "#include <stdint.h>", "#include <limits.h>", "#include <errno.h>",
         "#include <fcntl.h>", "#include <unistd.h>", "#include <time.h>", "#include <pthread.h>",
         "#include <sched.h>", "#include <dirent.h>", "#include <wchar.h>", "#include <sys/types.h>",
         "#include <sys/stat.h>", "#include <sys/time.h>", "#include <sys/socket.h>", "#include <sys/ioctl.h>",
         "#include <netinet/in.h>", "#include <netinet/tcp.h>", "#include <arpa/inet.h>", "#include <netdb.h>",
         "#include <poll.h>", "#define CHK(n, v) const long long n = (long long)(v);", ""]
    rs = ["#![no_std]", "#![allow(non_upper_case_globals)]", "use core::mem::{align_of, offset_of, size_of};",
          "const fn field<T, F>(_: fn(&T) -> &F) -> usize { size_of::<F>() }", ""]
    def chk(name, c_expr, rs_expr):
        c.append(f"CHK(chk_{name}, {c_expr})")
        rs.append(f"#[no_mangle] pub static chk_{name}: i64 = ({rs_expr}) as i64;")
    for kind, args in items(listing):
        if kind in ("int", "type", "struct"):
            rust, ctype = names(args[0])
            if kind == "struct":
                ctype = f"struct {ctype}"
            ty = f"libc::{rust}"
            chk(f"size_{rust}", f"sizeof({ctype})", f"size_of::<{ty}>()")
            chk(f"align_{rust}", f"_Alignof({ctype})", f"align_of::<{ty}>()")
            if kind == "int":
                chk(f"signed_{rust}", f"({ctype})-1 < ({ctype})0", f"{ty}::MIN != 0")
            for f in args[1:]:
                chk(f"offset_{rust}__{f}", f"offsetof({ctype}, {f})", f"offset_of!({ty}, {f})")
                chk(f"fsize_{rust}__{f}", f"sizeof((({ctype} *)0)->{f})", f"field(|s: &{ty}| &s.{f})")
        elif kind == "const":
            name, _, u32 = args[0].partition(":")
            c_val, rs_val = (f"(uint32_t)({name})", f"libc::{name} as u32") if u32 else (name, f"libc::{name}")
            c += [f"#ifdef {name}", f"CHK(chk_const_{name}, {c_val})", "#endif"]
            rs.append(f"#[no_mangle] pub static chk_const_{name}: i64 = {rs_val} as i64;")
        elif kind == "init":
            ty, name = args
            c.append(f"const {ty} chkobj_{name} = {name};")
            rs.append(f"#[no_mangle] pub static chkobj_{name}: libc::{ty} = libc::{name};")
        else:
            sys.exit(f"{listing}: unknown kind {kind}")
    open(c_out, "w").write("\n".join(c) + "\n")
    open(rs_out, "w").write("\n".join(rs) + "\n")

def symbols(path):
    data = open(path, "rb").read()
    if data[:4] != b"\x7fELF" or data[4] != 2:
        sys.exit(f"{path}: not an ELF64 object")
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, shoff + i * shentsize) for i in range(shnum)]
    out = {}
    for sh in sections:
        if sh[1] != 2:  # SHT_SYMTAB
            continue
        strtab = sections[sh[6]]
        for off in range(sh[4], sh[4] + sh[5], 24):
            st_name, _, _, shndx, value, size = struct.unpack_from("<IBBHQQ", data, off)
            end = data.index(b"\0", strtab[4] + st_name)
            name = data[strtab[4] + st_name:end].decode()
            if not name.startswith("chk") or shndx == 0 or shndx >= 0xff00:
                continue
            sec = sections[shndx]
            raw = bytes(size) if sec[1] == 8 else data[sec[4] + value:sec[4] + value + size]  # SHT_NOBITS
            out[name] = struct.unpack("<q", raw)[0] if name.startswith("chk_") and size == 8 else raw.hex()
    return out

def compare(c_obj, rs_obj):
    c, rs = symbols(c_obj), symbols(rs_obj)
    bad = 0
    for name in sorted(rs):
        if name.startswith("chk_"):
            kind, item = name[len("chk_"):].split("_", 1)
            label = f"{kind} {item.replace('__', '.', 1) if kind in ('offset', 'fsize') else item}"
        else:
            label = f"bytes {name[len('chkobj_'):]}"
        if name not in c:
            print(f"  missing in C   {label} (Rust {rs[name]})")
            bad += 1
        elif c[name] != rs[name]:
            print(f"  MISMATCH       {label}: C {c[name]}, Rust {rs[name]}")
            bad += 1
    print(f"{len(rs)} values compared, {bad} differ")
    sys.exit(1 if bad else 0)

mode = sys.argv[1]
if mode == "gen":
    generate(*sys.argv[2:])
else:
    compare(*sys.argv[2:])
PY
}

run_py gen "$here/libc-check.txt" "$work/check.c" "$work/src/lib.rs"

"$cc" -c -O1 -std=gnu11 -D__SWITCH__ -march=armv8-a+crc+crypto -mtp=soft -fPIE \
  -isystem "$DEVKITPRO/libnx/include" "$work/check.c" -o "$work/check-c.o"

rm -f "$work/check-rs.o"
(cd "$work" && CARGO_TARGET_DIR="$work/target" cargo "+$console_nightly" rustc -q --release --lib \
  --target "$here/aarch64-switch.json" -Zbuild-std=core -Zjson-target-spec -- --emit=obj="$work/check-rs.o")

run_py compare "$work/check-c.o" "$work/check-rs.o"
