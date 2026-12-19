use std::collections::{HashMap, HashSet};

use ember_target::{
    Group, PROTOCOL_VERSION, Request, ScriptBackend, parse_reply, request_text, respond,
};

use super::*;

struct Fake {
    vars: HashMap<&'static str, &'static str>,
    files: HashSet<PathBuf>,
    nightly: bool,
    dotnet: bool,
}

impl Fake {
    fn new(vars: &[(&'static str, &'static str)], files: &[&str]) -> Fake {
        Fake {
            vars: vars.iter().copied().collect(),
            files: files.iter().map(PathBuf::from).collect(),
            nightly: true,
            dotnet: true,
        }
    }
}

impl Environment for Fake {
    fn var(&self, name: &str) -> Option<String> {
        self.vars.get(name).map(|v| (*v).to_owned())
    }

    fn exists(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    fn nightly_has_rust_src(&self) -> Result<(), String> {
        if self.nightly {
            Ok(())
        } else {
            Err(format!("no {CONSOLE_NIGHTLY} toolchain"))
        }
    }

    fn dotnet_sdk(&self) -> Result<(), String> {
        if self.dotnet {
            Ok(())
        } else {
            Err("no dotnet".to_owned())
        }
    }

    fn locate_azahar(&self) -> Result<(), String> {
        if self.exists(Path::new("/usr/bin/azahar")) {
            Ok(())
        } else {
            Err("no Azahar".to_owned())
        }
    }
}

const RIDS: [(&str, &str); 7] = [
    ("psp", "psp-mips"),
    ("vita", "vita-arm"),
    ("3ds", "horizon-arm"),
    ("wii", "wii-ppc"),
    ("gamecube", "gc-ppc"),
    ("wiiu", "wiiu-ppc"),
    ("switch", "switch-arm64"),
];

#[test]
fn every_console_is_an_unofficial_console_target_with_its_rid() {
    for (console, (name, rid)) in Console::ALL.into_iter().zip(RIDS) {
        let d = console.descriptor();
        assert_eq!(d.name, name);
        assert_eq!(console.name(), name);
        assert_eq!(d.platform(), name);
        assert_eq!(d.group, Group::Console);
        assert!(!d.official);
        assert_eq!(d.protocol, PROTOCOL_VERSION);
        let scripts = d.scripts.as_ref().unwrap();
        let backend = if console == Console::Wiiu {
            ScriptBackend::Wasm2c
        } else {
            ScriptBackend::NativeaotStatic
        };
        assert_eq!(scripts.backend, backend);
        assert_eq!(d.capabilities.script_backends, [backend]);
        assert_eq!(scripts.rid.as_deref(), Some(rid));
        assert_eq!(d.capabilities.threads, console == Console::Switch, "{name}");
        let engine = d.engine.as_ref().unwrap();
        assert_eq!(engine.toolchain.as_deref(), Some(CONSOLE_NIGHTLY));
        assert_eq!(engine.build_std, ["std", "panic_abort"]);
    }
}

#[test]
fn each_target_names_a_crate_and_script_of_this_repository() {
    let root = source_root();
    let targets = root.join("targets");
    let members = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
    for console in Console::ALL {
        let engine = console.descriptor().engine.unwrap();
        let dir = match console {
            Console::Gamecube => "wii",
            other => other.name(),
        };
        let manifest = std::fs::read_to_string(targets.join(dir).join("Cargo.toml")).unwrap();
        assert!(
            manifest.contains(&format!("name = \"{}\"", engine.package)),
            "{dir}"
        );
        assert!(members.contains(&format!("\"targets/{dir}\"")), "{dir}");
        assert!(
            root.join(console.build_script()).is_file(),
            "{}",
            console.build_script()
        );
        let program = format!(
            "crates/ember-target-console/src/bin/ember-target-{}.rs",
            console.name()
        );
        assert!(
            std::fs::read_to_string(root.join(&program))
                .unwrap()
                .contains(&format!("serve(Console::{console:?})")),
            "{program}"
        );
    }
}

#[test]
fn the_nightly_is_the_one_the_console_scripts_use() {
    let consoles = std::fs::read_to_string(source_root().join("tools/consoles.sh")).unwrap();
    assert!(
        consoles
            .lines()
            .any(|l| l == format!("console_nightly={CONSOLE_NIGHTLY}"))
    );
}

#[test]
fn the_capabilities_match_the_crates_features() {
    for console in Console::ALL {
        let d = console.descriptor();
        let has_net = matches!(console, Console::Vita | Console::N3ds | Console::Switch);
        assert_eq!(d.capabilities.net, has_net, "{}", d.name);
        assert!(
            d.capabilities.render3d && d.capabilities.physics,
            "{}",
            d.name
        );
    }
    assert_eq!(
        Console::Psp.descriptor().capabilities.max_texture_size,
        Some(512)
    );
    assert_eq!(
        Console::Wiiu.descriptor().capabilities.max_texture_size,
        Some(2048)
    );
    assert_eq!(
        Console::Switch.descriptor().capabilities.max_texture_size,
        None
    );
}

#[test]
fn the_doctor_names_what_the_script_would_stop_on() {
    let nothing = Fake::new(&[], &[]);
    assert_eq!(
        missing(Console::Psp, &nothing),
        ["PSP_O32 is not set", "PSPDEV is not set"]
    );
    assert_eq!(missing(Console::Wiiu, &nothing), ["DEVKITPRO is not set"]);

    let mut bare = Fake::new(
        &[("DEVKITPRO", "/dkp")],
        &[
            "/dkp/devkitPPC/bin/powerpc-eabi-gcc",
            "/dkp/devkitPPC/bin/powerpc-eabi-ar",
        ],
    );
    assert_eq!(
        missing(Console::Wii, &bare),
        ["no elf2dol in /dkp/devkitPPC/bin or /dkp/tools/bin"]
    );
    bare.files.insert("/dkp/tools/bin/elf2dol".into());
    assert!(missing(Console::Gamecube, &bare).is_empty());
    bare.nightly = false;
    assert_eq!(
        missing(Console::Wii, &bare),
        [format!("no {CONSOLE_NIGHTLY} toolchain")]
    );

    let vita = Fake::new(
        &[("PATH", "/opt/bin")],
        &["/usr/local/vitasdk/bin/arm-vita-eabi-gcc"],
    );
    assert_eq!(
        missing(Console::Vita, &vita),
        [
            "no vita-elf-create, vita-make-fself, vita-mksfoex, vita-pack-vpk in /usr/local/vitasdk/bin"
        ]
    );
    let on_path = Fake::new(
        &[("PATH", "/opt/bin"), ("VITASDK", "/sdk")],
        &[
            "/sdk/bin/arm-vita-eabi-gcc",
            "/opt/bin/vita-elf-create",
            "/opt/bin/vita-make-fself",
            "/opt/bin/vita-mksfoex",
            "/opt/bin/vita-pack-vpk",
        ],
    );
    assert!(missing(Console::Vita, &on_path).is_empty());

    let three = Fake::new(
        &[("DEVKITPRO", "/dkp")],
        &[
            "/dkp/devkitARM/bin/arm-none-eabi-gcc",
            "/dkp/libctru/lib/libctru.a",
        ],
    );
    assert_eq!(
        missing(Console::N3ds, &three),
        [
            "no /dkp/libctru/lib/libcitro2d.a",
            "no /dkp/libctru/lib/libcitro3d.a",
            "no smdhtool, 3dsxtool in /dkp/tools/bin",
            "no python3 in PATH"
        ]
    );

    let mut switch = Fake::new(
        &[("DEVKITPRO", "/dkp"), ("PATH", "/usr/bin")],
        &[
            "/dkp/devkitA64/bin/aarch64-none-elf-gcc",
            "/dkp/devkitA64/bin/aarch64-none-elf-ar",
            "/dkp/tools/bin/elf2nro",
            "/usr/bin/python3",
        ],
    );
    assert_eq!(
        missing(Console::Switch, &switch),
        [
            "no nacptool in /dkp/devkitA64/bin or /dkp/tools/bin",
            "no /dkp/libnx/lib/libnx.a",
            "no /dkp/portlibs/switch/lib/libEGL.a"
        ]
    );
    switch.files.extend([
        "/dkp/tools/bin/nacptool".into(),
        "/dkp/libnx/lib/libnx.a".into(),
        "/dkp/portlibs/switch/lib/libEGL.a".into(),
    ]);
    assert!(missing(Console::Switch, &switch).is_empty());
}

const N3DS_READY: [&str; 6] = [
    "/dkp/devkitARM/bin/arm-none-eabi-gcc",
    "/dkp/libctru/lib/libctru.a",
    "/dkp/libctru/lib/libcitro2d.a",
    "/dkp/libctru/lib/libcitro3d.a",
    "/dkp/tools/bin/smdhtool",
    "/dkp/tools/bin/3dsxtool",
];

#[test]
fn the_doctor_reports_a_missing_emulator_without_blocking_3ds_packages() {
    let mut files = N3DS_READY.to_vec();
    files.push("/usr/bin/python3");
    let mut env = Fake::new(&[("DEVKITPRO", "/dkp"), ("PATH", "/usr/bin")], &files);
    let report = doctor(Console::N3ds, &env);
    assert!(report.available);
    assert_eq!(report.notes, ["can't run packages: no Azahar"]);
    for console in Console::ALL.into_iter().filter(|c| *c != Console::N3ds) {
        assert_eq!(doctor(console, &env).notes, missing(console, &env));
    }
    env.files.insert("/usr/bin/azahar".into());
    assert_eq!(doctor(Console::N3ds, &env), Doctor::ready());
    env.nightly = false;
    assert!(!doctor(Console::N3ds, &env).available);
}

#[test]
fn the_doctor_needs_dotnet_unless_a_linked_script_is_given() {
    let mut files = N3DS_READY.to_vec();
    files.push("/usr/bin/python3");
    let mut env = Fake::new(&[("DEVKITPRO", "/dkp"), ("PATH", "/usr/bin")], &files);
    assert!(missing(Console::N3ds, &env).is_empty());
    env.dotnet = false;
    assert_eq!(missing(Console::N3ds, &env), ["no dotnet"]);
    env.vars.insert(LINKED_SCRIPT_ENV, "/b/Game.a");
    assert!(missing(Console::N3ds, &env).is_empty());
}

#[test]
fn a_3ds_cia_needs_makerom_and_bannertool_and_valid_memory_options() {
    let mut files = N3DS_READY.to_vec();
    files.push("/usr/bin/python3");
    let mut env = Fake::new(
        &[
            ("DEVKITPRO", "/dkp"),
            ("PATH", "/usr/bin"),
            (n3ds::CIA_ENV, "1"),
        ],
        &files,
    );
    assert_eq!(
        missing(Console::N3ds, &env),
        ["no makerom, bannertool in /dkp/tools/bin"]
    );
    env.vars.insert(n3ds::TOOLS_ENV, "/opt/ctr");
    assert_eq!(
        missing(Console::N3ds, &env),
        ["no makerom, bannertool in /opt/ctr or /dkp/tools/bin"]
    );
    env.files
        .extend(["/opt/ctr/makerom".into(), "/usr/bin/bannertool".into()]);
    assert!(missing(Console::N3ds, &env).is_empty());
    assert!(
        missing(Console::Vita, &Fake::new(&[(n3ds::CIA_ENV, "1")], &[]))
            .iter()
            .all(|n| !n.contains("makerom"))
    );

    env.vars.insert(n3ds::MEMORY_ENV, "100MB");
    assert_eq!(
        missing(Console::N3ds, &env),
        ["EMBER_3DS_MEMORY is one of 64MB, 72MB, 80MB, 96MB, 124MB, 178MB, not \"100MB\""]
    );
}

fn options(vars: &[(&'static str, &'static str)]) -> Result<PackageOptions, String> {
    Console::N3ds.package_options(&Fake::new(vars, &[]))
}

#[test]
fn the_3ds_memory_options_are_checked_before_the_build() {
    assert_eq!(options(&[]), Ok(PackageOptions::default()));
    let full = options(&[
        (n3ds::CIA_ENV, "1"),
        (n3ds::REPLAY_ENV, "1"),
        (n3ds::MEMORY_ENV, "178MB"),
        (n3ds::HEAP_ENV, "96"),
        (n3ds::LINEAR_ENV, "32"),
    ])
    .unwrap();
    assert_eq!(
        full.flags.join(" "),
        "--cia --replay --memory 178MB --heap 96 --linear 32"
    );
    assert_eq!(full.extensions, ["cia"]);
    assert_eq!(
        options(&[(n3ds::CIA_ENV, "0"), (n3ds::REPLAY_ENV, "0")]),
        Ok(PackageOptions::default())
    );
    assert_eq!(
        options(&[(n3ds::REPLAY_ENV, "1")]).unwrap().flags,
        ["--replay"]
    );

    for (name, value) in [
        (n3ds::HEAP_ENV, "0"),
        (n3ds::HEAP_ENV, "178"),
        (n3ds::HEAP_ENV, "2048"),
        (n3ds::LINEAR_ENV, "-1"),
        (n3ds::LINEAR_ENV, "8.5"),
    ] {
        let error = options(&[(name, value)]).unwrap_err();
        assert_eq!(
            error,
            format!("{name} is a whole number of MiB from 1 to 177, not {value:?}")
        );
    }
    assert!(
        options(&[(n3ds::MEMORY_ENV, "64")])
            .unwrap_err()
            .starts_with("EMBER_3DS_MEMORY is one of 64MB")
    );
    assert_eq!(
        options(&[(n3ds::CIA_ENV, "yes")]).unwrap_err(),
        "EMBER_3DS_CIA is 1 or 0, not \"yes\""
    );
    assert_eq!(
        options(&[(n3ds::REPLAY_ENV, "on")]).unwrap_err(),
        "EMBER_3DS_REPLAY is 1 or 0, not \"on\""
    );

    let error = options(&[(n3ds::HEAP_ENV, "60")]).unwrap_err();
    assert!(
        error.contains("take 68 MiB") && error.contains("64MB memory mode"),
        "{error}"
    );
    assert!(options(&[(n3ds::HEAP_ENV, "60"), (n3ds::MEMORY_ENV, "72MB")]).is_ok());
    assert!(
        options(&[
            (n3ds::HEAP_ENV, "120"),
            (n3ds::LINEAR_ENV, "4"),
            (n3ds::MEMORY_ENV, "124MB")
        ])
        .is_err()
    );
    assert_eq!(
        Console::Vita.package_options(&Fake::new(&[(n3ds::HEAP_ENV, "0")], &[])),
        Ok(PackageOptions::default())
    );
}

fn job(out: &str) -> PackageJob {
    PackageJob {
        project: "/games/g/Game.emproj".into(),
        name: "Game".into(),
        platform: "wii".into(),
        profile: "release".into(),
        out: out.into(),
        stage: "/o/.stage/wii".into(),
        pack: None,
        engine: None,
        scripts: Vec::new(),
        features: Vec::new(),
    }
}

#[test]
fn packaging_runs_the_console_script_with_its_own_arguments() {
    let archive = Path::new("/b/Game.a");
    assert_eq!(
        script_arguments(
            Console::Psp,
            archive,
            &job("/o"),
            &PackageOptions::default()
        )
        .join(" "),
        "--script /b/Game.a --project /games/g/Game.emproj --out /o"
    );
    assert_eq!(
        script_arguments(
            Console::Gamecube,
            archive,
            &job("/o"),
            &PackageOptions::default()
        )
        .join(" "),
        "--script /b/Game.a --project /games/g/Game.emproj --out /o --gamecube"
    );
    let cia = options(&[(n3ds::CIA_ENV, "1"), (n3ds::MEMORY_ENV, "124MB")]).unwrap();
    assert_eq!(
        script_arguments(Console::N3ds, archive, &job("/o"), &cia).join(" "),
        "--script /b/Game.a --project /games/g/Game.emproj --out /o --cia --memory 124MB"
    );
}

#[test]
fn the_artifact_is_where_the_script_writes_it() {
    let archive = Path::new("/b/Game.a");
    let out = Path::new("/o");
    let of = |console| {
        let a = artifact(console, archive, out, &PackageOptions::default());
        (
            a.directory.display().to_string(),
            a.archives
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        of(Console::Psp),
        ("/o/Game".into(), vec!["/o/Game/EBOOT.PBP".into()])
    );
    assert_eq!(
        of(Console::Wii),
        ("/o/Game".into(), vec!["/o/Game/boot.dol".into()])
    );
    assert_eq!(
        of(Console::Gamecube),
        ("/o/Game".into(), vec!["/o/Game/boot.dol".into()])
    );
    assert_eq!(of(Console::Vita), ("/o".into(), vec!["/o/Game.vpk".into()]));
    assert_eq!(
        of(Console::N3ds),
        ("/o".into(), vec!["/o/Game.3dsx".into()])
    );
    assert_eq!(
        of(Console::Wiiu),
        ("/o".into(), vec!["/o/Game.wuhb".into()])
    );
    assert_eq!(
        of(Console::Switch),
        ("/o".into(), vec!["/o/Game.nro".into()])
    );
    let cia = options(&[(n3ds::CIA_ENV, "1")]).unwrap();
    assert_eq!(
        artifact(Console::N3ds, archive, out, &cia).archives,
        [PathBuf::from("/o/Game.3dsx"), PathBuf::from("/o/Game.cia")]
    );
}

#[test]
fn the_3ds_runner_passes_the_first_archive_as_one_argument() {
    let package = Artifact {
        directory: "/build output".into(),
        archives: vec![
            "/build output/Game.3dsx".into(),
            "/build output/Game.cia".into(),
        ],
    };
    let script = source_root().join("tools/3ds/run-azahar.sh");
    assert!(script.is_file());
    for device in [None, Some("azahar")] {
        let command = run_command(Console::N3ds, &package, device).unwrap();
        assert_eq!(command.get_program(), "bash");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                script.as_os_str(),
                std::ffi::OsStr::new("--interactive"),
                package.archives[0].as_os_str()
            ]
        );
    }
}

#[test]
fn the_run_request_rejects_an_unsupported_target_device_or_empty_package() {
    let request = |console, device: Option<&str>| {
        let run = Request::Run {
            artifact: Artifact {
                directory: "/build output".into(),
                archives: Vec::new(),
            },
            device: device.map(str::to_owned),
        };
        let (reply, ok) = respond(&ConsoleTarget::new(console), &request_text(&run));
        assert!(!ok);
        parse_reply::<()>(&reply).unwrap_err()
    };
    assert_eq!(
        request(Console::Psp, None),
        "target psp can't run a package"
    );
    assert_eq!(
        request(Console::N3ds, Some("console")),
        "target 3ds runs packages in azahar only, not on console"
    );
    assert!(request(Console::N3ds, None).contains("no archive to run"));
}

#[test]
fn the_program_describes_itself_and_leaves_building_to_its_script() {
    let target = ConsoleTarget::new(Console::Vita);
    let (reply, ok) = respond(&target, &request_text(&Request::Describe));
    assert!(ok);
    assert_eq!(
        parse_reply::<Descriptor>(&reply).unwrap(),
        Console::Vita.descriptor()
    );
    let configure = Request::Configure(ProjectJob {
        project: "/g/Game.emproj".into(),
        platform: "vita".into(),
        profile: "release".into(),
    });
    let (reply, ok) = respond(&target, &request_text(&configure));
    assert!(ok);
    let plan = parse_reply::<BuildPlan>(&reply).unwrap();
    assert_eq!(plan.engine, None);
    assert_eq!(plan.pack, PackFormat::None);
}

#[test]
fn the_plan_asks_ember_for_the_scripts_unless_an_archive_is_given() {
    for console in Console::ALL {
        let d = console.descriptor();
        assert_eq!(
            plan(&d, false),
            BuildPlan {
                scripts: d.scripts.clone(),
                engine: None,
                pack: PackFormat::None
            }
        );
        assert_eq!(
            plan(&d, true),
            BuildPlan {
                scripts: None,
                engine: None,
                pack: PackFormat::None
            }
        );
    }
    assert_eq!(
        plan(&Console::Psp.descriptor(), false)
            .scripts
            .unwrap()
            .backend,
        ScriptBackend::NativeaotStatic
    );
    assert_eq!(
        plan(&Console::Wiiu.descriptor(), false)
            .scripts
            .unwrap()
            .backend,
        ScriptBackend::Wasm2c
    );
}

#[test]
fn packaging_takes_the_built_archive_from_the_job_and_the_override_first() {
    let d = Console::Vita.descriptor();
    let mut built = job("/o");
    built.scripts = vec!["/b/Game.modules".into(), "/b/Game.a".into()];
    let beside = Fake::new(&[], &["/b/Game.linkargs"]);
    assert_eq!(
        script_archive(&d, &built, None, &beside),
        Ok(PathBuf::from("/b/Game.a"))
    );
    assert_eq!(
        script_archive(&d, &built, Some("/elsewhere/Other.a".into()), &beside),
        Ok(PathBuf::from("/elsewhere/Other.a"))
    );

    let alone = Fake::new(&[], &[]);
    assert!(
        script_archive(&d, &built, None, &alone)
            .unwrap_err()
            .contains("no /b/Game.linkargs next to the script archive /b/Game.a")
    );

    let mut managed = job("/o");
    managed.scripts = vec!["/g/bin/ember/Release/Game.dll".into()];
    let error = script_archive(&d, &managed, None, &beside).unwrap_err();
    assert!(
        error.contains("built for vita-arm")
            && error.contains("Game.dll")
            && error.contains(LINKED_SCRIPT_ENV),
        "{error}"
    );
}
