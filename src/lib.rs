//! voxbench library crate: cross-platform ASR evaluation workbench.
//! The binary in `main.rs` is a thin CLI over this library.

pub mod adapters;
pub mod align;
pub mod compare;
pub mod config;
pub mod manifest;
pub mod metrics;
pub mod report;
pub mod runner;
pub mod textnorm;
pub mod wav;
