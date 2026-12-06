//! Kernel integration: discovery, installation, protocol and process supervision.

pub mod connection;
pub mod discovery;
pub mod install;
pub mod manager;
pub mod protocol;

pub use discovery::KernelSpec;
pub use manager::{KernelEvent, KernelManager};
