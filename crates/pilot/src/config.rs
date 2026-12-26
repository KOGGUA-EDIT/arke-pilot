//! Persistent configuration for `arke-pilot`, stored in `%APPDATA%\Arke\pilot-settings.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::theme::ColorOverrides;

/// Saved split orientation for workspace persistence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedSplitAxis {
    /// Left / Right side-by-side split.
    Horizontal,
    /// Top / Bottom stacked split.
    Vertical,
}

/// Serializable layout tree node for workspace persistence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SavedLayoutNode {
    /// Leaf pane referencing `SavedPane::id`.
    Leaf(u64),
    /// Split dividing space between two subtrees.
    Split {
        /// Horizontal or Vertical split.
        axis: SavedSplitAxis,
        /// Fraction of space given to `first`.
        ratio: f32,
        /// Left or Top child.
        first: Box<Self>,
        /// Right or Bottom child.
        second: Box<Self>,
    },
}

/// Serializable tab state inside a saved pane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    /// Folder path (`None` = `此电脑`).
    pub path: Option<PathBuf>,
    /// Zoom percentage (`0..=100`, encodes `ViewMode`).
    pub zoom_pct: u8,
}

/// Serializable pane group inside a workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPane {
    /// Stable pane id within this workspace snapshot.
    pub id: u64,
    /// Ordered tabs in this pane.
    pub tabs: Vec<SavedTab>,
    /// Index of the active tab.
    pub active_tab: usize,
}

/// Persisted workspace layout + open tabs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    /// Unique workspace id.
    pub id: u64,
    /// User-visible workspace name.
    pub name: String,
    /// Split tree layout.
    pub layout: SavedLayoutNode,
    /// Panes referenced by `layout`.
    pub panes: Vec<SavedPane>,
    /// Focused pane id.
    pub active_pane: u64,
}

/// Persistent user configuration for `arke-pilot`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PilotConfig {
    /// Whether dark mode is active.
    pub dark_mode: bool,
    /// Active theme preset id (`"voidstar"`, `"material-indigo"`, etc.).
    pub preset_id: String,
    /// Dynamic Material 3 seed color (`0xRRGGBB`).
    pub seed_color: u32,
    /// Optional per-role semantic color overrides.
    pub color_overrides: ColorOverrides,
    /// Base UI font size in pixels.
    pub font_size: f32,
    /// Vertical padding / row spacing in pixels.
    pub row_spacing: f32,
    /// Enable Emphasized curve animations.
    pub animations: bool,
    /// Enable rounded corners on cards, pills, and selections.
    pub round_corners: bool,
    /// Enable alternating row background shading.
    pub alternating_rows: bool,
    /// Opacity of inactive split panes (`0.4..=1.0`).
    pub inactive_pane_opacity: f32,
    /// Show file extensions in name column.
    pub show_extensions: bool,
    /// Show clickable breadcrumb bar instead of plain path text.
    pub show_breadcrumbs: bool,
    /// Show hidden files and folders.
    pub show_hidden: bool,
    /// Show hover tooltips with keycaps.
    pub show_tooltips: bool,
    /// Whether the left sidebar is open.
    pub sidebar_open: bool,
    /// Background surface darkness depth (`0.0..=1.0`, `1.0` maps darkest surface to `#000000`).
    pub surface_depth: f32,
    /// Register Arke Pilot as the default Windows folder handler (`HKCU\Software\Classes\Folder`).
    pub default_file_manager: bool,
    /// Also intercept `Win+E` / File Explorer opennewwindow on Windows.
    pub takeover_win_e: bool,
    /// Keep process warm in the background after the last window closes for instant relaunch.
    pub background_resident: bool,
    /// Bookmarked folder paths.
    pub bookmarks: Vec<PathBuf>,
    /// Recently visited folder paths.
    pub recents: Vec<PathBuf>,
    /// Favorited Windows Shell context menu action labels pinned to the top.
    pub favorite_context_actions: Vec<String>,
    /// Custom shortcut overrides (`command_id -> GPUI keystroke string`).
    pub shortcuts: BTreeMap<String, String>,
    /// Saved workspaces (layout + tabs).
    pub workspaces: Vec<WorkspaceRecord>,
    /// Last active workspace id (restored on next launch).
    pub active_workspace_id: u64,
}

impl Default for PilotConfig {
    fn default() -> Self {
        Self {
            dark_mode: true,
            preset_id: "voidstar".to_owned(),
            seed_color: 0x0095D5,
            color_overrides: ColorOverrides::default(),
            font_size: 13.0,
            row_spacing: 6.0,
            animations: true,
            round_corners: true,
            alternating_rows: true,
            inactive_pane_opacity: 0.85,
            show_extensions: true,
            show_breadcrumbs: true,
            show_hidden: false,
            show_tooltips: true,
            sidebar_open: true,
            surface_depth: 0.0,
            default_file_manager: false,
            takeover_win_e: false,
            background_resident: cfg!(target_os = "linux"),
            bookmarks: Vec::new(),
            recents: Vec::new(),
            favorite_context_actions: Vec::new(),
            shortcuts: BTreeMap::new(),
            workspaces: Vec::new(),
            active_workspace_id: 1,
        }
    }
}

/// Returns the default configuration file path (`%APPDATA%\Arke\pilot-settings.json` on Windows,
/// Application Support on macOS, or `$XDG_CONFIG_HOME/arke/pilot-settings.json` on Linux).
pub fn config_path() -> PathBuf {
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Arke").join("pilot-settings.json");
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("Arke")
            .join("pilot-settings.json");
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            return PathBuf::from(xdg).join("arke").join("pilot-settings.json");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join(".config")
                .join("arke")
                .join("pilot-settings.json");
        }
    }
    PathBuf::from("pilot-settings.json")
}

impl PilotConfig {
    /// Loads configuration from [`config_path`], falling back to defaults if missing or invalid.
    pub fn load() -> Self {
        Self::load_from(&config_path())
    }

    /// Loads configuration from an explicit `path`, falling back to defaults on error.
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut cfg) => {
                cfg.font_size = cfg.font_size.clamp(10.0, 22.0);
                cfg.row_spacing = cfg.row_spacing.clamp(2.0, 16.0);
                cfg.inactive_pane_opacity = cfg.inactive_pane_opacity.clamp(0.4, 1.0);
                cfg.surface_depth = cfg.surface_depth.clamp(0.0, 1.0);
                cfg
            }
            Err(err) => {
                log::warn!("failed to parse {}: {err}", path.display());
                Self::default()
            }
        }
    }

    /// Saves configuration to [`config_path`].
    pub fn save(&self) {
        self.save_to(&config_path());
    }

    /// Saves configuration to an explicit `path`.
    pub fn save_to(&self, path: &Path) {
        if let Some(parent) = path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            log::warn!("failed to create config dir {}: {err}", parent.display());
            return;
        }
        match serde_json::to_string_pretty(self) {
            Ok(json) => {
                if let Err(err) = std::fs::write(path, json) {
                    log::warn!("failed to write {}: {err}", path.display());
                }
            }
            Err(err) => log::warn!("failed to serialize pilot config: {err}"),
        }
    }

    /// Records `path` at the front of `recents`, deduplicated and capped at 12 entries.
    pub fn push_recent(&mut self, path: PathBuf) {
        self.recents.retain(|p| p != &path);
        self.recents.insert(0, path);
        self.recents.truncate(12);
    }

    /// Toggles `path` in `bookmarks`; returns `true` if now bookmarked.
    pub fn toggle_bookmark(&mut self, path: PathBuf) -> bool {
        if let Some(ix) = self.bookmarks.iter().position(|p| p == &path) {
            self.bookmarks.remove(ix);
            false
        } else {
            self.bookmarks.push(path);
            true
        }
    }

    /// Toggles a context menu action `label` in `favorite_context_actions`; returns `true` if favorited.
    pub fn toggle_favorite_context_action(&mut self, label: String) -> bool {
        if let Some(ix) = self.favorite_context_actions.iter().position(|s| s == &label) {
            self.favorite_context_actions.remove(ix);
            false
        } else {
            self.favorite_context_actions.push(label);
            true
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    #[test]
    fn save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join("arke_pilot_cfg_test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("pilot-settings.json");

        let mut cfg = PilotConfig {
            dark_mode: false,
            seed_color: 0x6750A4,
            ..Default::default()
        };
        cfg.shortcuts.insert("new_tab".into(), "ctrl-n".into());
        cfg.save_to(&file);

        let loaded = PilotConfig::load_from(&file);
        assert_eq!(loaded, cfg);

        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn workspace_persistence_roundtrip() {
        let dir = std::env::temp_dir().join("arke_pilot_ws_test");
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("pilot-ws.json");

        let mut cfg = PilotConfig::default();
        cfg.active_workspace_id = 2;
        cfg.workspaces.push(WorkspaceRecord {
            id: 2,
            name: "开发工作区".to_owned(),
            layout: SavedLayoutNode::Split {
                axis: SavedSplitAxis::Horizontal,
                ratio: 0.45,
                first: Box::new(SavedLayoutNode::Leaf(1)),
                second: Box::new(SavedLayoutNode::Leaf(2)),
            },
            panes: vec![
                SavedPane {
                    id: 1,
                    tabs: vec![SavedTab {
                        path: Some(PathBuf::from(r"D:\app edit")),
                        zoom_pct: 16,
                    }],
                    active_tab: 0,
                },
                SavedPane {
                    id: 2,
                    tabs: vec![SavedTab {
                        path: None,
                        zoom_pct: 10,
                    }],
                    active_tab: 0,
                },
            ],
            active_pane: 2,
        });
        cfg.save_to(&file);

        let loaded = PilotConfig::load_from(&file);
        assert_eq!(loaded.active_workspace_id, 2);
        assert_eq!(loaded.workspaces.len(), 1);
        assert_eq!(loaded.workspaces[0].name, "开发工作区");

        let _ = std::fs::remove_file(&file);
    }
}
