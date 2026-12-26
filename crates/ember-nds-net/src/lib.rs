//! Ember Sync networking for the Nintendo DS host: Ember's own Rust Sync client
//! (`ember-sync` without `std`), a polled `ws://` WebSocket client over dswifi's BSD sockets,
//! and the client half of the engine's `sync` and `instances` modules, exported as the C
//! functions the DS host puts in its module tables. See README.md.
//!
//! With the `host` feature the crate uses `std` sockets, allocator and panics instead, so the
//! same WebSocket client and glue run on a PC (`examples/probe.rs`).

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
