//! CellCraft library: the notebook document, kernel transport, storage and UI.
//!
//! The binary in `main.rs` is a thin shell around [`app::App`]. Keeping the modules in a library
//! lets the kernel transport and document layers be tested without opening a window.

pub mod app;
pub mod config;
pub mod core;
pub mod extensions;
pub mod kernel;
pub mod storage;
pub mod ui;
pub mod utils;
