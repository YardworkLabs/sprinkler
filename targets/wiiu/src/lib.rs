#[cfg(target_arch = "powerpc")]
mod app;
pub mod audio;
#[cfg(target_arch = "powerpc")]
mod gpu;
pub mod input;
pub mod quad;
#[cfg(all(target_arch = "powerpc", feature = "render3d"))]
mod render3d;
#[cfg(target_arch = "powerpc")]
mod sys;
pub mod texture;
#[cfg(feature = "render3d")]
pub mod uniforms;

#[cfg(target_arch = "powerpc")]
pub use app::run;

pub const CONTENT: &str = "fs:/vol/content";
pub const SAVE_ROOT: &str = "fs:/vol/external01/wiiu/saves";
pub const DUMP_DIR: &str = "fs:/vol/external01/ember-frames";
