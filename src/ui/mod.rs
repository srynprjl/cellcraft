//! Presentation layer. Every widget reads colours from [`theme::Tokens`] and every user
//! intent leaves the renderer as an [`crate::extensions::Action`].

pub mod cell;
pub mod editor;
pub mod icons;
pub mod output;
pub mod sidebar;
pub mod theme;
pub mod toolbar;
pub mod workspace;
