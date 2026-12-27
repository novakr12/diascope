//! Diascope - a single-binary, folder-native photo and video gallery.
//!
//! The crate is split into a small library (this file) and a thin binary
//! (`src/main.rs`) so the core pieces can be tested and reused:
//!
//! * [`config`] - command line, environment and persisted user settings.
//! * [`db`] - SQLite metadata index (WAL, single-transaction batch upserts).
//! * [`scanner`] - read-only library scanner plus filesystem watcher.
//! * [`share`] - LAN / Tailscale address detection, QR codes and the share listener.
//! * [`thumbs`] - JPEG thumbnail cache with bounded concurrency.
//! * [`server`] - embedded UI, REST API, ranged originals and SSE events.
//!
//! The library folder is treated as strictly read-only: everything Diascope
//! derives lives in a private cache directory.

pub mod config;
pub mod db;
pub mod scanner;
pub mod server;
pub mod share;
pub mod thumbs;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
