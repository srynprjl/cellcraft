//! Persisted preferences, stored in the platform config directory as `config.toml`.

use std::path::{Path, PathBuf};

use craft_settings::Settings;
use serde::{Deserialize, Serialize};

/// Theme selection; `System` follows the desktop's light/dark preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    /// Resolve to a concrete dark/light decision given the desktop's preference.
    pub fn resolve(self, system_dark: Option<bool>) -> bool {
        match self {
            Self::Light => false,
            Self::Dark => true,
            Self::System => system_dark.unwrap_or(true),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }
}

/// Maximum number of recent files kept in the File menu.
pub const MAX_RECENT: usize = 8;

/// CellCraft preferences. Every field has a default so old config files keep working.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: ThemeChoice,
    /// Editor font size in points.
    pub editor_font_size: f32,
    /// Autosave interval in seconds; `0` disables autosave.
    pub autosave_seconds: f32,
    /// Seconds a running cell may go without kernel activity before it is flagged as stalled;
    /// `0` turns the warning off. Silent cells legitimately run for minutes, so the default is
    /// generous.
    pub stall_seconds: f32,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    /// Directory shown first in the file browser.
    pub last_directory: Option<PathBuf>,
    pub recent_files: Vec<PathBuf>,
    /// Kernelspec name chosen for new notebooks.
    pub default_kernel: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            editor_font_size: 13.0,
            autosave_seconds: 15.0,
            stall_seconds: 300.0,
            sidebar_visible: true,
            sidebar_width: 260.0,
            last_directory: None,
            recent_files: Vec::new(),
            default_kernel: "python3".to_owned(),
        }
    }
}

impl Settings for Prefs {
    const APP_ID: &'static str = "cellcraft";
    const SCHEMA_VERSION: u32 = 1;
}

impl Prefs {
    pub fn autosave_interval(&self) -> Option<std::time::Duration> {
        (self.autosave_seconds > 0.5)
            .then(|| std::time::Duration::from_secs_f32(self.autosave_seconds))
    }

    /// How long a running cell may stay silent before it is shown as stalled; `None` when the
    /// warning is turned off.
    pub fn stall_timeout(&self) -> Option<std::time::Duration> {
        (self.stall_seconds > 0.0)
            .then(|| std::time::Duration::from_secs_f32(self.stall_seconds))
    }

    /// Remember an opened/saved file: newest first, deduplicated, bounded.
    pub fn push_recent(&mut self, path: &Path) {
        self.recent_files.retain(|existing| existing != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(MAX_RECENT);
    }

    pub fn remove_recent(&mut self, path: &Path) {
        self.recent_files.retain(|existing| existing != path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_resolution() {
        assert!(ThemeChoice::Dark.resolve(None));
        assert!(!ThemeChoice::Light.resolve(Some(true)));
        assert!(ThemeChoice::System.resolve(Some(true)));
        assert!(!ThemeChoice::System.resolve(Some(false)));
        assert_eq!(ThemeChoice::System.next(), ThemeChoice::Light);
    }

    #[test]
    fn recent_files_are_newest_first_and_bounded() {
        let mut prefs = Prefs::default();
        for index in 0..(MAX_RECENT + 4) {
            prefs.push_recent(Path::new(&format!("/tmp/nb{index}.ipynb")));
        }
        assert_eq!(prefs.recent_files.len(), MAX_RECENT);
        assert!(prefs.recent_files[0].ends_with("nb11.ipynb"));
        prefs.push_recent(Path::new("/tmp/nb11.ipynb"));
        assert_eq!(prefs.recent_files.len(), MAX_RECENT);
        prefs.remove_recent(Path::new("/tmp/nb11.ipynb"));
        assert!(!prefs.recent_files.iter().any(|p| p.ends_with("nb11.ipynb")));
    }

    #[test]
    fn autosave_interval_respects_disable() {
        let mut prefs = Prefs::default();
        assert!(prefs.autosave_interval().is_some());
        prefs.autosave_seconds = 0.0;
        assert!(prefs.autosave_interval().is_none());
    }

    #[test]
    fn stall_timeout_has_a_generous_default_and_can_be_turned_off() {
        let mut prefs = Prefs::default();
        assert_eq!(
            prefs.stall_timeout(),
            Some(std::time::Duration::from_secs(300))
        );
        prefs.stall_seconds = 45.0;
        assert_eq!(prefs.stall_timeout(), Some(std::time::Duration::from_secs(45)));
        prefs.stall_seconds = 0.0;
        assert_eq!(prefs.stall_timeout(), None);
    }

    #[test]
    fn defaults_survive_missing_keys() {
        let prefs: Prefs = serde_json::from_str(r#"{"theme":"dark"}"#)
            .expect("partial config should deserialize");
        assert_eq!(prefs.theme, ThemeChoice::Dark);
        assert_eq!(prefs.sidebar_width, Prefs::default().sidebar_width);
    }
}
