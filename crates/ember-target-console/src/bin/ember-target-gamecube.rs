use std::process::ExitCode;

use ember_target_console::{Console, serve};

fn main() -> ExitCode {
    serve(Console::Gamecube)
}
