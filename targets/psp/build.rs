// Without the skip, rustfmt would rewrite this file inside the engine submodule.
#[rustfmt::skip]
#[path = "../../engine/crates/ember-script/linkargs.rs"]
mod linkargs;

const KNOBS: [(&str, &str, u32); 3] = [
    ("EMBER_PSP_HEAP_KB", "EMBERPSP_HEAP_KB", 4096),
    ("EMBER_PSP_RUNTIME_KB", "EMBERPSP_RUNTIME_KB", 5120),
    ("EMBER_PSP_STACK_KB", "EMBERPSP_STACK_KB", 512),
];

const SHIM: [&str; 4] = ["shim/psp.c", "shim/psp.h", "shim/render3d.c", "shim/std.c"];
const MAX_KB: u32 = 64 * 1024;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../engine/crates/ember-script/linkargs.rs");
    for file in SHIM {
        println!("cargo::rerun-if-changed={file}");
    }
    println!("cargo::rustc-check-cfg=cfg(psp)");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "vita" || var("CARGO_CFG_TARGET_ARCH") != "mips" {
        return;
    }
    println!("cargo::rustc-cfg=psp");
    for tool in ["CC", "CFLAGS", "AR"] {
        println!("cargo::rerun-if-env-changed={tool}_mipsel_psp_o32");
    }

    let mut shim = cc::Build::new();
    shim.files(["shim/psp.c", "shim/std.c"])
        .define("_PSP_FW_VERSION", "600")
        .flag("-O2")
        .warnings(true);
    if std::env::var_os("CARGO_FEATURE_RENDER3D").is_some() {
        shim.file("shim/render3d.c")
            .define("EMBERPSP_RENDER3D", None);
    }
    for (env, define, default) in KNOBS {
        println!("cargo::rerun-if-env-changed={env}");
        let kb = match std::env::var(env) {
            Ok(value) => match value.parse::<u32>() {
                Ok(kb) if kb > 0 && kb <= MAX_KB => kb,
                _ => {
                    println!("cargo::error={env}={value} is not a size in KiB from 1 to {MAX_KB}");
                    return;
                }
            },
            Err(_) => default,
        };
        shim.define(define, kb.to_string().as_str());
    }
    shim.cargo_metadata(false).compile("emberpsp");
    println!(
        "cargo::rustc-link-search=native={}",
        std::env::var("OUT_DIR").unwrap()
    );
    println!("cargo::rustc-link-lib=static:+whole-archive=emberpsp");
    for lib in ["pspgu", "pspge", "pspdisplay", "pspctrl", "pspaudio"] {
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
