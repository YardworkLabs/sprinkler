// Without the skip, rustfmt would rewrite this file inside the engine submodule.
#[rustfmt::skip]
#[path = "../../engine/crates/ember-script/linkargs.rs"]
mod linkargs;

use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../engine/crates/ember-script/linkargs.rs");
    println!("cargo::rerun-if-changed=shim");
    println!("cargo::rerun-if-env-changed=VITASDK");
    println!("cargo::rustc-check-cfg=cfg(dump_frames)");
    println!("cargo::rerun-if-env-changed=EMBER_VITA_DUMP_FRAMES");
    let dumps = std::env::var("EMBER_VITA_DUMP_FRAMES").is_ok_and(|frames| !frames.is_empty());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("vita") {
        return;
    }
    if dumps {
        println!("cargo::rustc-cfg=dump_frames");
    }
    let Some(vitasdk) = std::env::var_os("VITASDK").map(PathBuf::from) else {
        println!("cargo::error=VITASDK is not set");
        return;
    };
    let bin = vitasdk.join("bin");
    let build = |file: &str| {
        let mut build = cc::Build::new();
        build
            .compiler(bin.join("arm-vita-eabi-gcc"))
            .archiver(bin.join("arm-vita-eabi-ar"))
            .ranlib(bin.join("arm-vita-eabi-ranlib"))
            .file(file)
            .flags([
                "-mcpu=cortex-a9",
                "-mfpu=neon",
                "-mfloat-abi=hard",
                "-mthumb",
                "-O2",
            ])
            .pic(false)
            .warnings(true);
        build
    };
    let mut shim = build("shim/vita.c");
    if dumps {
        shim.define("EMBERVITA_DUMP", None);
    }
    if std::env::var_os("CARGO_FEATURE_RENDER3D").is_some() {
        shim.file("shim/render3d.c")
            .define("EMBERVITA_RENDER3D", None);
    }
    shim.compile("embervita");
    build("shim/std.c")
        .cargo_metadata(false)
        .compile("embervita_std");
    println!(
        "cargo::rustc-link-search=native={}",
        std::env::var("OUT_DIR").unwrap()
    );
    println!("cargo::rustc-link-lib=static:+whole-archive=embervita_std");
    println!("cargo::rustc-link-lib=static:+whole-archive,-bundle=pthread");
    let stubs = [
        "SceGxm",
        "SceDisplay",
        "SceCtrl",
        "SceTouch",
        "SceAudio",
        "SceAppMgr",
        "SceSysmem",
        "SceKernelThreadMgr",
        "SceLibKernel",
    ];
    for stub in stubs {
        println!("cargo::rustc-link-arg-bins=-l{stub}_stub");
    }
    println!("cargo::rustc-link-arg-bins=-Wl,--no-enum-size-warning");
    println!("cargo::rustc-link-arg-bins=-Wl,--require-defined=sceUserMainThreadStackSize");
    println!("cargo::rustc-link-arg-bins=-Wl,--defsym=__sce_headroom=0x10000");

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
