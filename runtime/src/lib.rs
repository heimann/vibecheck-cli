//! Runtime evidence for vibecheck: an app states claims in
//! `runtime-claims.toml`, records signed observations of them while it runs,
//! and this crate checks those observations and decides each claim's
//! standing. A claim the evidence contradicts is never reported as holding.
#![forbid(unsafe_code)]

pub mod claims;
pub mod encoding;
pub mod evidence;
pub mod judge;
pub mod limits;
pub mod record;
pub mod render;
pub mod sources;
