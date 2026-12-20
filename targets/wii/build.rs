// Without the skip, rustfmt would rewrite this file inside the engine submodule.
#[rustfmt::skip]
#[path = "../../engine/crates/ember-script/linkargs.rs"]
mod linkargs;

use std::path::{Path, PathBuf};

const KNOBS: [(&str, &str, [u32; 2], u32); 3] = [
    ("EMBER_WII_STACK_KB", "EWII_STACK_KB", [1024, 256], 1),
    ("EMBER_WII_FIFO_KB", "EWII_FIFO_KB", [256, 64], 64),
    (
        "EMBER_WII_RUNTIME_KB",
        "EWII_RUNTIME_KB",
        [8192, 6144],
        5120,
    ),
];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../engine/crates/ember-script/linkargs.rs");
    rerun_if_any_changed(Path::new("shim"));
    println!("cargo::rerun-if-env-changed=DEVKITPRO");
    println!("cargo::rerun-if-env-changed=DEVKITPPC");
    println!("cargo::rerun-if-env-changed=EMBER_WII_PACK");
    let libogc = std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("powerpc")
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("horizon")
        && std::env::var("CARGO_CFG_TARGET_ABI").as_deref() != Ok("wiiu");
    if !libogc {
        return;
    }
    println!("cargo::rustc-cfg=libogc");
    let Some(devkitpro) = std::env::var_os("DEVKITPRO").map(PathBuf::from) else {
        println!("cargo::error=DEVKITPRO is not set");
        return;
    };
    let gamecube = std::env::var("CARGO_CFG_TARGET_ABI").as_deref() == Ok("gamecube");
    let render3d = std::env::var_os("CARGO_FEATURE_RENDER3D").is_some();
    let (machine, specs, libs) = if gamecube {
        ("-mogc", "ogc.specs", "cube")
    } else {
        ("-mrvl", "rvl.specs", "wii")
    };
    let libogc = devkitpro.join("libogc");
    println!(
        "cargo::rustc-link-arg=-specs={}",
        libogc.join("share").join(specs).display()
    );
    println!(
        "cargo::rustc-link-search=native={}",
        libogc.join("lib").join(libs).display()
    );
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let pack = match std::env::var_os("EMBER_WII_PACK")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
    {
        Some(pack) if pack.is_absolute() && pack.is_file() => pack,
        Some(pack) => {
            println!(
                "cargo::error=EMBER_WII_PACK={} is not an absolute path to a pack file",
                pack.display()
            );
            return;
        }
        None => {
            let empty = out.join("empty.empak");
            if !empty.exists() {
                std::fs::write(&empty, []).unwrap();
            }
            empty
        }
    };
    println!("cargo::rerun-if-changed={}", pack.display());
    println!("cargo::rustc-env=EMBER_WII_PACK_FILE={}", pack.display());
    let bin = std::env::var_os("DEVKITPPC")
        .map_or_else(|| devkitpro.join("devkitPPC"), PathBuf::from)
        .join("bin");
    let mut knobs = Vec::new();
    for (env, define, defaults, min) in KNOBS {
        println!("cargo::rerun-if-env-changed={env}");
        let kb = match std::env::var(env) {
            Ok(value) => match value.parse::<u32>() {
                Ok(kb) if kb >= min => kb,
                _ => {
                    println!("cargo::error={env}={value} is not a size of at least {min} KiB");
                    return;
                }
            },
            Err(_) => defaults[usize::from(gamecube)],
        };
        knobs.push((define, kb.to_string()));
    }
    let build = |file: &str| {
        let mut build = cc::Build::new();
        build
            .compiler(bin.join("powerpc-eabi-gcc"))
            .archiver(bin.join("powerpc-eabi-ar"))
            .ranlib(bin.join("powerpc-eabi-ranlib"))
            .file(file)
            .include(libogc.join("include"))
            .flags([
                machine,
                "-mcpu=750",
                "-meabi",
                "-mhard-float",
                "-O2",
                "-ffunction-sections",
                "-fdata-sections",
            ])
            .pic(false)
            .warnings(true)
            .flag("-Wno-cast-function-type");
        for (define, kb) in &knobs {
            build.define(define, kb.as_str());
        }
        if render3d {
            build.define("EWII_RENDER3D", None);
        }
        build
    };
    let mut shim = build("shim/wii.c");
    if render3d {
        shim.file("shim/render3d.c");
    }
    shim.compile("emberwii");
    build("shim/std.c")
        .flag("-Wno-builtin-declaration-mismatch")
        .cargo_metadata(false)
        .compile("emberwii_std");
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static:+whole-archive=emberwii_std");
    println!("cargo::rustc-link-arg=-Wl,--wrap=__syscall_thread_create");
    println!("cargo::rustc-link-lib=aesnd");
    if machine == "-mrvl" {
        println!("cargo::rustc-link-lib=wiiuse");
        println!("cargo::rustc-link-lib=bte");
    }

    if std::env::var_os("CARGO_FEATURE_LINKED").is_none() {
        return;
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

fn rerun_if_any_changed(dir: &Path) {
    println!("cargo::rerun-if-changed={}", dir.display());
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rerun_if_any_changed(&path);
        } else {
            println!("cargo::rerun-if-changed={}", path.display());
        }
    }
}
