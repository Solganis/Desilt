pub mod base;
#[cfg(windows)]
pub mod builtin;
pub mod class;
pub mod cleanerml;
pub mod environment;
#[cfg(windows)]
mod handle;
#[cfg(unix)]
#[path = "unix_handle.rs"]
mod handle;
pub mod journal;
pub mod layer;
#[cfg(windows)]
pub mod machine;
pub mod managed;
#[cfg(unix)]
pub mod native;
pub mod platform;
mod pool;
pub mod protect;
pub mod quarantine;
pub mod registry;
mod resolve;
pub mod reviewed;
pub mod rule;
pub mod scan;
pub mod size;
#[cfg(test)]
#[cfg(windows)]
mod testing;
pub mod wildcard;
pub mod winapp2;
