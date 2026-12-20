pub mod audio;
pub mod input;

#[cfg(all(target_os = "horizon", target_arch = "aarch64"))]
mod app;
#[cfg(all(target_os = "horizon", target_arch = "aarch64"))]
mod sys;

#[cfg(all(target_os = "horizon", target_arch = "aarch64"))]
pub use app::run;
#[cfg(all(target_os = "horizon", target_arch = "aarch64"))]
getrandom::register_custom_getrandom!(sys::fill_random);

use std::path::Path;

use ember_asset::Source;
use ember_host::{PROJECT_ASSET, Project};
use ember_platform::LoopConfig;
use ember_render::RenderOptions;

pub const HANDHELD: (u32, u32) = (1280, 720);
pub const DOCKED: (u32, u32) = (1920, 1080);
pub const ASSET_ROOT: &str = "romfs:/";
pub const SAVE_ROOT: &str = "sdmc:/switch";
pub const DUMP_FILE: &str = "dump-frames";
pub const FIXED_DT_FILE: &str = "fixed-dt";

pub fn resolution(docked: bool) -> (u32, u32) {
    if docked { DOCKED } else { HANDHELD }
}

pub fn scale_factor(height: u32) -> f64 {
    f64::from(height) / f64::from(HANDHELD.1)
}

pub fn project(assets: &dyn Source) -> (Project, RenderOptions) {
    let parsed = assets
        .read(PROJECT_ASSET)
        .map_err(|e| e.to_string())
        .and_then(|bytes| {
            let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
            ember_project::parse(text).map_err(|e| e.to_string())
        });
    match parsed {
        Ok(file) => {
            let name = file
                .project
                .id
                .clone()
                .unwrap_or_else(|| file.project.name.clone());
            let render = RenderOptions::from_engine_settings(&file.default_run_engine());
            let physics = file.engine.physics;
            (
                Project {
                    name,
                    physics,
                    config: LoopConfig::from_project_file(file),
                },
                render,
            )
        }
        Err(e) => {
            log::warn!("{PROJECT_ASSET}: {e}");
            (
                Project {
                    name: String::new(),
                    config: LoopConfig::default(),
                    physics: None,
                },
                RenderOptions::default(),
            )
        }
    }
}

pub fn dump_frames(dirs: &[&Path]) -> Vec<u64> {
    let mut frames: Vec<u64> = dirs
        .iter()
        .find_map(|dir| std::fs::read_to_string(dir.join(DUMP_FILE)).ok())
        .unwrap_or_default()
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|n| n.parse().ok())
        .collect();
    frames.sort_unstable();
    frames.dedup();
    frames
}

pub fn fixed_dt(dirs: &[&Path]) -> Option<f32> {
    let text = dirs
        .iter()
        .find_map(|dir| std::fs::read_to_string(dir.join(FIXED_DT_FILE)).ok())?;
    text.trim().parse().ok().filter(|dt: &f32| *dt > 0.0)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ember_asset::MemorySource;
    use ember_platform::InputPolicy;
    use ember_render::ember_gfx::{QualitySetting, QualityTier};

    use super::*;

    #[test]
    fn the_packed_project_names_the_save_folder_the_loop_and_the_quality() {
        let assets = MemorySource::new();
        let (fallback, render) = project(&assets);
        assert_eq!(
            (fallback.name.as_str(), fallback.config.input_policy),
            ("", InputPolicy::default())
        );
        assert_eq!(render.quality, RenderOptions::default().quality);
        assets.insert(
            PROJECT_ASSET,
            br#"{ "version": 1, "project": { "name": "My Game" }, "settings": { "input": { "touchMouse": true } },
                  "engine": { "graphicsQuality": "medium" } }"#
                .to_vec(),
        );
        let (parsed, render) = project(&assets);
        assert_eq!(parsed.name, "My Game");
        assert!(parsed.config.input_policy.touch_mouse);
        assert_eq!(render.quality, QualitySetting::Tier(QualityTier::Medium));
        assert_eq!(
            ember_host::storage_dir(SAVE_ROOT, &parsed.name),
            PathBuf::from("sdmc:/switch/My_Game")
        );
        assert_eq!(
            ember_host::storage_dir(SAVE_ROOT, ""),
            PathBuf::from("sdmc:/switch/ember")
        );
        assert_eq!(
            ember_host::storage_dir(SAVE_ROOT, "dev.ember.cloth"),
            PathBuf::from("sdmc:/switch/dev.ember.cloth")
        );
    }

    #[test]
    fn docked_draws_1080p_with_the_handheld_layout() {
        assert_eq!(resolution(false), (1280, 720));
        assert_eq!(resolution(true), (1920, 1080));
        assert_eq!(scale_factor(720), 1.0);
        assert_eq!(scale_factor(1080), 1.5);
    }

    fn dirs(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!("ember-switch-{name}-{}", std::process::id()));
        let (save, romfs) = (dir.join("save"), dir.join("romfs"));
        std::fs::create_dir_all(&save).unwrap();
        std::fs::create_dir_all(&romfs).unwrap();
        (dir, save, romfs)
    }

    #[test]
    fn the_dump_list_is_sorted_numbers_from_the_first_file_and_missing_means_none() {
        let (dir, save, romfs) = dirs("dump");
        assert!(dump_frames(&[&save, &romfs]).is_empty());
        std::fs::write(romfs.join(DUMP_FILE), "30").unwrap();
        assert_eq!(dump_frames(&[&save, &romfs]), [30]);
        std::fs::write(save.join(DUMP_FILE), "120, 60\n60 x 240,").unwrap();
        assert_eq!(dump_frames(&[&save, &romfs]), [60, 120, 240]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_fixed_step_is_a_positive_number_of_seconds_from_the_first_file() {
        let (dir, save, romfs) = dirs("dt");
        assert_eq!(fixed_dt(&[&save, &romfs]), None);
        std::fs::write(romfs.join(FIXED_DT_FILE), "0.0166667\n").unwrap();
        assert_eq!(fixed_dt(&[&save, &romfs]), Some(0.0166667));
        std::fs::write(save.join(FIXED_DT_FILE), "0").unwrap();
        assert_eq!(fixed_dt(&[&save, &romfs]), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
