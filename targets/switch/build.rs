// Without the skip, rustfmt would rewrite this file inside the engine submodule.
#[rustfmt::skip]
#[path = "../../engine/crates/ember-script/linkargs.rs"]
mod linkargs;

use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../engine/crates/ember-script/linkargs.rs");
    println!("cargo::rerun-if-changed=shim");
    println!("cargo::rerun-if-env-changed=DEVKITPRO");
    let switch = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("horizon")
        && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64");
    if !switch {
        return;
    }
    let Some(devkitpro) = std::env::var_os("DEVKITPRO").map(PathBuf::from) else {
        println!("cargo::error=DEVKITPRO is not set");
        return;
    };
    let libnx = devkitpro.join("libnx");
    let bin = devkitpro.join("devkitA64/bin");
    let build = |file: &str| {
        let mut build = cc::Build::new();
        build
            .compiler(bin.join("aarch64-none-elf-gcc"))
            .archiver(bin.join("aarch64-none-elf-ar"))
            .ranlib(bin.join("aarch64-none-elf-ranlib"))
            .file(file)
            .include(libnx.join("include"))
            .define("__SWITCH__", None)
            .flags([
                "-march=armv8-a+crc+crypto",
                "-mtune=cortex-a57",
                "-mtp=soft",
                "-O2",
            ])
            .pic(true)
            .warnings(true);
        build
    };
    build("shim/switch.c").compile("emberswitch");
    build("shim/std.c")
        .cargo_metadata(false)
        .compile("emberswitch_std");
    println!(
        "cargo::rustc-link-search=native={}",
        std::env::var("OUT_DIR").unwrap()
    );
    println!("cargo::rustc-link-lib=static:+whole-archive=emberswitch_std");
    println!(
        "cargo::rustc-link-search=native={}",
        devkitpro.join("portlibs/switch/lib").display()
    );
    println!(
        "cargo::rustc-link-search=native={}",
        libnx.join("lib").display()
    );
    for lib in ["EGL", "glapi", "drm_nouveau", "stdc++", "nx"] {
        println!("cargo::rustc-link-lib={lib}");
    }
    println!(
        "cargo::rustc-link-arg-bins=-specs={}",
        libnx.join("switch.specs").display()
    );
    println!("cargo::rustc-link-arg-bins=-Wl,--wrap=pthread_attr_setstacksize");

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
