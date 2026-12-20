pub mod audio;
pub mod input;
#[cfg(feature = "render3d")]
pub mod lighting;
#[cfg(feature = "render3d")]
pub mod mesh;
pub mod quad;
pub mod texture;

#[cfg(libogc)]
mod app;
#[cfg(libogc)]
mod gx;
#[cfg(all(libogc, feature = "render3d"))]
mod render3d;
#[cfg_attr(not(libogc), allow(dead_code))]
mod sys;

#[cfg(libogc)]
pub use app::run;
