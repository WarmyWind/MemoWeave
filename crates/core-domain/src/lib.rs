//! Shared value types and ports. No database, model provider, or desktop dependencies.
pub mod calendar;
pub mod ports;
pub mod types;
pub use types::*;
pub const PROTOCOL_VERSION: u32 = 1;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
