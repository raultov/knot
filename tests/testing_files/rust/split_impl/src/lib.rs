//! Issue #91: `impl Gauge` in `src/gauge/ops.rs`, for the `Gauge` of
//! `src/gauge.rs` imported with `use super::Gauge`, next to another `Gauge`
//! with a same-named method in `src/decoy.rs`.

pub mod decoy;
pub mod gauge;
