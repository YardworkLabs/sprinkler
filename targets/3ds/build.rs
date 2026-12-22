// Without the skip, rustfmt would rewrite this file inside the engine submodule.
#[rustfmt::skip]
#[path = "../../engine/crates/ember-script/linkargs.rs"]
mod linkargs;

use std::path::PathBuf;
use std::process::Command;

const MEMORY_ENV: &str = "EMBER_3DS_MEMORY";
const HEAP_ENV: &str = "EMBER_3DS_HEAP_MIB";
const LINEAR_ENV: &str = "EMBER_3DS_LINEAR_MIB";
const MEMORY_MODES_MIB: [u32; 6] = [64, 72, 80, 96, 124, 178];
const DEFAULT_MEMORY_MIB: u32 = 64;

struct Memory {
    app_mib: u32,
    heap_mib: u32,
    linear_mib: u32,
}

impl Memory {
    fn from_env() -> Result<Memory, String> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let largest = MEMORY_MODES_MIB[MEMORY_MODES_MIB.len() - 1];
        let mib = |name: &str, default: u32| match var(name) {
            None => Ok(default),
            Some(text) => text
                .parse::<u32>()
                .ok()
                .filter(|m| (1..largest).contains(m))
                .ok_or_else(|| {
                    format!(
                        "{name} is a whole number of MiB from 1 to {}, not {text:?}",
                        largest - 1
                    )
                }),
        };
        let app_mib = match var(MEMORY_ENV) {
            None => DEFAULT_MEMORY_MIB,
            Some(text) => text
                .strip_suffix("MB")
                .and_then(|m| m.parse::<u32>().ok())
                .filter(|m| MEMORY_MODES_MIB.contains(m))
                .ok_or_else(|| format!("{MEMORY_ENV} is one of 64MB, 72MB, 80MB, 96MB, 124MB or 178MB, not {text:?}"))?,
        };
        let memory = Memory {
            app_mib,
            heap_mib: mib(HEAP_ENV, 16)?,
            linear_mib: mib(LINEAR_ENV, 8)?,
        };
        if memory.heap_mib + memory.linear_mib >= memory.app_mib {
            return Err(format!(
                "{HEAP_ENV} and {LINEAR_ENV} take {} MiB, which leaves nothing of the {}MB memory mode for the code and the GC",
                memory.heap_mib + memory.linear_mib,
                memory.app_mib
            ));
        }
        Ok(memory)
    }
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../engine/crates/ember-script/linkargs.rs");
    println!("cargo::rerun-if-changed=shim/copy.S");
    println!("cargo::rerun-if-changed=shim/ember3ds.c");
    println!("cargo::rerun-if-changed=shim/lz4.c");
    println!("cargo::rerun-if-changed=shim/render3d.c");
    println!("cargo::rerun-if-changed=shim/render3d.v.pica");
    println!("cargo::rerun-if-changed=shim/std.c");
    println!("cargo::rerun-if-changed=shim/tile.c");
    println!("cargo::rerun-if-env-changed=DEVKITPRO");
    println!("cargo::rerun-if-env-changed=DEVKITARM");
    for name in [MEMORY_ENV, HEAP_ENV, LINEAR_ENV] {
        println!("cargo::rerun-if-env-changed={name}");
    }
    let memory = match Memory::from_env() {
        Ok(memory) => memory,
        Err(e) => {
            println!("cargo::error={e}");
            return;
        }
    };
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("horizon") {
        if std::env::var_os("CARGO_CFG_UNIX").is_some() {
            cc::Build::new()
                .file("shim/lz4.c")
                .file("shim/tile.c")
                .warnings(true)
                .compile("ember3ds_loops");
        }
        return;
    }
    let Some(devkitpro) = std::env::var_os("DEVKITPRO").map(PathBuf::from) else {
        println!("cargo::error=DEVKITPRO is not set");
        return;
    };
    let libctru = devkitpro.join("libctru");
    let bin = std::env::var_os("DEVKITARM")
        .map_or_else(|| devkitpro.join("devkitARM"), PathBuf::from)
        .join("bin");
    let build = |file: &str| {
        let mut build = cc::Build::new();
        build
            .compiler(bin.join("arm-none-eabi-gcc"))
            .archiver(bin.join("arm-none-eabi-ar"))
            .ranlib(bin.join("arm-none-eabi-ranlib"))
            .file(file)
            .include(libctru.join("include"))
            .define("__3DS__", None)
            .flags([
                "-march=armv6k",
                "-mtune=mpcore",
                "-mfloat-abi=hard",
                "-mtp=soft",
                "-mword-relocations",
                "-O2",
            ])
            .pic(false)
            .warnings(true);
        build
    };
    let mut shim = build("shim/ember3ds.c");
    shim.define("EMBER3DS_HEAP_MIB", memory.heap_mib.to_string().as_str());
    shim.define(
        "EMBER3DS_LINEAR_MIB",
        memory.linear_mib.to_string().as_str(),
    );
    if memory.app_mib > DEFAULT_MEMORY_MIB {
        shim.define("EMBER3DS_APP_MIB", memory.app_mib.to_string().as_str());
        println!("cargo::rustc-link-arg-bins=-Wl,--wrap=__system_allocateHeaps");
    }
    if std::env::var_os("CARGO_FEATURE_RENDER3D").is_some() {
        shim.file("shim/render3d.c")
            .define("EMBER3DS_RENDER3D", None);
        let shbin = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("render3d.shbin");
        let picasso = devkitpro.join("tools/bin/picasso");
        if !Command::new(&picasso)
            .arg("-o")
            .arg(&shbin)
            .arg("shim/render3d.v.pica")
            .status()
            .is_ok_and(|s| s.success())
        {
            println!(
                "cargo::error={} did not assemble shim/render3d.v.pica",
                picasso.display()
            );
            return;
        }
    }
    shim.compile("ember3ds");
    let net = std::env::var_os("CARGO_FEATURE_NET_HTTP").is_some();
    let mut std_shim = build("shim/std.c");
    if net {
        std_shim.define("EMBER3DS_NET", None);
    }
    std_shim.cargo_metadata(false).compile("ember3ds_std");
    let mut copies = build("shim/copy.S");
    copies.file("shim/lz4.c").file("shim/tile.c").flags([
        "-mno-unaligned-access",
        "-fno-tree-loop-distribute-patterns",
    ]);
    copies.cargo_metadata(false).compile("ember3ds_copies");
    println!(
        "cargo::rustc-link-search=native={}",
        std::env::var("OUT_DIR").unwrap()
    );
    println!("cargo::rustc-link-lib=static:+whole-archive=ember3ds_std");
    println!("cargo::rustc-link-lib=static:+whole-archive=ember3ds_copies");
    println!(
        "cargo::rustc-link-search=native={}",
        libctru.join("lib").display()
    );
    if net {
        println!("cargo::rustc-link-lib=static:-bundle=ctru");
        println!("cargo::rustc-link-arg-bins=-Wl,--wrap=fcntl");
    }
    for lib in ["citro2d", "citro3d", "ctru"] {
        println!("cargo::rustc-link-arg-bins=-l{lib}");
    }

    println!("cargo::rerun-if-env-changed={}", linkargs::ENV);
    let target = linkargs::Target::from_env();
    let script = match linkargs::from_env(&target) {
        Ok(s) => s,
        Err(e) => {
            println!("cargo::error={e}");
            return;
        }
    };
    println!("cargo::rerun-if-changed={}", script.library.display());
    println!("cargo::rerun-if-changed={}", script.linkargs.display());
    print!(
        "{}",
        linkargs::directives(&script.items, false, Some("rustc-link-arg-bins"))
    );
    for flag in linkargs::engine_flags(&target) {
        println!("cargo::rustc-link-arg-bins={flag}");
    }
}
