#[cfg(psp)]
fn main() {
    std::process::exit(ember_psp::run());
}

#[cfg(not(psp))]
fn main() {
    eprintln!("ember-psp runs on the PSP: build an EBOOT.PBP with tools/psp/build-eboot.sh");
    std::process::exit(2);
}
