#[cfg(target_os = "vita")]
fn main() {
    std::process::exit(ember_vita::run());
}

#[cfg(not(target_os = "vita"))]
fn main() {
    eprintln!("ember-vita runs on the PS Vita: build a .vpk with tools/vita/build-vpk.sh");
    std::process::exit(2);
}
