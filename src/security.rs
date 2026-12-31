//! Desktop unlock methods wrap the same workspace key used by core.
pub(crate) use parchment_core::security::*;

#[cfg(target_os = "linux")]
mod fido;
pub(crate) mod quick;
#[cfg(windows)]
pub(crate) mod secrets;
