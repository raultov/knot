//! Issue #91: `impl Gauge` in `src/gauge/ops.rs`, for the `Gauge` of
//! `src/gauge.rs` imported with `use super::Gauge`, next to another `Gauge`
//! with a same-named method in `src/decoy.rs`.
//!
//! Issue #107: the same `Gauge` reached through a glob import
//! (`src/gauge/glob_ops.rs`) and written as a path (`src/gauge/path_ops.rs`).

pub mod decoy;
pub mod gauge;
