#[cfg(all(
    target_os = "horizon",
    target_arch = "aarch64",
    not(feature = "linked")
))]
compile_error!("ember-switch needs the game's C# script: the `linked` feature");

#[cfg(all(target_os = "horizon", target_arch = "aarch64", feature = "linked"))]
fn main() {
    std::process::exit(ember_switch::run(|| {
        Ok(ember_script::ScriptModule::load_linked(
            ember_script::linked_exports(),
        )?)
    }));
}

#[cfg(not(all(target_os = "horizon", target_arch = "aarch64")))]
fn main() {
    eprintln!(
        "ember-switch runs on the Nintendo Switch: build an .nro with tools/switch/build-nro.sh"
    );
    std::process::exit(2);
}
