#[cfg(all(target_arch = "powerpc", feature = "linked"))]
ember_wasm2c::link!();

#[cfg(target_arch = "powerpc")]
fn main() {
    #[cfg(feature = "linked")]
    ember_wiiu::run(|| {
        Ok(ember_script::ScriptModule::load_linked(
            ember_script::linked_exports(),
        )?)
    });
    #[cfg(not(feature = "linked"))]
    ember_wiiu::run(|| Err("no script is linked into this build".into()));
}

#[cfg(not(target_arch = "powerpc"))]
fn main() {
    eprintln!("ember-wiiu runs on the Wii U: build an .rpx");
    std::process::exit(2);
}
