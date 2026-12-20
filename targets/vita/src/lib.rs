pub mod audio;
pub mod input;
pub mod quad;
pub mod texture;

#[cfg(target_os = "vita")]
mod app;
#[cfg(target_os = "vita")]
mod gpu;
#[cfg(all(target_os = "vita", feature = "render3d"))]
mod render3d;
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
mod sys;
#[cfg(feature = "render3d")]
pub mod uniforms;

#[cfg(target_os = "vita")]
pub use app::run;

pub const WINDOW_WIDTH: u32 = 960;
pub const WINDOW_HEIGHT: u32 = 544;
pub const ASSET_ROOT: &str = "app0:/";
pub const SAVE_ROOT: &str = "ux0:data";
