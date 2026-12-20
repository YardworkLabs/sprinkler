#[cfg(libogc)]
fn main() {
    #[cfg(feature = "linked")]
    ember_wii::run(|| {
        Ok(ember_script::ScriptModule::load_linked(
            ember_script::linked_exports(),
        )?)
    });
    #[cfg(not(feature = "linked"))]
    ember_wii::run(|| Err("no script is linked into this build".into()));
}

#[cfg(not(libogc))]
fn main() {
    eprintln!("ember-wii runs on the Wii and GameCube: build a .dol with tools/wii/build-dol.sh");
    std::process::exit(2);
}
