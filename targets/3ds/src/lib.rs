pub mod audio;
pub mod citro;
pub mod cooked;
pub mod cache;
#[cfg(feature = "render3d")]
pub mod cut;
#[cfg(feature = "render3d")]
pub mod mesh_cache;
#[cfg(feature = "render3d")]
pub mod skin;
pub mod input;
#[cfg(feature = "replay")]
pub mod replay;
pub mod second_screen;
#[cfg(feature = "render3d")]
pub mod lighting;
pub mod texture;

#[cfg(target_os = "horizon")]
mod app;
#[cfg(target_os = "horizon")]
mod gpu;
#[cfg(all(target_os = "horizon", feature = "render3d"))]
mod render3d;
#[cfg(all(target_os = "horizon", feature = "net-http"))]
mod soc;
#[cfg(target_os = "horizon")]
mod sys;

#[cfg(target_os = "horizon")]
pub use app::run;

pub const WINDOW_WIDTH: u32 = 400;
pub const WINDOW_HEIGHT: u32 = 240;
pub const SECOND_WIDTH: u32 = 320;
pub const SECOND_HEIGHT: u32 = 240;
pub const ASSET_ROOT: &str = "romfs:/";
pub const SAVE_ROOT: &str = "sdmc:/3ds";
