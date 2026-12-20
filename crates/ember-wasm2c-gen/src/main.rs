use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::Deserialize;
use twine_gen::config::Wasm2cOutput;
use twine_gen::{Mode, Project};

const CONFIG: &str = "twine-gen.toml";
const ENGINE_CONFIG: &str = "engine/twine-gen.toml";

// Only what Sprinkler owns: the symbols, C# settings and IDL come from the engine's config, so the
// imports always match the scripts the engine compiles.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Overlay {
    headers: Headers,
    wasm2c: Wasm2cOutput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Headers {
    rust: String,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(root: &Path, mode: Mode) -> Result<Vec<String>, String> {
    let path = root.join(CONFIG);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let overlay: Overlay = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let engine = Project::open(&root.join(ENGINE_CONFIG))?;
    let api = engine.load_api()?;
    let mut config = engine.config;
    config.headers.rust = overlay.headers.rust;
    let cs = config
        .cs
        .as_ref()
        .ok_or_else(|| format!("{ENGINE_CONFIG} has no [cs], which the wasm2c imports follow"))?;
    let outputs = [twine_gen::wasm2c::emit(&api, &config, &overlay.wasm2c, cs)];
    match mode {
        Mode::Write => twine_gen::write(root, &config, &outputs),
        Mode::Check => twine_gen::stale(root, &config, &outputs),
    }
}

fn main() -> ExitCode {
    let mode = match std::env::args().nth(1).as_deref() {
        None => Mode::Write,
        Some("--check") => Mode::Check,
        Some(other) => {
            eprintln!("usage: ember-wasm2c-gen [--check]   (unknown argument `{other}`)");
            return ExitCode::from(2);
        }
    };
    match run(&repo_root(), mode) {
        Ok(changed) if mode == Mode::Check && !changed.is_empty() => {
            eprintln!("stale wasm2c imports (run `cargo run -p ember-wasm2c-gen`):");
            for p in changed {
                eprintln!("  {p}");
            }
            ExitCode::FAILURE
        }
        Ok(changed) => {
            if changed.is_empty() {
                println!("wasm2c imports are up to date");
            }
            for p in changed {
                println!("wrote {p}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
