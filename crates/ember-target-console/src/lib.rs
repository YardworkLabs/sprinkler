use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use ember_target::{
    Artifact, BuildPlan, Descriptor, Doctor, PackFormat, PackageJob, ProjectJob, Target,
};

pub const LINKED_SCRIPT_ENV: &str = "EMBER_LINKED_SCRIPT";
pub const CONSOLE_NIGHTLY: &str = "nightly-2026-12-15";
pub const DOTNET_SDK_MAJOR: u32 = 10;

pub mod n3ds;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Console {
    Psp,
    Vita,
    N3ds,
    Wii,
    Gamecube,
    Wiiu,
    Switch,
}

pub enum Output {
    InGameFolder(&'static str),
    BesideGameFolder(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Requirement {
    Env(&'static str),
    File {
        root: &'static str,
        default: Option<&'static str>,
        path: &'static str,
    },
    Tools {
        dirs: &'static [(&'static str, Option<&'static str>, &'static str)],
        tools: &'static [&'static str],
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageOptions {
    pub flags: Vec<String>,
    pub extensions: Vec<&'static str>,
    pub requirements: Vec<&'static Requirement>,
}

pub(crate) const DEVKITPRO_TOOLS: (&str, Option<&str>, &str) = ("DEVKITPRO", None, "tools/bin");
const DEVKITPPC_BIN: (&str, Option<&str>, &str) = ("DEVKITPPC", None, "bin");
const DEVKITA64_BIN: (&str, Option<&str>, &str) = ("DEVKITA64", None, "bin");
const AZAHAR_RUNNER: &str = "tools/3ds/run-azahar.sh";

impl Console {
    pub const ALL: [Console; 7] = [
        Console::Psp,
        Console::Vita,
        Console::N3ds,
        Console::Wii,
        Console::Gamecube,
        Console::Wiiu,
        Console::Switch,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Console::Psp => "psp",
            Console::Vita => "vita",
            Console::N3ds => "3ds",
            Console::Wii => "wii",
            Console::Gamecube => "gamecube",
            Console::Wiiu => "wiiu",
            Console::Switch => "switch",
        }
    }

    pub fn descriptor_text(self) -> &'static str {
        match self {
            Console::Psp => include_str!("../../../targets/psp/target.toml"),
            Console::Vita => include_str!("../../../targets/vita/target.toml"),
            Console::N3ds => include_str!("../../../targets/3ds/target.toml"),
            Console::Wii => include_str!("../../../targets/wii/target.toml"),
            Console::Gamecube => include_str!("../../../targets/gamecube/target.toml"),
            Console::Wiiu => include_str!("../../../targets/wiiu/target.toml"),
            Console::Switch => include_str!("../../../targets/switch/target.toml"),
        }
    }

    pub fn descriptor(self) -> Descriptor {
        Descriptor::parse(self.descriptor_text())
            .unwrap_or_else(|e| panic!("targets/{}/target.toml: {e}", self.name()))
    }

    pub fn build_script(self) -> &'static str {
        match self {
            Console::Psp => "tools/psp/build-eboot.sh",
            Console::Vita => "tools/vita/build-vpk.sh",
            Console::N3ds => "tools/3ds/build-3dsx.sh",
            Console::Wii | Console::Gamecube => "tools/wii/build-dol.sh",
            Console::Wiiu => "tools/wiiu/build-wuhb.sh",
            Console::Switch => "tools/switch/build-nro.sh",
        }
    }

    pub fn script_flags(self) -> &'static [&'static str] {
        match self {
            Console::Gamecube => &["--gamecube"],
            _ => &[],
        }
    }

    pub fn output(self) -> Output {
        match self {
            Console::Psp => Output::InGameFolder("EBOOT.PBP"),
            Console::Wii | Console::Gamecube => Output::InGameFolder("boot.dol"),
            Console::Vita => Output::BesideGameFolder("vpk"),
            Console::N3ds => Output::BesideGameFolder("3dsx"),
            Console::Wiiu => Output::BesideGameFolder("wuhb"),
            Console::Switch => Output::BesideGameFolder("nro"),
        }
    }

    pub fn requirements(self) -> &'static [Requirement] {
        match self {
            Console::Psp => &[
                Requirement::Env("PSP_O32"),
                Requirement::Env("PSPDEV"),
                Requirement::Tools {
                    dirs: &[("PSP_O32", None, "bin"), ("PSPDEV", None, "bin")],
                    tools: &[
                        "psp-o32-clang",
                        "psp-o32-link",
                        "psp-ar",
                        "psp-fixup-imports",
                        "psp-prxgen",
                        "mksfoex",
                        "pack-pbp",
                    ],
                },
            ],
            Console::Vita => &[Requirement::Tools {
                dirs: &[("VITASDK", Some("/usr/local/vitasdk"), "bin")],
                tools: &[
                    "arm-vita-eabi-gcc",
                    "vita-elf-create",
                    "vita-make-fself",
                    "vita-mksfoex",
                    "vita-pack-vpk",
                ],
            }],
            Console::N3ds => &[
                Requirement::Env("DEVKITPRO"),
                Requirement::Tools {
                    dirs: &[("DEVKITARM", None, "bin")],
                    tools: &["arm-none-eabi-gcc"],
                },
                Requirement::File {
                    root: "DEVKITPRO",
                    default: None,
                    path: "libctru/lib/libctru.a",
                },
                Requirement::File {
                    root: "DEVKITPRO",
                    default: None,
                    path: "libctru/lib/libcitro2d.a",
                },
                Requirement::File {
                    root: "DEVKITPRO",
                    default: None,
                    path: "libctru/lib/libcitro3d.a",
                },
                Requirement::Tools {
                    dirs: &[DEVKITPRO_TOOLS],
                    tools: &["smdhtool", "3dsxtool"],
                },
                Requirement::Tools {
                    dirs: &[],
                    tools: &["python3"],
                },
            ],
            Console::Wii | Console::Gamecube => &[
                Requirement::Env("DEVKITPRO"),
                Requirement::Tools {
                    dirs: &[DEVKITPPC_BIN, DEVKITPRO_TOOLS],
                    tools: &["powerpc-eabi-gcc", "powerpc-eabi-ar", "elf2dol"],
                },
            ],
            Console::Wiiu => &[
                Requirement::Env("DEVKITPRO"),
                Requirement::Tools {
                    dirs: &[DEVKITPPC_BIN, DEVKITPRO_TOOLS],
                    tools: &[
                        "powerpc-eabi-gcc",
                        "powerpc-eabi-ar",
                        "powerpc-eabi-objcopy",
                        "elf2rpl",
                        "wuhbtool",
                    ],
                },
                Requirement::File {
                    root: "DEVKITPRO",
                    default: None,
                    path: "wut/include",
                },
            ],
            Console::Switch => &[
                Requirement::Env("DEVKITPRO"),
                Requirement::Tools {
                    dirs: &[DEVKITA64_BIN, DEVKITPRO_TOOLS],
                    tools: &[
                        "aarch64-none-elf-gcc",
                        "aarch64-none-elf-ar",
                        "elf2nro",
                        "nacptool",
                    ],
                },
                Requirement::File {
                    root: "DEVKITPRO",
                    default: None,
                    path: "libnx/lib/libnx.a",
                },
                Requirement::File {
                    root: "DEVKITPRO",
                    default: None,
                    path: "portlibs/switch/lib/libEGL.a",
                },
                Requirement::Tools {
                    dirs: &[],
                    tools: &["python3"],
                },
            ],
        }
    }

    pub fn package_options(self, env: &dyn Environment) -> Result<PackageOptions, String> {
        match self {
            Console::N3ds => Ok(n3ds::Options::from_env(env)?.package()),
            _ => Ok(PackageOptions::default()),
        }
    }
}

pub fn source_root() -> PathBuf {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .ancestors()
        .nth(2)
        .expect("the crate sits at crates/<name>");
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}

pub trait Environment {
    fn var(&self, name: &str) -> Option<String>;
    fn exists(&self, path: &Path) -> bool;
    fn nightly_has_rust_src(&self) -> Result<(), String>;
    fn dotnet_sdk(&self) -> Result<(), String>;
    fn locate_azahar(&self) -> Result<(), String>;
}

pub struct Host;

impl Environment for Host {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn nightly_has_rust_src(&self) -> Result<(), String> {
        let output = Command::new("rustc")
            .args([format!("+{CONSOLE_NIGHTLY}"), "--print".into(), "sysroot".into()])
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .ok_or_else(|| format!("no {CONSOLE_NIGHTLY} toolchain (rustup toolchain install {CONSOLE_NIGHTLY} --component rust-src)"))?;
        let sysroot = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
        if sysroot.join("lib/rustlib/src/rust/library").is_dir() {
            Ok(())
        } else {
            Err(format!(
                "{CONSOLE_NIGHTLY} has no rust-src (rustup component add rust-src --toolchain {CONSOLE_NIGHTLY})"
            ))
        }
    }

    fn dotnet_sdk(&self) -> Result<(), String> {
        let output = Command::new("dotnet")
            .arg("--list-sdks")
            .stderr(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .ok_or_else(|| format!("no dotnet on PATH to build the game's scripts (install a .NET {DOTNET_SDK_MAJOR} SDK, or set {LINKED_SCRIPT_ENV})"))?;
        let major = format!("{DOTNET_SDK_MAJOR}.");
        if String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|l| l.starts_with(&major))
        {
            Ok(())
        } else {
            Err(format!(
                "dotnet has no .NET {DOTNET_SDK_MAJOR} SDK to build the game's scripts (dotnet --list-sdks)"
            ))
        }
    }

    fn locate_azahar(&self) -> Result<(), String> {
        let output = Command::new("bash")
            .arg(source_root().join(AZAHAR_RUNNER))
            .arg("--locate")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not run {AZAHAR_RUNNER}: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
        }
    }
}

fn root_dir(env: &dyn Environment, name: &str, default: Option<&str>) -> Option<PathBuf> {
    let derived = match name {
        "DEVKITARM" => env.var("DEVKITPRO").map(|p| format!("{p}/devkitARM")),
        "DEVKITPPC" => env.var("DEVKITPRO").map(|p| format!("{p}/devkitPPC")),
        "DEVKITA64" => env.var("DEVKITPRO").map(|p| format!("{p}/devkitA64")),
        _ => None,
    };
    env.var(name)
        .or(derived)
        .or(default.map(str::to_owned))
        .map(PathBuf::from)
}

pub fn missing(console: Console, env: &dyn Environment) -> Vec<String> {
    let mut notes = Vec::new();
    for requirement in console.requirements() {
        check(requirement, env, &mut notes);
    }
    match console.package_options(env) {
        Ok(options) => options
            .requirements
            .iter()
            .for_each(|requirement| check(requirement, env, &mut notes)),
        Err(e) => notes.push(e),
    }
    if env.var(LINKED_SCRIPT_ENV).is_none()
        && let Err(e) = env.dotnet_sdk()
    {
        notes.push(e);
    }
    if let Err(e) = env.nightly_has_rust_src() {
        notes.push(e);
    }
    notes
}

fn doctor(console: Console, env: &dyn Environment) -> Doctor {
    let mut notes = missing(console, env);
    let available = notes.is_empty();
    if console == Console::N3ds
        && let Err(error) = env.locate_azahar()
    {
        notes.push(format!("can't run packages: {error}"));
    }
    Doctor { available, notes }
}

fn check(requirement: &Requirement, env: &dyn Environment, notes: &mut Vec<String>) {
    match requirement {
        Requirement::Env(name) => {
            if env.var(name).is_none() {
                notes.push(format!("{name} is not set"));
            }
        }
        Requirement::File {
            root,
            default,
            path,
        } => match root_dir(env, root, *default) {
            Some(dir) if env.exists(&dir.join(path)) => {}
            Some(dir) => notes.push(format!("no {}", dir.join(path).display())),
            None => {}
        },
        Requirement::Tools { dirs, tools } => {
            let searched: Vec<PathBuf> = dirs
                .iter()
                .filter_map(|(root, default, sub)| {
                    root_dir(env, root, *default)
                        .map(|dir| if sub.is_empty() { dir } else { dir.join(sub) })
                })
                .collect();
            if searched.is_empty() && !dirs.is_empty() {
                return;
            }
            let path: Vec<PathBuf> = env
                .var("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default();
            let found = |tool: &str| {
                searched
                    .iter()
                    .chain(&path)
                    .any(|dir| env.exists(&dir.join(tool)))
            };
            let absent: Vec<&str> = tools.iter().copied().filter(|tool| !found(tool)).collect();
            if !absent.is_empty() {
                let mut places: Vec<String> =
                    searched.iter().map(|d| d.display().to_string()).collect();
                if places.is_empty() {
                    places.push("PATH".to_owned());
                }
                notes.push(format!(
                    "no {} in {}",
                    absent.join(", "),
                    places.join(" or ")
                ));
            }
        }
    }
}

pub fn script_arguments(
    console: Console,
    script_archive: &Path,
    job: &PackageJob,
    options: &PackageOptions,
) -> Vec<String> {
    let mut args = vec![
        "--script".to_owned(),
        script_archive.display().to_string(),
        "--project".to_owned(),
        job.project.display().to_string(),
        "--out".to_owned(),
        job.out.display().to_string(),
    ];
    args.extend(console.script_flags().iter().map(|f| (*f).to_owned()));
    args.extend(options.flags.iter().cloned());
    args
}

pub fn artifact(
    console: Console,
    script_archive: &Path,
    out: &Path,
    options: &PackageOptions,
) -> Artifact {
    let name = script_archive
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (directory, file) = match console.output() {
        Output::InGameFolder(file) => (out.join(&name), file.to_owned()),
        Output::BesideGameFolder(extension) => (out.to_path_buf(), format!("{name}.{extension}")),
    };
    let mut archives = vec![directory.join(file)];
    archives.extend(
        options
            .extensions
            .iter()
            .map(|extension| directory.join(format!("{name}.{extension}"))),
    );
    Artifact {
        directory,
        archives,
    }
}

pub const SCRIPT_ARCHIVE_EXTENSION: &str = "a";
pub const LINK_ARGS_EXTENSION: &str = "linkargs";

pub fn plan(descriptor: &Descriptor, script_override: bool) -> BuildPlan {
    let scripts = if script_override {
        None
    } else {
        descriptor.scripts.clone()
    };
    BuildPlan {
        scripts,
        engine: None,
        pack: PackFormat::None,
    }
}

pub fn script_archive(
    descriptor: &Descriptor,
    job: &PackageJob,
    script_override: Option<PathBuf>,
    env: &dyn Environment,
) -> Result<PathBuf, String> {
    if let Some(archive) = script_override {
        return Ok(archive);
    }
    let rid = descriptor
        .scripts
        .as_ref()
        .and_then(|s| s.rid.as_deref())
        .unwrap_or_default();
    let archive = job.scripts.iter().find(|p| p.extension().is_some_and(|e| e == SCRIPT_ARCHIVE_EXTENSION)).ok_or_else(|| {
        let built: Vec<String> = job.scripts.iter().map(|p| p.display().to_string()).collect();
        format!(
            "a {} package needs the game's scripts as a static archive built for {rid} (Name.a with Name.linkargs next to it); the build gave [{}]. \
             Set {LINKED_SCRIPT_ENV}=/abs/Name.a to use one built elsewhere",
            descriptor.display_name,
            built.join(", ")
        )
    })?;
    let link_args = archive.with_extension(LINK_ARGS_EXTENSION);
    if !env.exists(&link_args) {
        return Err(format!(
            "no {} next to the script archive {}",
            link_args.display(),
            archive.display()
        ));
    }
    Ok(archive.clone())
}

fn run_command(
    console: Console,
    artifact: &Artifact,
    device: Option<&str>,
) -> Result<Command, String> {
    if console != Console::N3ds {
        return Err(format!("target {} can't run a package", console.name()));
    }
    if let Some(device) = device.filter(|name| *name != "azahar") {
        return Err(format!(
            "target 3ds runs packages in azahar only, not on {device}"
        ));
    }
    let archive = artifact.archives.first().ok_or_else(|| {
        format!(
            "the 3ds artifact in {} has no archive to run",
            artifact.directory.display()
        )
    })?;
    let mut command = Command::new("bash");
    command
        .arg(source_root().join(AZAHAR_RUNNER))
        .arg("--interactive")
        .arg(archive)
        .stdin(Stdio::null())
        .stdout(Stdio::from(std::io::stderr()));
    Ok(command)
}

pub struct ConsoleTarget {
    console: Console,
    descriptor: Descriptor,
}

impl ConsoleTarget {
    pub fn new(console: Console) -> ConsoleTarget {
        ConsoleTarget {
            console,
            descriptor: console.descriptor(),
        }
    }
}

impl Target for ConsoleTarget {
    fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    fn doctor(&self) -> Doctor {
        doctor(self.console, &Host)
    }

    fn configure(&self, _project: &ProjectJob) -> Result<BuildPlan, String> {
        self.console.package_options(&Host)?;
        Ok(plan(
            &self.descriptor,
            Host.var(LINKED_SCRIPT_ENV).is_some(),
        ))
    }

    fn package(&self, job: &PackageJob) -> Result<Artifact, String> {
        let options = self.console.package_options(&Host)?;
        let script_archive = script_archive(
            &self.descriptor,
            job,
            Host.var(LINKED_SCRIPT_ENV).map(PathBuf::from),
            &Host,
        )?;
        let root = source_root();
        let script = root.join(self.console.build_script());
        let args = script_arguments(self.console, &script_archive, job, &options);
        eprintln!("target: {} {}", self.console.build_script(), args.join(" "));
        let status = Command::new("bash")
            .arg(&script)
            .args(&args)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::from(std::io::stderr()))
            .status()
            .map_err(|e| format!("could not run {}: {e}", script.display()))?;
        if !status.success() {
            return Err(format!("{} failed ({status})", self.console.build_script()));
        }
        let artifact = artifact(self.console, &script_archive, &job.out, &options);
        match artifact.archives.iter().find(|a| !a.is_file()) {
            Some(absent) => Err(format!(
                "{} did not produce {}",
                self.console.build_script(),
                absent.display()
            )),
            None => Ok(artifact),
        }
    }

    fn run(&self, artifact: &Artifact, device: Option<&str>) -> Result<(), String> {
        let status = run_command(self.console, artifact, device)?
            .status()
            .map_err(|e| format!("could not run {AZAHAR_RUNNER}: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("{AZAHAR_RUNNER} failed ({status})"))
        }
    }
}

pub fn serve(console: Console) -> ExitCode {
    ember_target::serve(ConsoleTarget::new(console))
}

#[cfg(test)]
mod tests;
