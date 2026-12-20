use std::path::{Path, PathBuf};

use ember_target::{DESCRIPTOR_FILE, Descriptor, Origin, PROGRAM_PREFIX, Sources, discover};
use ember_target_console::Console;

fn targets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../targets")
}

#[test]
fn every_target_is_an_unofficial_descriptor_with_its_launcher_on_ember_target_path() {
    let mut consoles: Vec<&str> = Console::ALL.iter().map(|c| c.name()).collect();
    consoles.sort();
    let mut dirs: Vec<String> = std::fs::read_dir(targets())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    dirs.sort();
    assert_eq!(dirs, consoles);

    for name in &consoles {
        let file = targets().join(name).join(DESCRIPTOR_FILE);
        let text =
            std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let descriptor =
            Descriptor::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert_eq!(descriptor.name, *name);
        assert!(!descriptor.official, "{name}");
        let launcher = targets().join(name).join(format!("{PROGRAM_PREFIX}{name}"));
        assert!(launcher.is_file(), "{}", launcher.display());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(
                launcher.metadata().unwrap().permissions().mode() & 0o111,
                0,
                "{} is not executable",
                launcher.display()
            );
        }
    }

    let discovery = discover(&Sources {
        path: vec![targets()],
        ..Sources::default()
    });
    assert!(
        discovery.problems.is_empty() && discovery.clashes.is_empty(),
        "{:?}",
        discovery.warnings().collect::<Vec<_>>()
    );
    let mut found = discovery.names();
    found.sort();
    assert_eq!(found, consoles);
    for target in &discovery.targets {
        let name = &target.descriptor.name;
        assert_eq!(target.origin, Origin::EnvPath, "{name}");
        assert_eq!(
            target.program().unwrap(),
            targets().join(name).join(format!("{PROGRAM_PREFIX}{name}"))
        );
    }
}
