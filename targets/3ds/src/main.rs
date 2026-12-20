#[cfg(target_os = "horizon")]
fn main() {
    std::process::exit(ember_3ds::run());
}

#[cfg(not(target_os = "horizon"))]
fn main() {
    eprintln!("ember-3ds runs on the Nintendo 3DS: build a .3dsx with tools/3ds/build-3dsx.sh");
    std::process::exit(2);
}
