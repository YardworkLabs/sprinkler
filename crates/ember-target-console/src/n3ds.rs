use crate::{DEVKITPRO_TOOLS, Environment, PackageOptions, Requirement};

pub const CIA_ENV: &str = "EMBER_3DS_CIA";
pub const REPLAY_ENV: &str = "EMBER_3DS_REPLAY";
pub const MEMORY_ENV: &str = "EMBER_3DS_MEMORY";
pub const HEAP_ENV: &str = "EMBER_3DS_HEAP_MIB";
pub const LINEAR_ENV: &str = "EMBER_3DS_LINEAR_MIB";
pub const TOOLS_ENV: &str = "EMBER_3DS_TOOLS";

pub const MEMORY_MODES_MIB: [u32; 6] = [64, 72, 80, 96, 124, 178];
pub const DEFAULT_MEMORY_MIB: u32 = 64;
pub const DEFAULT_HEAP_MIB: u32 = 16;
pub const DEFAULT_LINEAR_MIB: u32 = 8;

pub const CIA_REQUIREMENTS: &[Requirement] = &[Requirement::Tools {
    dirs: &[(TOOLS_ENV, None, ""), DEVKITPRO_TOOLS],
    tools: &["makerom", "bannertool"],
}];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub cia: bool,
    pub replay: bool,
    pub memory_mib: Option<u32>,
    pub heap_mib: Option<u32>,
    pub linear_mib: Option<u32>,
}

impl Options {
    pub fn from_env(env: &dyn Environment) -> Result<Options, String> {
        let cia = parse_switch(env, CIA_ENV)?;
        let replay = parse_switch(env, REPLAY_ENV)?;
        let memory_mib = env
            .var(MEMORY_ENV)
            .map(|text| parse_memory(&text))
            .transpose()?;
        let heap_mib = env
            .var(HEAP_ENV)
            .map(|text| parse_mib(HEAP_ENV, &text))
            .transpose()?;
        let linear_mib = env
            .var(LINEAR_ENV)
            .map(|text| parse_mib(LINEAR_ENV, &text))
            .transpose()?;
        let options = Options {
            cia,
            replay,
            memory_mib,
            heap_mib,
            linear_mib,
        };
        options.check_fit()?;
        Ok(options)
    }

    fn check_fit(&self) -> Result<(), String> {
        let memory = self.memory_mib.unwrap_or(DEFAULT_MEMORY_MIB);
        let heaps = self.heap_mib.unwrap_or(DEFAULT_HEAP_MIB)
            + self.linear_mib.unwrap_or(DEFAULT_LINEAR_MIB);
        if heaps < memory {
            Ok(())
        } else {
            Err(format!(
                "{HEAP_ENV} and {LINEAR_ENV} take {heaps} MiB, which leaves nothing of the {memory}MB memory mode for the code and the GC"
            ))
        }
    }

    pub fn package(&self) -> PackageOptions {
        let mut options = PackageOptions::default();
        if self.cia {
            options.flags.push("--cia".to_owned());
            options.extensions.push("cia");
            options.requirements.extend(CIA_REQUIREMENTS);
        }
        if self.replay {
            options.flags.push("--replay".to_owned());
        }
        let values = [
            ("--memory", self.memory_mib.map(|m| format!("{m}MB"))),
            ("--heap", self.heap_mib.map(|m| m.to_string())),
            ("--linear", self.linear_mib.map(|m| m.to_string())),
        ];
        for (flag, value) in values {
            if let Some(value) = value {
                options.flags.extend([flag.to_owned(), value]);
            }
        }
        options
    }
}

fn parse_switch(env: &dyn Environment, name: &str) -> Result<bool, String> {
    match env.var(name).as_deref() {
        None | Some("0") => Ok(false),
        Some("1") => Ok(true),
        Some(other) => Err(format!("{name} is 1 or 0, not {other:?}")),
    }
}

fn parse_memory(text: &str) -> Result<u32, String> {
    text.strip_suffix("MB")
        .and_then(|m| m.parse::<u32>().ok())
        .filter(|m| MEMORY_MODES_MIB.contains(m))
        .ok_or_else(|| {
            let modes: Vec<String> = MEMORY_MODES_MIB.iter().map(|m| format!("{m}MB")).collect();
            format!("{MEMORY_ENV} is one of {}, not {text:?}", modes.join(", "))
        })
}

fn parse_mib(name: &str, text: &str) -> Result<u32, String> {
    let largest = MEMORY_MODES_MIB[MEMORY_MODES_MIB.len() - 1];
    text.parse::<u32>()
        .ok()
        .filter(|m| (1..largest).contains(m))
        .ok_or_else(|| {
            format!(
                "{name} is a whole number of MiB from 1 to {}, not {text:?}",
                largest - 1
            )
        })
}
