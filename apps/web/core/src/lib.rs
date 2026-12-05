//! The Licash wallet in a web page's worker.

#[cfg_attr(
    not(all(target_family = "wasm", target_os = "unknown")),
    allow(dead_code)
)]
mod metadata;
#[cfg_attr(
    not(all(target_family = "wasm", target_os = "unknown")),
    allow(dead_code)
)]
mod views;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod fetch;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod operations;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
mod worker;

#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub use worker::{call, round, state, storage};
