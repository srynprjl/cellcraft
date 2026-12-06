//! Document layer: cells, notebooks, execution state and sessions.
//!
//! Nothing here knows about egui, tokio or kernels, which is what keeps the document model
//! testable without a window or a Python installation.

pub mod cell;
pub mod execution;
pub mod notebook;
pub mod session;
