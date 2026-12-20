pub mod audio;
#[cfg(feature = "render3d")]
pub mod clip;
pub mod input;
#[cfg(feature = "render3d")]
pub mod lighting;
pub mod quad;
pub mod texture;

#[cfg(psp)]
mod app;
#[cfg(psp)]
mod gpu;
#[cfg(all(psp, feature = "render3d"))]
mod render3d;
#[cfg_attr(not(psp), allow(dead_code))]
mod sys;

#[cfg(psp)]
pub use app::run;

pub const WINDOW_WIDTH: u32 = 480;
pub const WINDOW_HEIGHT: u32 = 272;
pub const SAVE_ROOT: &str = "ms0:/PSP/SAVEDATA";
