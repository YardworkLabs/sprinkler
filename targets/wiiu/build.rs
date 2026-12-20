use std::path::{Path, PathBuf};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    rerun_if_any_changed(Path::new("shim"));
    println!("cargo::rerun-if-env-changed=DEVKITPRO");
    println!("cargo::rerun-if-env-changed=DEVKITPPC");
    println!("cargo::rerun-if-env-changed=EMBER_WIIU_PACK");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() != Ok("powerpc") {
        return;
    }
    let Some(devkitpro) = std::env::var_os("DEVKITPRO").map(PathBuf::from) else {
        println!("cargo::error=DEVKITPRO is not set");
        return;
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let wut = devkitpro.join("wut");
    println!(
        "cargo::rustc-link-arg=-specs={}",
        wut.join("share/wut.specs").display()
    );
    println!("cargo::rustc-link-arg=-L{}", wut.join("lib").display());
    let pack = match std::env::var_os("EMBER_WIIU_PACK")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
    {
        Some(pack) if pack.is_absolute() && pack.is_file() => pack,
        Some(pack) => {
            println!(
                "cargo::error=EMBER_WIIU_PACK={} is not an absolute path to a pack file",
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
    println!("cargo::rustc-env=EMBER_WIIU_PACK_FILE={}", pack.display());
    let bin = std::env::var_os("DEVKITPPC")
        .map_or_else(|| devkitpro.join("devkitPPC"), PathBuf::from)
        .join("bin");
    let build = |file: &str| {
        let mut build = cc::Build::new();
        build
            .compiler(bin.join("powerpc-eabi-gcc"))
            .archiver(bin.join("powerpc-eabi-ar"))
            .ranlib(bin.join("powerpc-eabi-ranlib"))
            .file(file)
            .include(wut.join("include"))
            .flags([
                "-mcpu=750",
                "-meabi",
                "-mhard-float",
                "-O2",
                "-ffunction-sections",
                "-fdata-sections",
            ])
            .define("ESPRESSO", None)
            .define("__WIIU__", None)
            .define("__WUT__", None)
            .pic(false)
            .warnings(true);
        build
    };
    let mut shim = build("shim/wiiu.c");
    shim.file("shim/gx2.c")
        .file("shim/input.c")
        .file("shim/audio.c");
    if std::env::var_os("CARGO_FEATURE_RENDER3D").is_some() {
        shim.file("shim/render3d.c");
    }
    shim.compile("emberwiiu");
    build("shim/std.c")
        .cargo_metadata(false)
        .compile("emberwiiu_std");
    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static:+whole-archive=emberwiiu_std");
    let wrapped = [
        "thread_create",
        "lock_acquire",
        "lock_try_acquire",
        "lock_release",
        "lock_close",
        "lock_acquire_recursive",
        "lock_try_acquire_recursive",
        "lock_release_recursive",
        "lock_close_recursive",
        "cond_signal",
        "cond_broadcast",
        "cond_wait",
        "cond_wait_recursive",
        "cond_close",
    ];
    for name in wrapped {
        println!("cargo::rustc-link-arg=-Wl,--wrap=__syscall_{name}");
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
