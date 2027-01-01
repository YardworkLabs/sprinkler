#![cfg_attr(not(feature = "host"), no_std)]

extern crate alloc;

pub mod config;
pub mod exports;
#[cfg(not(feature = "host"))]
mod rt;
pub mod service;
mod sha1;
pub mod sys;
pub mod ws;

pub use ember_sync;
