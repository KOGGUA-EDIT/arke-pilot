//! Main `PilotShell` view, state machine, frame animations, drag-and-drop docking, and context menu.

mod pane_view;
mod settings_modal;
mod sidebar;
mod titlebar;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use arke_core::filetype::FileKind;
use arke_core::format::format_size;
use arke_core::{Entry, EntryKind, Fs, NavKind, RealFs, SortColumn};
use arke_platform::types::{ShellMenu, ShellMenuEntry};
use arke_ui::assets::Icon;
use arke_ui::text_input::{InputEvent, TextInput};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Entity, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Render, RenderImage,
    ScrollHandle, SharedString, StatefulInteractiveElement, Window, canvas, div, img, point,
    prelude::*, px, svg,
};

use crate::config::{
    PilotConfig, SavedLayoutNode, SavedPane, SavedSplitAxis, SavedTab, WorkspaceRecord,
};
use crate::keymap::{
    self, ClosePane, CloseTab, CopyFullPath, CopySelected, CursorDown, CursorEnd, CursorHome,
    CursorUp, CutSelected, DeleteSelected, DismissOverlay, DuplicateTab, FocusFilter, FocusPathBar,
    NavBack, NavForward, NavUp, NewFolder, NewTab, NextPane, NextTab, OpenColorCustomizer,
    OpenProperties, OpenSelected, OpenSettings, OpenShortcuts, PasteFiles, PermanentDelete,
    PrevTab, Refresh, RenameSelected, SHELL_CONTEXT, SelectAll, SelectDown, SelectEnd, SelectHome,
    SelectUp, SplitDown, SplitRight, ToggleHidden, ToggleSidebar, ToggleThemeMode,
    TreeCollapseOrParent, TreeExpandOrOpen, Undo, ViewDetails, ViewExtraLargeIcons,
    ViewLargeIcons, ViewList, ViewMediumIcons, ViewTree,
};
use crate::layout::{DockZone, LayoutNode, PaneId, SplitAxis, TabId};
use crate::motion::{self, AnimTrack, CurveKind, SpringSpec, SpringState};
use crate::pane::{KernelMsg, PaneState, TabLocation, TabState, ViewMode};
use crate::picker::{PickerConfig, PickerMode};
use crate::sys::{self, DriveInfo, FileProperties, PlaceItem};
use crate::theme::{self, M3Scheme, state_hover, state_pressed};
use crate::widgets::{
    AnchorBoundsMap, MeasuredHeightsMap, PopoverTransformSpec, bounds_to_rect, m3_keycap,
    place_popover_y, popover_transform_shell, r, tick_switch_springs,
};

/// Payload carried when dragging a folder tab.
#[derive(Clone, Debug)]
pub struct DragTabPayload {
    /// Source pane group.
    pub from_pane: PaneId,
    /// Dragged tab identifier.
    pub tab_id: TabId,
    /// Display title for the drag ghost.
    pub title: SharedString,
    /// Whether the tab is currently on "This PC".
    pub is_this_pc: bool,
}

/// Ghost preview rendered under the cursor while dragging a tab.
pub struct DragTabGhost {
    title: SharedString,
    grab: Point<Pixels>,
    scheme: M3Scheme,
    round_corners: bool,
}

impl Render for DragTabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let card = div()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(r(12.0, self.round_corners))
            .bg(self.scheme.surface_container_high)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(self.scheme.on_surface)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(self.scheme.on_surface_variant)
                    .child("拖放至靶点分组 · 按住 Ctrl 复制"),
            );
        div()
            .pl(self.grab.x + px(14.0))
            .pt(self.grab.y + px(14.0))
            .child(card)
    }
}

/// Returns whether any source path can be dropped into `dest_dir`.
pub fn can_drop_paths_into_dir(sources: &[PathBuf], dest_dir: &Path) -> bool {
    sources.iter().any(|src| {
        src.as_path() != dest_dir
            && src.parent() != Some(dest_dir)
            && !dest_dir.starts_with(src)
    })
}

/// Payload carried when dragging one or more files/folders.
#[derive(Clone, Debug)]
pub struct DragFilesPayload {
    /// Full local paths being dragged alongside their `is_dir` flags.
    pub entries: Vec<(PathBuf, bool)>,
    /// Display label for the first item.
    pub label: SharedString,
    /// File kind of the primary dragged item.
    pub kind: FileKind,
    /// Whether the primary dragged item is a directory.
    pub is_dir: bool,
}

impl DragFilesPayload {
    /// Extracts the owned source paths from this payload.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.entries.iter().map(|(p, _)| p.clone()).collect()
    }
}

/// Global marker storing the active file drag paths for OS OLE drag-out handoff.
#[derive(Clone, Debug)]
pub struct PendingFileDragOut {
    /// Full local paths being dragged.
    pub paths: Vec<PathBuf>,
}

impl gpui::Global for PendingFileDragOut {}

/// Global marker while the OS OLE drag loop owns the pointer outside the window.
pub struct DraggingFilesOutside;

impl gpui::Global for DraggingFilesOutside {}

/// Ghost preview rendered under the cursor while dragging files inside `arke-pilot`.
pub struct DragFilesGhost {
    /// Label of the primary dragged file/folder.
    pub label: SharedString,
    /// Total count of dragged items.
    pub count: usize,
    /// Whether the primary dragged item is a directory.
    pub is_dir: bool,
    /// File kind of the primary dragged item.
    pub kind: FileKind,
    /// Offset from element origin to mouse grab point.
    pub grab: Point<Pixels>,
    /// Active theme scheme.
    pub scheme: M3Scheme,
    /// Rounded corner preference.
    pub round_corners: bool,
}

impl Render for DragFilesGhost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx.has_global::<DraggingFilesOutside>() {
            return div().into_any_element();
        }
        let (icon, icon_color) = if self.is_dir {
            (Icon::Folder, gpui::hsla(0.12, 0.88, 0.58, 1.0))
        } else {
            match self.kind {
                FileKind::Image => (Icon::FtImage, gpui::hsla(0.75, 0.70, 0.65, 1.0)),
                FileKind::Video => (Icon::FtVideo, gpui::hsla(0.92, 0.75, 0.62, 1.0)),
                FileKind::Audio => (Icon::FtAudio, gpui::hsla(0.08, 0.80, 0.60, 1.0)),
                FileKind::Archive => (Icon::FtArchive, gpui::hsla(0.12, 0.75, 0.56, 1.0)),
                FileKind::Code => (Icon::FtCode, self.scheme.primary),
                FileKind::Text => (Icon::FtText, self.scheme.on_surface_variant),
                FileKind::Pdf => (Icon::FtPdf, self.scheme.error),
                FileKind::Document => (Icon::FtDoc, gpui::hsla(0.58, 0.78, 0.60, 1.0)),
                FileKind::Spreadsheet => (Icon::FtSheet, gpui::hsla(0.38, 0.72, 0.52, 1.0)),
                FileKind::Presentation => (Icon::FtSlides, gpui::hsla(0.06, 0.80, 0.58, 1.0)),
                FileKind::Executable => (Icon::FtApp, self.scheme.tertiary),
                FileKind::Shortcut => (Icon::FtShortcut, self.scheme.secondary),
                FileKind::Font => (Icon::FtFont, self.scheme.on_surface_variant),
                FileKind::DiskImage => (Icon::FtDisk, self.scheme.secondary),
                FileKind::Other | FileKind::Folder => {
                    (Icon::PageLine, self.scheme.on_surface_variant)
                }
            }
        };
        let is_copy = window.modifiers().control;
        let card = div()
            .px(px(12.0))
            .py(px(7.0))
            .rounded(r(12.0, self.round_corners))
            .bg(self.scheme.surface_container_high)
            .border_1()
            .border_color(self.scheme.primary)
            .shadow_md()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(svg().path(icon.path()).size(px(15.0)).text_color(icon_color))
            .child(
                div()
                    .max_w(px(220.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(12.5))
                    .text_color(self.scheme.on_surface)
                    .child(self.label.clone()),
            )
            .when(self.count > 1, |d| {
                d.child(
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(r(999.0, self.round_corners))
                        .bg(self.scheme.primary)
                        .text_size(px(11.0))
                        .text_color(self.scheme.on_primary)
                        .child(format!("+{}", self.count - 1)),
                )
            })
            .when(is_copy, |d| {
                d.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(r(6.0, self.round_corners))
                        .bg(self.scheme.secondary_container)
                        .text_size(px(10.0))
                        .text_color(self.scheme.on_secondary_container)
                        .child("复制"),
                )
            });
        div()
            .pl(self.grab.x + px(14.0))
            .pt(self.grab.y + px(14.0))
            .child(card)
            .into_any_element()
    }
}

/// Active tab inside the Settings modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    /// General appearance and browsing options.
    General,
    /// M3 seed color, presets, and semantic overrides.
    Colors,
    /// Interactive keyboard shortcut editor.
    Shortcuts,
}

/// Modal overlay currently shown over the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayState {
    /// No overlay open.
    None,
    /// Settings modal open on a specific tab.
    Settings(SettingsTab),
}

/// Sidebar collapsible section flags.
#[derive(Clone, Copy, Debug)]
pub struct SidebarSections {
    /// Recents section expanded.
    pub recents: bool,
    /// Bookmarks section expanded.
    pub bookmarks: bool,
    /// Storage drives section expanded.
    pub storage: bool,
    /// Places section expanded.
    pub places: bool,
}

impl Default for SidebarSections {
    fn default() -> Self {
        Self {
            recents: true,
            bookmarks: true,
            storage: true,
            places: true,
        }
    }
}

/// Floating tooltip data (e.g. drive info or shortcut hint).
#[derive(Clone, Debug)]
pub struct HoverTip {
    /// Primary title.
    pub title: String,
    /// Key-value detail lines.
    pub lines: Vec<(String, String)>,
    /// Optional shortcut badges `(action_label, key_display)`.
    pub shortcuts: Vec<(String, String)>,
    /// Optional window-space anchor `(left, top)` (e.g. next to a hovered drive row).
    pub anchor: Option<Point<Pixels>>,
}

/// Active split-divider drag state using delta-from-start to prevent jump.
#[derive(Clone, Copy, Debug)]
pub struct DividerDrag {
    /// Split node id being resized.
    pub split_id: u64,
    /// Split orientation.
    pub axis: SplitAxis,
    /// Split ratio at mouse-down.
    pub start_ratio: f32,
    /// Pointer coordinate along `axis` at mouse-down.
    pub start_mouse_px: f32,
    /// Total pixel span of the parent `Split` container along `axis`.
    pub total_px: f32,
}

/// Active rubber-band (marquee) selection state.
#[derive(Clone, Debug)]
pub struct MarqueeState {
    /// Pane group being box-selected.
    pub pane_id: PaneId,
    /// Window-space drag start position.
    pub start: Point<Pixels>,
    /// Current window-space pointer position.
    pub current: Point<Pixels>,
    /// Whether Ctrl/Shift was held when starting the marquee.
    pub additive: bool,
    /// Snapshot of selected entry names before starting an additive marquee.
    pub base_selected: HashSet<Arc<str>>,
}

/// Active file/folder Properties modal state.
#[derive(Clone, Debug)]
pub struct PropertiesModalState {
    /// Loaded item metadata.
    pub props: FileProperties,
    /// Optional recursive directory statistics `(folders, files, total_bytes)`.
    pub dir_stats: Option<(u64, u64, u64)>,
    /// Whether background recursive counting is still running.
    pub dir_stats_loading: bool,
    /// Detected MIME type for non-directory files.
    pub mime_type: Option<String>,
    /// Current default application name (or desktop ID fallback) for files.
    pub default_app_name: Option<String>,
    /// Type-specific extended metadata sections (video, audio, image, PDF, archive, code, ...).
    pub extra_sections: Vec<crate::metadata::PropertySection>,
    /// Whether background extended metadata probing is still running.
    pub extra_loading: bool,
    /// Monotonic generation to discard stale async updates.
    pub gen_id: u64,
}

/// Active "默认打开设置" modal state.
#[derive(Clone, Debug)]
pub(crate) struct DefaultAppModalState {
    /// Loaded MIME type and candidate desktop apps.
    pub query: Option<crate::default_app::DefaultAppQuery>,
    /// Target file path.
    pub path: PathBuf,
    /// True while background discovery is in flight.
    pub loading: bool,
    /// Currently highlighted desktop entry ID.
    pub selected_id: Option<String>,
    /// Monotonic generation to discard stale async updates.
    pub gen_id: u64,
}

/// Target of a right-click context menu.
#[derive(Clone, Debug)]
pub enum ContextMenuTarget {
    /// Right-clicked a file or folder row.
    Entry {
        /// Pane containing the entry.
        pane_id: PaneId,
        /// Full path on disk.
        path: PathBuf,
        /// Display name.
        name: String,
        /// Whether this entry is folder-like.
        is_dir: bool,
    },
    /// Right-clicked empty area inside a folder view.
    EmptyArea {
        /// Pane containing the folder.
        pane_id: PaneId,
        /// Current folder path.
        dir: PathBuf,
    },
    /// Right-clicked a tab pill.
    Tab {
        /// Pane containing the tab.
        pane_id: PaneId,
        /// Tab index.
        tab_index: usize,
    },
}

/// Active cascading submenu inside [`ContextMenuState`].
#[derive(Clone, Debug)]
pub struct ContextSubmenuState {
    /// Index of the parent `Submenu` entry in `shell_menu.entries`.
    pub index: usize,
    /// Submenu title.
    pub label: String,
    /// Relative Y offset inside the context menu card.
    pub anchor_y: f32,
    /// Loaded submenu items.
    pub entries: Vec<ShellMenuEntry>,
    /// Cached GPUI `RenderImage` icons parallel to `entries`.
    pub icon_images: Vec<Option<Arc<RenderImage>>>,
    /// True while lazy-loading via `fill_submenu`.
    pub loading: bool,
}

/// State of the floating right-click context menu.
#[derive(Clone, Debug)]
pub struct ContextMenuState {
    /// Anchor position in window pixels.
    pub pos: Point<Pixels>,
    /// What was right-clicked.
    pub target: ContextMenuTarget,
    /// Real Windows Shell context menu entries, once loaded on a background thread.
    pub shell_menu: Option<ShellMenu>,
    /// Cached GPUI `RenderImage` icons parallel to `shell_menu.entries`.
    pub icon_images: Vec<Option<Arc<RenderImage>>>,
    /// True while querying Windows Shell extensions in the background.
    pub shell_loading: bool,
    /// Generation counter to discard stale async query results.
    pub menu_gen: u64,
    /// Currently open cascading Windows Shell submenu, if any.
    pub open_submenu: Option<ContextSubmenuState>,
    /// Measured window-space bounds of each `Submenu` row for exact submenu Y alignment.
    pub submenu_row_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Whether the pointer is currently inside the main context menu card.
    pub menu_hovered: bool,
    /// Whether the pointer is currently inside the open cascading submenu card.
    pub submenu_hovered: bool,
    /// Grace deadline before closing `open_submenu` when pointer leaves both cards.
    pub submenu_close_at: Option<Instant>,
    /// True while the submenu is smoothly retracting via Container Transform.
    pub closing_submenu: bool,
}

/// Active hover video preview state (at most one video streams at a time).
pub struct VideoHoverPreview {
    pub path: PathBuf,
    pub gen_id: u64,
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
    /// Handle to the running `ffmpeg` child so stopping kills it immediately.
    pub child: Arc<parking_lot::Mutex<Option<std::process::Child>>>,
    /// Current decoded preview frame (replaces the first-frame thumbnail while hovering).
    pub frame: Option<Arc<RenderImage>>,
    /// Pane and item index of the hovered row/tile (used to position the floating card in list view).
    pub pane_id: PaneId,
    pub item_idx: usize,
    /// True when hovering in list/details view (renders a floating preview card next to the row).
    pub floating: bool,
}

fn is_video_path(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
        matches!(
            arke_core::filetype::kind_for_extension(&ext.to_ascii_lowercase()),
            arke_core::filetype::FileKind::Video
        )
    })
}

fn decode_image_bytes_to_render_image(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let dyn_img = image::load_from_memory(bytes).ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut bgra = rgba.into_raw();
    for chunk in bgra.chunks_exact_mut(4) {
        chunk.swap(0, 2);
    }
    let buf = image::RgbaImage::from_raw(w, h, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// Extracts the first frame of a video file as a scaled GPUI `RenderImage` using `ffmpeg`.
fn decode_video_first_frame(path: &std::path::Path) -> Option<Arc<RenderImage>> {
    use std::process::{Command, Stdio};
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=240:240:force_original_aspect_ratio=decrease",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() || output.stdout.is_empty() {
        return None;
    }
    decode_image_bytes_to_render_image(&output.stdout)
}

/// Converts a Windows Shell `Thumbnail` (RGBA) into a GPUI `RenderImage` (BGRA).
fn thumb_to_render_image(t: &arke_core::thumbs::Thumbnail) -> Option<Arc<RenderImage>> {
    if t.width == 0 || t.height == 0 {
        return None;
    }
    let mut bgra = t.rgba.clone();
    for px_chunk in bgra.chunks_exact_mut(4) {
        px_chunk.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(t.width, t.height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

fn cache_menu_icons(entries: &[ShellMenuEntry]) -> Vec<Option<Arc<RenderImage>>> {
    entries
        .iter()
        .map(|e| match e {
            ShellMenuEntry::Item { icon, .. } | ShellMenuEntry::Submenu { icon, .. } => {
                icon.as_ref().and_then(thumb_to_render_image)
            }
            ShellMenuEntry::Separator => None,
        })
        .collect()
}

/// Which Details column divider is being resized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColKind {
    /// Type column width.
    Type,
    /// Modified date column width.
    Modified,
    /// Created date column width.
    Created,
    /// Size column width.
    Size,
}

/// Active column-width drag state (adjusts only the boundary between two adjacent columns).
#[derive(Clone, Copy, Debug)]
pub struct ColResizeDrag {
    /// Pane owning the dragged header divider.
    pub pane_id: PaneId,
    /// Target column divider.
    pub kind: ColKind,
    /// Mouse X at drag start.
    pub start_x: f32,
    /// Left column width at drag start (`0.0` for `Name|Type`).
    pub start_left_w: f32,
    /// Right column width at drag start.
    pub start_right_w: f32,
    /// Effective column scale factor at drag start (`<= 1.0`).
    pub scale: f32,
}

/// Active inline file/folder rename state.
#[derive(Clone, Debug)]
pub struct RenameState {
    /// Pane owning the row.
    pub pane_id: PaneId,
    /// Full path on disk.
    pub path: PathBuf,
    /// Entry key inside `TabState`.
    pub rel_name: Arc<str>,
}

/// Reversible filesystem operation recorded for `Ctrl+Z` undo.
#[derive(Clone, Debug)]
pub enum UndoAction {
    /// Rename `from` -> `to`.
    Rename {
        /// Original path before rename.
        from: PathBuf,
        /// Renamed path.
        to: PathBuf,
    },
    /// Created a new folder at `path`.
    CreateFolder {
        /// Created folder path.
        path: PathBuf,
    },
    /// Moved items into the Recycle Bin.
    DeleteToRecycleBin {
        /// Original paths before deletion.
        paths: Vec<PathBuf>,
    },
    /// Copied items into new destination paths.
    Copy {
        /// Newly created destination paths.
        created: Vec<PathBuf>,
    },
    /// Moved items `(original_src, moved_dst)`.
    Move {
        /// Pairs of `(original_src, moved_dst)`.
        pairs: Vec<(PathBuf, PathBuf)>,
    },
}

/// Floating breadcrumb path navigator popup (opened by double-clicking a breadcrumb segment).
#[derive(Clone, Debug)]
pub struct PathPopupState {
    /// Target pane to navigate on selection.
    pub pane_id: PaneId,
    /// Current directory shown in the popup.
    pub dir: PathBuf,
    /// Popup-local navigation history.
    pub history: Vec<PathBuf>,
    /// Current index inside `history`.
    pub hist_idx: usize,
    /// Listed entries inside `dir`.
    pub entries: Vec<Entry>,
    /// Highlighted row index.
    pub cursor: usize,
    /// True while background listing is running.
    pub loading: bool,
    /// Async generation id.
    pub gen_id: u64,
    /// Window-space anchor point below/above the double-clicked breadcrumb chip.
    pub anchor: Point<Pixels>,
    /// Exact window-space bounds of the double-clicked breadcrumb chip (Container Transform origin).
    pub origin_bounds: Option<Bounds<Pixels>>,
}

/// Transient Material 3 ink ripple rendered on a clicked sidebar item.
#[derive(Clone, Debug)]
pub struct SidebarRipple {
    /// Sidebar row/header identifier key.
    pub key: (&'static str, u64),
    /// Click X coordinate relative to the row's top-left corner.
    pub origin_x: f32,
    /// Click Y coordinate relative to the row's top-left corner.
    pub origin_y: f32,
    /// Maximum expanded ripple radius in pixels.
    pub max_radius: f32,
    /// Timestamp when the ripple started.
    pub started_at: Instant,
    /// Total animation duration in milliseconds.
    pub duration_ms: u64,
}

/// Root GPUI view for `arke-pilot`.
pub struct PilotShell {
    /// Persistent configuration.
    pub config: PilotConfig,
    /// Computed Material 3 color scheme.
    pub scheme: M3Scheme,
    /// Focus handle for `PilotShell` key context.
    pub focus_handle: FocusHandle,
    /// Shared Arke filesystem backend.
    pub fs: Arc<dyn Fs>,
    /// Channel sender handed to every `DirService`.
    pub kernel_tx: flume::Sender<KernelMsg>,
    /// Recursive split layout tree.
    pub layout: LayoutNode,
    /// Real measured bounds of each `Split` node for jump-free divider dragging.
    pub split_bounds: Rc<RefCell<HashMap<u64, Bounds<Pixels>>>>,
    /// All pane groups indexed by `PaneId`.
    pub panes: HashMap<PaneId, PaneState>,
    /// Currently focused pane group.
    pub active_pane: PaneId,
    /// Monotonic id generator for panes, tabs, and split nodes.
    next_id: u64,
    /// Mounted drives (refreshed in background).
    pub drives: Vec<DriveInfo>,
    /// Known user places.
    pub places: Vec<PlaceItem>,
    /// Sidebar search input.
    pub sidebar_filter_input: Entity<TextInput>,
    /// Sidebar filter query.
    pub sidebar_filter: String,
    /// Sidebar section expand states.
    pub sidebar_sections: SidebarSections,
    /// Sidebar open/close width animation track.
    pub sidebar_anim: AnimTrack,
    /// Sidebar section expand animations.
    pub sec_recents_anim: AnimTrack,
    /// Sidebar bookmarks section expand animation.
    pub sec_bookmarks_anim: AnimTrack,
    /// Sidebar storage section expand animation.
    pub sec_storage_anim: AnimTrack,
    /// Sidebar places section expand animation.
    pub sec_places_anim: AnimTrack,
    /// Settings modal search input.
    pub settings_search_input: Entity<TextInput>,
    /// Settings modal filter query.
    pub settings_search: String,
    /// Hex seed color editor input inside Color Customizer.
    pub hex_input: Entity<TextInput>,
    /// Active overlay state.
    pub overlay: OverlayState,
    /// Settings modal open/retract spring (`1.0/680` Container Transform).
    pub settings_anim: SpringState,
    /// Optional trigger button rect `(x, y, w, h)` for the Settings modal Container Transform.
    pub settings_origin: Option<(f32, f32, f32, f32)>,
    /// Command id currently recording a new shortcut.
    pub recording_cmd: Option<&'static str>,
    /// Active tab drag state (used to show 5-zone dock targets).
    pub dragging_tab: Option<DragTabPayload>,
    /// Dock overlay open/retract animation track.
    pub dock_anim: AnimTrack,
    /// Currently hovered dock zone `(pane, zone)` during tab drag.
    pub hovered_dock: Option<(PaneId, DockZone)>,
    /// Pane currently hovered during a tab drag (gates per-pane dock targets).
    pub hovered_pane_for_dock: Option<PaneId>,
    /// Measured bounds of sidebar drive rows (used to anchor drive hover tips).
    pub drive_row_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Active split divider resize drag.
    pub divider_drag: Option<DividerDrag>,
    /// Currently hovered tooltip shown in floating info strip.
    pub hover_tip: Option<HoverTip>,
    /// Active right-click context menu.
    pub context_menu: Option<ContextMenuState>,
    /// Context menu Container Transform spring (`1.0/680`).
    pub context_menu_anim: SpringState,
    /// Context submenu Container Transform spring (`1.0/680`).
    pub submenu_anim: SpringState,
    /// Active transient M3 ripples inside the left sidebar.
    pub sidebar_ripples: Vec<SidebarRipple>,
    /// Measured window-space bounds of each clickable sidebar row/header.
    pub sidebar_row_bounds: Rc<RefCell<HashMap<(&'static str, u64), Bounds<Pixels>>>>,
    /// Settings modal top tab shared sliding pill (`0.0..=2.0`).
    pub settings_tab_pill: AnimTrack,
    /// Settings modal body horizontal slide-in track on tab change.
    pub settings_content_anim: AnimTrack,
    /// Settings body slide direction (`-1.0` or `1.0`).
    pub settings_slide_dir: f32,
    /// Animated M3 Switch tracks keyed by widget id.
    pub switch_anims: HashMap<&'static str, AnimTrack>,
    /// Animated M3 Slider tracks keyed by widget id.
    pub slider_anims: HashMap<&'static str, AnimTrack>,
    /// Window entrance animation track.
    pub window_enter_anim: AnimTrack,
    /// Sidebar vertical scroll handle.
    pub sidebar_scroll: ScrollHandle,
    /// Sidebar Emphasized smooth scroll track.
    pub sidebar_scroll_anim: AnimTrack,
    /// Sidebar smooth scroll target Y (`<= 0.0`).
    pub sidebar_scroll_target: f32,
    /// Sidebar search box M3 focus shape morph (`0.0` pill -> `1.0` square-round).
    pub sidebar_search_morph: AnimTrack,
    /// Settings body vertical scroll handle.
    pub settings_scroll: ScrollHandle,
    /// Settings Emphasized smooth scroll track.
    pub settings_scroll_anim: AnimTrack,
    /// Settings smooth scroll target Y (`<= 0.0`).
    pub settings_scroll_target: f32,
    /// Settings search box M3 focus shape morph.
    pub settings_search_morph: AnimTrack,
    /// Animated split-ratio transitions after tab docking / splitting.
    pub split_ratio_anims: HashMap<u64, AnimTrack>,
    /// Pane groups currently animating closed (`pane_id -> parent_split_id`).
    pub closing_panes: HashMap<PaneId, u64>,
    /// Decoded image thumbnail cache for Medium/Large/ExtraLarge icon views (`None` = pending/failed).
    pub thumb_cache: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    /// Queue of image/video paths requested during rendering to decode on background threads.
    pub thumb_queue: Rc<RefCell<Vec<PathBuf>>>,
    /// Pending video first-frame thumbnail extractions (concurrency-capped).
    pub video_thumb_queue: std::collections::VecDeque<PathBuf>,
    /// Number of video first-frame `ffmpeg` jobs currently running.
    pub video_thumb_active: usize,
    /// Active hover video preview streamer, if any.
    pub video_hover: Option<VideoHoverPreview>,
    /// Monotonic generation id for hover video previews.
    pub video_hover_gen: u64,
    /// Context menu vertical scroll handle.
    pub ctx_scroll: ScrollHandle,
    /// Context menu smooth scroll animation track.
    pub ctx_scroll_anim: AnimTrack,
    /// Context menu smooth scroll target Y (`<= 0.0`).
    pub ctx_scroll_target: f32,
    /// Active column resize drag.
    pub col_resize: Option<ColResizeDrag>,
    /// Internal file clipboard `(paths, is_cut)`.
    pub file_clipboard: Option<(Vec<PathBuf>, bool)>,
    /// Active inline rename state.
    pub renaming: Option<RenameState>,
    /// Remaining `(full_path, rel_name)` entries queued for sequential multi-file rename.
    pub rename_queue: std::collections::VecDeque<(PathBuf, Arc<str>)>,
    /// Pane owning the active sequential rename batch.
    pub rename_queue_pane: Option<PaneId>,
    /// Total number of entries in the active sequential rename batch (`0` if inactive).
    pub rename_batch_total: usize,
    /// Number of entries already confirmed/skipped in the active batch.
    pub rename_batch_done: usize,
    /// Inline rename text input.
    pub rename_input: Entity<TextInput>,
    /// Active double-click breadcrumb path popup.
    pub path_popup: Option<PathPopupState>,
    /// Path popup Container Transform spring (`1.0/680`).
    pub path_popup_anim: SpringState,
    /// Editable path input inside `path_popup`.
    pub path_popup_input: Entity<TextInput>,
    /// Cached `is_dir` status for bookmarked paths (populated off-thread).
    pub bookmark_is_dir: HashMap<PathBuf, bool>,
    /// Monotonic context menu query generation.
    pub menu_gen: u64,
    /// Stack of reversible file operations (`Ctrl+Z`).
    pub undo_stack: Vec<UndoAction>,
    /// Currently active workspace id.
    pub active_workspace_id: u64,
    /// Open/retract spring (`1.0/680`) for the top-left workspace switcher popup.
    pub workspace_menu_anim: SpringState,
    /// Workspace id currently being inline-renamed inside the workspace popup.
    pub renaming_workspace: Option<u64>,
    /// Inline rename text input inside the workspace popup.
    pub workspace_rename_input: Entity<TextInput>,
    /// Active marquee box selection drag, if any.
    pub marquee: Option<MarqueeState>,
    /// Active Properties modal, if any.
    pub properties_modal: Option<PropertiesModalState>,
    /// Monotonic Properties modal generation.
    pub properties_gen: u64,
    /// Properties modal Container Transform spring (`1.0/680`).
    pub properties_anim: SpringState,
    /// Optional trigger rect `(x, y, w, h)` for the Properties modal Container Transform.
    pub properties_origin: Option<(f32, f32, f32, f32)>,
    /// Scroll state for the Properties modal body.
    pub properties_scroll: ScrollHandle,
    /// Active "默认打开设置" modal, if any.
    pub default_app_modal: Option<DefaultAppModalState>,
    /// Monotonic "默认打开设置" modal generation.
    pub default_app_gen: u64,
    /// "默认打开设置" modal Container Transform spring (`1.0/680`).
    pub default_app_anim: SpringState,
    /// Optional trigger rect `(x, y, w, h)` for the Default App modal Container Transform.
    pub default_app_origin: Option<(f32, f32, f32, f32)>,
    /// Search input inside the "默认打开设置" modal.
    pub default_app_search_input: Entity<TextInput>,
    /// Current search query inside the "默认打开设置" modal.
    pub default_app_search: String,
    /// Scroll state for the installed apps list inside the "默认打开设置" modal.
    pub default_app_scroll: ScrollHandle,
    /// Window-space trigger anchor bounds keyed by control name (`tb-menu`, `tb-workspace`, ...).
    pub anchor_bounds: AnchorBoundsMap,
    /// Cached natural heights of popover surfaces keyed by popover id (prevents final-frame jump).
    pub popover_heights: MeasuredHeightsMap,
    /// Timestamp of the last animation frame tick for clamped spring `dt`.
    pub last_anim_tick: Instant,
    /// Brief operation error/status toast `(message, expires_at)`.
    pub op_toast: Option<(String, Instant)>,
    /// Modal file/folder picker configuration when launched with `--picker` / `--pick-mode`.
    pub picker: Option<PickerConfig>,
    /// Filename text input shown in the picker footer (primarily for Save mode).
    pub picker_name_input: Entity<TextInput>,
    /// Aggregated items inside the FreeDesktop Trash view.
    pub trash_items: Vec<sys::TrashItem>,
    /// True while a background Trash scan is in flight.
    pub trash_loading: bool,
    /// Selected trashed item paths inside the Trash view.
    pub trash_selected: HashSet<PathBuf>,
}

impl Drop for PilotShell {
    fn drop(&mut self) {
        self.stop_all_video_hover();
        self.save_workspace_state();
    }
}

impl Focusable for PilotShell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PilotShell {
    /// Constructs the shell, spawns background drive/place discovery and kernel event loop.
    pub fn new(
        mut config: PilotConfig,
        initial_loc: Option<TabLocation>,
        picker: Option<PickerConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if config.bookmarks.is_empty() {
            let imported = sys::load_file_pilot_bookmarks();
            if !imported.is_empty() {
                config.bookmarks = imported;
                config.save();
            }
        }
        let scheme = M3Scheme::from_config(
            config.dark_mode,
            config.seed_color,
            config.surface_depth,
            &config.color_overrides,
        );
        theme::sync_arke_ui(config.dark_mode, config.seed_color);
        motion::set_animations_enabled(config.animations);
        if picker.is_none() && config.default_file_manager {
            let win_e = config.takeover_win_e;
            if let Err(err) = std::thread::Builder::new()
                .name("pilot-sync-fm".to_owned())
                .spawn(move || {
                    if let Err(sync_err) = sys::sync_default_file_manager(true, win_e) {
                        log::warn!("background sync_default_file_manager failed: {sync_err}");
                    }
                })
            {
                log::warn!("failed to spawn sync_default_file_manager thread: {err}");
            }
        }

        let (kernel_tx, kernel_rx) = flume::unbounded::<KernelMsg>();
        let fs: Arc<dyn Fs> = Arc::new(RealFs);

        let sidebar_filter_input = cx.new(|cx| TextInput::new("过滤快速访问...", cx));
        let settings_search_input = cx.new(|cx| TextInput::new("搜索设置、颜色或快捷键...", cx));
        let default_app_search_input = cx.new(|cx| TextInput::new("搜索已安装的应用...", cx));
        let rename_input = cx.new(|cx| TextInput::new("输入新名称...", cx));
        let path_popup_input = cx.new(|cx| TextInput::new("输入路径并回车...", cx));
        let workspace_rename_input = cx.new(|cx| TextInput::new("输入工作区名称...", cx));
        let picker_suggested = picker.as_ref().and_then(|p| p.suggested_name.clone());
        let picker_name_input = cx.new(|cx| {
            let mut input = TextInput::new("输入文件名...", cx);
            if let Some(name) = picker_suggested {
                input.set_text(name, cx);
            }
            input
        });
        let hex_input = cx.new(|cx| {
            let mut input = TextInput::new("#0095D5", cx);
            input.set_text(theme::rgb_to_hex(config.seed_color), cx);
            input
        });

        cx.subscribe(&workspace_rename_input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Confirm => {
                this.commit_workspace_rename(cx);
            }
            InputEvent::Cancel => {
                this.renaming_workspace = None;
                cx.notify();
            }
            InputEvent::Changed => {}
        })
        .detach();

        cx.subscribe(&picker_name_input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Confirm => {
                this.confirm_picker(cx);
            }
            InputEvent::Cancel => {
                this.cancel_picker(cx);
            }
            InputEvent::Changed => {}
        })
        .detach();

        cx.subscribe_in(&rename_input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Confirm => {
                this.commit_rename_and_advance(window, cx);
            }
            InputEvent::Cancel => {
                this.cancel_rename(cx);
                this.focus_handle.focus(window, cx);
            }
            InputEvent::Changed => {}
        })
        .detach();

        cx.subscribe(&path_popup_input, |this, entity, ev: &InputEvent, cx| match ev {
            InputEvent::Confirm => {
                let raw = entity.read(cx).text().trim().to_owned();
                if !raw.is_empty()
                    && let Some(pop) = &this.path_popup
                {
                    let pid = pop.pane_id;
                    this.path_popup_anim.close();
                    let target = if crate::pane::is_trash_path_str(&raw) {
                        TabLocation::Trash
                    } else {
                        TabLocation::Folder(PathBuf::from(raw))
                    };
                    this.navigate_pane(pid, target, NavKind::New, cx);
                }
            }
            InputEvent::Cancel => {
                this.path_popup_anim.close();
                cx.notify();
            }
            InputEvent::Changed => {}
        })
        .detach();

        cx.subscribe(&sidebar_filter_input, |this, entity, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Changed) {
                this.sidebar_filter = entity.read(cx).text().to_owned();
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&settings_search_input, |this, entity, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Changed) {
                this.settings_search = entity.read(cx).text().to_owned();
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(
            &default_app_search_input,
            |this, entity, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Changed) {
                    this.default_app_search = entity.read(cx).text().to_owned();
                    cx.notify();
                }
            },
        )
        .detach();

        cx.subscribe(&hex_input, |this, entity, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Changed | InputEvent::Confirm) {
                let raw = entity.read(cx).text().to_owned();
                if let Some(rgb) = theme::parse_hex(&raw) {
                    this.config.seed_color = rgb;
                    "custom".clone_into(&mut this.config.preset_id);
                    this.refresh_theme(cx);
                    this.config.save();
                }
            }
        })
        .detach();

        let mut next_id = 3_u64;
        let (layout, panes, active_pane, active_workspace_id) = if picker.is_some() {
            let first_pane_id = PaneId(1);
            let first_tab_id = TabId(2);
            let start_loc = initial_loc.unwrap_or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_dir())
                    .map_or(TabLocation::ThisPc, TabLocation::Folder)
            });
            let first_pane = Self::build_pane(
                first_pane_id,
                first_tab_id,
                start_loc,
                &fs,
                &kernel_tx,
                config.show_hidden,
                (0.0, 0.0),
                false,
                cx,
            );
            let mut panes = HashMap::new();
            panes.insert(first_pane_id, first_pane);
            let lay = LayoutNode::Leaf(first_pane_id);
            (lay, panes, first_pane_id, config.active_workspace_id)
        } else if let Some(ws) = config
            .workspaces
            .iter()
            .find(|w| w.id == config.active_workspace_id)
            .or_else(|| config.workspaces.first())
            .cloned()
        {
                let (lay, mut restored_panes, act_pane) = Self::build_workspace_parts(
                    &ws,
                    &mut next_id,
                    &fs,
                    &kernel_tx,
                    config.show_hidden,
                    cx,
                );
                if let Some(loc) = initial_loc
                    && let Some(pane) = restored_panes.get_mut(&act_pane)
                {
                    let already = pane.active().is_some_and(|t| t.location == loc);
                    if !already {
                        let tid = TabId(next_id);
                        next_id += 1;
                        let tab = TabState::new(
                            tid,
                            act_pane,
                            loc,
                            &fs,
                            &kernel_tx,
                            config.show_hidden,
                        );
                        pane.tabs.push(tab);
                        pane.active_tab = pane.tabs.len().saturating_sub(1);
                    }
                }
                (lay, restored_panes, act_pane, ws.id)
            } else {
                let first_pane_id = PaneId(1);
                let first_tab_id = TabId(2);
                let start_loc = initial_loc.unwrap_or_else(|| {
                    config
                        .recents
                        .first()
                        .cloned()
                        .map_or(TabLocation::ThisPc, TabLocation::Folder)
                });
                let first_pane = Self::build_pane(
                    first_pane_id,
                    first_tab_id,
                    start_loc,
                    &fs,
                    &kernel_tx,
                    config.show_hidden,
                    (0.0, 0.0),
                    false,
                    cx,
                );
                let mut panes = HashMap::new();
                panes.insert(first_pane_id, first_pane);
                let lay = LayoutNode::Leaf(first_pane_id);
                let init_ws = Self::make_workspace_record(
                    1,
                    "默认工作区".to_owned(),
                    &lay,
                    &panes,
                    first_pane_id,
                );
                config.workspaces.push(init_ws);
                config.active_workspace_id = 1;
                config.save();
                (lay, panes, first_pane_id, 1)
            };

        cx.spawn(async move |this, cx| {
            while let Ok(msg) = kernel_rx.recv_async().await {
                let mut batch = vec![msg];
                while let Ok(more) = kernel_rx.try_recv() {
                    batch.push(more);
                    if batch.len() >= 64 {
                        break;
                    }
                }
                let ok = this.update(cx, |shell, cx| {
                    let mut changed = false;
                    for m in batch {
                        if let Some(pane) = shell.panes.get_mut(&m.pane_id)
                            && let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == m.tab_id)
                            && tab.handle_event(m, shell.config.show_hidden)
                        {
                            changed = true;
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        let bm_paths = config.bookmarks.clone();
        cx.spawn(async move |this, cx| {
            let (drives, places, bm_kinds) = cx
                .background_executor()
                .spawn(async move {
                    let drives = sys::query_drives();
                    let places = sys::query_places();
                    let bm_kinds: HashMap<PathBuf, bool> =
                        bm_paths.into_iter().map(|p| {
                            let is_d = p.is_dir();
                            (p, is_d)
                        }).collect();
                    (drives, places, bm_kinds)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.drives = drives;
                shell.places = places;
                shell.bookmark_is_dir = bm_kinds;
                cx.notify();
            });
        })
        .detach();

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.finish_marquee(cx);
                this.divider_drag = None;
                this.col_resize = None;
                if this.dragging_tab.is_some() {
                    this.dragging_tab = None;
                    this.hovered_dock = None;
                    this.hovered_pane_for_dock = None;
                    this.dock_anim.close();
                }
                cx.stop_active_drag(window);
                this.close_context_menu();
                this.path_popup_anim.close();
                this.workspace_menu_anim.close();
                for pane in this.panes.values_mut() {
                    pane.folder_menu_anim.close();
                    pane.view_popup_anim.close();
                    pane.view_menu_open = false;
                }
                cx.notify();
            }
        })
        .detach();

        let need_trash_refresh = panes.values().any(|p| {
            p.active()
                .is_some_and(|t| matches!(t.location, TabLocation::Trash))
        });

        let sidebar_open = config.sidebar_open;

        let mut shell = Self {
            config,
            scheme,
            focus_handle,
            fs,
            kernel_tx,
            layout,
            split_bounds: Rc::new(RefCell::new(HashMap::new())),
            panes,
            active_pane,
            next_id,
            drives: Vec::new(),
            places: Vec::new(),
            sidebar_filter_input,
            sidebar_filter: String::new(),
            sidebar_sections: SidebarSections::default(),
            sidebar_anim: AnimTrack::settled(if sidebar_open { 1.0 } else { 0.0 }),
            sec_recents_anim: AnimTrack::settled(1.0),
            sec_bookmarks_anim: AnimTrack::settled(1.0),
            sec_storage_anim: AnimTrack::settled(1.0),
            sec_places_anim: AnimTrack::settled(1.0),
            settings_search_input,
            settings_search: String::new(),
            hex_input,
            overlay: OverlayState::None,
            settings_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            settings_origin: None,
            recording_cmd: None,
            dragging_tab: None,
            dock_anim: AnimTrack::settled(0.0),
            hovered_dock: None,
            hovered_pane_for_dock: None,
            drive_row_bounds: Rc::new(RefCell::new(HashMap::new())),
            divider_drag: None,
            hover_tip: None,
            context_menu: None,
            context_menu_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            submenu_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            sidebar_ripples: Vec::new(),
            sidebar_row_bounds: Rc::new(RefCell::new(HashMap::new())),
            settings_tab_pill: AnimTrack::settled(0.0),
            settings_content_anim: AnimTrack::settled(1.0),
            settings_slide_dir: 1.0,
            switch_anims: HashMap::new(),
            slider_anims: HashMap::new(),
            window_enter_anim: AnimTrack::settled(1.0),
            sidebar_scroll: ScrollHandle::new(),
            sidebar_scroll_anim: AnimTrack::settled(0.0),
            sidebar_scroll_target: 0.0,
            sidebar_search_morph: AnimTrack::settled(0.0),
            settings_scroll: ScrollHandle::new(),
            settings_scroll_anim: AnimTrack::settled(0.0),
            settings_scroll_target: 0.0,
            settings_search_morph: AnimTrack::settled(0.0),
            split_ratio_anims: HashMap::new(),
            closing_panes: HashMap::new(),
            thumb_cache: HashMap::new(),
            thumb_queue: Rc::new(RefCell::new(Vec::new())),
            video_thumb_queue: std::collections::VecDeque::new(),
            video_thumb_active: 0,
            video_hover: None,
            video_hover_gen: 0,
            ctx_scroll: ScrollHandle::new(),
            ctx_scroll_anim: AnimTrack::settled(0.0),
            ctx_scroll_target: 0.0,
            col_resize: None,
            file_clipboard: None,
            renaming: None,
            rename_queue: std::collections::VecDeque::new(),
            rename_queue_pane: None,
            rename_batch_total: 0,
            rename_batch_done: 0,
            rename_input,
            path_popup: None,
            path_popup_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            path_popup_input,
            bookmark_is_dir: HashMap::new(),
            menu_gen: 0,
            undo_stack: Vec::new(),
            active_workspace_id,
            workspace_menu_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            renaming_workspace: None,
            workspace_rename_input,
            marquee: None,
            properties_modal: None,
            properties_gen: 0,
            properties_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            properties_origin: None,
            properties_scroll: ScrollHandle::new(),
            default_app_modal: None,
            default_app_gen: 0,
            default_app_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            default_app_origin: None,
            default_app_search_input,
            default_app_search: String::new(),
            default_app_scroll: ScrollHandle::new(),
            anchor_bounds: Rc::new(RefCell::new(HashMap::new())),
            popover_heights: Rc::new(RefCell::new(HashMap::new())),
            last_anim_tick: Instant::now(),
            op_toast: None,
            picker,
            picker_name_input,
            trash_items: Vec::new(),
            trash_loading: need_trash_refresh,
            trash_selected: HashSet::new(),
        };
        if need_trash_refresh {
            shell.refresh_trash(cx);
        }
        shell
    }

    /// Global UI scale factor derived from `config.font_size` (base `13.0px`).
    pub(crate) fn ui_scale(&self) -> f32 {
        (self.config.font_size / 13.0).clamp(0.85, 1.65)
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    #[expect(clippy::too_many_arguments, reason = "constructs pane with entrance anim")]
    fn build_pane_with_tabs(
        pane_id: PaneId,
        tabs_spec: Vec<(TabId, TabLocation, u8)>,
        active_tab: usize,
        fs: &Arc<dyn Fs>,
        tx: &flume::Sender<KernelMsg>,
        show_hidden: bool,
        enter_from: (f32, f32),
        animate_enter: bool,
        cx: &mut Context<Self>,
    ) -> PaneState {
        let filter_input = cx.new(|cx| TextInput::new("过滤当前目录...", cx));
        let path_input = cx.new(|cx| TextInput::new("输入路径并回车...", cx));

        cx.subscribe(&filter_input, move |this, entity, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Changed) {
                let mut need_rec = false;
                if let Some(pane) = this.panes.get_mut(&pane_id)
                    && let Some(tab) = pane.active_mut()
                {
                    let text = entity.read(cx).text().to_owned();
                    tab.set_filter(text);
                    need_rec = tab.filter_subfolders;
                }
                if need_rec {
                    this.trigger_recursive_filter(pane_id, cx);
                } else {
                    cx.notify();
                }
            }
        })
        .detach();

        cx.subscribe(&path_input, move |this, entity, ev: &InputEvent, cx| match ev {
            InputEvent::Confirm => {
                let raw = entity.read(cx).text().trim().to_owned();
                if let Some(pane) = this.panes.get_mut(&pane_id) {
                    pane.editing_path = false;
                }
                let target = if raw.is_empty() || raw == "此电脑" {
                    Some(TabLocation::ThisPc)
                } else if crate::pane::is_trash_path_str(&raw) {
                    Some(TabLocation::Trash)
                } else {
                    Some(TabLocation::Folder(PathBuf::from(&raw)))
                };
                if let Some(loc) = target {
                    this.navigate_pane(pane_id, loc, NavKind::New, cx);
                } else {
                    cx.notify();
                }
            }
            InputEvent::Cancel => {
                if let Some(pane) = this.panes.get_mut(&pane_id) {
                    pane.editing_path = false;
                    cx.notify();
                }
            }
            InputEvent::Changed => {}
        })
        .detach();

        let active_tab = active_tab.min(tabs_spec.len().saturating_sub(1));
        let tabs: Vec<TabState> = tabs_spec
            .into_iter()
            .enumerate()
            .map(|(idx, (tab_id, location, zoom_pct))| {
                let mut tab = TabState::new_with_load(
                    tab_id,
                    pane_id,
                    location,
                    fs,
                    tx,
                    show_hidden,
                    idx == active_tab,
                    animate_enter,
                );
                tab.zoom_pct = zoom_pct;
                tab.view_mode = ViewMode::from_zoom_pct(zoom_pct);
                tab.visual_zoom = AnimTrack::settled(f32::from(zoom_pct));
                tab
            })
            .collect();
        PaneState {
            id: pane_id,
            tabs,
            active_tab,
            filter_input,
            path_input,
            editing_path: false,
            view_menu_open: false,
            view_popup_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            folder_menu_anim: SpringState::settled(0.0, SpringSpec::MODAL_TRANSFORM),
            pane_bounds: Rc::new(Cell::new(None)),
            more_btn_bounds: Rc::new(Cell::new(None)),
            view_btn_bounds: Rc::new(Cell::new(None)),
            enter_anim: if animate_enter {
                AnimTrack::from_to(0.0, 1.0, 320, CurveKind::EmphasizedDecelerate)
            } else {
                AnimTrack::settled(1.0)
            },
            enter_from,
            tab_bounds: Rc::new(RefCell::new(HashMap::new())),
            tab_strip_left: Rc::new(Cell::new(0.0)),
            tab_scroll: ScrollHandle::new(),
            tab_scroll_anim: AnimTrack::settled(0.0),
            tab_scroll_target: 0.0,
            tab_scroll_to_end: Rc::new(Cell::new(false)),
            crumb_bounds: Rc::new(RefCell::new(HashMap::new())),
            crumbs_scroll: ScrollHandle::new(),
            crumbs_scroll_anim: AnimTrack::settled(0.0),
            crumbs_scroll_target: 0.0,
            crumbs_scroll_to_end: Rc::new(Cell::new(true)),
            details_width: Rc::new(Cell::new(0.0)),
            tab_pill_x: AnimTrack::settled(0.0),
            tab_pill_w: AnimTrack::settled(0.0),
            tab_pill_ready: false,
            last_pill_tab: None,
            filter_morph: AnimTrack::settled(0.0),
            path_morph: AnimTrack::settled(0.0),
            col_type_w: 110.0,
            col_mod_w: 146.0,
            col_created_w: 146.0,
            col_size_w: 92.0,
        }
    }

    #[expect(clippy::too_many_arguments, reason = "constructs pane with entrance anim")]
    fn build_pane(
        pane_id: PaneId,
        tab_id: TabId,
        location: TabLocation,
        fs: &Arc<dyn Fs>,
        tx: &flume::Sender<KernelMsg>,
        show_hidden: bool,
        enter_from: (f32, f32),
        animate_enter: bool,
        cx: &mut Context<Self>,
    ) -> PaneState {
        Self::build_pane_with_tabs(
            pane_id,
            vec![(tab_id, location, ViewMode::Details.default_zoom_pct())],
            0,
            fs,
            tx,
            show_hidden,
            enter_from,
            animate_enter,
            cx,
        )
    }

    fn save_layout_node(node: &LayoutNode) -> SavedLayoutNode {
        match node {
            LayoutNode::Leaf(pid) => SavedLayoutNode::Leaf(pid.0),
            LayoutNode::Split {
                axis,
                ratio,
                first,
                second,
                ..
            } => SavedLayoutNode::Split {
                axis: match axis {
                    SplitAxis::Horizontal => SavedSplitAxis::Horizontal,
                    SplitAxis::Vertical => SavedSplitAxis::Vertical,
                },
                ratio: *ratio,
                first: Box::new(Self::save_layout_node(first)),
                second: Box::new(Self::save_layout_node(second)),
            },
        }
    }

    fn restore_layout_node(
        node: &SavedLayoutNode,
        pane_map: &HashMap<u64, PaneId>,
        next_id: &mut u64,
    ) -> LayoutNode {
        match node {
            SavedLayoutNode::Leaf(old_pid) => {
                let mapped = pane_map
                    .get(old_pid)
                    .copied()
                    .or_else(|| pane_map.values().next().copied())
                    .unwrap_or(PaneId(1));
                LayoutNode::Leaf(mapped)
            }
            SavedLayoutNode::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let id = *next_id;
                *next_id += 1;
                LayoutNode::Split {
                    id,
                    axis: match axis {
                        SavedSplitAxis::Horizontal => SplitAxis::Horizontal,
                        SavedSplitAxis::Vertical => SplitAxis::Vertical,
                    },
                    ratio: ratio.clamp(0.15, 0.85),
                    first: Box::new(Self::restore_layout_node(first, pane_map, next_id)),
                    second: Box::new(Self::restore_layout_node(second, pane_map, next_id)),
                }
            }
        }
    }

    fn make_workspace_record(
        id: u64,
        name: String,
        layout: &LayoutNode,
        panes: &HashMap<PaneId, PaneState>,
        active_pane: PaneId,
    ) -> WorkspaceRecord {
        let mut saved_panes: Vec<SavedPane> = panes
            .iter()
            .map(|(pid, pane)| SavedPane {
                id: pid.0,
                tabs: pane
                    .tabs
                    .iter()
                    .map(|t| SavedTab {
                        path: match &t.location {
                            TabLocation::ThisPc => None,
                            TabLocation::Trash => Some(PathBuf::from("trash:/")),
                            TabLocation::Folder(p) => Some(p.clone()),
                        },
                        zoom_pct: t.zoom_pct,
                    })
                    .collect(),
                active_tab: pane.active_tab,
            })
            .collect();
        saved_panes.sort_by_key(|p| p.id);
        WorkspaceRecord {
            id,
            name,
            layout: Self::save_layout_node(layout),
            panes: saved_panes,
            active_pane: active_pane.0,
        }
    }

    fn build_workspace_parts(
        ws: &WorkspaceRecord,
        next_id: &mut u64,
        fs: &Arc<dyn Fs>,
        tx: &flume::Sender<KernelMsg>,
        show_hidden: bool,
        cx: &mut Context<Self>,
    ) -> (LayoutNode, HashMap<PaneId, PaneState>, PaneId) {
        let mut pane_map: HashMap<u64, PaneId> = HashMap::new();
        let mut panes: HashMap<PaneId, PaneState> = HashMap::new();

        for sp in &ws.panes {
            let new_pid = PaneId(*next_id);
            *next_id += 1;
            pane_map.insert(sp.id, new_pid);
            let mut tabs_spec: Vec<(TabId, TabLocation, u8)> = sp
                .tabs
                .iter()
                .map(|st| {
                    let tid = TabId(*next_id);
                    *next_id += 1;
                    let loc = match &st.path {
                        Some(p) if p.to_str().is_some_and(crate::pane::is_trash_path_str) => {
                            TabLocation::Trash
                        }
                        Some(p) => TabLocation::Folder(p.clone()),
                        None => TabLocation::ThisPc,
                    };
                    (tid, loc, st.zoom_pct)
                })
                .collect();
            if tabs_spec.is_empty() {
                let tid = TabId(*next_id);
                *next_id += 1;
                tabs_spec.push((tid, TabLocation::ThisPc, ViewMode::Details.default_zoom_pct()));
            }
            let pane = Self::build_pane_with_tabs(
                new_pid,
                tabs_spec,
                sp.active_tab,
                fs,
                tx,
                show_hidden,
                (0.0, 0.0),
                false,
                cx,
            );
            panes.insert(new_pid, pane);
        }

        if panes.is_empty() {
            let pid = PaneId(*next_id);
            *next_id += 1;
            let tid = TabId(*next_id);
            *next_id += 1;
            let pane = Self::build_pane(
                pid,
                tid,
                TabLocation::ThisPc,
                fs,
                tx,
                show_hidden,
                (0.0, 0.0),
                false,
                cx,
            );
            panes.insert(pid, pane);
            return (LayoutNode::Leaf(pid), panes, pid);
        }

        let layout = Self::restore_layout_node(&ws.layout, &pane_map, next_id);
        let active_pane = pane_map
            .get(&ws.active_pane)
            .copied()
            .or_else(|| layout.leaves().into_iter().next())
            .unwrap_or(PaneId(1));
        (layout, panes, active_pane)
    }

    /// Display name of the currently active workspace.
    pub fn active_workspace_name(&self) -> String {
        self.config
            .workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
            .map_or_else(|| "默认工作区".to_owned(), |w| w.name.clone())
    }

    /// Snapshots the active workspace into `config.workspaces` and saves `pilot-settings.json`.
    pub fn save_workspace_state(&mut self) {
        if self.picker.is_some() {
            return;
        }
        let name = self.active_workspace_name();
        let rec = Self::make_workspace_record(
            self.active_workspace_id,
            name,
            &self.layout,
            &self.panes,
            self.active_pane,
        );
        if let Some(slot) = self
            .config
            .workspaces
            .iter_mut()
            .find(|w| w.id == self.active_workspace_id)
        {
            *slot = rec;
        } else {
            self.config.workspaces.push(rec);
        }
        self.config.active_workspace_id = self.active_workspace_id;
        self.config.save();
    }

    fn apply_workspace_record(&mut self, ws: &WorkspaceRecord, cx: &mut Context<Self>) {
        for pane in self.panes.values_mut() {
            for tab in &mut pane.tabs {
                tab.service.cancel();
                tab.tree.clear();
            }
        }
        let mut next_id = self.next_id;
        let (layout, panes, active_pane) = Self::build_workspace_parts(
            ws,
            &mut next_id,
            &self.fs,
            &self.kernel_tx,
            self.config.show_hidden,
            cx,
        );
        self.next_id = next_id;
        self.layout = layout;
        self.panes = panes;
        self.active_pane = active_pane;
        self.closing_panes.clear();
        self.split_ratio_anims.clear();
        self.active_workspace_id = ws.id;
        self.config.active_workspace_id = ws.id;
        self.config.save();
    }

    /// Toggles the top-left workspace switcher/creator popup.
    pub fn toggle_workspace_menu(&mut self, cx: &mut Context<Self>) {
        if self.workspace_menu_anim.is_open() {
            self.commit_workspace_rename(cx);
            self.workspace_menu_anim.close();
        } else {
            self.save_workspace_state();
            self.workspace_menu_anim.open();
        }
        cx.notify();
    }

    /// Switches to saved workspace `target_id` after persisting the current workspace.
    pub fn switch_workspace(&mut self, target_id: u64, cx: &mut Context<Self>) {
        self.commit_workspace_rename(cx);
        if target_id == self.active_workspace_id {
            self.workspace_menu_anim.close();
            cx.notify();
            return;
        }
        self.save_workspace_state();
        if let Some(ws) = self
            .config
            .workspaces
            .iter()
            .find(|w| w.id == target_id)
            .cloned()
        {
            self.apply_workspace_record(&ws, cx);
        }
        self.workspace_menu_anim.close();
        cx.notify();
    }

    /// Creates a new workspace (either blank `此电脑` or cloned from the current workspace) and activates it.
    pub fn create_workspace(&mut self, clone_current: bool, cx: &mut Context<Self>) {
        self.commit_workspace_rename(cx);
        self.save_workspace_state();
        let next_ws_id = self
            .config
            .workspaces
            .iter()
            .map(|w| w.id)
            .max()
            .unwrap_or(0)
            + 1;
        let name = format!("工作区 {}", self.config.workspaces.len() + 1);
        let new_ws = if clone_current {
            let mut cloned = Self::make_workspace_record(
                next_ws_id,
                name,
                &self.layout,
                &self.panes,
                self.active_pane,
            );
            cloned.id = next_ws_id;
            cloned
        } else {
            WorkspaceRecord {
                id: next_ws_id,
                name,
                layout: SavedLayoutNode::Leaf(1),
                panes: vec![SavedPane {
                    id: 1,
                    tabs: vec![SavedTab {
                        path: None,
                        zoom_pct: ViewMode::Details.default_zoom_pct(),
                    }],
                    active_tab: 0,
                }],
                active_pane: 1,
            }
        };
        self.config.workspaces.push(new_ws.clone());
        self.apply_workspace_record(&new_ws, cx);
        self.workspace_menu_anim.close();
        cx.notify();
    }

    /// Deletes saved workspace `target_id` (keeps at least 1 workspace).
    pub fn delete_workspace(&mut self, target_id: u64, cx: &mut Context<Self>) {
        if self.config.workspaces.len() <= 1 {
            return;
        }
        if self.renaming_workspace == Some(target_id) {
            self.renaming_workspace = None;
        }
        self.config.workspaces.retain(|w| w.id != target_id);
        if target_id == self.active_workspace_id
            && let Some(first) = self.config.workspaces.first().cloned()
        {
            self.apply_workspace_record(&first, cx);
        } else {
            self.config.save();
        }
        cx.notify();
    }

    /// Commits any active inline workspace rename.
    pub fn commit_workspace_rename(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.renaming_workspace.take() else {
            return;
        };
        let next_name = self.workspace_rename_input.read(cx).text().trim().to_owned();
        if !next_name.is_empty()
            && let Some(ws) = self.config.workspaces.iter_mut().find(|w| w.id == ws_id)
        {
            ws.name = next_name;
            self.config.save();
        }
        cx.notify();
    }

    /// Returns the target `0.0`/`1.0` value for an M3 Switch (actual bounce runs on `m3_switch` springs).
    pub fn switch_anim_val(&self, _id: &'static str, checked: bool) -> f32 {
        if checked { 1.0 } else { 0.0 }
    }

    /// Snaps the tracked switch state immediately so `m3_switch`'s internal springs drive the bounce without double-easing.
    pub fn animate_switch(&mut self, id: &'static str, checked: bool) {
        let target = if checked { 1.0 } else { 0.0 };
        let track = self
            .switch_anims
            .entry(id)
            .or_insert_with(|| AnimTrack::settled(target));
        track.snap(target);
    }

    /// Returns the smoothed `0.0..=1.0` value for an M3 Slider.
    pub fn slider_anim_val(&self, id: &'static str, actual: f32) -> f32 {
        self.slider_anims
            .get(id)
            .map_or(actual, AnimTrack::value)
            .clamp(0.0, 1.0)
    }

    /// Animates an M3 Slider toward `target` along the Emphasized curve.
    pub fn animate_slider(&mut self, id: &'static str, target: f32) {
        let clamped = target.clamp(0.0, 1.0);
        let track = self
            .slider_anims
            .entry(id)
            .or_insert_with(|| AnimTrack::settled(clamped));
        track.set_target(clamped, 120, CurveKind::EmphasizedDecelerate);
    }

    /// Starts or clears a background recursive subfolder filter walk for `pane_id`.
    pub fn trigger_recursive_filter(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(&pane_id) else {
            return;
        };
        let Some(tab) = pane.active_mut() else {
            return;
        };
        let query = tab.filter_text.clone();
        let tab_id = tab.id;
        let root_opt = match &tab.location {
            TabLocation::Folder(p) => Some(p.clone()),
            TabLocation::ThisPc | TabLocation::Trash => None,
        };

        if !tab.filter_subfolders || query.trim().is_empty() || root_opt.is_none() {
            tab.recursive_gen = tab.recursive_gen.wrapping_add(1);
            tab.recursive_entries = None;
            tab.recursive_loading = false;
            tab.recompute_filter();
            cx.notify();
            return;
        }

        let Some(root_path) = root_opt else {
            return;
        };
        tab.recursive_gen = tab.recursive_gen.wrapping_add(1);
        let rec_gen = tab.recursive_gen;
        tab.recursive_loading = true;
        tab.recompute_filter();
        let fs = Arc::clone(&self.fs);
        let show_hidden = self.config.show_hidden;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let matched = cx
                .background_executor()
                .spawn(async move {
                    let mut collected = Vec::new();
                    let mut queue = VecDeque::new();
                    queue.push_back((root_path, String::new(), 0usize));
                    const MAX_DEPTH: usize = 8;
                    const MAX_ENTRIES: usize = 25_000;

                    while let Some((dir, prefix, depth)) = queue.pop_front() {
                        if collected.len() >= MAX_ENTRIES {
                            break;
                        }
                        let Ok(iter) = fs.read_dir(&dir) else {
                            continue;
                        };
                        for item in iter {
                            let Ok(e) = item else {
                                continue;
                            };
                            if !show_hidden && e.is_hidden() {
                                continue;
                            }
                            let rel = if prefix.is_empty() {
                                e.name.to_string()
                            } else {
                                format!("{prefix}{}{}", std::path::MAIN_SEPARATOR, e.name)
                            };
                            let is_plain_dir = matches!(e.kind, EntryKind::Dir);
                            collected.push(Entry::new(
                                rel.as_str(),
                                e.kind,
                                e.size,
                                e.modified,
                                e.attributes,
                            ));
                            if is_plain_dir && depth < MAX_DEPTH && collected.len() < MAX_ENTRIES {
                                queue.push_back((dir.join(e.name.as_ref()), rel, depth + 1));
                            }
                            if collected.len() >= MAX_ENTRIES {
                                break;
                            }
                        }
                    }

                    arke_core::filter::filter_entries(&collected, &query).unwrap_or_default()
                })
                .await;

            let _ = this.update(cx, |shell, cx| {
                if let Some(pane) = shell.panes.get_mut(&pane_id)
                    && let Some(tab) = pane.tabs.iter_mut().find(|t| t.id == tab_id)
                    && tab.recursive_gen == rec_gen
                {
                    tab.recursive_entries = Some(matched);
                    tab.recursive_loading = false;
                    tab.recompute_counts();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn sync_tab_pills(&mut self) {
        for pane in self.panes.values_mut() {
            let Some(active_id) = pane.active().map(|t| t.id) else {
                continue;
            };
            let bounds_opt = pane.tab_bounds.borrow().get(&active_id).copied();
            let Some(bounds) = bounds_opt else {
                continue;
            };
            let target_x = f32::from(bounds.left()) - pane.tab_strip_left.get();
            let target_w = f32::from(bounds.size.width).max(1.0);
            if !pane.tab_pill_ready || pane.last_pill_tab.is_none() {
                pane.tab_pill_x.snap(target_x);
                pane.tab_pill_w.snap(target_w);
                pane.tab_pill_ready = true;
                pane.last_pill_tab = Some(active_id);
            } else {
                let changed_tab = pane.last_pill_tab != Some(active_id);
                pane.tab_pill_x
                    .set_target(target_x, 260, CurveKind::EmphasizedDecelerate);
                pane.tab_pill_w
                    .set_target(target_w, 260, CurveKind::EmphasizedDecelerate);
                pane.last_pill_tab = Some(active_id);
                if changed_tab && !pane.tab_scroll_to_end.get() {
                    let vp = pane.tab_scroll.bounds();
                    let vp_left = f32::from(vp.left());
                    let vp_right = f32::from(vp.right());
                    let tab_left = f32::from(bounds.left());
                    let tab_right = f32::from(bounds.right());
                    let max_x = f32::from(pane.tab_scroll.max_offset().x).max(0.0);
                    if vp_right > vp_left && max_x > 0.5 {
                        let cur_x = f32::from(pane.tab_scroll.offset().x);
                        let delta = if tab_left < vp_left + 8.0 {
                            (vp_left + 8.0) - tab_left
                        } else if tab_right > vp_right - 8.0 {
                            (vp_right - 8.0) - tab_right
                        } else {
                            0.0
                        };
                        if delta.abs() > 0.5 {
                            let next = (cur_x + delta).clamp(-max_x, 0.0);
                            pane.tab_scroll_target = next;
                            pane.tab_scroll_anim = AnimTrack::from_to(
                                cur_x,
                                next,
                                200,
                                CurveKind::EmphasizedDecelerate,
                            );
                        }
                    }
                }
            }
        }
    }

    fn sync_focus_morphs(&mut self, window: &Window, cx: &App) {
        let sb_focus = self.sidebar_filter_input.read(cx).focus_handle(cx).is_focused(window);
        self.sidebar_search_morph.set_target(
            if sb_focus { 1.0 } else { 0.0 },
            220,
            CurveKind::EmphasizedDecelerate,
        );

        let st_focus = self.settings_search_input.read(cx).focus_handle(cx).is_focused(window);
        self.settings_search_morph.set_target(
            if st_focus { 1.0 } else { 0.0 },
            220,
            CurveKind::EmphasizedDecelerate,
        );

        for pane in self.panes.values_mut() {
            let f_focus = pane.filter_input.read(cx).focus_handle(cx).is_focused(window);
            pane.filter_morph.set_target(
                if f_focus { 1.0 } else { 0.0 },
                220,
                CurveKind::EmphasizedDecelerate,
            );
            let p_focus = pane.editing_path
                && pane.path_input.read(cx).focus_handle(cx).is_focused(window);
            pane.path_morph.set_target(
                if p_focus { 1.0 } else { 0.0 },
                220,
                CurveKind::EmphasizedDecelerate,
            );
        }
    }

    fn tick_animations(&mut self, window: &mut Window, cx: &App) {
        self.sync_tab_pills();
        self.sync_focus_morphs(window, cx);

        let now = Instant::now();
        let dt = motion::clamped_spring_dt(
            now.saturating_duration_since(self.last_anim_tick)
                .as_secs_f32(),
        );
        self.last_anim_tick = now;

        let mut active = false;
        active |= self.window_enter_anim.tick(now);
        active |= self.sidebar_anim.tick(now);
        active |= self.sec_recents_anim.tick(now);
        active |= self.sec_bookmarks_anim.tick(now);
        active |= self.sec_storage_anim.tick(now);
        active |= self.sec_places_anim.tick(now);
        active |= self.dock_anim.tick(now);
        active |= self.settings_anim.step(dt);
        active |= self.context_menu_anim.step(dt);
        active |= self.submenu_anim.step(dt);
        active |= self.path_popup_anim.step(dt);
        active |= self.workspace_menu_anim.step(dt);
        active |= self.properties_anim.step(dt);
        active |= self.default_app_anim.step(dt);
        active |= tick_switch_springs(dt);
        self.sidebar_ripples.retain(|rip| {
            now.saturating_duration_since(rip.started_at).as_millis() < u128::from(rip.duration_ms)
        });
        if !self.sidebar_ripples.is_empty() {
            active = true;
        }
        active |= self.settings_tab_pill.tick(now);
        active |= self.settings_content_anim.tick(now);
        active |= self.sidebar_search_morph.tick(now);
        active |= self.settings_search_morph.tick(now);

        if self.sidebar_scroll_anim.tick(now) {
            active = true;
            let x = self.sidebar_scroll.offset().x;
            self.sidebar_scroll
                .set_offset(point(x, px(self.sidebar_scroll_anim.value())));
        }
        if self.settings_scroll_anim.tick(now) {
            active = true;
            let x = self.settings_scroll.offset().x;
            self.settings_scroll
                .set_offset(point(x, px(self.settings_scroll_anim.value())));
        }
        if self.ctx_scroll_anim.tick(now) {
            active = true;
            let x = self.ctx_scroll.offset().x;
            self.ctx_scroll
                .set_offset(point(x, px(self.ctx_scroll_anim.value())));
        }

        self.split_ratio_anims.retain(|_, tr| {
            let r = tr.tick(now);
            active |= r;
            r
        });

        let finished_closing: Vec<(PaneId, u64)> = self
            .closing_panes
            .iter()
            .filter(|(_, sid)| !self.split_ratio_anims.contains_key(sid))
            .map(|(pid, sid)| (*pid, *sid))
            .collect();
        for (pid, _) in finished_closing {
            self.closing_panes.remove(&pid);
            if self.layout.remove_leaf(pid)
                && let Some(mut pane) = self.panes.remove(&pid)
            {
                for mut t in pane.tabs.drain(..) {
                    t.service.cancel();
                    t.tree.clear();
                }
            }
            if self.active_pane == pid
                && let Some(first) = self.layout.leaves().first().copied()
            {
                self.active_pane = first;
            }
        }

        for tr in self.switch_anims.values_mut() {
            active |= tr.tick(now);
        }
        for tr in self.slider_anims.values_mut() {
            active |= tr.tick(now);
        }

        for pane in self.panes.values_mut() {
            active |= pane.view_popup_anim.step(dt);
            active |= pane.folder_menu_anim.step(dt);
            active |= pane.enter_anim.tick(now);
            active |= pane.tab_pill_x.tick(now);
            active |= pane.tab_pill_w.tick(now);
            active |= pane.filter_morph.tick(now);
            active |= pane.path_morph.tick(now);
            if pane.crumbs_scroll_anim.tick(now) {
                active = true;
                let y = pane.crumbs_scroll.offset().y;
                pane.crumbs_scroll
                    .set_offset(point(px(pane.crumbs_scroll_anim.value()), y));
            }
            if pane.tab_scroll_anim.tick(now) {
                active = true;
                let max_x = f32::from(pane.tab_scroll.max_offset().x).max(0.0);
                let y = pane.tab_scroll.offset().y;
                pane.tab_scroll
                    .set_offset(point(px(pane.tab_scroll_anim.value().clamp(-max_x, 0.0)), y));
            }
            pane.view_menu_open = pane.view_popup_anim.is_visible();
            for tab in &mut pane.tabs {
                active |= tab.visual_zoom.tick(now);
                active |= tab.tree_anim.tick(now);
                active |= tab.enter_anim.tick(now);
                active |= tab.slide_x.tick(now);
                if tab.scroll_anim.tick(now) {
                    active = true;
                    let base = tab.list_scroll.0.borrow().base_handle.clone();
                    let x = base.offset().x;
                    base.set_offset(point(x, px(tab.scroll_anim.value())));
                }
                for chev in tab.chevron_anims.values_mut() {
                    active |= chev.tick(now);
                }
            }
        }

        if self.overlay != OverlayState::None && !self.settings_anim.is_visible() {
            self.overlay = OverlayState::None;
            self.settings_origin = None;
        }
        if self.properties_modal.is_some() && !self.properties_anim.is_visible() {
            self.properties_modal = None;
            self.properties_origin = None;
        }
        if self.default_app_modal.is_some() && !self.default_app_anim.is_visible() {
            self.default_app_modal = None;
            self.default_app_origin = None;
        }
        if self.path_popup.is_some() && !self.path_popup_anim.is_visible() {
            self.path_popup = None;
        }
        if self.context_menu.is_some() && !self.context_menu_anim.is_visible() {
            if let Some(m) = self.context_menu.take()
                && let Some(sm) = m.shell_menu
            {
                sys::shell_menu_release(sm.session);
            }
        }
        if let Some(m) = &mut self.context_menu {
            if m.closing_submenu && !self.submenu_anim.is_visible() {
                m.open_submenu = None;
                m.closing_submenu = false;
            }
            if let Some(deadline) = m.submenu_close_at {
                if m.menu_hovered || m.submenu_hovered {
                    m.submenu_close_at = None;
                } else if now >= deadline {
                    m.submenu_close_at = None;
                    m.closing_submenu = true;
                    self.submenu_anim.close();
                    active = true;
                } else {
                    active = true;
                }
            }
        }

        if active {
            window.request_animation_frame();
        }
    }

    /// Recomputes `scheme` and syncs `arke_ui` + `motion`.
    pub fn refresh_theme(&mut self, cx: &mut Context<Self>) {
        self.scheme = M3Scheme::from_config(
            self.config.dark_mode,
            self.config.seed_color,
            self.config.surface_depth,
            &self.config.color_overrides,
        );
        theme::sync_arke_ui(self.config.dark_mode, self.config.seed_color);
        motion::set_animations_enabled(self.config.animations);
        cx.notify();
    }

    /// Navigates the active tab of `pane_id` to `target`.
    pub fn navigate_pane(
        &mut self,
        pane_id: PaneId,
        target: TabLocation,
        kind: NavKind,
        cx: &mut Context<Self>,
    ) {
        if kind != NavKind::Refresh {
            self.commit_rename(cx);
            self.stop_all_video_hover();
        }
        self.active_pane = pane_id;
        let is_trash = matches!(target, TabLocation::Trash);
        if let TabLocation::Folder(ref p) = target {
            self.config.push_recent(p.clone());
            self.config.save();
        }
        let show_hidden = self.config.show_hidden;
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            let filter_ent = pane.filter_input.clone();
            if let Some(tab) = pane.active_mut() {
                tab.navigate(target, kind, show_hidden);
            }
            if kind != NavKind::Refresh {
                pane.crumbs_scroll_to_end.set(true);
            }
            filter_ent.update(cx, |ti, cx| ti.set_text("", cx));
        }
        if is_trash {
            self.refresh_trash(cx);
        }
        if kind != NavKind::Refresh {
            self.save_workspace_state();
        }
        cx.notify();
    }

    /// Refreshes cached `is_dir` status for bookmarks on a background thread.
    pub fn refresh_bookmark_kinds(&mut self, cx: &mut Context<Self>) {
        let paths = self.config.bookmarks.clone();
        cx.spawn(async move |this, cx| {
            let kinds = cx
                .background_executor()
                .spawn(async move {
                    paths
                        .into_iter()
                        .map(|p| {
                            let is_d = p.is_dir();
                            (p, is_d)
                        })
                        .collect::<HashMap<PathBuf, bool>>()
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                shell.bookmark_is_dir = kinds;
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens `loc` in a brand-new tab inside `pane_id`.
    pub fn open_in_new_tab(&mut self, pane_id: PaneId, loc: TabLocation, cx: &mut Context<Self>) {
        let tab_id = TabId(self.alloc_id());
        let is_trash = matches!(loc, TabLocation::Trash);
        if let TabLocation::Folder(ref p) = loc {
            self.config.push_recent(p.clone());
            self.config.save();
        }
        let tab = TabState::new(
            tab_id,
            pane_id,
            loc,
            &self.fs,
            &self.kernel_tx,
            self.config.show_hidden,
        );
        if let Some(pane) = self.panes.get_mut(&pane_id) {
            pane.tabs.push(tab);
            pane.active_tab = pane.tabs.len().saturating_sub(1);
            pane.tab_scroll_to_end.set(true);
            let filter_ent = pane.filter_input.clone();
            filter_ent.update(cx, |ti, cx| ti.set_text("", cx));
        }
        self.active_pane = pane_id;
        if is_trash {
            self.refresh_trash(cx);
        }
        self.save_workspace_state();
        cx.notify();
    }

    /// Closes tab at `index` inside `pane_id`, removing empty pane groups automatically.
    pub fn close_tab_at(&mut self, pane_id: PaneId, index: usize, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(&pane_id) else {
            return;
        };
        if index >= pane.tabs.len() {
            return;
        }
        if pane.tabs.len() == 1 {
            if self.layout.pane_count() > 1 {
                self.close_pane_group(pane_id, cx);
            } else if let Some(tab) = pane.active_mut() {
                tab.navigate(TabLocation::ThisPc, NavKind::New, self.config.show_hidden);
                cx.notify();
            }
            return;
        }
        let removed_id = pane.tabs[index].id;
        let removed_w = pane
            .tab_bounds
            .borrow()
            .get(&removed_id)
            .map_or(140.0, |b| f32::from(b.size.width).max(60.0));
        let mut removed = pane.tabs.remove(index);
        removed.service.cancel();
        removed.tree.clear();
        for tab in pane.tabs.iter_mut().skip(index) {
            tab.slide_x = AnimTrack::from_to(removed_w + 4.0, 0.0, 260, CurveKind::EmphasizedDecelerate);
        }
        if pane.active_tab >= pane.tabs.len() {
            pane.active_tab = pane.tabs.len().saturating_sub(1);
        }
        if let Some(tab) = pane.active_mut() {
            tab.ensure_loaded(self.config.show_hidden);
        }
        let filter_text = pane
            .active()
            .map(|t| t.filter_text.clone())
            .unwrap_or_default();
        let filter_ent = pane.filter_input.clone();
        filter_ent.update(cx, |ti, cx| ti.set_text(filter_text, cx));
        self.save_workspace_state();
        cx.notify();
    }

    /// Closes an entire pane group smoothly along Emphasized curve before collapsing its split.
    pub fn close_pane_group(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if self.layout.pane_count() <= 1 || self.closing_panes.contains_key(&pane_id) {
            return;
        }
        if let Some((split_id, cur_ratio, is_first)) = self.layout.find_parent_split(pane_id) {
            let start = self
                .split_ratio_anims
                .get(&split_id)
                .map_or(cur_ratio, AnimTrack::value);
            let target = if is_first { 0.0 } else { 1.0 };
            self.split_ratio_anims.insert(
                split_id,
                AnimTrack::from_to(start, target, 240, CurveKind::EmphasizedDecelerate),
            );
            self.closing_panes.insert(pane_id, split_id);
            if self.active_pane == pane_id
                && let Some(other) = self
                    .layout
                    .leaves()
                    .into_iter()
                    .find(|&id| id != pane_id && !self.closing_panes.contains_key(&id))
            {
                self.active_pane = other;
            }
            cx.notify();
            return;
        }
        if self.layout.remove_leaf(pane_id) {
            if let Some(mut pane) = self.panes.remove(&pane_id) {
                for mut t in pane.tabs.drain(..) {
                    t.service.cancel();
                    t.tree.clear();
                }
            }
            if self.active_pane == pane_id
                && let Some(first) = self.layout.leaves().first().copied()
            {
                self.active_pane = first;
            }
            cx.notify();
        }
    }

    /// Handles dropping a dragged tab onto `target_pane` at `zone` (move, or copy when `copy == true`).
    pub fn dock_tab(
        &mut self,
        payload: &DragTabPayload,
        target_pane: PaneId,
        zone: DockZone,
        copy: bool,
        cx: &mut Context<Self>,
    ) {
        self.dragging_tab = None;
        self.hovered_dock = None;
        self.hovered_pane_for_dock = None;
        self.dock_anim.close();

        let (loc, view_mode, zoom_pct, sort) = {
            let Some(src_pane) = self.panes.get(&payload.from_pane) else {
                return;
            };
            let Some(src_tab) = src_pane.tabs.iter().find(|t| t.id == payload.tab_id) else {
                return;
            };
            (
                src_tab.location.clone(),
                src_tab.view_mode,
                src_tab.zoom_pct,
                src_tab.sort,
            )
        };

        if zone == DockZone::Center && payload.from_pane == target_pane && !copy {
            return;
        }

        if !copy
            && payload.from_pane == target_pane
            && self
                .panes
                .get(&payload.from_pane)
                .is_some_and(|p| p.tabs.len() <= 1)
        {
            return;
        }

        let moved_tab: Option<TabState> = if copy {
            None
        } else if let Some(src_pane) = self.panes.get_mut(&payload.from_pane)
            && let Some(idx) = src_pane.tabs.iter().position(|t| t.id == payload.tab_id)
        {
            let tab = src_pane.tabs.remove(idx);
            if src_pane.active_tab >= src_pane.tabs.len() && !src_pane.tabs.is_empty() {
                src_pane.active_tab = src_pane.tabs.len() - 1;
            }
            if let Some(active) = src_pane.active_mut() {
                active.ensure_loaded(self.config.show_hidden);
            }
            Some(tab)
        } else {
            None
        };

        let dest_pane_id = match zone {
            DockZone::Center => target_pane,
            DockZone::Left | DockZone::Right | DockZone::Top | DockZone::Bottom => {
                let new_pane_id = PaneId(self.alloc_id());
                let split_id = self.alloc_id();
                let (axis, new_first, enter_from) = match zone {
                    DockZone::Left => (SplitAxis::Horizontal, true, (-32.0, 0.0)),
                    DockZone::Right => (SplitAxis::Horizontal, false, (32.0, 0.0)),
                    DockZone::Top => (SplitAxis::Vertical, true, (0.0, -28.0)),
                    DockZone::Bottom => (SplitAxis::Vertical, false, (0.0, 28.0)),
                    DockZone::Center => unreachable!(),
                };
                if !self
                    .layout
                    .split_leaf(target_pane, axis, new_pane_id, new_first, split_id)
                {
                    return;
                }
                let dummy_tab_id = TabId(self.alloc_id());
                let mut new_pane = Self::build_pane(
                    new_pane_id,
                    dummy_tab_id,
                    loc.clone(),
                    &self.fs,
                    &self.kernel_tx,
                    self.config.show_hidden,
                    enter_from,
                    true,
                    cx,
                );
                if let Some(t) = new_pane.tabs.first_mut() {
                    t.view_mode = view_mode;
                    t.zoom_pct = zoom_pct;
                    t.visual_zoom = AnimTrack::settled(f32::from(zoom_pct));
                    t.sort = sort;
                }
                self.panes.insert(new_pane_id, new_pane);
                self.split_ratio_anims.insert(
                    split_id,
                    AnimTrack::from_to(
                        if new_first { 0.08 } else { 0.92 },
                        0.5,
                        320,
                        CurveKind::EmphasizedDecelerate,
                    ),
                );
                if let Some(mut old_tab) = moved_tab {
                    old_tab.service.cancel();
                    old_tab.tree.clear();
                }
                if self
                    .panes
                    .get(&payload.from_pane)
                    .is_some_and(|p| p.tabs.is_empty())
                {
                    self.close_pane_group(payload.from_pane, cx);
                }
                self.active_pane = new_pane_id;
                cx.notify();
                return;
            }
        };

        if let Some(mut tab) = moved_tab {
            tab.rebind_pane(
                dest_pane_id,
                &self.fs,
                &self.kernel_tx,
                self.config.show_hidden,
            );
            if let Some(dest) = self.panes.get_mut(&dest_pane_id) {
                dest.tabs.push(tab);
                dest.active_tab = dest.tabs.len() - 1;
            }
        } else {
            let new_tab_id = TabId(self.alloc_id());
            let mut tab = TabState::new(
                new_tab_id,
                dest_pane_id,
                loc,
                &self.fs,
                &self.kernel_tx,
                self.config.show_hidden,
            );
            tab.view_mode = view_mode;
            tab.zoom_pct = zoom_pct;
            tab.visual_zoom = AnimTrack::settled(f32::from(zoom_pct));
            tab.sort = sort;
            if let Some(dest) = self.panes.get_mut(&dest_pane_id) {
                dest.tabs.push(tab);
                dest.active_tab = dest.tabs.len() - 1;
            }
        }

        if self
            .panes
            .get(&payload.from_pane)
            .is_some_and(|p| p.tabs.is_empty())
        {
            self.close_pane_group(payload.from_pane, cx);
        }
        self.active_pane = dest_pane_id;
        self.save_workspace_state();
        cx.notify();
    }

    /// Drops a dragged tab onto a window-edge global wing, splitting the entire root layout.
    pub fn dock_tab_global(
        &mut self,
        payload: &DragTabPayload,
        zone: DockZone,
        copy: bool,
        cx: &mut Context<Self>,
    ) {
        self.dragging_tab = None;
        self.hovered_dock = None;
        self.hovered_pane_for_dock = None;
        self.dock_anim.close();

        let (loc, view_mode, zoom_pct, sort) = {
            let Some(src_pane) = self.panes.get(&payload.from_pane) else {
                return;
            };
            let Some(src_tab) = src_pane.tabs.iter().find(|t| t.id == payload.tab_id) else {
                return;
            };
            (
                src_tab.location.clone(),
                src_tab.view_mode,
                src_tab.zoom_pct,
                src_tab.sort,
            )
        };

        if !copy
            && self.layout.pane_count() == 1
            && self
                .panes
                .get(&payload.from_pane)
                .is_some_and(|p| p.tabs.len() <= 1)
        {
            return;
        }

        if !copy
            && let Some(src_pane) = self.panes.get_mut(&payload.from_pane)
            && let Some(idx) = src_pane.tabs.iter().position(|t| t.id == payload.tab_id)
        {
            let mut removed = src_pane.tabs.remove(idx);
            removed.service.cancel();
            removed.tree.clear();
            if src_pane.active_tab >= src_pane.tabs.len() && !src_pane.tabs.is_empty() {
                src_pane.active_tab = src_pane.tabs.len() - 1;
            }
            if let Some(active) = src_pane.active_mut() {
                active.ensure_loaded(self.config.show_hidden);
            }
        }

        let new_pane_id = PaneId(self.alloc_id());
        let split_id = self.alloc_id();
        let (axis, new_first, enter_from) = match zone {
            DockZone::Left => (SplitAxis::Horizontal, true, (-32.0, 0.0)),
            DockZone::Right => (SplitAxis::Horizontal, false, (32.0, 0.0)),
            DockZone::Top => (SplitAxis::Vertical, true, (0.0, -28.0)),
            DockZone::Bottom => (SplitAxis::Vertical, false, (0.0, 28.0)),
            DockZone::Center => return,
        };
        self.layout.split_root(axis, new_pane_id, new_first, split_id);

        let dummy_tab_id = TabId(self.alloc_id());
        let mut new_pane = Self::build_pane(
            new_pane_id,
            dummy_tab_id,
            loc,
            &self.fs,
            &self.kernel_tx,
            self.config.show_hidden,
            enter_from,
            true,
            cx,
        );
        if let Some(t) = new_pane.tabs.first_mut() {
            t.view_mode = view_mode;
            t.zoom_pct = zoom_pct;
            t.visual_zoom = AnimTrack::settled(f32::from(zoom_pct));
            t.sort = sort;
        }
        self.panes.insert(new_pane_id, new_pane);
        self.split_ratio_anims.insert(
            split_id,
            AnimTrack::from_to(
                if new_first { 0.08 } else { 0.92 },
                0.5,
                320,
                CurveKind::EmphasizedDecelerate,
            ),
        );
        if self
            .panes
            .get(&payload.from_pane)
            .is_some_and(|p| p.tabs.is_empty())
        {
            self.close_pane_group(payload.from_pane, cx);
        }
        self.active_pane = new_pane_id;
        cx.notify();
    }

    /// Reorders or moves a tab directly onto a pane's tab bar.
    pub fn drop_tab_on_bar(
        &mut self,
        payload: &DragTabPayload,
        target_pane: PaneId,
        target_index: Option<usize>,
        copy: bool,
        cx: &mut Context<Self>,
    ) {
        self.dragging_tab = None;
        self.hovered_dock = None;
        self.hovered_pane_for_dock = None;
        self.dock_anim.close();

        if payload.from_pane == target_pane && !copy {
            if let Some(dest_idx) = target_index
                && let Some(pane) = self.panes.get_mut(&target_pane)
                && let Some(src_idx) = pane.tabs.iter().position(|t| t.id == payload.tab_id)
                && src_idx != dest_idx
            {
                let tab = pane.tabs.remove(src_idx);
                let insert_idx = dest_idx.min(pane.tabs.len());
                pane.tabs.insert(insert_idx, tab);
                pane.active_tab = insert_idx;
                cx.notify();
            }
            return;
        }

        self.dock_tab(payload, target_pane, DockZone::Center, copy, cx);
    }

    /// Splits `pane_id` along `axis` with a new tab cloned from the active tab's location.
    pub fn split_pane(&mut self, pane_id: PaneId, axis: SplitAxis, cx: &mut Context<Self>) {
        let loc = self
            .panes
            .get(&pane_id)
            .and_then(|p| p.active())
            .map_or(TabLocation::ThisPc, |t| t.location.clone());
        let new_pane_id = PaneId(self.alloc_id());
        let new_tab_id = TabId(self.alloc_id());
        let split_id = self.alloc_id();
        if !self
            .layout
            .split_leaf(pane_id, axis, new_pane_id, false, split_id)
        {
            return;
        }
        let enter_from = if axis == SplitAxis::Horizontal {
            (32.0, 0.0)
        } else {
            (0.0, 28.0)
        };
        let pane = Self::build_pane(
            new_pane_id,
            new_tab_id,
            loc,
            &self.fs,
            &self.kernel_tx,
            self.config.show_hidden,
            enter_from,
            true,
            cx,
        );
        self.panes.insert(new_pane_id, pane);
        self.split_ratio_anims.insert(
            split_id,
            AnimTrack::from_to(0.92, 0.5, 320, CurveKind::EmphasizedDecelerate),
        );
        self.active_pane = new_pane_id;
        self.save_workspace_state();
        cx.notify();
    }

    /// Switches view mode on the active tab of `pane_id`.
    pub fn set_view_mode(&mut self, pane_id: PaneId, mode: ViewMode, cx: &mut Context<Self>) {
        self.stop_all_video_hover();
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            tab.view_mode = mode;
            tab.zoom_pct = mode.default_zoom_pct();
            tab.visual_zoom.set_target(
                f32::from(tab.zoom_pct),
                240,
                CurveKind::EmphasizedDecelerate,
            );
            self.save_workspace_state();
            cx.notify();
        }
    }

    /// Sets zoom percentage on the active tab of `pane_id` and updates `view_mode`.
    pub fn set_zoom_pct(&mut self, pane_id: PaneId, pct: u8, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            tab.zoom_pct = pct;
            tab.view_mode = ViewMode::from_zoom_pct(pct);
            tab.visual_zoom
                .set_target(f32::from(pct), 140, CurveKind::EmphasizedDecelerate);
            cx.notify();
        }
    }

    /// Toggles sort column or direction on the active tab of `pane_id`.
    pub fn toggle_sort(&mut self, pane_id: PaneId, col: SortColumn, cx: &mut Context<Self>) {
        let show_hidden = self.config.show_hidden;
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            if tab.sort.column == col {
                tab.sort.ascending = !tab.sort.ascending;
            } else {
                tab.sort.column = col;
                tab.sort.ascending = col.starts_ascending();
            }
            let loc = tab.location.clone();
            let opts = tab.list_options(show_hidden);
            tab.tree.refresh_all(opts);
            tab.navigate(loc, NavKind::Refresh, show_hidden);
            cx.notify();
        }
    }

    /// Expands or collapses a folder row in Tree view, driving `tree_anim`.
    pub fn toggle_tree_node(
        &mut self,
        pane_id: PaneId,
        rel_name: Arc<str>,
        cx: &mut Context<Self>,
    ) {
        let show_hidden = self.config.show_hidden;
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
            && let TabLocation::Folder(root_path) = &tab.location
        {
            let expanding = !tab.tree.is_expanded(&rel_name);
            let opts = tab.list_options(show_hidden);
            tab.tree.toggle(
                Arc::clone(&rel_name),
                root_path,
                &self.fs,
                pane_id,
                tab.id,
                &self.kernel_tx,
                opts,
            );
            if expanding {
                tab.last_expanded_prefix = Some(Arc::clone(&rel_name));
                tab.tree_anim = AnimTrack::from_to(0.0, 1.0, 260, CurveKind::EmphasizedDecelerate);
            }
            let chev = tab
                .chevron_anims
                .entry(rel_name)
                .or_insert_with(|| AnimTrack::settled(if expanding { 0.0 } else { 1.0 }));
            if expanding {
                chev.open();
            } else {
                chev.close();
            }
            cx.notify();
        }
    }

    /// Opens Settings modal on `tab` with Container Transform from an optional trigger rect.
    pub fn open_settings_modal(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_modal_from(tab, None, window, cx);
    }

    /// Opens Settings modal on `tab`, morphing seamlessly from `origin` (`(x, y, w, h)`) if provided.
    pub fn open_settings_modal_from(
        &mut self,
        tab: SettingsTab,
        origin: Option<(f32, f32, f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = OverlayState::Settings(tab);
        self.settings_origin = origin;
        self.settings_anim.open();
        self.settings_tab_pill.snap(tab as u8 as f32);
        self.settings_content_anim.snap(1.0);
        self.recording_cmd = None;
        self.settings_search.clear();
        self.settings_search_input
            .update(cx, |ti, cx| ti.set_text("", cx));
        let search_focus = self.settings_search_input.read(cx).focus_handle(cx);
        search_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes Settings modal smoothly via critically damped Container Transform reversal.
    pub fn close_settings_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recording_cmd = None;
        self.settings_anim.close();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Opens the floating right-click context menu at `pos`, querying Windows Shell items on a background thread.
    pub fn open_context_menu(
        &mut self,
        pos: Point<Pixels>,
        target: ContextMenuTarget,
        cx: &mut Context<Self>,
    ) {
        self.stop_all_video_hover();
        if let Some(prev) = self.context_menu.take()
            && let Some(sm) = prev.shell_menu
        {
            sys::shell_menu_release(sm.session);
        }
        self.menu_gen = self.menu_gen.wrapping_add(1);
        let gen_id = self.menu_gen;

        let query_arg: Option<(Vec<PathBuf>, bool)> = match &target {
            ContextMenuTarget::Entry { path, .. } => Some((vec![path.clone()], false)),
            ContextMenuTarget::EmptyArea { dir, .. } => Some((vec![dir.clone()], true)),
            ContextMenuTarget::Tab { .. } => None,
        };
        #[cfg(windows)]
        let should_query_shell = query_arg.is_some();
        #[cfg(not(windows))]
        let should_query_shell = false;

        self.ctx_scroll.set_offset(point(px(0.0), px(0.0)));
        self.ctx_scroll_anim.snap(0.0);
        self.ctx_scroll_target = 0.0;
        self.submenu_anim.snap(0.0);
        self.context_menu = Some(ContextMenuState {
            pos,
            target,
            shell_menu: None,
            icon_images: Vec::new(),
            shell_loading: should_query_shell,
            menu_gen: gen_id,
            open_submenu: None,
            submenu_row_bounds: Rc::new(RefCell::new(HashMap::new())),
            menu_hovered: false,
            submenu_hovered: false,
            submenu_close_at: None,
            closing_submenu: false,
        });
        self.context_menu_anim.snap(0.0);
        self.context_menu_anim.open();

        if should_query_shell && let Some((paths, is_bg)) = query_arg {
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { sys::shell_menu_query(&paths, is_bg) })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    if let Some(menu) = &mut shell.context_menu
                        && menu.menu_gen == gen_id
                    {
                        menu.shell_loading = false;
                        match res {
                            Ok(sm) => {
                                menu.icon_images = cache_menu_icons(&sm.entries);
                                menu.shell_menu = Some(sm);
                            }
                            Err(err) => log::debug!("shell context menu query: {err}"),
                        }
                        cx.notify();
                    } else if let Ok(sm) = res {
                        sys::shell_menu_release(sm.session);
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Closes the context menu and releases any active Windows Shell menu session.
    pub fn close_context_menu(&mut self) {
        self.context_menu_anim.close();
        if let Some(m) = &mut self.context_menu {
            if m.open_submenu.is_some() {
                m.closing_submenu = true;
                self.submenu_anim.close();
            }
            if let Some(sm) = m.shell_menu.take() {
                sys::shell_menu_release(sm.session);
            }
        }
    }

    /// Closes all transient popups and returns focus to `PilotShell` (commits active rename).
    pub fn dismiss_popups_and_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_all_video_hover();
        for pane in self.panes.values_mut() {
            pane.editing_path = false;
            pane.view_popup_anim.close();
            pane.folder_menu_anim.close();
        }
        self.commit_rename(cx);
        self.commit_workspace_rename(cx);
        self.path_popup_anim.close();
        self.workspace_menu_anim.close();
        self.close_context_menu();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn show_op_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let expires = Instant::now() + std::time::Duration::from_secs(3);
        self.op_toast = Some((msg.into(), expires));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = this.update(cx, |shell, cx| {
                if shell
                    .op_toast
                    .as_ref()
                    .is_some_and(|(_, exp)| Instant::now() >= *exp)
                {
                    shell.op_toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_image_convert(
        &mut self,
        pane_id: PaneId,
        sources: Vec<PathBuf>,
        target: sys::ImageConvertFormat,
        cx: &mut Context<Self>,
    ) {
        let label = target.label();
        self.show_op_toast(format!("正在转换为 {label}…"), cx);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { sys::convert_image_files(&sources, target) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                let ok_count = res.converted.len();
                let err_count = res.errors.len();
                if ok_count > 0
                    && let Some(loc) = shell
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .map(|t| t.location.clone())
                {
                    shell.navigate_pane(pane_id, loc, NavKind::Refresh, cx);
                }
                let msg = match (ok_count, err_count) {
                    (0, 0) => format!("没有需要转换为 {label} 的图片"),
                    (1, 0) => {
                        let name = res.converted[0]
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        format!("已转换：{name}")
                    }
                    (n, 0) => format!("已转换 {n} 张图片为 {label}"),
                    (0, _) => format!("转换失败：{}", res.errors[0]),
                    (n, e) => format!("已转换 {n} 张，失败 {e} 张"),
                };
                shell.show_op_toast(msg, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn push_undo(&mut self, action: UndoAction) {
        self.undo_stack.push(action);
        if self.undo_stack.len() > 50 {
            let excess = self.undo_stack.len() - 50;
            self.undo_stack.drain(0..excess);
        }
    }

    /// Clears any temporary top-pin on `pane_id`'s active tab and reports whether one was set.
    fn clear_pinned_top(&mut self, pane_id: PaneId) -> bool {
        self.panes
            .get_mut(&pane_id)
            .and_then(|p| p.active_mut())
            .and_then(|t| t.pinned_top_entry.take())
            .is_some()
    }

    fn clear_rename_queue(&mut self) {
        self.rename_queue.clear();
        self.rename_queue_pane = None;
        self.rename_batch_total = 0;
        self.rename_batch_done = 0;
    }

    fn open_inline_rename_for(
        &mut self,
        pane_id: PaneId,
        path: PathBuf,
        rel_name: Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaf = arke_core::tree::leaf(rel_name.as_ref()).to_owned();
        let mut is_dir = false;
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            let found = if tab.view_mode == ViewMode::Tree {
                tab.tree
                    .flat_cached(tab.base_entries())
                    .entries
                    .iter()
                    .enumerate()
                    .find(|(_, e)| e.name == rel_name)
                    .map(|(i, e)| (i, e.is_dir_like()))
            } else {
                tab.base_entries()
                    .iter()
                    .enumerate()
                    .find(|(_, e)| e.name == rel_name)
                    .map(|(i, e)| (i, e.is_dir_like()))
            };
            if let Some((idx, dir)) = found {
                is_dir = dir;
                tab.cursor = Some(idx);
                tab.list_scroll
                    .scroll_to_item(idx, gpui::ScrollStrategy::Nearest);
            }
        }
        let sel_range = arke_core::path::rename_selection(&leaf, is_dir);
        self.renaming = Some(RenameState {
            pane_id,
            path,
            rel_name,
        });
        let ent = self.rename_input.clone();
        ent.update(cx, |ti, cx| {
            ti.set_text(leaf, cx);
            ti.select_range(sel_range, cx);
        });
        ent.read(cx).focus_handle(cx).focus(window, cx);
    }

    /// Cancels an active inline rename (and any remaining multi-file rename queue).
    pub fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        self.clear_rename_queue();
        let Some(st) = self.renaming.take() else {
            return;
        };
        if self.clear_pinned_top(st.pane_id)
            && let Some(loc) = self
                .panes
                .get(&st.pane_id)
                .and_then(|p| p.active())
                .map(|t| t.location.clone())
        {
            self.navigate_pane(st.pane_id, loc, NavKind::Refresh, cx);
            return;
        }
        cx.notify();
    }

    /// Commits any active inline rename without advancing a multi-file batch.
    pub fn commit_rename(&mut self, cx: &mut Context<Self>) {
        self.commit_rename_with(None, false, cx);
    }

    /// Commits the current inline rename and opens the next queued file if in a batch.
    pub fn commit_rename_and_advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_rename_with(Some(window), true, cx);
    }

    fn commit_rename_with(
        &mut self,
        window: Option<&mut Window>,
        advance_queue: bool,
        cx: &mut Context<Self>,
    ) {
        if !advance_queue {
            self.clear_rename_queue();
        }
        let Some(st) = self.renaming.take() else {
            if !advance_queue {
                return;
            }
            self.clear_rename_queue();
            return;
        };
        let was_pinned = self.clear_pinned_top(st.pane_id);
        let new_name = self.rename_input.read(cx).text().trim().to_owned();
        let pane_id = st.pane_id;
        let unchanged = new_name.is_empty()
            || st
                .path
                .file_name()
                .is_some_and(|n| n.to_string_lossy() == new_name);

        let next_item = if advance_queue && self.rename_queue_pane == Some(pane_id) {
            self.rename_queue.pop_front()
        } else {
            None
        };

        if !unchanged {
            let src = st.path;
            cx.spawn(async move |this, cx| {
                let src_bg = src.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move { sys::rename_path(&src_bg, &new_name) })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    match res {
                        Ok(dest) => {
                            shell.push_undo(UndoAction::Rename { from: src, to: dest });
                        }
                        Err(err) => {
                            log::warn!("rename_path failed: {err}");
                            shell.show_op_toast(format!("重命名失败：{err}"), cx);
                        }
                    }
                    if let Some(loc) = shell
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .map(|t| t.location.clone())
                    {
                        shell.navigate_pane(pane_id, loc, NavKind::Refresh, cx);
                    }
                });
            })
            .detach();
        } else if was_pinned
            && next_item.is_none()
            && let Some(loc) = self
                .panes
                .get(&pane_id)
                .and_then(|p| p.active())
                .map(|t| t.location.clone())
        {
            self.navigate_pane(pane_id, loc, NavKind::Refresh, cx);
        }

        if let Some(win) = window {
            if let Some((next_path, next_rel)) = next_item {
                self.rename_batch_done += 1;
                let step = (self.rename_batch_done + 1).min(self.rename_batch_total.max(1));
                let total = self.rename_batch_total.max(step);
                self.open_inline_rename_for(pane_id, next_path, next_rel, win, cx);
                self.show_op_toast(
                    format!("连续重命名 {step}/{total}（Enter 下一个，Esc 取消）"),
                    cx,
                );
                return;
            }
            if self.rename_batch_total > 0 {
                self.clear_rename_queue();
            }
            self.focus_handle.focus(win, cx);
            cx.notify();
            return;
        }

        if self.rename_batch_total > 0 {
            self.clear_rename_queue();
        }
        cx.notify();
    }

    /// Undoes the most recent file operation (`Ctrl+Z`).
    pub fn undo_last_action(&mut self, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            self.commit_rename(cx);
            return;
        }
        let Some(action) = self.undo_stack.pop() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let res: std::io::Result<()> = cx
                .background_executor()
                .spawn(async move {
                    match action {
                        UndoAction::Rename { from, to } => std::fs::rename(&to, &from),
                        UndoAction::CreateFolder { path } => sys::delete_paths(&[path], false),
                        UndoAction::DeleteToRecycleBin { paths } => {
                            for p in paths {
                                sys::restore_from_recycle_bin(&p)?;
                            }
                            Ok(())
                        }
                        UndoAction::Copy { created } => sys::delete_paths(&created, false),
                        UndoAction::Move { pairs } => {
                            for (orig, dst) in pairs {
                                sys::move_path_back(&dst, &orig)?;
                            }
                            Ok(())
                        }
                    }
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Err(err) = res {
                    log::warn!("undo_last_action failed: {err}");
                    shell.show_op_toast(format!("撤销失败：{err}"), cx);
                }
                let refresh_targets: Vec<(PaneId, TabLocation)> = shell
                    .panes
                    .iter()
                    .filter_map(|(&pid, p)| {
                        p.active().and_then(|t| match &t.location {
                            TabLocation::Folder(_) | TabLocation::Trash => {
                                Some((pid, t.location.clone()))
                            }
                            TabLocation::ThisPc => None,
                        })
                    })
                    .collect();
                for (pid, loc) in refresh_targets {
                    shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                }
            });
        })
        .detach();
    }

    /// Returns the full paths of selected entries in `pane_id`.
    pub fn selected_paths_for_pane(&self, pane_id: PaneId) -> Vec<PathBuf> {
        let Some(pane) = self.panes.get(&pane_id) else {
            return Vec::new();
        };
        let Some(tab) = pane.active() else {
            return Vec::new();
        };
        let TabLocation::Folder(root) = &tab.location else {
            return Vec::new();
        };
        tab.selected
            .iter()
            .map(|rel| root.join(rel.as_ref()))
            .collect()
    }

    /// Begins inline rename for the selected entry (or sequentially across all selected entries).
    pub fn start_rename(&mut self, pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let mut queue: std::collections::VecDeque<(PathBuf, Arc<str>)> = {
            let Some(pane) = self.panes.get(&pane_id) else {
                return;
            };
            let Some(tab) = pane.active() else {
                return;
            };
            let TabLocation::Folder(root) = &tab.location else {
                return;
            };
            let ordered: Vec<(PathBuf, Arc<str>)> = if tab.view_mode == ViewMode::Tree {
                tab.tree
                    .flat_cached(tab.base_entries())
                    .entries
                    .iter()
                    .filter(|e| tab.selected.contains(&e.name))
                    .map(|e| (root.join(e.name.as_ref()), Arc::clone(&e.name)))
                    .collect()
            } else {
                tab.base_entries()
                    .iter()
                    .filter(|e| tab.selected.contains(&e.name))
                    .map(|e| (root.join(e.name.as_ref()), Arc::clone(&e.name)))
                    .collect()
            };
            if ordered.is_empty() {
                tab.selected
                    .iter()
                    .map(|rel| (root.join(rel.as_ref()), Arc::clone(rel)))
                    .collect()
            } else {
                ordered.into()
            }
        };
        let total = queue.len();
        let Some((path, rel_name)) = queue.pop_front() else {
            return;
        };
        self.clear_rename_queue();
        if !queue.is_empty() {
            self.rename_queue = queue;
            self.rename_queue_pane = Some(pane_id);
            self.rename_batch_total = total;
            self.rename_batch_done = 0;
        }
        self.open_inline_rename_for(pane_id, path, rel_name, window, cx);
        if total > 1 {
            self.show_op_toast(
                format!("连续重命名 1/{total}（Enter 下一个，Esc 取消）"),
                cx,
            );
        } else {
            cx.notify();
        }
    }

    /// Copies or cuts selected items in `pane_id` to the file clipboard.
    pub fn copy_or_cut_selected(
        &mut self,
        pane_id: PaneId,
        is_cut: bool,
        cx: &mut Context<Self>,
    ) {
        let paths = self.selected_paths_for_pane(pane_id);
        if !paths.is_empty() {
            if let Some(first) = paths.first() {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    first.to_string_lossy().into_owned(),
                ));
            }
            self.file_clipboard = Some((paths, is_cut));
            cx.notify();
        }
    }

    /// Pastes files from `self.file_clipboard` into the active folder of `pane_id`.
    pub fn paste_into_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let Some((sources, is_cut)) = self.file_clipboard.clone() else {
            return;
        };
        let Some(TabLocation::Folder(dest_dir)) = self
            .panes
            .get(&pane_id)
            .and_then(|p| p.active())
            .map(|t| t.location.clone())
        else {
            return;
        };
        if is_cut {
            self.file_clipboard = None;
        }
        cx.spawn(async move |this, cx| {
            let sources_bg = sources.clone();
            let dest_bg = dest_dir.clone();
            let res = cx
                .background_executor()
                .spawn(async move { sys::copy_or_move_paths(&sources_bg, &dest_bg, is_cut) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(pairs) => {
                        if !pairs.is_empty() {
                            if is_cut {
                                shell.push_undo(UndoAction::Move { pairs });
                            } else {
                                let created = pairs.into_iter().map(|(_, dst)| dst).collect();
                                shell.push_undo(UndoAction::Copy { created });
                            }
                        }
                    }
                    Err(err) => {
                        log::warn!("paste failed: {err}");
                        shell.show_op_toast(format!("粘贴失败：{err}"), cx);
                    }
                }
                let refresh_targets: Vec<(PaneId, TabLocation)> = shell
                    .panes
                    .iter()
                    .filter_map(|(&pid, p)| {
                        p.active().and_then(|t| match &t.location {
                            TabLocation::Folder(_) | TabLocation::Trash => {
                                Some((pid, t.location.clone()))
                            }
                            TabLocation::ThisPc => None,
                        })
                    })
                    .collect();
                for (pid, loc) in refresh_targets {
                    shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                }
            });
        })
        .detach();
    }

    /// Deletes selected items in `pane_id` (to Recycle Bin, or permanently when `permanent == true`).
    pub fn delete_selected_in_pane(
        &mut self,
        pane_id: PaneId,
        permanent: bool,
        cx: &mut Context<Self>,
    ) {
        let paths = self.selected_paths_for_pane(pane_id);
        if paths.is_empty() {
            return;
        }
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            tab.selected.clear();
            tab.cursor = None;
        }
        cx.spawn(async move |this, cx| {
            let paths_bg = paths.clone();
            let res = cx
                .background_executor()
                .spawn(async move { sys::delete_paths(&paths_bg, permanent) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(()) => {
                        if !permanent {
                            shell.push_undo(UndoAction::DeleteToRecycleBin { paths });
                        }
                    }
                    Err(err) => {
                        log::warn!("delete_paths failed: {err}");
                        shell.show_op_toast(format!("删除失败：{err}"), cx);
                    }
                }
                if let Some(loc) = shell
                    .panes
                    .get(&pane_id)
                    .and_then(|p| p.active())
                    .map(|t| t.location.clone())
                {
                    shell.navigate_pane(pane_id, loc, NavKind::Refresh, cx);
                }
            });
        })
        .detach();
    }

    /// Creates a new folder in `pane_id` and immediately enters inline rename for it.
    pub fn create_folder_in_pane(
        &mut self,
        pane_id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_rename(cx);
        let Some(TabLocation::Folder(dir)) = self
            .panes
            .get(&pane_id)
            .and_then(|p| p.active())
            .map(|t| t.location.clone())
        else {
            return;
        };
        let created_path = match sys::create_new_folder(&dir) {
            Ok(p) => p,
            Err(err) => {
                log::warn!("create_new_folder failed: {err}");
                self.show_op_toast(format!("新建文件夹失败：{err}"), cx);
                return;
            }
        };
        self.push_undo(UndoAction::CreateFolder {
            path: created_path.clone(),
        });
        let folder_name = created_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "新建文件夹".to_owned());
        let rel_name: Arc<str> = Arc::from(folder_name.as_str());
        let show_hidden = self.config.show_hidden;

        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            tab.pinned_top_entry = Some(Arc::clone(&rel_name));
            if !tab.model.entries.iter().any(|e| e.name == rel_name) {
                Arc::make_mut(&mut tab.model.entries).insert(
                    0,
                    Entry::new(
                        folder_name.as_str(),
                        EntryKind::Dir,
                        0,
                        Some(std::time::SystemTime::now()),
                        0x10,
                    ),
                );
            }
            tab.recompute_filter();
            tab.selected.clear();
            tab.selected.insert(Arc::clone(&rel_name));
            tab.cursor = Some(0);
            tab.scroll_to_top();
            tab.navigate(TabLocation::Folder(dir), NavKind::Refresh, show_hidden);
        }

        self.renaming = Some(RenameState {
            pane_id,
            path: created_path,
            rel_name,
        });
        let ent = self.rename_input.clone();
        ent.update(cx, |ti, cx| {
            ti.set_text(folder_name, cx);
            ti.select_all_text(cx);
        });
        ent.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Copies the full path of the selected item (or active folder) to clipboard.
    pub fn copy_full_path_in_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        let paths = self.selected_paths_for_pane(pane_id);
        let text = if let Some(first) = paths.first() {
            first.to_string_lossy().into_owned()
        } else if let Some(TabLocation::Folder(dir)) = self
            .panes
            .get(&pane_id)
            .and_then(|p| p.active())
            .map(|t| t.location.clone())
        {
            dir.to_string_lossy().into_owned()
        } else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Opens the floating breadcrumb path popup for `dir` anchored near `anchor`.
    pub fn open_path_popup(
        &mut self,
        pane_id: PaneId,
        dir: PathBuf,
        anchor: Point<Pixels>,
        origin_bounds: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gen_id = self
            .path_popup
            .as_ref()
            .map_or(1, |p| p.gen_id.wrapping_add(1));
        self.path_popup = Some(PathPopupState {
            pane_id,
            dir: dir.clone(),
            history: vec![dir.clone()],
            hist_idx: 0,
            entries: Vec::new(),
            cursor: 0,
            loading: true,
            gen_id,
            anchor,
            origin_bounds,
        });
        self.path_popup_anim.open();
        let text = dir.to_string_lossy().into_owned();
        let ent = self.path_popup_input.clone();
        ent.update(cx, |ti, cx| {
            ti.set_text(text, cx);
            ti.select_all_text(cx);
        });
        ent.read(cx).focus_handle(cx).focus(window, cx);
        self.load_path_popup_dir(dir, gen_id, cx);
        cx.notify();
    }

    fn load_path_popup_dir(&mut self, dir: PathBuf, gen_id: u64, cx: &mut Context<Self>) {
        let fs = Arc::clone(&self.fs);
        let show_hidden = self.config.show_hidden;
        cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async move {
                    let mut out = Vec::new();
                    if let Ok(iter) = fs.read_dir(&dir) {
                        for item in iter.flatten() {
                            if show_hidden || !item.is_hidden() {
                                out.push(item);
                            }
                        }
                    }
                    out.sort_by(|a, b| {
                        b.is_dir_like()
                            .cmp(&a.is_dir_like())
                            .then_with(|| a.sort_key.cmp(&b.sort_key))
                    });
                    out
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                if let Some(pop) = &mut shell.path_popup
                    && pop.gen_id == gen_id
                {
                    pop.entries = entries;
                    pop.loading = false;
                    pop.cursor = 0;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cmd_id) = self.recording_cmd else {
            return;
        };
        cx.stop_propagation();
        if ev.keystroke.key == "escape"
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.alt
        {
            self.recording_cmd = None;
            cx.notify();
            return;
        }
        if let Some(binding) = keymap::keystroke_to_binding(&ev.keystroke) {
            self.config.shortcuts.insert(cmd_id.to_owned(), binding);
            self.recording_cmd = None;
            keymap::rebind_keys(&self.config, cx);
            self.config.save();
            self.focus_handle.focus(window, cx);
            cx.notify();
        }
    }

    fn render_layout(&self, node: &LayoutNode, cx: &mut Context<Self>) -> AnyElement {
        match node {
            LayoutNode::Leaf(pane_id) => self.render_pane(*pane_id, cx),
            LayoutNode::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let split_id = *id;
                let axis = *axis;
                let ratio = self
                    .split_ratio_anims
                    .get(&split_id)
                    .map_or(*ratio, AnimTrack::value);
                let first_el = self.render_layout(first, cx);
                let second_el = self.render_layout(second, cx);
                let divider_bg = self.scheme.surface_container_lowest;
                let divider_hover = self.scheme.primary;
                let bounds_map = Rc::clone(&self.split_bounds);
                let bounds_map_read = Rc::clone(&self.split_bounds);

                let mut container = div().relative().size_full().flex().min_w_0().min_h_0();
                if axis == SplitAxis::Horizontal {
                    container = container.flex_row();
                } else {
                    container = container.flex_col();
                }

                let first_wrap = div()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .when(axis == SplitAxis::Horizontal, |d| {
                        d.w(gpui::relative(ratio)).h_full()
                    })
                    .when(axis == SplitAxis::Vertical, |d| {
                        d.h(gpui::relative(ratio)).w_full()
                    })
                    .child(first_el);

                let second_wrap = div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(second_el);

                let divider = div()
                    .id(("split-div", split_id))
                    .flex_shrink_0()
                    .bg(divider_bg)
                    .hover(move |s| s.bg(divider_hover))
                    .when(axis == SplitAxis::Horizontal, |d| {
                        d.w(px(4.0)).h_full().cursor_col_resize()
                    })
                    .when(axis == SplitAxis::Vertical, |d| {
                        d.h(px(4.0)).w_full().cursor_row_resize()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            let b = bounds_map_read.borrow().get(&split_id).copied();
                            let total_px = b.map_or(800.0, |rect| {
                                if axis == SplitAxis::Horizontal {
                                    f32::from(rect.size.width).max(1.0)
                                } else {
                                    f32::from(rect.size.height).max(1.0)
                                }
                            });
                            let start_mouse_px = if axis == SplitAxis::Horizontal {
                                f32::from(ev.position.x)
                            } else {
                                f32::from(ev.position.y)
                            };
                            this.divider_drag = Some(DividerDrag {
                                split_id,
                                axis,
                                start_ratio: ratio,
                                start_mouse_px,
                                total_px,
                            });
                            cx.stop_propagation();
                        }),
                    );

                // Measure real container bounds without consuming pointer events.
                let bounds_probe = canvas(
                    move |bounds, _, _| {
                        bounds_map.borrow_mut().insert(split_id, bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full();

                container
                    .child(bounds_probe)
                    .child(first_wrap)
                    .child(divider)
                    .child(second_wrap)
                    .into_any_element()
            }
        }
    }
}

impl Render for PilotShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_hidden = self.config.show_hidden;
        for pane in self.panes.values_mut() {
            if let Some(tab) = pane.active_mut() {
                tab.ensure_loaded(show_hidden);
            }
        }
        if self.dragging_tab.is_some() && !cx.has_active_drag() {
            self.dragging_tab = None;
            self.hovered_dock = None;
            self.hovered_pane_for_dock = None;
            self.dock_anim.close();
        }
        if self.video_hover.is_some() && !window.is_window_hovered() {
            self.stop_all_video_hover();
        }
        self.tick_animations(window, cx);

        let surface = self.scheme.surface;
        let on_surface = self.scheme.on_surface;
        let font_px = self.config.font_size;
        let win_p = self.window_enter_anim.value().clamp(0.0, 1.0);

        let mut root = div()
            .id("pilot-root")
            .key_context(SHELL_CONTEXT)
            .track_focus(&self.focus_handle)
            .font_family("Roboto")
            .size_full()
            .relative()
            .top(px(12.0 * (1.0 - win_p)))
            .flex()
            .flex_col()
            .bg(surface)
            .text_color(on_surface)
            .text_size(px(font_px))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.dismiss_popups_and_blur(window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                let left_held = ev.pressed_button == Some(MouseButton::Left);
                if !left_held && cx.has_active_drag() && !cx.has_global::<DraggingFilesOutside>() {
                    cx.stop_active_drag(window);
                    if cx.has_global::<PendingFileDragOut>() {
                        cx.remove_global::<PendingFileDragOut>();
                    }
                    if this.dragging_tab.is_some() {
                        this.dragging_tab = None;
                        this.hovered_dock = None;
                        this.hovered_pane_for_dock = None;
                        this.dock_anim.close();
                    }
                    cx.notify();
                }
                if this.marquee.is_some() {
                    if left_held {
                        this.update_marquee(ev.position, cx);
                    } else {
                        this.finish_marquee(cx);
                    }
                } else if let Some(drag) = this.divider_drag {
                    if !left_held {
                        this.divider_drag = None;
                        this.save_workspace_state();
                        cx.notify();
                        return;
                    }
                    this.split_ratio_anims.remove(&drag.split_id);
                    let pos = if drag.axis == SplitAxis::Horizontal {
                        f32::from(ev.position.x)
                    } else {
                        f32::from(ev.position.y)
                    };
                    let delta = (pos - drag.start_mouse_px) / drag.total_px.max(1.0);
                    let next_ratio = (drag.start_ratio + delta).clamp(0.15, 0.85);
                    if this.layout.set_ratio(drag.split_id, next_ratio) {
                        cx.notify();
                    }
                } else if let Some(cr) = this.col_resize
                    && let Some(pane) = this.panes.get_mut(&cr.pane_id)
                {
                    if !left_held {
                        this.col_resize = None;
                        cx.notify();
                        return;
                    }
                    let delta = (f32::from(ev.position.x) - cr.start_x) / cr.scale.max(0.15);
                    let min_w = 64.0_f32;
                    match cr.kind {
                        ColKind::Type => {
                            pane.col_type_w = (cr.start_right_w - delta).clamp(min_w, 360.0);
                        }
                        ColKind::Modified => {
                            let sum = cr.start_left_w + cr.start_right_w;
                            let left = (cr.start_left_w + delta).clamp(min_w, (sum - min_w).max(min_w));
                            pane.col_type_w = left;
                            pane.col_mod_w = (sum - left).max(min_w);
                        }
                        ColKind::Created => {
                            let sum = cr.start_left_w + cr.start_right_w;
                            let left = (cr.start_left_w + delta).clamp(min_w, (sum - min_w).max(min_w));
                            pane.col_mod_w = left;
                            pane.col_created_w = (sum - left).max(min_w);
                        }
                        ColKind::Size => {
                            let sum = cr.start_left_w + cr.start_right_w;
                            let left = (cr.start_left_w + delta).clamp(min_w, (sum - min_w).max(min_w));
                            pane.col_created_w = left;
                            pane.col_size_w = (sum - left).max(min_w);
                        }
                    }
                    cx.notify();
                } else if let Some(hv) = &this.video_hover {
                    let still_inside = this
                        .panes
                        .get(&hv.pane_id)
                        .and_then(|p| p.active())
                        .and_then(|t| t.item_bounds.borrow().get(&hv.item_idx).map(|(_, b)| *b))
                        .is_some_and(|b| b.contains(&ev.position));
                    if !still_inside {
                        this.stop_all_video_hover();
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.finish_marquee(cx);
                    if this.divider_drag.is_some() {
                        this.divider_drag = None;
                        this.save_workspace_state();
                    }
                    this.col_resize = None;
                }),
            )
            .on_action(cx.listener(|this, _: &NewTab, _, cx| {
                let loc = this
                    .panes
                    .get(&this.active_pane)
                    .and_then(|p| p.active())
                    .map_or(TabLocation::ThisPc, |t| t.location.clone());
                this.open_in_new_tab(this.active_pane, loc, cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if let Some(idx) = this.panes.get(&this.active_pane).map(|p| p.active_tab) {
                    this.close_tab_at(this.active_pane, idx, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DuplicateTab, _, cx| {
                let loc = this
                    .panes
                    .get(&this.active_pane)
                    .and_then(|p| p.active())
                    .map_or(TabLocation::ThisPc, |t| t.location.clone());
                this.open_in_new_tab(this.active_pane, loc, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| {
                if let Some(pane) = this.panes.get_mut(&this.active_pane)
                    && !pane.tabs.is_empty()
                {
                    pane.active_tab = (pane.active_tab + 1) % pane.tabs.len();
                    if let Some(tab) = pane.active_mut() {
                        tab.ensure_loaded(this.config.show_hidden);
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &PrevTab, _, cx| {
                if let Some(pane) = this.panes.get_mut(&this.active_pane)
                    && !pane.tabs.is_empty()
                {
                    pane.active_tab = (pane.active_tab + pane.tabs.len() - 1) % pane.tabs.len();
                    if let Some(tab) = pane.active_mut() {
                        tab.ensure_loaded(this.config.show_hidden);
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &NavBack, _, cx| {
                let target = this
                    .panes
                    .get(&this.active_pane)
                    .and_then(|p| p.active())
                    .and_then(|t| t.history.back_target().cloned())
                    .map(|l| TabLocation::from_core(&l));
                if let Some(loc) = target {
                    this.navigate_pane(this.active_pane, loc, NavKind::Back, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NavForward, _, cx| {
                let target = this
                    .panes
                    .get(&this.active_pane)
                    .and_then(|p| p.active())
                    .and_then(|t| t.history.forward_target().cloned())
                    .map(|l| TabLocation::from_core(&l));
                if let Some(loc) = target {
                    this.navigate_pane(this.active_pane, loc, NavKind::Forward, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NavUp, _, cx| {
                let parent = this
                    .panes
                    .get(&this.active_pane)
                    .and_then(|p| p.active())
                    .and_then(|t| match &t.location {
                        TabLocation::ThisPc => None,
                        TabLocation::Trash => Some(TabLocation::ThisPc),
                        TabLocation::Folder(p) => {
                            Some(p.parent().map_or(TabLocation::ThisPc, |par| {
                                TabLocation::Folder(par.to_path_buf())
                            }))
                        }
                    });
                if let Some(loc) = parent {
                    this.navigate_pane(this.active_pane, loc, NavKind::New, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                let loc = this
                    .panes
                    .get(&this.active_pane)
                    .and_then(|p| p.active())
                    .map(|t| t.location.clone());
                if let Some(loc) = loc {
                    this.navigate_pane(this.active_pane, loc, NavKind::Refresh, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                if let Some(pane) = this.panes.get(&this.active_pane) {
                    let fh = pane.filter_input.read(cx).focus_handle(cx);
                    fh.focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusPathBar, window, cx| {
                if let Some(pane) = this.panes.get_mut(&this.active_pane) {
                    let path_str = match pane.active().map(|t| &t.location) {
                        Some(TabLocation::Folder(p)) => p.to_string_lossy().into_owned(),
                        Some(TabLocation::Trash) => "trash:/".to_owned(),
                        _ => String::new(),
                    };
                    pane.editing_path = true;
                    let ent = pane.path_input.clone();
                    ent.update(cx, |ti, cx| {
                        ti.set_text(path_str, cx);
                        ti.select_all_text(cx);
                    });
                    let fh = ent.read(cx).focus_handle(cx);
                    fh.focus(window, cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| {
                this.split_pane(this.active_pane, SplitAxis::Horizontal, cx);
            }))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| {
                this.split_pane(this.active_pane, SplitAxis::Vertical, cx);
            }))
            .on_action(cx.listener(|this, _: &ClosePane, _, cx| {
                this.close_pane_group(this.active_pane, cx);
            }))
            .on_action(cx.listener(|this, _: &NextPane, _, cx| {
                let leaves = this.layout.leaves();
                if let Some(pos) = leaves.iter().position(|&id| id == this.active_pane) {
                    this.active_pane = leaves[(pos + 1) % leaves.len()];
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ViewDetails, _, cx| {
                this.set_view_mode(this.active_pane, ViewMode::Details, cx);
            }))
            .on_action(cx.listener(|this, _: &ViewList, _, cx| {
                this.set_view_mode(this.active_pane, ViewMode::List, cx);
            }))
            .on_action(cx.listener(|this, _: &ViewTree, _, cx| {
                this.set_view_mode(this.active_pane, ViewMode::Tree, cx);
            }))
            .on_action(cx.listener(|this, _: &ViewMediumIcons, _, cx| {
                this.set_view_mode(this.active_pane, ViewMode::MediumIcons, cx);
            }))
            .on_action(cx.listener(|this, _: &ViewLargeIcons, _, cx| {
                this.set_view_mode(this.active_pane, ViewMode::LargeIcons, cx);
            }))
            .on_action(cx.listener(|this, _: &ViewExtraLargeIcons, _, cx| {
                this.set_view_mode(this.active_pane, ViewMode::ExtraLargeIcons, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.config.sidebar_open = !this.config.sidebar_open;
                if this.config.sidebar_open {
                    this.sidebar_anim.open();
                } else {
                    this.sidebar_anim.close();
                }
                this.config.save();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| {
                this.toggle_hidden_files(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleThemeMode, _, cx| {
                this.config.dark_mode = !this.config.dark_mode;
                this.refresh_theme(cx);
                this.config.save();
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                this.open_settings_modal(SettingsTab::General, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenShortcuts, window, cx| {
                this.open_settings_modal(SettingsTab::Shortcuts, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenColorCustomizer, window, cx| {
                this.open_settings_modal(SettingsTab::Colors, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.select_all_in_pane(this.active_pane, cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteSelected, _, cx| {
                this.delete_selected_in_pane(this.active_pane, false, cx);
            }))
            .on_action(cx.listener(|this, _: &PermanentDelete, _, cx| {
                this.delete_selected_in_pane(this.active_pane, true, cx);
            }))
            .on_action(cx.listener(|this, _: &RenameSelected, window, cx| {
                this.start_rename(this.active_pane, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopySelected, _, cx| {
                this.copy_or_cut_selected(this.active_pane, false, cx);
            }))
            .on_action(cx.listener(|this, _: &CutSelected, _, cx| {
                this.copy_or_cut_selected(this.active_pane, true, cx);
            }))
            .on_action(cx.listener(|this, _: &PasteFiles, _, cx| {
                this.paste_into_pane(this.active_pane, cx);
            }))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| {
                this.create_folder_in_pane(this.active_pane, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                this.undo_last_action(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenProperties, _, cx| {
                if let Some(first) = this.selected_paths_for_pane(this.active_pane).into_iter().next() {
                    this.open_properties_for_path(first, cx);
                } else if let Some(TabLocation::Folder(dir)) = this
                    .panes
                    .get(&this.active_pane)
                    .and_then(|p| p.active())
                    .map(|t| t.location.clone())
                {
                    this.open_properties_for_path(dir, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyFullPath, _, cx| {
                this.copy_full_path_in_pane(this.active_pane, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorUp, _, cx| {
                this.move_cursor(-1, false, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorDown, _, cx| {
                this.move_cursor(1, false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| {
                this.move_cursor(-1, true, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| {
                this.move_cursor(1, true, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorHome, _, cx| {
                this.jump_cursor(false, false, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorEnd, _, cx| {
                this.jump_cursor(true, false, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectHome, _, cx| {
                this.jump_cursor(false, true, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectEnd, _, cx| {
                this.jump_cursor(true, true, cx);
            }))
            .on_action(cx.listener(|this, _: &TreeExpandOrOpen, _, cx| {
                this.handle_tree_key(true, cx);
            }))
            .on_action(cx.listener(|this, _: &TreeCollapseOrParent, _, cx| {
                this.handle_tree_key(false, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, _, cx| {
                this.open_cursor_item(cx);
            }))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                if this.recording_cmd.is_some() {
                    this.recording_cmd = None;
                } else if this.renaming.is_some() {
                    this.cancel_rename(cx);
                    this.focus_handle.focus(window, cx);
                    return;
                } else if this.default_app_modal.is_some() && this.default_app_anim.is_open() {
                    this.close_default_app_modal(window, cx);
                    return;
                } else if this.properties_modal.is_some() && this.properties_anim.is_open() {
                    this.close_properties_modal(window, cx);
                    return;
                } else if this.overlay != OverlayState::None {
                    this.close_settings_modal(window, cx);
                    return;
                } else if this.context_menu.is_some()
                    || this.path_popup.is_some()
                    || this.workspace_menu_anim.is_open()
                {
                    this.dismiss_popups_and_blur(window, cx);
                    return;
                } else if this.picker.is_some() {
                    this.cancel_picker(cx);
                    return;
                } else {
                    this.dismiss_popups_and_blur(window, cx);
                    return;
                }
                cx.notify();
            }));

        let layout_el = self.render_layout(&self.layout, cx);
        self.drain_thumb_queue(cx);

        root = root
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .when(self.sidebar_anim.is_visible(), |d| {
                        d.child(self.render_sidebar(cx))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .bg(self.scheme.surface_container_lowest)
                            .child(layout_el)
                            .when(self.dragging_tab.is_some() && self.dock_anim.is_visible(), |d| {
                                d.child(self.render_global_dock_wings(cx))
                            }),
                    ),
            )
            .when(self.picker.is_some(), |d| {
                d.child(self.render_picker_footer(cx))
            });

        if let Some(tip) = &self.hover_tip
            && self.config.show_tooltips
        {
            root = root.child(self.render_hover_tip(tip, window));
        }

        if let Some(hv) = &self.video_hover
            && hv.floating
            && let Some(card) = self.render_video_hover_card(hv, window)
        {
            root = root.child(card);
        }

        if self.path_popup.is_some() && self.path_popup_anim.is_visible() {
            root = root.child(self.render_path_popup(window, cx));
        }

        if self.workspace_menu_anim.is_visible() {
            root = root.child(self.render_workspace_menu(window, cx));
        }

        if let Some(m) = &self.marquee {
            let weak_up = cx.entity().downgrade();
            root = root.child(
                canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        let weak_up = weak_up.clone();
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                            if phase == gpui::DispatchPhase::Capture
                                && ev.button == MouseButton::Left
                            {
                                let _ = weak_up.update(cx, |shell, cx| {
                                    shell.finish_marquee(cx);
                                });
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            );
            let x0 = f32::from(m.start.x);
            let y0 = f32::from(m.start.y);
            let x1 = f32::from(m.current.x);
            let y1 = f32::from(m.current.y);
            let w = (x1 - x0).abs();
            let h = (y1 - y0).abs();
            if w > 3.0 || h > 3.0 {
                root = root.child(
                    div()
                        .absolute()
                        .left(px(x0.min(x1)))
                        .top(px(y0.min(y1)))
                        .w(px(w.max(1.0)))
                        .h(px(h.max(1.0)))
                        .rounded(r(4.0, self.config.round_corners))
                        .bg(crate::theme::with_alpha(self.scheme.primary, 0.16))
                        .border_1()
                        .border_color(self.scheme.primary),
                );
            }
        }

        if let Some(menu) = &self.context_menu
            && self.context_menu_anim.is_visible()
        {
            root = root.child(self.render_context_menu(menu, window, cx));
        }

        if let OverlayState::Settings(tab) = self.overlay
            && self.settings_anim.is_visible()
        {
            root = root.child(self.render_settings_modal(tab, window, cx));
        }

        if let Some(pm) = &self.properties_modal
            && self.properties_anim.is_visible()
        {
            root = root.child(self.render_properties_modal(pm, window, cx));
        }

        if let Some(dam) = &self.default_app_modal
            && self.default_app_anim.is_visible()
        {
            root = root.child(self.render_default_app_modal(dam, window, cx));
        }

        if let Some((msg, expires)) = &self.op_toast {
            if Instant::now() < *expires {
                root = root.child(
                    div()
                        .absolute()
                        .bottom(px(46.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(14.0))
                                .py(px(8.0))
                                .rounded(r(12.0, self.config.round_corners))
                                .bg(self.scheme.error_container)
                                .border_1()
                                .border_color(self.scheme.error)
                                .text_size(px(12.5))
                                .text_color(self.scheme.on_error_container)
                                .child(msg.clone()),
                        ),
                );
            }
        }

        root.children(self.render_file_drag_out_watch(cx))
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn hand_file_drag_to_os(
    shell_weak: gpui::WeakEntity<PilotShell>,
    window: &mut Window,
    cx: &mut App,
    after_lost_press: bool,
) {
    if !cx.has_global::<PendingFileDragOut>() {
        return;
    }
    let pending = cx.remove_global::<PendingFileDragOut>();
    cx.set_global(DraggingFilesOutside);
    window.refresh();
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let res = sys::drag_files_out(&pending.paths, after_lost_press);
        if let Err(err) = &res {
            log::warn!("drag_files_out failed: {err}");
        }
        let _ = cx.update_window(handle, |_, window, cx| {
            if cx.has_global::<DraggingFilesOutside>() {
                cx.remove_global::<DraggingFilesOutside>();
            }
            cx.stop_active_drag(window);
            window.refresh();
            let _ = shell_weak.update(cx, |shell, cx| {
                let refresh_targets: Vec<(PaneId, TabLocation)> = shell
                    .panes
                    .iter()
                    .filter_map(|(&pid, p)| {
                        p.active().and_then(|t| match &t.location {
                            TabLocation::Folder(_) | TabLocation::Trash => {
                                Some((pid, t.location.clone()))
                            }
                            TabLocation::ThisPc => None,
                        })
                    })
                    .collect();
                for (pid, loc) in refresh_targets {
                    shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                }
            });
        });
    })
    .detach();
}

impl PilotShell {
    fn render_file_drag_out_watch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        #[cfg(not(windows))]
        {
            let _ = cx;
            None
        }
        #[cfg(windows)]
        {
            if !cx.has_active_drag() {
                if cx.has_global::<PendingFileDragOut>() {
                    cx.remove_global::<PendingFileDragOut>();
                }
                if cx.has_global::<DraggingFilesOutside>() {
                    cx.remove_global::<DraggingFilesOutside>();
                }
                return None;
            }
            if !cx.has_global::<PendingFileDragOut>() {
                return None;
            }
            let weak_move = cx.entity().downgrade();
            let weak_up = cx.entity().downgrade();
            Some(
                gpui::canvas(
                    |_, _, _| (),
                    move |_, (), window, _| {
                        let weak_move = weak_move.clone();
                        let weak_up = weak_up.clone();
                        window.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, window, cx| {
                            if phase != gpui::DispatchPhase::Bubble
                                || e.pressed_button != Some(MouseButton::Left)
                            {
                                return;
                            }
                            let size = window.viewport_size();
                            let inside = e.position.x >= px(0.0)
                                && e.position.y >= px(0.0)
                                && e.position.x < size.width
                                && e.position.y < size.height;
                            if !inside {
                                hand_file_drag_to_os(weak_move.clone(), window, cx, false);
                            }
                        });
                        window.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, window, cx| {
                            let lost = e.click_count == 0 && e.position.x < px(-50_000.0);
                            if phase == gpui::DispatchPhase::Capture
                                && lost
                                && e.button == MouseButton::Left
                                && cx.has_global::<PendingFileDragOut>()
                            {
                                hand_file_drag_to_os(weak_up.clone(), window, cx, true);
                            }
                        });
                    },
                )
                .absolute()
                .size_0()
                .into_any_element(),
            )
        }
    }

    /// Copies or moves `sources` into `dest_dir` from an internal or external drag-and-drop.
    pub fn drop_files_into_dir(
        &mut self,
        sources: Vec<PathBuf>,
        dest_dir: PathBuf,
        is_move: bool,
        cx: &mut Context<Self>,
    ) {
        let valid: Vec<PathBuf> = sources
            .into_iter()
            .filter(|src| {
                *src != dest_dir
                    && src.parent() != Some(dest_dir.as_path())
                    && !dest_dir.starts_with(src)
            })
            .collect();
        if valid.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let src_bg = valid.clone();
            let dst_bg = dest_dir.clone();
            let res = cx
                .background_executor()
                .spawn(async move { sys::copy_or_move_paths(&src_bg, &dst_bg, is_move) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(pairs) => {
                        if !pairs.is_empty() {
                            if is_move {
                                shell.push_undo(UndoAction::Move { pairs });
                            } else {
                                let created = pairs.into_iter().map(|(_, dst)| dst).collect();
                                shell.push_undo(UndoAction::Copy { created });
                            }
                        }
                    }
                    Err(err) => {
                        log::warn!("drop_files_into_dir failed: {err}");
                        shell.show_op_toast(format!("拖放失败：{err}"), cx);
                    }
                }
                let refresh_targets: Vec<(PaneId, TabLocation)> = shell
                    .panes
                    .iter()
                    .filter_map(|(&pid, p)| {
                        p.active().and_then(|t| match &t.location {
                            TabLocation::Folder(_) | TabLocation::Trash => {
                                Some((pid, t.location.clone()))
                            }
                            TabLocation::ThisPc => None,
                        })
                    })
                    .collect();
                for (pid, loc) in refresh_targets {
                    shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                }
            });
        })
        .detach();
    }

    /// Moves `paths` to the system Trash / Recycle Bin and refreshes active panes.
    pub fn trash_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let paths_bg = paths.clone();
            let res = cx
                .background_executor()
                .spawn(async move { sys::delete_paths(&paths_bg, false) })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(()) => {
                        shell.push_undo(UndoAction::DeleteToRecycleBin { paths });
                    }
                    Err(err) => {
                        log::warn!("trash_paths failed: {err}");
                        shell.show_op_toast(format!("移至回收站失败：{err}"), cx);
                    }
                }
                let refresh_targets: Vec<(PaneId, TabLocation)> = shell
                    .panes
                    .iter()
                    .filter_map(|(&pid, p)| {
                        p.active().and_then(|t| match &t.location {
                            TabLocation::Folder(_) | TabLocation::Trash => {
                                Some((pid, t.location.clone()))
                            }
                            TabLocation::ThisPc => None,
                        })
                    })
                    .collect();
                for (pid, loc) in refresh_targets {
                    shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                }
            });
        })
        .detach();
    }

    fn tab_visible_names(tab: &TabState) -> Vec<Arc<str>> {
        if tab.view_mode == ViewMode::Tree {
            tab.tree
                .flat_cached(tab.base_entries())
                .entries
                .iter()
                .map(|e| Arc::clone(&e.name))
                .collect()
        } else {
            tab.base_entries()
                .iter()
                .map(|e| Arc::clone(&e.name))
                .collect()
        }
    }

    /// Selects an entry at `idx` in `pane_id`, supporting Shift range and Ctrl toggle.
    pub fn select_entry_at(
        &mut self,
        pane_id: PaneId,
        idx: usize,
        shift: bool,
        ctrl: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.panes.get_mut(&pane_id) else {
            return;
        };
        let Some(tab) = pane.active_mut() else {
            return;
        };
        let names = Self::tab_visible_names(tab);
        let Some(target) = names.get(idx).cloned() else {
            return;
        };
        if shift {
            let anchor = tab
                .selection_anchor
                .or(tab.cursor)
                .unwrap_or(idx)
                .min(names.len().saturating_sub(1));
            if !ctrl {
                tab.selected.clear();
            }
            let (lo, hi) = if anchor <= idx {
                (anchor, idx)
            } else {
                (idx, anchor)
            };
            for name in &names[lo..=hi] {
                tab.selected.insert(Arc::clone(name));
            }
            tab.selection_anchor = Some(anchor);
            tab.cursor = Some(idx);
        } else if ctrl {
            if tab.selected.contains(&target) {
                tab.selected.remove(&target);
            } else {
                tab.selected.insert(target);
            }
            tab.selection_anchor = Some(idx);
            tab.cursor = Some(idx);
        } else {
            tab.selected.clear();
            tab.selected.insert(target.clone());
            tab.selection_anchor = Some(idx);
            tab.cursor = Some(idx);
            if let Some(picker) = &self.picker
                && picker.mode == PickerMode::SaveFile
                && let TabLocation::Folder(root) = &tab.location
            {
                let path = root.join(target.as_ref());
                if !path.is_dir() {
                    let name = arke_core::tree::leaf(target.as_ref()).to_owned();
                    self.picker_name_input.update(cx, |ti, cx| {
                        ti.set_text(name, cx);
                    });
                }
            }
        }
        cx.notify();
    }

    /// Starts rubber-band (marquee) box selection in `pane_id`.
    pub fn start_marquee(
        &mut self,
        pane_id: PaneId,
        pos: Point<Pixels>,
        additive: bool,
        cx: &mut Context<Self>,
    ) {
        let base_selected = if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            if !additive {
                tab.selected.clear();
                tab.cursor = None;
                tab.selection_anchor = None;
                HashSet::new()
            } else {
                tab.selected.clone()
            }
        } else {
            HashSet::new()
        };
        self.marquee = Some(MarqueeState {
            pane_id,
            start: pos,
            current: pos,
            additive,
            base_selected,
        });
        cx.notify();
    }

    fn update_marquee(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(m) = &mut self.marquee else {
            return;
        };
        m.current = pos;
        let x0 = f32::from(m.start.x);
        let y0 = f32::from(m.start.y);
        let x1 = f32::from(m.current.x);
        let y1 = f32::from(m.current.y);
        if (x1 - x0).abs() <= 3.0 && (y1 - y0).abs() <= 3.0 {
            return;
        }
        let rect = Bounds::from_corners(
            point(px(x0.min(x1)), px(y0.min(y1))),
            point(px(x0.max(x1)), px(y0.max(y1))),
        );
        let pane_id = m.pane_id;
        let additive = m.additive;
        let base_selected = m.base_selected.clone();

        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            let mut next_sel = if additive {
                base_selected
            } else {
                HashSet::new()
            };
            let mut first_idx: Option<usize> = None;
            let mut last_idx: Option<usize> = None;
            for (&idx, (name, bounds)) in tab.item_bounds.borrow().iter() {
                if rect.intersects(bounds) {
                    next_sel.insert(Arc::clone(name));
                    first_idx = Some(first_idx.map_or(idx, |cur| cur.min(idx)));
                    last_idx = Some(last_idx.map_or(idx, |cur| cur.max(idx)));
                }
            }
            tab.selected = next_sel;
            if let Some(last) = last_idx {
                tab.cursor = Some(last);
                if tab.selection_anchor.is_none() {
                    tab.selection_anchor = first_idx;
                }
            }
        }
        cx.notify();
    }

    fn finish_marquee(&mut self, cx: &mut Context<Self>) {
        if self.marquee.take().is_some() {
            cx.notify();
        }
    }

    /// Selects all visible items in `pane_id`.
    pub fn select_all_in_pane(&mut self, pane_id: PaneId, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get_mut(&pane_id)
            && let Some(tab) = pane.active_mut()
        {
            let names = Self::tab_visible_names(tab);
            if !names.is_empty() {
                tab.selection_anchor = Some(0);
            }
            tab.selected = names.into_iter().collect();
            cx.notify();
        }
    }

    /// Toggles hidden files visibility across all panes and refreshes.
    pub fn toggle_hidden_files(&mut self, cx: &mut Context<Self>) {
        self.config.show_hidden = !self.config.show_hidden;
        self.config.save();
        let show_hidden = self.config.show_hidden;
        for pane in self.panes.values_mut() {
            for tab in &mut pane.tabs {
                let loc = tab.location.clone();
                tab.navigate(loc, NavKind::Refresh, show_hidden);
            }
        }
        cx.notify();
    }

    fn set_cursor_index(&mut self, next: usize, extend: bool, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(&self.active_pane) else {
            return;
        };
        let Some(tab) = pane.active_mut() else {
            return;
        };
        if matches!(tab.location, TabLocation::ThisPc | TabLocation::Trash) {
            return;
        }
        let names = Self::tab_visible_names(tab);
        if names.is_empty() {
            return;
        }
        let clamped = next.min(names.len() - 1);
        let prev_cursor = tab.cursor;
        tab.cursor = Some(clamped);
        tab.list_scroll
            .scroll_to_item(clamped, gpui::ScrollStrategy::Nearest);

        if extend {
            let anchor = tab
                .selection_anchor
                .or(prev_cursor)
                .unwrap_or(clamped)
                .min(names.len() - 1);
            tab.selection_anchor = Some(anchor);
            let (lo, hi) = if anchor <= clamped {
                (anchor, clamped)
            } else {
                (clamped, anchor)
            };
            tab.selected.clear();
            for name in &names[lo..=hi] {
                tab.selected.insert(Arc::clone(name));
            }
        } else if let Some(n) = names.get(clamped) {
            tab.selection_anchor = Some(clamped);
            tab.selected.clear();
            tab.selected.insert(Arc::clone(n));
        }
        cx.notify();
    }

    fn move_cursor(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(&self.active_pane) else {
            return;
        };
        let Some(tab) = pane.active() else {
            return;
        };
        if matches!(tab.location, TabLocation::ThisPc | TabLocation::Trash) {
            return;
        }
        let entries_len = Self::tab_visible_names(tab).len();
        if entries_len == 0 {
            return;
        }
        let next = match tab.cursor {
            None => 0,
            Some(cur) => {
                (cur.cast_signed() + delta).clamp(0, entries_len.cast_signed() - 1) as usize
            }
        };
        self.set_cursor_index(next, extend, cx);
    }

    fn jump_cursor(&mut self, to_end: bool, extend: bool, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get(&self.active_pane) else {
            return;
        };
        let Some(tab) = pane.active() else {
            return;
        };
        if matches!(tab.location, TabLocation::ThisPc | TabLocation::Trash) {
            return;
        }
        let entries_len = Self::tab_visible_names(tab).len();
        if entries_len == 0 {
            return;
        }
        let next = if to_end { entries_len - 1 } else { 0 };
        self.set_cursor_index(next, extend, cx);
    }

    fn handle_tree_key(&mut self, expand: bool, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let Some(pane) = self.panes.get_mut(&pane_id) else {
            return;
        };
        let Some(tab) = pane.active_mut() else {
            return;
        };
        if tab.view_mode != ViewMode::Tree {
            return;
        }
        let Some(cursor) = tab.cursor else {
            return;
        };
        let base = tab.filtered_entries.clone();
        let top = base.as_deref().unwrap_or(&tab.model.entries);
        let target = tab.tree.flat(top).entries.get(cursor).cloned();
        let Some(entry) = target else {
            return;
        };
        if !entry.is_dir_like() {
            return;
        }
        if expand {
            if !tab.tree.is_expanded(&entry.name) {
                self.toggle_tree_node(pane_id, entry.name, cx);
            }
        } else if tab.tree.is_expanded(&entry.name) {
            self.toggle_tree_node(pane_id, entry.name, cx);
        }
    }

    fn open_cursor_item(&mut self, cx: &mut Context<Self>) {
        let pane_id = self.active_pane;
        let action = {
            let Some(pane) = self.panes.get_mut(&pane_id) else {
                return;
            };
            let Some(tab) = pane.active_mut() else {
                return;
            };
            let TabLocation::Folder(root) = &tab.location else {
                return;
            };
            let Some(cursor) = tab.cursor else {
                return;
            };
            let entry = if tab.view_mode == ViewMode::Tree {
                let base = tab.filtered_entries.clone();
                let top = base.as_deref().unwrap_or(&tab.model.entries);
                tab.tree.flat(top).entries.get(cursor).cloned()
            } else {
                tab.base_entries().get(cursor).cloned()
            };
            entry.map(|e| (root.join(e.name.as_ref()), e.is_dir_like()))
        };
        if let Some((path, is_dir)) = action {
            if is_dir {
                self.navigate_pane(pane_id, TabLocation::Folder(path), NavKind::New, cx);
            } else {
                self.activate_file_entry(path, cx);
            }
        }
    }

    /// Refreshes the aggregated FreeDesktop Trash item list in the background.
    pub fn refresh_trash(&mut self, cx: &mut Context<Self>) {
        self.trash_loading = true;
        cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move { sys::list_trash_items() })
                .await;
            let _ = this.update(cx, |shell, cx| {
                let valid: HashSet<PathBuf> =
                    items.iter().map(|it| it.trashed_path.clone()).collect();
                shell.trash_selected.retain(|p| valid.contains(p));
                shell.trash_items = items;
                shell.trash_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// Restores the specified items from Trash back to their original paths.
    pub fn restore_trash_items(&mut self, items: Vec<sys::TrashItem>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let total = items.len();
            let res: Result<usize, String> = cx
                .background_executor()
                .spawn(async move {
                    let mut ok_count = 0usize;
                    for item in &items {
                        sys::restore_trash_item(item)?;
                        ok_count += 1;
                    }
                    Ok(ok_count)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(n) => shell.show_op_toast(format!("已还原 {n} 项"), cx),
                    Err(err) => {
                        let _ = total;
                        shell.show_op_toast(format!("还原失败：{err}"), cx);
                    }
                }
                shell.refresh_trash(cx);
            });
        })
        .detach();
    }

    /// Permanently deletes the specified items from Trash.
    pub fn delete_trash_items(&mut self, items: Vec<sys::TrashItem>, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let res: Result<usize, String> = cx
                .background_executor()
                .spawn(async move {
                    let mut ok_count = 0usize;
                    for item in &items {
                        sys::delete_trash_item_permanently(item)?;
                        ok_count += 1;
                    }
                    Ok(ok_count)
                })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(n) => shell.show_op_toast(format!("已永久删除 {n} 项"), cx),
                    Err(err) => shell.show_op_toast(format!("删除失败：{err}"), cx),
                }
                shell.refresh_trash(cx);
            });
        })
        .detach();
    }

    /// Empties all Trash directories on a background thread.
    pub fn empty_trash_all(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { sys::empty_trash() })
                .await;
            let _ = this.update(cx, |shell, cx| {
                match res {
                    Ok(n) => shell.show_op_toast(format!("已清空回收站（共 {n} 项）"), cx),
                    Err(err) => shell.show_op_toast(format!("清空失败：{err}"), cx),
                }
                shell.refresh_trash(cx);
            });
        })
        .detach();
    }

    fn current_pane_dir(&self) -> Option<PathBuf> {
        let pane = self.panes.get(&self.active_pane)?;
        let tab = pane.active()?;
        match &tab.location {
            TabLocation::Folder(dir) => Some(dir.clone()),
            TabLocation::ThisPc | TabLocation::Trash => None,
        }
    }

    fn resolve_picker_selection(&self, cx: &App) -> Vec<PathBuf> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        match picker.mode {
            PickerMode::OpenFolder => {
                let mut dirs: Vec<PathBuf> = self
                    .selected_paths_for_pane(self.active_pane)
                    .into_iter()
                    .filter(|p| p.is_dir())
                    .collect();
                if !picker.multiple && dirs.len() > 1 {
                    dirs.truncate(1);
                }
                if dirs.is_empty() {
                    return self.current_pane_dir().into_iter().collect();
                }
                dirs
            }
            PickerMode::OpenFile => {
                let mut files: Vec<PathBuf> = self
                    .selected_paths_for_pane(self.active_pane)
                    .into_iter()
                    .filter(|p| !p.is_dir())
                    .collect();
                if !picker.multiple && files.len() > 1 {
                    files.truncate(1);
                }
                files
            }
            PickerMode::SaveFile => {
                let raw = self.picker_name_input.read(cx).text().trim().to_owned();
                if raw.is_empty() {
                    return Vec::new();
                }
                let candidate = PathBuf::from(&raw);
                if candidate.is_absolute() {
                    vec![candidate]
                } else {
                    self.current_pane_dir()
                        .map(|dir| dir.join(candidate))
                        .into_iter()
                        .collect()
                }
            }
        }
    }

    /// Confirms the picker dialog with the current selection or save filename.
    pub fn confirm_picker(&mut self, cx: &mut Context<Self>) {
        let paths = self.resolve_picker_selection(cx);
        if paths.is_empty() {
            let msg = match self.picker.as_ref().map(|p| p.mode) {
                Some(PickerMode::OpenFolder) => "请先进入或选择一个文件夹",
                Some(PickerMode::SaveFile) => "请输入要保存的文件名",
                _ => "请先选择文件",
            };
            self.show_op_toast(msg, cx);
            return;
        }
        self.confirm_picker_paths(paths, cx);
    }

    /// Writes `paths` to the picker output and exits the dialog process.
    pub fn confirm_picker_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(picker) = &self.picker
            && let Err(err) = picker.write_result(&paths)
        {
            self.show_op_toast(format!("输出选择结果失败：{err}"), cx);
            return;
        }
        cx.quit();
    }

    /// Cancels the picker dialog and exits without writing any output.
    pub fn cancel_picker(&mut self, cx: &mut Context<Self>) {
        cx.quit();
    }

    /// Handles activating a non-directory entry via double-click or Enter.
    pub fn activate_file_entry(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(mode) = self.picker.as_ref().map(|p| p.mode) else {
            sys::open_file(path);
            return;
        };
        match mode {
            PickerMode::OpenFile => {
                self.confirm_picker_paths(vec![path], cx);
            }
            PickerMode::SaveFile => {
                if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) {
                    self.picker_name_input.update(cx, |ti, cx| {
                        ti.set_text(name, cx);
                    });
                    self.confirm_picker(cx);
                }
            }
            PickerMode::OpenFolder => {}
        }
    }

    fn render_picker_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.picker else {
            return div().into_any_element();
        };
        let scheme = self.scheme;
        let round = self.config.round_corners;
        let selected = self.resolve_picker_selection(cx);

        let left_content: AnyElement = if picker.mode == PickerMode::SaveFile {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(scheme.on_surface_variant)
                        .child("文件名"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(34.0))
                        .px(px(10.0))
                        .rounded(r(10.0, round))
                        .bg(scheme.surface_container_highest)
                        .border_1()
                        .border_color(scheme.outline_variant)
                        .flex()
                        .items_center()
                        .child(self.picker_name_input.clone()),
                )
                .into_any_element()
        } else {
            let summary = if selected.is_empty() {
                self.current_pane_dir().map_or_else(
                    || "未选择项目".to_owned(),
                    |dir| format!("当前位置：{}", dir.to_string_lossy()),
                )
            } else if selected.len() == 1 {
                format!("已选：{}", selected[0].to_string_lossy())
            } else {
                format!("已选 {} 项", selected.len())
            };
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(12.5))
                .text_color(scheme.on_surface_variant)
                .child(summary)
                .into_any_element()
        };

        let cancel_bg = scheme.surface_container_high;
        let cancel_hov = state_hover(cancel_bg, scheme.on_surface);
        let ok_bg = scheme.primary;
        let ok_hov = state_hover(ok_bg, scheme.on_primary);

        div()
            .id("picker-footer")
            .w_full()
            .h(px(56.0))
            .px(px(16.0))
            .bg(scheme.surface_container)
            .border_t_1()
            .border_color(scheme.outline_variant)
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(left_content)
            .child(
                div()
                    .id("picker-cancel")
                    .h(px(34.0))
                    .px(px(16.0))
                    .rounded(r(17.0, round))
                    .bg(cancel_bg)
                    .hover(move |s| s.bg(cancel_hov))
                    .cursor(CursorStyle::PointingHand)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(scheme.on_surface)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel_picker(cx);
                    }))
                    .child("取消"),
            )
            .child(
                div()
                    .id("picker-confirm")
                    .h(px(34.0))
                    .px(px(20.0))
                    .rounded(r(17.0, round))
                    .bg(ok_bg)
                    .hover(move |s| s.bg(ok_hov))
                    .cursor(CursorStyle::PointingHand)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .text_color(scheme.on_primary)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_picker(cx);
                    }))
                    .child(picker.accept_label.clone()),
            )
            .into_any_element()
    }

    fn drain_thumb_queue(&mut self, cx: &mut Context<Self>) {
        let queued: Vec<PathBuf> = self.thumb_queue.borrow_mut().drain(..).collect();
        if queued.is_empty() {
            self.drain_video_thumb_queue(cx);
            return;
        }
        if self.thumb_cache.len() > 512 {
            self.thumb_cache.clear();
        }
        for path in queued {
            if self.thumb_cache.contains_key(&path) {
                continue;
            }
            self.thumb_cache.insert(path.clone(), None);
            if is_video_path(&path) {
                self.video_thumb_queue.push_back(path);
                continue;
            }
            let p_bg = path.clone();
            cx.spawn(async move |this, cx| {
                let decoded = cx
                    .background_executor()
                    .spawn(async move {
                        #[cfg(target_os = "linux")]
                        let decode_path = if p_bg
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
                        {
                            sys::resolve_desktop_icon_path(&p_bg)?
                        } else {
                            p_bg
                        };
                        #[cfg(not(target_os = "linux"))]
                        let decode_path = p_bg;

                        let reader = image::ImageReader::open(&decode_path).ok()?;
                        let dyn_img = reader
                            .with_guessed_format()
                            .ok()
                            .and_then(|r| r.decode().ok())
                            .or_else(|| image::open(&decode_path).ok())?;
                        let thumb = dyn_img.thumbnail(180, 180).to_rgba8();
                        let (w, h) = thumb.dimensions();
                        let mut bgra = thumb.into_raw();
                        for chunk in bgra.chunks_exact_mut(4) {
                            chunk.swap(0, 2);
                        }
                        let buf = image::RgbaImage::from_raw(w, h, bgra)?;
                        Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
                    })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    shell.thumb_cache.insert(path, decoded);
                    cx.notify();
                });
            })
            .detach();
        }
        self.drain_video_thumb_queue(cx);
    }

    fn drain_video_thumb_queue(&mut self, cx: &mut Context<Self>) {
        const MAX_VIDEO_THUMB_JOBS: usize = 2;
        while self.video_thumb_active < MAX_VIDEO_THUMB_JOBS {
            let Some(path) = self.video_thumb_queue.pop_front() else {
                break;
            };
            self.video_thumb_active += 1;
            let p_bg = path.clone();
            cx.spawn(async move |this, cx| {
                let decoded = cx
                    .background_executor()
                    .spawn(async move { decode_video_first_frame(&p_bg) })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    shell.video_thumb_active = shell.video_thumb_active.saturating_sub(1);
                    shell.thumb_cache.insert(path, decoded);
                    shell.drain_video_thumb_queue(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Cancels any active hover video preview immediately and kills its `ffmpeg` process.
    pub fn stop_all_video_hover(&mut self) {
        self.video_hover_gen = self.video_hover_gen.wrapping_add(1);
        if let Some(hv) = self.video_hover.take() {
            hv.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(child) = hv.child.lock().as_mut() {
                let _ = child.kill();
            }
        }
    }

    /// Stops the active hover video preview if it belongs to `path`.
    pub fn stop_video_hover_preview(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        if self
            .video_hover
            .as_ref()
            .is_some_and(|hv| hv.path == path)
        {
            self.stop_all_video_hover();
            cx.notify();
        }
    }

    /// Starts streaming a muted, looping, normal-speed hover preview for `path` via `ffmpeg`.
    pub fn start_video_hover_preview(
        &mut self,
        path: PathBuf,
        floating: bool,
        pane_id: PaneId,
        item_idx: usize,
        cx: &mut Context<Self>,
    ) {
        if self
            .video_hover
            .as_ref()
            .is_some_and(|hv| hv.path == path && hv.floating == floating)
        {
            return;
        }
        self.stop_all_video_hover();
        let gen_id = self.video_hover_gen;
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let child_slot: Arc<parking_lot::Mutex<Option<std::process::Child>>> =
            Arc::new(parking_lot::Mutex::new(None));
        self.video_hover = Some(VideoHoverPreview {
            path: path.clone(),
            gen_id,
            cancel: Arc::clone(&cancel),
            child: Arc::clone(&child_slot),
            frame: None,
            pane_id,
            item_idx,
            floating,
        });
        cx.notify();

        let (tx, rx) = flume::bounded::<Arc<RenderImage>>(2);
        let cancel_bg = Arc::clone(&cancel);
        let child_slot_bg = Arc::clone(&child_slot);
        std::thread::Builder::new()
            .name("video-hover-preview".into())
            .spawn(move || {
                use std::io::Read;
                use std::process::{Command, Stdio};
                use std::sync::atomic::Ordering;
                use std::time::{Duration, Instant};

                const PREVIEW_FPS: u64 = 12;
                let frame_interval = Duration::from_micros(1_000_000 / PREVIEW_FPS);

                // Debounce briefly so sweeping the pointer across items does not spawn ffmpeg.
                for _ in 0..9 {
                    if cancel_bg.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                if cancel_bg.load(Ordering::Relaxed) {
                    return;
                }

                let Ok(mut child) = Command::new("ffmpeg")
                    .args([
                        "-v",
                        "error",
                        "-nostdin",
                        "-threads",
                        "2",
                        "-stream_loop",
                        "-1",
                        "-i",
                    ])
                    .arg(&path)
                    .args([
                        "-an",
                        "-vf",
                        "fps=12,scale=260:260:force_original_aspect_ratio=decrease",
                        "-flush_packets",
                        "1",
                        "-f",
                        "image2pipe",
                        "-vcodec",
                        "mjpeg",
                        "-q:v",
                        "6",
                        "pipe:1",
                    ])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    return;
                };

                let stdout = child.stdout.take();
                {
                    let mut guard = child_slot_bg.lock();
                    *guard = Some(child);
                }
                if cancel_bg.load(Ordering::Relaxed) {
                    if let Some(mut c) = child_slot_bg.lock().take() {
                        let _ = c.kill();
                        let _ = c.wait();
                    }
                    return;
                }

                if let Some(mut stdout) = stdout {
                    let mut read_buf = [0u8; 16 * 1024];
                    let mut frame_buf: Vec<u8> = Vec::with_capacity(64 * 1024);
                    let mut next_frame_at = Instant::now();
                    while !cancel_bg.load(Ordering::Relaxed) {
                        let Ok(n) = stdout.read(&mut read_buf) else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        frame_buf.extend_from_slice(&read_buf[..n]);
                        loop {
                            let Some(soi) = frame_buf.windows(2).position(|w| w == [0xFF, 0xD8])
                            else {
                                frame_buf.clear();
                                break;
                            };
                            if soi > 0 {
                                frame_buf.drain(..soi);
                            }
                            let Some(eoi_rel) = frame_buf[2..]
                                .windows(2)
                                .position(|w| w == [0xFF, 0xD9])
                            else {
                                break;
                            };
                            let end = 2 + eoi_rel + 2;
                            // Pace emission to exact 1.0x real-time speed; OS pipe backpressure throttles ffmpeg.
                            loop {
                                if cancel_bg.load(Ordering::Relaxed) {
                                    break;
                                }
                                let now = Instant::now();
                                if now >= next_frame_at {
                                    break;
                                }
                                std::thread::sleep(
                                    (next_frame_at - now).min(Duration::from_millis(15)),
                                );
                            }
                            if cancel_bg.load(Ordering::Relaxed) {
                                break;
                            }
                            next_frame_at = (next_frame_at + frame_interval).max(Instant::now());
                            if let Some(ri) = decode_image_bytes_to_render_image(&frame_buf[..end])
                            {
                                let _ = tx.try_send(ri);
                            }
                            frame_buf.drain(..end);
                        }
                    }
                }

                if let Some(mut c) = child_slot_bg.lock().take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            })
            .ok();

        cx.spawn(async move |this, cx| {
            while let Ok(frame) = rx.recv_async().await {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let keep_going = this
                    .update(cx, |shell, cx| {
                        let Some(hv) = shell.video_hover.as_mut() else {
                            return false;
                        };
                        if hv.gen_id != gen_id {
                            return false;
                        }
                        hv.frame = Some(frame);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    break;
                }
            }
        })
        .detach();
    }

    fn render_video_hover_card(
        &self,
        hv: &VideoHoverPreview,
        window: &Window,
    ) -> Option<AnyElement> {
        let preview_img = hv
            .frame
            .clone()
            .or_else(|| self.thumb_cache.get(&hv.path).and_then(|v| v.clone()))?;
        let bounds = self
            .panes
            .get(&hv.pane_id)
            .and_then(|p| p.active())
            .and_then(|t| t.item_bounds.borrow().get(&hv.item_idx).map(|(_, b)| *b));

        let vp = window.viewport_size();
        let vw = f32::from(vp.width);
        let vh = f32::from(vp.height);
        let card_w = 248.0_f32;
        let card_h = 188.0_f32;
        let (left, top) = if let Some(b) = bounds {
            let bx = f32::from(b.origin.x);
            let by = f32::from(b.origin.y);
            let bh = f32::from(b.size.height);
            let mut x = bx + 48.0;
            let mut y = by + bh + 6.0;
            if x + card_w + 12.0 > vw {
                x = (vw - card_w - 12.0).max(8.0);
            }
            if y + card_h + 12.0 > vh {
                y = (by - card_h - 6.0).max(8.0);
            }
            (x, y)
        } else {
            let mp = window.mouse_position();
            let mut x = f32::from(mp.x) + 18.0;
            let mut y = f32::from(mp.y) + 18.0;
            if x + card_w + 12.0 > vw {
                x = (vw - card_w - 12.0).max(8.0);
            }
            if y + card_h + 12.0 > vh {
                y = (vh - card_h - 12.0).max(8.0);
            }
            (x, y)
        };

        let round = self.config.round_corners;
        let scheme = self.scheme;
        let name = hv
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(card_w))
                .p(px(6.0))
                .rounded(r(14.0, round))
                .bg(scheme.surface_container_high)
                .border_1()
                .border_color(scheme.outline_variant)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .h(px(148.0))
                        .rounded(r(10.0, round))
                        .overflow_hidden()
                        .bg(scheme.surface_container_lowest)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(preview_img)
                                .size_full()
                                .object_fit(gpui::ObjectFit::Contain),
                        ),
                )
                .child(
                    div()
                        .px(px(4.0))
                        .text_size(px(11.0))
                        .text_color(scheme.on_surface_variant)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(name),
                )
                .into_any_element(),
        )
    }

    /// Opens the M3 Properties modal for `path` and computes recursive directory stats if needed.
    pub fn open_properties_for_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_properties_for_path_from(path, None, cx);
    }

    /// Opens the M3 Properties modal for `path`, optionally morphing from `origin` `(x, y, w, h)`.
    pub fn open_properties_for_path_from(
        &mut self,
        path: PathBuf,
        origin: Option<(f32, f32, f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        self.properties_gen = self.properties_gen.wrapping_add(1);
        let gen_id = self.properties_gen;
        let is_refresh = self.properties_modal.is_some() && self.properties_anim.is_open();
        if !is_refresh {
            self.properties_origin = origin;
        }
        let path_bg = path.clone();
        cx.spawn(async move |this, cx| {
            let props_res = cx
                .background_executor()
                .spawn(async move { sys::query_file_properties(&path_bg) })
                .await;
            let Ok(props) = props_res else {
                return;
            };
            let is_dir = props.is_dir;
            let _ = this.update(cx, |shell, cx| {
                if shell.properties_gen != gen_id {
                    return;
                }
                let opening = shell.properties_modal.is_none() || !shell.properties_anim.is_open();
                shell.properties_modal = Some(PropertiesModalState {
                    props,
                    dir_stats: None,
                    dir_stats_loading: is_dir,
                    mime_type: None,
                    default_app_name: None,
                    extra_sections: Vec::new(),
                    extra_loading: !is_dir,
                    gen_id,
                });
                if opening {
                    shell.properties_scroll.set_offset(point(px(0.0), px(0.0)));
                    shell.properties_anim.open();
                }
                cx.notify();
            });
            if is_dir {
                let stats = cx
                    .background_executor()
                    .spawn(async move { sys::query_dir_stats(&path) })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    if let Some(pm) = &mut shell.properties_modal
                        && pm.gen_id == gen_id
                    {
                        pm.dir_stats = Some(stats);
                        pm.dir_stats_loading = false;
                        cx.notify();
                    }
                });
            } else {
                let extra = cx
                    .background_executor()
                    .spawn(async move {
                        let mime = crate::default_app::query_mime_type(&path);
                        let def_info = crate::default_app::query_default_app_info(&path);
                        let def_name = def_info
                            .current_default_name
                            .or(def_info.current_default_id);
                        let sections = crate::metadata::query_extended_properties(&path);
                        (mime, def_name, sections)
                    })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    if let Some(pm) = &mut shell.properties_modal
                        && pm.gen_id == gen_id
                    {
                        pm.mime_type = Some(extra.0);
                        pm.default_app_name = extra.1;
                        pm.extra_sections = extra.2;
                        pm.extra_loading = false;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Closes the Properties modal smoothly via critically damped Container Transform reversal.
    pub fn close_properties_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.properties_anim.close();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Opens the M3 "默认打开设置" modal for `path` (or the native OS dialog on Windows).
    pub(crate) fn open_default_app_modal(
        &mut self,
        path: PathBuf,
        origin: Option<(f32, f32, f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(windows)]
        {
            let _ = origin;
            if let Err(err) = crate::default_app::open_system_default_app_dialog(&path) {
                self.show_op_toast(err, cx);
            }
            cx.notify();
            return;
        }
        #[cfg(not(windows))]
        {
            self.default_app_gen = self.default_app_gen.wrapping_add(1);
            let gen_id = self.default_app_gen;
            self.default_app_origin = origin;
            self.default_app_search.clear();
            self.default_app_search_input
                .update(cx, |inp, cx| inp.set_text("", cx));
            self.default_app_scroll.set_offset(point(px(0.0), px(0.0)));
            self.default_app_modal = Some(DefaultAppModalState {
                query: None,
                path: path.clone(),
                loading: true,
                selected_id: None,
                gen_id,
            });
            self.default_app_anim.open();
            cx.notify();

            cx.spawn(async move |this, cx| {
                let query = cx
                    .background_executor()
                    .spawn(async move { crate::default_app::query_default_app_info(&path) })
                    .await;
                let _ = this.update(cx, |shell, cx| {
                    if let Some(dam) = &mut shell.default_app_modal
                        && dam.gen_id == gen_id
                    {
                        let initial_sel = query
                            .current_default_id
                            .clone()
                            .or_else(|| {
                                query
                                    .apps
                                    .iter()
                                    .find(|a| a.recommended)
                                    .map(|a| a.desktop_id.clone())
                            })
                            .or_else(|| query.apps.first().map(|a| a.desktop_id.clone()));
                        dam.selected_id = initial_sel;
                        dam.query = Some(query);
                        dam.loading = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Closes the "默认打开设置" modal smoothly.
    pub(crate) fn close_default_app_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.default_app_anim.close();
        if self.properties_modal.is_none() || !self.properties_anim.is_open() {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    fn render_default_app_modal(
        &self,
        dam: &DefaultAppModalState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let file_name = dam
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| dam.path.to_string_lossy().into_owned());
        let needle = self.default_app_search.trim().to_ascii_lowercase();

        let (mime_label, current_label, rec_apps, other_apps) = if let Some(q) = &dam.query {
            let cur = q
                .current_default_name
                .as_deref()
                .or(q.current_default_id.as_deref())
                .unwrap_or("未设置")
                .to_owned();
            let mut rec = Vec::new();
            let mut other = Vec::new();
            for app in &q.apps {
                if !needle.is_empty() {
                    let hit = app.name.to_ascii_lowercase().contains(&needle)
                        || app.desktop_id.to_ascii_lowercase().contains(&needle)
                        || app
                            .comment
                            .as_deref()
                            .is_some_and(|c| c.to_ascii_lowercase().contains(&needle));
                    if !hit {
                        continue;
                    }
                }
                if app.recommended {
                    rec.push(app.clone());
                } else {
                    other.push(app.clone());
                }
            }
            (q.mime_type.clone(), cur, rec, other)
        } else {
            ("正在检测…".to_owned(), "—".to_owned(), Vec::new(), Vec::new())
        };

        let current_def_id = dam
            .query
            .as_ref()
            .and_then(|q| q.current_default_id.clone());
        let selected_id = dam.selected_id.clone();

        let make_app_row = |app: crate::default_app::DesktopAppInfo, idx: usize| {
            let is_sel = selected_id.as_deref() == Some(app.desktop_id.as_str());
            let is_cur = current_def_id.as_deref() == Some(app.desktop_id.as_str());
            let app_id = app.desktop_id.clone();
            let bg = if is_sel {
                scheme.primary_container
            } else {
                scheme.surface_container
            };
            let fg = if is_sel {
                scheme.on_primary_container
            } else {
                scheme.on_surface
            };
            let sub_fg = if is_sel {
                crate::theme::with_alpha(scheme.on_primary_container, 0.78)
            } else {
                scheme.on_surface_variant
            };
            let hov_bg = state_hover(bg, fg);
            let sub_line = app
                .comment
                .clone()
                .unwrap_or_else(|| app.desktop_id.clone());

            div()
                .id(("default-app-row", idx))
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(r(10.0, round))
                .bg(bg)
                .hover(move |s| s.bg(hov_bg))
                .cursor(CursorStyle::PointingHand)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(m) = &mut this.default_app_modal {
                        m.selected_id = Some(app_id.clone());
                        cx.notify();
                    }
                }))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            svg()
                                .path(Icon::FtApp.path())
                                .size(px(18.0))
                                .flex_shrink_0()
                                .text_color(if is_sel { scheme.primary } else { sub_fg }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .flex_1()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(fg)
                                        .truncate()
                                        .child(app.name),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(sub_fg)
                                        .truncate()
                                        .child(sub_line),
                                ),
                        ),
                )
                .when(is_cur, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(r(999.0, round))
                            .bg(scheme.primary)
                            .text_size(px(10.5))
                            .text_color(scheme.on_primary)
                            .child("当前默认"),
                    )
                })
                .into_any_element()
        };

        let mut list_items: Vec<AnyElement> = Vec::new();
        let mut row_idx = 0usize;
        if dam.loading {
            list_items.push(
                div()
                    .w_full()
                    .py(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(10.0))
                    .child(crate::widgets::m3_petal_loader(18.0, scheme.primary))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(scheme.on_surface_variant)
                            .child("正在扫描已安装的应用..."),
                    )
                    .into_any_element(),
            );
        } else if rec_apps.is_empty() && other_apps.is_empty() {
            list_items.push(
                div()
                    .w_full()
                    .py(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .text_color(scheme.on_surface_variant)
                    .child("未找到匹配的应用")
                    .into_any_element(),
            );
        } else {
            if !rec_apps.is_empty() {
                list_items.push(
                    div()
                        .px(px(4.0))
                        .pt(px(2.0))
                        .text_size(px(11.5))
                        .text_color(scheme.primary)
                        .child("推荐应用")
                        .into_any_element(),
                );
                for app in rec_apps {
                    list_items.push(make_app_row(app, row_idx));
                    row_idx += 1;
                }
            }
            if !other_apps.is_empty() {
                list_items.push(
                    div()
                        .px(px(4.0))
                        .pt(px(if row_idx > 0 { 8.0 } else { 2.0 }))
                        .text_size(px(11.5))
                        .text_color(scheme.on_surface_variant)
                        .child("其他应用")
                        .into_any_element(),
                );
                for app in other_apps {
                    list_items.push(make_app_row(app, row_idx));
                    row_idx += 1;
                }
            }
        }

        let selected_app = dam.query.as_ref().and_then(|q| {
            let sid = dam.selected_id.as_deref()?;
            q.apps.iter().find(|a| a.desktop_id == sid).cloned()
        });
        let can_act = !dam.loading && selected_app.is_some();

        let sel_for_open = selected_app.clone();
        let path_for_open = dam.path.clone();
        let sel_for_set = selected_app;
        let path_for_set = dam.path.clone();
        let mime_for_set = dam.query.as_ref().map(|q| q.mime_type.clone());
        let gen_id = dam.gen_id;

        let modal = div()
            .id("default-app-modal-card")
            .w_full()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path(Icon::OpenWith.path())
                                    .size(px(18.0))
                                    .text_color(scheme.primary),
                            )
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .text_color(scheme.on_surface)
                                    .child("默认打开设置"),
                            ),
                    )
                    .child(crate::widgets::m3_icon_button(
                        "da-close",
                        Icon::Close,
                        false,
                        false,
                        round,
                        &scheme,
                        cx.listener(|this, _, window, cx| {
                            this.close_default_app_modal(window, cx);
                        }),
                    )),
            )
            .child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(r(12.0, round))
                    .bg(scheme.surface_container)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(scheme.on_surface)
                            .truncate()
                            .child(file_name),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .text_size(px(11.5))
                            .text_color(scheme.on_surface_variant)
                            .child(div().truncate().child(format!("类型：{mime_label}")))
                            .child(div().flex_shrink_0().child(format!("当前默认：{current_label}"))),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(r(16.0, round))
                    .bg(scheme.surface_container_highest)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg()
                            .path(Icon::Search.path())
                            .size(px(15.0))
                            .text_color(scheme.on_surface_variant),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.default_app_search_input.clone()),
                    ),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(300.0))
                    .p(px(6.0))
                    .rounded(r(14.0, round))
                    .bg(scheme.surface_container_low)
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .id("default-app-list-scroll")
                            .track_scroll(&self.default_app_scroll)
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .children(list_items),
                    )
                    .child(crate::widgets::m3_scrollbar(
                        "default-app-sb",
                        self.default_app_scroll.clone(),
                        round,
                        &scheme,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .when(can_act, |d| {
                        let s_open = sel_for_open;
                        let p_open = path_for_open;
                        let s_set = sel_for_set;
                        let p_set = path_for_set;
                        let m_set = mime_for_set;
                        d.child(crate::widgets::m3_pill_button(
                            "da-open-once",
                            "仅本次打开",
                            Some(Icon::Open),
                            false,
                            round,
                            &scheme,
                            cx.listener(move |this, _, window, cx| {
                                if let Some(app) = &s_open {
                                    let res = crate::default_app::open_with_desktop_app(
                                        &p_open,
                                        &app.desktop_id,
                                        &app.exec,
                                    );
                                    if let Err(err) = res {
                                        this.show_op_toast(err, cx);
                                    } else {
                                        this.close_default_app_modal(window, cx);
                                    }
                                }
                            }),
                        ))
                        .child(crate::widgets::m3_pill_button(
                            "da-set-default",
                            "设为默认",
                            Some(Icon::Check),
                            true,
                            round,
                            &scheme,
                            cx.listener(move |_, _, _, cx| {
                                let (Some(app), Some(mime)) = (s_set.clone(), m_set.clone()) else {
                                    return;
                                };
                                let mime_bg = mime.clone();
                                let id_bg = app.desktop_id.clone();
                                let app_name = app.name.clone();
                                let p_match = p_set.clone();
                                cx.spawn(async move |this, cx| {
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move {
                                            crate::default_app::set_default_app(&mime_bg, &id_bg)
                                        })
                                        .await;
                                    let _ = this.update(cx, |shell, cx| match res {
                                        Ok(()) => {
                                            if let Some(dam) = &mut shell.default_app_modal
                                                && dam.gen_id == gen_id
                                                && let Some(q) = &mut dam.query
                                            {
                                                q.current_default_id = Some(app.desktop_id.clone());
                                                q.current_default_name = Some(app_name.clone());
                                                for item in &mut q.apps {
                                                    if item.desktop_id == app.desktop_id {
                                                        item.recommended = true;
                                                    }
                                                }
                                                let def_id = app.desktop_id.clone();
                                                q.apps.sort_by(|a, b| {
                                                    let a_def = a.desktop_id == def_id;
                                                    let b_def = b.desktop_id == def_id;
                                                    b_def
                                                        .cmp(&a_def)
                                                        .then_with(|| b.recommended.cmp(&a.recommended))
                                                        .then_with(|| {
                                                            a.name
                                                                .to_lowercase()
                                                                .cmp(&b.name.to_lowercase())
                                                        })
                                                });
                                            }
                                            if let Some(pm) = &mut shell.properties_modal
                                                && pm.props.path == p_match
                                            {
                                                pm.mime_type = Some(mime.clone());
                                                pm.default_app_name = Some(app_name.clone());
                                            }
                                            shell.show_op_toast(
                                                format!("已将 {app_name} 设为 {mime} 的默认打开方式"),
                                                cx,
                                            );
                                            cx.notify();
                                        }
                                        Err(err) => {
                                            shell.show_op_toast(
                                                format!("设置默认应用失败：{err}"),
                                                cx,
                                            );
                                        }
                                    });
                                })
                                .detach();
                            }),
                        ))
                    })
                    .child(crate::widgets::m3_pill_button(
                        "da-cancel",
                        "关闭",
                        None,
                        false,
                        round,
                        &scheme,
                        cx.listener(|this, _, window, cx| {
                            this.close_default_app_modal(window, cx);
                        }),
                    )),
            );

        let dam_p = self.default_app_anim.value().clamp(0.0, 1.0);
        let vp = window.viewport_size();
        let vw = f32::from(vp.width);
        let vh = f32::from(vp.height);
        let target_w = 480.0_f32.min((vw - 24.0).max(300.0));
        let measured_h = self
            .popover_heights
            .borrow()
            .get("default-app-modal")
            .copied()
            .unwrap_or(520.0);
        let target_x = ((vw - target_w) * 0.5).max(12.0);
        let target_y = ((vh - measured_h) * 0.5).max(12.0);

        div()
            .id("default-app-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.44 * dam_p))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_default_app_modal(window, cx);
                }),
            )
            .child(popover_transform_shell(
                PopoverTransformSpec {
                    measure_key: "default-app-modal".to_owned(),
                    measured_heights: self.popover_heights.clone(),
                    origin: self.default_app_origin,
                    origin_bg: scheme.surface_container_highest,
                    target_x,
                    target_y,
                    target_w,
                    target_h: measured_h,
                    target_bg: scheme.surface_container_high,
                    progress: dam_p,
                    round_corners: round,
                    border_color: Some(crate::theme::with_alpha(scheme.outline_variant, 0.55)),
                    fixed_h: false,
                },
                modal.into_any_element(),
            ))
            .into_any_element()
    }

    fn render_properties_modal(
        &self,
        pm: &PropertiesModalState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let p = &pm.props;
        let size_line = if p.is_dir {
            if let Some((dirs, files, bytes)) = pm.dir_stats {
                format!("{}（{dirs} 个文件夹，{files} 个文件）", format_size(bytes))
            } else if pm.dir_stats_loading {
                "正在统计...".to_owned()
            } else {
                "—".to_owned()
            }
        } else {
            format!("{} ({} 字节)", format_size(p.size_bytes), p.size_bytes)
        };

        let prop_row = |label: String, value: String| {
            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(12.0))
                .text_size(px(12.5))
                .child(
                    div()
                        .w(px(92.0))
                        .flex_shrink_0()
                        .text_color(scheme.on_surface_variant)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(scheme.on_surface)
                        .child(value),
                )
                .into_any_element()
        };

        let mut rows = vec![
            prop_row("名称".to_owned(), p.name.clone()),
            prop_row("类型".to_owned(), p.type_label.clone()),
        ];
        if !p.is_dir
            && let Some(mime) = &pm.mime_type
        {
            rows.push(prop_row("MIME 类型".to_owned(), mime.clone()));
        }
        rows.extend([
            prop_row("位置".to_owned(), p.parent.clone()),
            prop_row("大小".to_owned(), size_line),
        ]);
        if let Some(target) = &p.symlink_target {
            rows.push(prop_row("链接目标".to_owned(), target.clone()));
        }
        rows.extend([
            prop_row("修改时间".to_owned(), p.modified.clone()),
            prop_row("创建时间".to_owned(), p.created.clone()),
            prop_row("访问时间".to_owned(), p.accessed.clone()),
            prop_row("权限".to_owned(), p.permissions_text.clone()),
        ]);

        let default_app_row = if !p.is_dir {
            let cur_name = pm
                .default_app_name
                .clone()
                .unwrap_or_else(|| if pm.extra_loading { "正在查询...".to_owned() } else { "未设置".to_owned() });
            let p_change = p.path.clone();
            Some(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .text_size(px(12.5))
                    .child(
                        div()
                            .w(px(92.0))
                            .flex_shrink_0()
                            .text_color(scheme.on_surface_variant)
                            .child("默认打开方式"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(scheme.on_surface)
                            .truncate()
                            .child(cur_name),
                    )
                    .child(
                        div()
                            .id("prop-change-default-app")
                            .flex_shrink_0()
                            .px(px(10.0))
                            .py(px(3.0))
                            .rounded(r(999.0, round))
                            .bg(scheme.secondary_container)
                            .text_size(px(11.5))
                            .text_color(scheme.on_secondary_container)
                            .cursor(CursorStyle::PointingHand)
                            .hover(move |s| {
                                s.bg(state_hover(
                                    scheme.secondary_container,
                                    scheme.on_secondary_container,
                                ))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_default_app_modal(p_change.clone(), None, cx);
                            }))
                            .child("更改"),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        #[cfg(unix)]
        let exec_row = if !p.is_dir && !p.is_symlink {
            let p_exec = p.path.clone();
            let cur_exec = p.is_executable;
            Some(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(scheme.on_surface)
                            .child("允许作为可执行文件运行 (+x)"),
                    )
                    .child(crate::widgets::m3_switch(
                        "sw-prop-exec",
                        if cur_exec { 1.0 } else { 0.0 },
                        round,
                        &scheme,
                        cx.listener(move |this, _, _, cx| {
                            let next = !cur_exec;
                            if sys::set_executable_bit(&p_exec, next).is_ok() {
                                this.open_properties_for_path(p_exec.clone(), cx);
                            }
                        }),
                    ))
                    .into_any_element(),
            )
        } else {
            None
        };
        #[cfg(not(unix))]
        let exec_row: Option<AnyElement> = None;

        let mut extra_cards: Vec<AnyElement> = Vec::new();
        if !p.is_dir && pm.extra_loading {
            extra_cards.push(
                div()
                    .w_full()
                    .p(px(12.0))
                    .rounded(r(14.0, round))
                    .bg(scheme.surface_container)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(crate::widgets::m3_petal_loader(16.0, scheme.primary))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(scheme.on_surface_variant)
                            .child("正在读取详细元数据..."),
                    )
                    .into_any_element(),
            );
        } else {
            for sec in &pm.extra_sections {
                let sec_rows: Vec<AnyElement> = sec
                    .rows
                    .iter()
                    .map(|(k, v)| prop_row(k.clone(), v.clone()))
                    .collect();
                extra_cards.push(
                    div()
                        .w_full()
                        .p(px(12.0))
                        .rounded(r(14.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(scheme.primary)
                                .child(sec.title.clone()),
                        )
                        .children(sec_rows)
                        .into_any_element(),
                );
            }
        }

        let vp = window.viewport_size();
        let vw = f32::from(vp.width);
        let vh = f32::from(vp.height);
        let body_max_h = (vh - 180.0).clamp(240.0, 560.0);

        let path_copy = p.path.to_string_lossy().into_owned();
        let modal = div()
            .id("properties-modal-card")
            .w_full()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(14.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path(Icon::Info.path())
                                    .size(px(18.0))
                                    .text_color(scheme.primary),
                            )
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .text_color(scheme.on_surface)
                                    .child("属性"),
                            ),
                    )
                    .child(crate::widgets::m3_icon_button(
                        "prop-close",
                        Icon::Close,
                        false,
                        false,
                        round,
                        &scheme,
                        cx.listener(|this, _, window, cx| {
                            this.close_properties_modal(window, cx);
                        }),
                    )),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .id("properties-body-scroll")
                            .track_scroll(&self.properties_scroll)
                            .flex_1()
                            .min_w_0()
                            .max_h(px(body_max_h))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w_full()
                                    .p(px(12.0))
                                    .rounded(r(14.0, round))
                                    .bg(scheme.surface_container)
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .children(rows)
                                    .when_some(default_app_row, |d, r_el| d.child(r_el))
                                    .when_some(exec_row, |d, r_el| d.child(r_el)),
                            )
                            .children(extra_cards),
                    )
                    .child(crate::widgets::m3_scrollbar(
                        "properties-sb",
                        self.properties_scroll.clone(),
                        round,
                        &scheme,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(crate::widgets::m3_pill_button(
                        "prop-copy-path",
                        "复制路径",
                        Some(Icon::Copy),
                        false,
                        round,
                        &scheme,
                        cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(path_copy.clone()));
                        }),
                    ))
                    .child(crate::widgets::m3_pill_button(
                        "prop-ok",
                        "关闭",
                        None,
                        true,
                        round,
                        &scheme,
                        cx.listener(|this, _, window, cx| {
                            this.close_properties_modal(window, cx);
                        }),
                    )),
            );

        let prop_p = self.properties_anim.value().clamp(0.0, 1.0);
        let target_w = 520.0_f32.min((vw - 24.0).max(300.0));
        let measured_h = self
            .popover_heights
            .borrow()
            .get("properties-modal")
            .copied()
            .unwrap_or(420.0);
        let target_x = ((vw - target_w) * 0.5).max(12.0);
        let target_y = ((vh - measured_h) * 0.5).max(12.0);

        div()
            .id("properties-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.42 * prop_p))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_properties_modal(window, cx);
                }),
            )
            .child(popover_transform_shell(
                PopoverTransformSpec {
                    measure_key: "properties-modal".to_owned(),
                    measured_heights: self.popover_heights.clone(),
                    origin: self.properties_origin,
                    origin_bg: scheme.surface_container_highest,
                    target_x,
                    target_y,
                    target_w,
                    target_h: measured_h,
                    target_bg: scheme.surface_container_high,
                    progress: prop_p,
                    round_corners: round,
                    border_color: Some(crate::theme::with_alpha(scheme.outline_variant, 0.55)),
                    fixed_h: false,
                },
                modal.into_any_element(),
            ))
            .into_any_element()
    }

    fn render_global_dock_wings(&self, cx: &mut Context<Self>) -> AnyElement {
        let (show_lr, show_tb) = match &self.layout {
            LayoutNode::Leaf(_) => return div().into_any_element(),
            LayoutNode::Split { axis, .. } => match axis {
                SplitAxis::Horizontal => (false, true),
                SplitAxis::Vertical => (true, false),
            },
        };
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let p = self.dock_anim.value().clamp(0.0, 1.0);
        let active_block = scheme.primary;
        let dim_block = scheme.surface_container_highest;

        let wing = |zone: DockZone| {
            let (w, h, mini) = match zone {
                DockZone::Left => (
                    48.0,
                    92.0,
                    div()
                        .w(px(32.0))
                        .h(px(68.0))
                        .p(px(3.0))
                        .rounded(r(8.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_row()
                        .gap(px(2.0))
                        .child(div().h_full().w(px(10.0)).rounded(r(4.0, round)).bg(active_block))
                        .child(div().h_full().flex_1().rounded(r(4.0, round)).bg(dim_block)),
                ),
                DockZone::Right => (
                    48.0,
                    92.0,
                    div()
                        .w(px(32.0))
                        .h(px(68.0))
                        .p(px(3.0))
                        .rounded(r(8.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_row()
                        .gap(px(2.0))
                        .child(div().h_full().flex_1().rounded(r(4.0, round)).bg(dim_block))
                        .child(div().h_full().w(px(10.0)).rounded(r(4.0, round)).bg(active_block)),
                ),
                DockZone::Top => (
                    92.0,
                    48.0,
                    div()
                        .w(px(68.0))
                        .h(px(32.0))
                        .p(px(3.0))
                        .rounded(r(8.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().w_full().h(px(10.0)).rounded(r(4.0, round)).bg(active_block))
                        .child(div().w_full().flex_1().rounded(r(4.0, round)).bg(dim_block)),
                ),
                DockZone::Bottom => (
                    92.0,
                    48.0,
                    div()
                        .w(px(68.0))
                        .h(px(32.0))
                        .p(px(3.0))
                        .rounded(r(8.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(div().w_full().flex_1().rounded(r(4.0, round)).bg(dim_block))
                        .child(div().w_full().h(px(10.0)).rounded(r(4.0, round)).bg(active_block)),
                ),
                DockZone::Center => unreachable!(),
            };

            div()
                .id(("global-dock-wing", zone as u64))
                .w(px(w))
                .h(px(h))
                .rounded(r(14.0, round))
                .bg(scheme.surface_container_high)
                .border_2()
                .border_color(crate::theme::with_alpha(scheme.outline, 0.35))
                .shadow_lg()
                .flex()
                .items_center()
                .justify_center()
                .child(mini)
                .drag_over::<DragTabPayload>(move |s, _, _, _| {
                    s.bg(scheme.primary_container).border_color(scheme.primary)
                })
                .on_drop(cx.listener(move |this, dragged: &DragTabPayload, window, cx| {
                    let copy = window.modifiers().control;
                    this.dock_tab_global(dragged, zone, copy, cx);
                }))
        };

        div()
            .absolute()
            .inset_0()
            .when(show_lr, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(10.0 - 14.0 * (1.0 - p)))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .child(wing(DockZone::Left)),
                )
                .child(
                    div()
                        .absolute()
                        .right(px(10.0 - 14.0 * (1.0 - p)))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .child(wing(DockZone::Right)),
                )
            })
            .when(show_tb, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(10.0 - 14.0 * (1.0 - p)))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(wing(DockZone::Top)),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(10.0 - 14.0 * (1.0 - p)))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(wing(DockZone::Bottom)),
                )
            })
            .into_any_element()
    }

    fn render_hover_tip(&self, tip: &HoverTip, window: &Window) -> AnyElement {
        let round = self.config.round_corners;
        let scale = self.ui_scale();
        let mut box_el = div()
            .absolute()
            .max_w(px(360.0))
            .p(px(12.0))
            .rounded(r(14.0, round))
            .bg(self.scheme.surface_container_high)
            .border_1()
            .border_color(self.scheme.outline_variant)
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(4.0));
        if let Some(pt) = tip.anchor {
            let max_top = (f32::from(window.viewport_size().height) - 180.0).max(48.0);
            box_el = box_el
                .left(pt.x)
                .top(px(f32::from(pt.y).clamp(48.0, max_top)));
        } else {
            box_el = box_el.bottom(px(38.0)).left(px(276.0 * scale));
        }
        box_el
            .child(
                div()
                    .text_size(px(12.5 * scale))
                    .text_color(self.scheme.on_surface)
                    .child(tip.title.clone()),
            )
            .children(tip.lines.iter().map(|(k, v)| {
                div()
                    .flex()
                    .gap(px(10.0))
                    .text_size(px(11.5 * scale))
                    .child(
                        div()
                            .w(px(96.0))
                            .text_color(self.scheme.on_surface_variant)
                            .child(k.clone()),
                    )
                    .child(div().text_color(self.scheme.on_surface).child(v.clone()))
            }))
            .children(tip.shortcuts.iter().map(|(label, key)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .mt(px(2.0))
                    .text_size(px(11.5 * scale))
                    .child(
                        div()
                            .text_color(self.scheme.on_surface_variant)
                            .child(label.clone()),
                    )
                    .child(m3_keycap(key.clone(), round, &self.scheme))
            }))
            .into_any_element()
    }

    fn render_context_menu(
        &self,
        menu: &ContextMenuState,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let scale = self.ui_scale();
        let font_px = self.config.font_size;
        let row_h = (30.0 * scale).round();
        let progress = self.context_menu_anim.value();
        let vp = window.viewport_size();
        let menu_w = 276.0 * scale;
        let left_px = f32::from(menu.pos.x).min((f32::from(vp.width) - menu_w - 12.0).max(8.0));

        let row_bounds_map = Rc::clone(&menu.submenu_row_bounds);

        let item = |id: &'static str,
                    icon: Icon,
                    label: &'static str,
                    shortcut: Option<&'static str>,
                    on_click: Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>| {
            let hov_bg = state_hover(scheme.surface_container_high, scheme.on_surface);
            let prs_bg = state_pressed(scheme.surface_container_high, scheme.on_surface);
            div()
                .id(id)
                .w_full()
                .h(px(row_h))
                .px(px(10.0 * scale))
                .rounded(r(10.0, round))
                .hover(move |s| s.bg(hov_bg))
                .active(move |s| s.bg(prs_bg))
                .cursor(CursorStyle::PointingHand)
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if *hovered
                        && let Some(m) = &mut this.context_menu
                        && m.open_submenu.is_some()
                        && !m.closing_submenu
                    {
                        m.closing_submenu = true;
                        this.submenu_anim.close();
                        cx.notify();
                    }
                }))
                .on_click(move |ev, window, cx| {
                    on_click(ev, window, cx);
                    cx.stop_propagation();
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg()
                                .path(icon.path())
                                .size(px(15.0 * scale))
                                .text_color(scheme.on_surface_variant),
                        )
                        .child(
                            div()
                                .text_size(px(font_px))
                                .text_color(scheme.on_surface)
                                .child(label),
                        ),
                )
                .when_some(shortcut, |d, sc| d.child(m3_keycap(sc, round, &scheme)))
                .into_any_element()
        };

        let quick_btn = |id: &'static str,
                         icon: Icon,
                         enabled: bool,
                         on_click: Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static>| {
            let hov = state_hover(scheme.surface_container_highest, scheme.on_surface);
            let prs = state_pressed(scheme.surface_container_highest, scheme.on_surface);
            let fg = if enabled {
                scheme.on_surface
            } else {
                crate::theme::with_alpha(scheme.on_surface_variant, 0.35)
            };
            let mut el = div()
                .id(id)
                .flex_1()
                .h(px(36.0 * scale))
                .rounded(r(10.0, round))
                .bg(scheme.surface_container_highest)
                .flex()
                .items_center()
                .justify_center()
                .child(svg().path(icon.path()).size(px(16.0 * scale)).text_color(fg));
            if enabled {
                el = el
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |s| s.bg(hov))
                    .active(move |s| s.bg(prs).rounded(r(7.0, round)))
                    .on_click(move |ev, window, cx| {
                        on_click(ev, window, cx);
                        cx.stop_propagation();
                    });
            }
            el.into_any_element()
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut sep_count: usize = 0;
        let mut quick_bar: Option<AnyElement> = None;

        match &menu.target {
            ContextMenuTarget::Entry { pane_id, path, .. } => {
                let pid = *pane_id;
                let p_rn = path.clone();
                let p_cp = path.clone();
                let p_cut = path.clone();
                let p_del = path.clone();
                let parent_dir = path.parent().map(PathBuf::from);
                let has_clip = self.file_clipboard.is_some();

                quick_bar = Some(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .pb(px(4.0))
                        .child(quick_btn(
                            "qb-rename",
                            Icon::Rename,
                            true,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.close_context_menu();
                                if let Some(rel) = p_rn.file_name().map(|n| n.to_string_lossy().into_owned())
                                    && let Some(p) = this.panes.get_mut(&pid)
                                    && let Some(t) = p.active_mut()
                                {
                                    t.selected.clear();
                                    t.selected.insert(Arc::from(rel));
                                }
                                this.start_rename(pid, window, cx);
                            })),
                        ))
                        .child(quick_btn(
                            "qb-copy",
                            Icon::Copy,
                            true,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.file_clipboard = Some((vec![p_cp.clone()], false));
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    p_cp.to_string_lossy().into_owned(),
                                ));
                                cx.notify();
                            })),
                        ))
                        .child(quick_btn(
                            "qb-cut",
                            Icon::Cut,
                            true,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.file_clipboard = Some((vec![p_cut.clone()], true));
                                cx.notify();
                            })),
                        ))
                        .child(quick_btn(
                            "qb-mkdir",
                            Icon::FolderPlus,
                            parent_dir.is_some(),
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.close_context_menu();
                                this.create_folder_in_pane(pid, window, cx);
                            })),
                        ))
                        .child(quick_btn(
                            "qb-paste",
                            Icon::Paste,
                            has_clip,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.paste_into_pane(pid, cx);
                            })),
                        ))
                        .child(quick_btn(
                            "qb-del",
                            Icon::Trash,
                            true,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                if let Some(p) = this.panes.get_mut(&pid)
                                    && let Some(t) = p.active_mut()
                                {
                                    t.selected.clear();
                                }
                                let del_p = p_del.clone();
                                cx.spawn(async move |this, cx| {
                                    let del_bg = del_p.clone();
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move { sys::delete_paths(&[del_bg], false) })
                                        .await;
                                    let _ = this.update(cx, |shell, cx| {
                                        if res.is_ok() {
                                            shell.push_undo(UndoAction::DeleteToRecycleBin {
                                                paths: vec![del_p],
                                            });
                                        }
                                        if let Some(loc) = shell
                                            .panes
                                            .get(&pid)
                                            .and_then(|p| p.active())
                                            .map(|t| t.location.clone())
                                        {
                                            shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                                        }
                                    });
                                })
                                .detach();
                            })),
                        ))
                        .into_any_element(),
                );
            }
            ContextMenuTarget::EmptyArea { pane_id, .. } => {
                let pid = *pane_id;
                let has_clip = self.file_clipboard.is_some();
                quick_bar = Some(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .pb(px(4.0))
                        .child(quick_btn(
                            "qb-e-mkdir",
                            Icon::FolderPlus,
                            true,
                            Box::new(cx.listener(move |this, _, window, cx| {
                                this.close_context_menu();
                                this.create_folder_in_pane(pid, window, cx);
                            })),
                        ))
                        .child(quick_btn(
                            "qb-e-paste",
                            Icon::Paste,
                            has_clip,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.paste_into_pane(pid, cx);
                            })),
                        ))
                        .child(quick_btn(
                            "qb-e-refresh",
                            Icon::Refresh,
                            true,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                if let Some(loc) = this
                                    .panes
                                    .get(&pid)
                                    .and_then(|p| p.active())
                                    .map(|t| t.location.clone())
                                {
                                    this.navigate_pane(pid, loc, NavKind::Refresh, cx);
                                }
                            })),
                        ))
                        .into_any_element(),
                );
            }
            ContextMenuTarget::Tab { pane_id, tab_index } => {
                let pid = *pane_id;
                let tix = *tab_index;
                rows.push(item(
                    "ctx-tab-dup",
                    Icon::TabNew,
                    "复制标签页",
                    Some("Ctrl+Shift+D"),
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.close_context_menu();
                        let loc = this
                            .panes
                            .get(&pid)
                            .and_then(|p| p.tabs.get(tix))
                            .map_or(TabLocation::ThisPc, |t| t.location.clone());
                        this.open_in_new_tab(pid, loc, cx);
                    })),
                ));
                rows.push(item(
                    "ctx-tab-split-r",
                    Icon::Split,
                    "向右分屏",
                    Some("Ctrl+\\"),
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.close_context_menu();
                        this.split_pane(pid, SplitAxis::Horizontal, cx);
                    })),
                ));
                rows.push(item(
                    "ctx-tab-split-d",
                    Icon::Split,
                    "向下分屏",
                    Some("Ctrl+Shift+\\"),
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.close_context_menu();
                        this.split_pane(pid, SplitAxis::Vertical, cx);
                    })),
                ));
                rows.push(item(
                    "ctx-tab-close",
                    Icon::Close,
                    "关闭标签页",
                    Some("Ctrl+W"),
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.close_context_menu();
                        this.close_tab_at(pid, tix, cx);
                    })),
                ));
            }
        }

        let has_quick_bar = quick_bar.is_some();
        let is_dup_quick = |verb: Option<&str>, label: &str| -> bool {
            if !has_quick_bar {
                return false;
            }
            if let Some(v) = verb
                && matches!(
                    v.to_ascii_lowercase().as_str(),
                    "rename" | "copy" | "cut" | "paste" | "delete"
                )
            {
                return true;
            }
            let clean = label
                .split(['(', '（'])
                .next()
                .unwrap_or(label)
                .trim()
                .to_ascii_lowercase();
            matches!(
                clean.as_str(),
                "重命名" | "复制" | "剪切" | "粘贴" | "删除" | "rename" | "copy" | "cut" | "paste" | "delete"
            )
        };
        let is_blocked_item = |verb: Option<&str>, label: &str| -> bool {
            if let Some(v) = verb
                && v.eq_ignore_ascii_case("format")
            {
                return true;
            }
            let lower = label.to_ascii_lowercase();
            label.contains("格式化") || lower.trim() == "format" || lower.starts_with("format(")
        };
        let clean_action_key = |label: &str| -> String {
            label
                .split(['(', '（'])
                .next()
                .unwrap_or(label)
                .trim()
                .to_owned()
        };

        #[cfg(windows)]
        if let ContextMenuTarget::Entry {
            pane_id,
            path,
            is_dir: false,
            ..
        } = &menu.target
        {
            let pid = *pane_id;
            let sel_paths = {
                let sel = self.selected_paths_for_pane(pid);
                if sel.contains(path) && !sel.is_empty() {
                    sel
                } else {
                    vec![path.clone()]
                }
            };
            let convert_targets = sys::convertible_target_formats(&sel_paths);
            for fmt in convert_targets {
                let srcs = sel_paths.clone();
                let id = match fmt {
                    sys::ImageConvertFormat::Jpg => "ctx-win-convert-jpg",
                    sys::ImageConvertFormat::Png => "ctx-win-convert-png",
                    sys::ImageConvertFormat::Webp => "ctx-win-convert-webp",
                };
                rows.push(item(
                    id,
                    Icon::FtImage,
                    fmt.menu_label(),
                    None,
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.close_context_menu();
                        this.start_image_convert(pid, srcs.clone(), fmt, cx);
                    })),
                ));
            }
            let has_runas = menu.shell_menu.as_ref().is_some_and(|sm| {
                sm.entries.iter().any(|e| match e {
                    ShellMenuEntry::Item { verb, label, .. } => {
                        verb.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("runas"))
                            || label.contains("管理员")
                    }
                    _ => false,
                })
            });
            if !has_runas {
                let p_admin = path.clone();
                rows.push(item(
                    "ctx-run-admin",
                    Icon::UacShieldBlue,
                    "以管理员身份运行",
                    None,
                    Box::new(cx.listener(move |this, _, _, cx| {
                        this.close_context_menu();
                        sys::run_as_admin(p_admin.clone());
                        cx.notify();
                    })),
                ));
            }
            let p_def = path.clone();
            rows.push(item(
                "ctx-win-default-app",
                Icon::OpenWith,
                "默认打开设置",
                None,
                Box::new(cx.listener(move |this, _, _, cx| {
                    this.close_context_menu();
                    if let Err(err) = crate::default_app::open_system_default_app_dialog(&p_def) {
                        this.show_op_toast(err, cx);
                    }
                    cx.notify();
                })),
            ));
        }

        #[cfg(not(windows))]
        {
            let mut sep = || {
                sep_count += 1;
                div()
                    .w_full()
                    .h(px(1.0))
                    .my(px(3.0))
                    .bg(crate::theme::with_alpha(scheme.outline_variant, 0.45))
                    .into_any_element()
            };
            match &menu.target {
                ContextMenuTarget::Entry {
                    pane_id,
                    path,
                    is_dir,
                    ..
                } => {
                    let pid = *pane_id;
                    let is_dir_flag = *is_dir;
                    let p_open = path.clone();
                    rows.push(item(
                        "ctx-linux-open",
                        Icon::Open,
                        "打开",
                        Some("Enter"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            if is_dir_flag {
                                this.navigate_pane(
                                    pid,
                                    TabLocation::Folder(p_open.clone()),
                                    NavKind::New,
                                    cx,
                                );
                            } else {
                                sys::open_file(p_open.clone());
                                cx.notify();
                            }
                        })),
                    ));
                    if !is_dir_flag {
                        let p_def = path.clone();
                        rows.push(item(
                            "ctx-linux-default-app",
                            Icon::OpenWith,
                            "默认打开设置",
                            None,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                let origin = this.context_menu.as_ref().map(|m| {
                                    (
                                        f32::from(m.pos.x) - 12.0,
                                        f32::from(m.pos.y) - 12.0,
                                        24.0,
                                        24.0,
                                    )
                                });
                                this.close_context_menu();
                                this.open_default_app_modal(p_def.clone(), origin, cx);
                            })),
                        ));
                    }
                    if is_dir_flag {
                        let p_tab = path.clone();
                        rows.push(item(
                            "ctx-linux-new-tab",
                            Icon::TabNew,
                            "在新标签页中打开",
                            None,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.open_in_new_tab(pid, TabLocation::Folder(p_tab.clone()), cx);
                            })),
                        ));
                        let p_split = path.clone();
                        rows.push(item(
                            "ctx-linux-split",
                            Icon::Split,
                            "在右侧分屏打开",
                            None,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.split_pane(pid, SplitAxis::Horizontal, cx);
                                let new_pid = this.active_pane;
                                this.navigate_pane(
                                    new_pid,
                                    TabLocation::Folder(p_split.clone()),
                                    NavKind::New,
                                    cx,
                                );
                            })),
                        ));
                    }
                    let term_dir = if is_dir_flag {
                        path.clone()
                    } else {
                        path.parent().map_or_else(|| path.clone(), PathBuf::from)
                    };
                    rows.push(item(
                        "ctx-linux-terminal",
                        Icon::Terminal,
                        "在终端中打开",
                        None,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            sys::open_terminal(term_dir.clone());
                            cx.notify();
                        })),
                    ));
                    let p_reveal = path.clone();
                    rows.push(item(
                        "ctx-linux-reveal",
                        Icon::External,
                        "在系统文件管理器中显示",
                        None,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            sys::open_in_explorer(p_reveal.clone(), true);
                            cx.notify();
                        })),
                    ));
                    let sel_paths = {
                        let sel = self.selected_paths_for_pane(pid);
                        if sel.contains(path) && !sel.is_empty() {
                            sel
                        } else {
                            vec![path.clone()]
                        }
                    };
                    let convert_targets = sys::convertible_target_formats(&sel_paths);
                    if !convert_targets.is_empty() {
                        rows.push(sep());
                        for fmt in convert_targets {
                            let srcs = sel_paths.clone();
                            let id = match fmt {
                                sys::ImageConvertFormat::Jpg => "ctx-linux-convert-jpg",
                                sys::ImageConvertFormat::Png => "ctx-linux-convert-png",
                                sys::ImageConvertFormat::Webp => "ctx-linux-convert-webp",
                            };
                            rows.push(item(
                                id,
                                Icon::FtImage,
                                fmt.menu_label(),
                                None,
                                Box::new(cx.listener(move |this, _, _, cx| {
                                    this.close_context_menu();
                                    this.start_image_convert(pid, srcs.clone(), fmt, cx);
                                })),
                            ));
                        }
                    }
                    if sys::find_7z_bin().is_some() {
                        rows.push(sep());
                        if !is_dir_flag && sys::is_archive_path(path) {
                            let p_ext_here = path.clone();
                            rows.push(item(
                                "ctx-linux-extract-here",
                                Icon::FtArchive,
                                "解压到当前文件夹",
                                None,
                                Box::new(cx.listener(move |this, _, _, cx| {
                                    this.close_context_menu();
                                    let p = p_ext_here.clone();
                                    this.show_op_toast("正在解压…", cx);
                                    cx.spawn(async move |this, cx| {
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move { sys::extract_archive_here(&p) })
                                            .await;
                                        let _ = this.update(cx, |shell, cx| {
                                            match res {
                                                Ok(_) => {
                                                    shell.show_op_toast("解压完成", cx);
                                                    if let Some(loc) = shell
                                                        .panes
                                                        .get(&pid)
                                                        .and_then(|p| p.active())
                                                        .map(|t| t.location.clone())
                                                    {
                                                        shell.navigate_pane(
                                                            pid,
                                                            loc,
                                                            NavKind::Refresh,
                                                            cx,
                                                        );
                                                    }
                                                }
                                                Err(err) => {
                                                    shell.show_op_toast(
                                                        format!("解压失败：{err}"),
                                                        cx,
                                                    );
                                                }
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                            ));
                            let p_ext_dir = path.clone();
                            rows.push(item(
                                "ctx-linux-extract-folder",
                                Icon::FtArchive,
                                "解压到单独文件夹",
                                None,
                                Box::new(cx.listener(move |this, _, _, cx| {
                                    this.close_context_menu();
                                    let p = p_ext_dir.clone();
                                    this.show_op_toast("正在解压…", cx);
                                    cx.spawn(async move |this, cx| {
                                        let res = cx
                                            .background_executor()
                                            .spawn(async move {
                                                sys::extract_archive_to_folder(&p)
                                            })
                                            .await;
                                        let _ = this.update(cx, |shell, cx| {
                                            match res {
                                                Ok(dest) => {
                                                    let name = dest
                                                        .file_name()
                                                        .map(|n| n.to_string_lossy().into_owned())
                                                        .unwrap_or_default();
                                                    shell.show_op_toast(
                                                        format!("已解压到 {name}"),
                                                        cx,
                                                    );
                                                    if let Some(loc) = shell
                                                        .panes
                                                        .get(&pid)
                                                        .and_then(|p| p.active())
                                                        .map(|t| t.location.clone())
                                                    {
                                                        shell.navigate_pane(
                                                            pid,
                                                            loc,
                                                            NavKind::Refresh,
                                                            cx,
                                                        );
                                                    }
                                                }
                                                Err(err) => {
                                                    shell.show_op_toast(
                                                        format!("解压失败：{err}"),
                                                        cx,
                                                    );
                                                }
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                })),
                            ));
                        }
                        let sel_7z = sel_paths.clone();
                        rows.push(item(
                            "ctx-linux-compress-7z",
                            Icon::FtArchive,
                            "压缩为 .7z",
                            None,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                let srcs = sel_7z.clone();
                                this.show_op_toast("正在压缩为 .7z…", cx);
                                cx.spawn(async move |this, cx| {
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move { sys::compress_paths(&srcs, "7z") })
                                        .await;
                                    let _ = this.update(cx, |shell, cx| {
                                        match res {
                                            Ok(dest) => {
                                                let name = dest
                                                    .file_name()
                                                    .map(|n| n.to_string_lossy().into_owned())
                                                    .unwrap_or_default();
                                                shell.show_op_toast(
                                                    format!("已压缩：{name}"),
                                                    cx,
                                                );
                                                if let Some(loc) = shell
                                                    .panes
                                                    .get(&pid)
                                                    .and_then(|p| p.active())
                                                    .map(|t| t.location.clone())
                                                {
                                                    shell.navigate_pane(
                                                        pid,
                                                        loc,
                                                        NavKind::Refresh,
                                                        cx,
                                                    );
                                                }
                                            }
                                            Err(err) => {
                                                shell.show_op_toast(
                                                    format!("压缩失败：{err}"),
                                                    cx,
                                                );
                                            }
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            })),
                        ));
                        let sel_zip = sel_paths.clone();
                        rows.push(item(
                            "ctx-linux-compress-zip",
                            Icon::FtArchive,
                            "压缩为 .zip",
                            None,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                let srcs = sel_zip.clone();
                                this.show_op_toast("正在压缩为 .zip…", cx);
                                cx.spawn(async move |this, cx| {
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move { sys::compress_paths(&srcs, "zip") })
                                        .await;
                                    let _ = this.update(cx, |shell, cx| {
                                        match res {
                                            Ok(dest) => {
                                                let name = dest
                                                    .file_name()
                                                    .map(|n| n.to_string_lossy().into_owned())
                                                    .unwrap_or_default();
                                                shell.show_op_toast(
                                                    format!("已压缩：{name}"),
                                                    cx,
                                                );
                                                if let Some(loc) = shell
                                                    .panes
                                                    .get(&pid)
                                                    .and_then(|p| p.active())
                                                    .map(|t| t.location.clone())
                                                {
                                                    shell.navigate_pane(
                                                        pid,
                                                        loc,
                                                        NavKind::Refresh,
                                                        cx,
                                                    );
                                                }
                                            }
                                            Err(err) => {
                                                shell.show_op_toast(
                                                    format!("压缩失败：{err}"),
                                                    cx,
                                                );
                                            }
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            })),
                        ));
                    }
                    let sel_desk = sel_paths;
                    rows.push(item(
                        "ctx-linux-send-desktop",
                        Icon::KfDesktop,
                        "发送到桌面",
                        None,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            match sys::send_to_desktop(&sel_desk) {
                                Ok(created) => {
                                    if created.len() == 1 {
                                        this.show_op_toast("已发送到桌面", cx);
                                    } else {
                                        this.show_op_toast(
                                            format!("已发送 {} 项到桌面", created.len()),
                                            cx,
                                        );
                                    }
                                }
                                Err(err) => {
                                    this.show_op_toast(err, cx);
                                }
                            }
                            cx.notify();
                        })),
                    ));
                    rows.push(sep());
                    rows.push(item(
                        "ctx-linux-copy",
                        Icon::Copy,
                        "复制",
                        Some("Ctrl+C"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            this.copy_or_cut_selected(pid, false, cx);
                        })),
                    ));
                    rows.push(item(
                        "ctx-linux-cut",
                        Icon::Cut,
                        "剪切",
                        Some("Ctrl+X"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            this.copy_or_cut_selected(pid, true, cx);
                        })),
                    ));
                    if self.file_clipboard.is_some() {
                        rows.push(item(
                            "ctx-linux-paste",
                            Icon::Paste,
                            "粘贴",
                            Some("Ctrl+V"),
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.paste_into_pane(pid, cx);
                            })),
                        ));
                    }
                    rows.push(item(
                        "ctx-linux-rename",
                        Icon::Rename,
                        "重命名",
                        Some("F2"),
                        Box::new(cx.listener(move |this, _, window, cx| {
                            this.close_context_menu();
                            this.start_rename(pid, window, cx);
                        })),
                    ));
                    let p_cp_path = path.clone();
                    rows.push(item(
                        "ctx-linux-copy-path",
                        Icon::Copy,
                        "复制完整路径",
                        Some("Ctrl+Alt+C"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                p_cp_path.to_string_lossy().into_owned(),
                            ));
                            cx.notify();
                        })),
                    ));
                    rows.push(sep());
                    if is_dir_flag {
                        let is_pinned = self.config.bookmarks.contains(path);
                        let p_pin = path.clone();
                        rows.push(item(
                            "ctx-linux-pin",
                            Icon::Pin,
                            if is_pinned {
                                "从侧边栏取消固定"
                            } else {
                                "固定到侧边栏"
                            },
                            None,
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.config.toggle_bookmark(p_pin.clone());
                                this.config.save();
                                this.refresh_bookmark_kinds(cx);
                            })),
                        ));
                    }
                    rows.push(item(
                        "ctx-linux-trash",
                        Icon::Trash,
                        "移至回收站",
                        Some("Del"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            this.delete_selected_in_pane(pid, false, cx);
                        })),
                    ));
                    rows.push(item(
                        "ctx-linux-perm-del",
                        Icon::Trash,
                        "永久删除",
                        Some("Shift+Del"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            this.delete_selected_in_pane(pid, true, cx);
                        })),
                    ));
                    rows.push(sep());
                    let p_props = path.clone();
                    rows.push(item(
                        "ctx-linux-props",
                        Icon::Info,
                        "属性",
                        Some("Alt+Enter"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            let origin = this
                                .context_menu
                                .as_ref()
                                .map(|m| (f32::from(m.pos.x) - 12.0, f32::from(m.pos.y) - 12.0, 24.0, 24.0));
                            this.close_context_menu();
                            this.open_properties_for_path_from(p_props.clone(), origin, cx);
                        })),
                    ));
                }
                ContextMenuTarget::EmptyArea { pane_id, dir } => {
                    let pid = *pane_id;
                    rows.push(item(
                        "ctx-linux-mkdir",
                        Icon::FolderPlus,
                        "新建文件夹",
                        Some("Ctrl+Shift+N"),
                        Box::new(cx.listener(move |this, _, window, cx| {
                            this.close_context_menu();
                            this.create_folder_in_pane(pid, window, cx);
                        })),
                    ));
                    if self.file_clipboard.is_some() {
                        rows.push(item(
                            "ctx-linux-e-paste",
                            Icon::Paste,
                            "粘贴",
                            Some("Ctrl+V"),
                            Box::new(cx.listener(move |this, _, _, cx| {
                                this.close_context_menu();
                                this.paste_into_pane(pid, cx);
                            })),
                        ));
                    }
                    rows.push(item(
                        "ctx-linux-refresh",
                        Icon::Refresh,
                        "刷新",
                        Some("F5"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            if let Some(loc) = this
                                .panes
                                .get(&pid)
                                .and_then(|p| p.active())
                                .map(|t| t.location.clone())
                            {
                                this.navigate_pane(pid, loc, NavKind::Refresh, cx);
                            }
                        })),
                    ));
                    rows.push(sep());
                    let dir_term = dir.clone();
                    rows.push(item(
                        "ctx-linux-e-term",
                        Icon::Terminal,
                        "在此处打开终端",
                        None,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            sys::open_terminal(dir_term.clone());
                            cx.notify();
                        })),
                    ));
                    let dir_ext = dir.clone();
                    rows.push(item(
                        "ctx-linux-e-ext",
                        Icon::External,
                        "在系统文件管理器中打开",
                        None,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            sys::open_in_explorer(dir_ext.clone(), false);
                            cx.notify();
                        })),
                    ));
                    let dir_cp = dir.clone();
                    rows.push(item(
                        "ctx-linux-e-copy-path",
                        Icon::Copy,
                        "复制当前目录路径",
                        None,
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                dir_cp.to_string_lossy().into_owned(),
                            ));
                            cx.notify();
                        })),
                    ));
                    rows.push(sep());
                    rows.push(item(
                        "ctx-linux-select-all",
                        Icon::Check,
                        "全选",
                        Some("Ctrl+A"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            this.select_all_in_pane(pid, cx);
                        })),
                    ));
                    rows.push(item(
                        "ctx-linux-toggle-hidden",
                        Icon::EyeOff,
                        "显示/隐藏隐藏文件",
                        Some("Ctrl+H"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            this.close_context_menu();
                            this.toggle_hidden_files(cx);
                        })),
                    ));
                    rows.push(sep());
                    let dir_props = dir.clone();
                    rows.push(item(
                        "ctx-linux-e-props",
                        Icon::Info,
                        "属性",
                        Some("Alt+Enter"),
                        Box::new(cx.listener(move |this, _, _, cx| {
                            let origin = this
                                .context_menu
                                .as_ref()
                                .map(|m| (f32::from(m.pos.x) - 12.0, f32::from(m.pos.y) - 12.0, 24.0, 24.0));
                            this.close_context_menu();
                            this.open_properties_for_path_from(dir_props.clone(), origin, cx);
                        })),
                    ));
                }
                ContextMenuTarget::Tab { .. } => {}
            }
        }

        if menu.shell_loading {
            rows.push(
                div()
                    .px(px(10.0 * scale))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(crate::widgets::m3_petal_loader(16.0 * scale, scheme.primary))
                    .child(
                        div()
                            .text_size(px(font_px * 0.92))
                            .text_color(scheme.on_surface_variant)
                            .child("正在读取系统右键菜单..."),
                    )
                    .into_any_element(),
            );
        } else if let Some(sm) = &menu.shell_menu {
            let session = sm.session;
            let pid = match &menu.target {
                ContextMenuTarget::Entry { pane_id, .. }
                | ContextMenuTarget::EmptyArea { pane_id, .. }
                | ContextMenuTarget::Tab { pane_id, .. } => *pane_id,
            };
            let pt = (f32::from(menu.pos.x) as i32, f32::from(menu.pos.y) as i32);

            let mut fav_rows: Vec<AnyElement> = Vec::new();
            let mut normal_rows: Vec<AnyElement> = Vec::new();
            let fav_count = sm
                .entries
                .iter()
                .filter(|e| match e {
                    ShellMenuEntry::Item { verb, label, .. } => {
                        !is_dup_quick(verb.as_deref(), label)
                            && !is_blocked_item(verb.as_deref(), label)
                            && self
                                .config
                                .favorite_context_actions
                                .contains(&clean_action_key(label))
                    }
                    _ => false,
                })
                .count();

            let mut last_was_sep = true;
            let mut normal_pos = rows.len() + if fav_count > 0 { fav_count + 1 } else { 0 };
            for (idx, entry) in sm.entries.iter().enumerate() {
                let icon_img = menu.icon_images.get(idx).and_then(|o| o.clone());
                let icon_slot = div()
                    .w(px(18.0 * scale))
                    .h(px(18.0 * scale))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when_some(icon_img, |d, ri| {
                        d.child(img(ri).size(px(16.0 * scale)))
                    });

                match entry {
                    ShellMenuEntry::Separator => {
                        if !last_was_sep {
                            sep_count += 1;
                            normal_rows.push(
                                div()
                                    .w_full()
                                    .h(px(1.0))
                                    .my(px(3.0))
                                    .bg(crate::theme::with_alpha(scheme.outline_variant, 0.45))
                                    .into_any_element(),
                            );
                            last_was_sep = true;
                        }
                    }
                    ShellMenuEntry::Item {
                        id,
                        verb,
                        label,
                        enabled,
                        ..
                    } => {
                        if is_dup_quick(verb.as_deref(), label)
                            || is_blocked_item(verb.as_deref(), label)
                        {
                            continue;
                        }
                        let fav_key = clean_action_key(label);
                        let is_fav = self.config.favorite_context_actions.contains(&fav_key);
                        if !is_fav {
                            last_was_sep = false;
                            normal_pos += 1;
                        }
                        let cmd_id = *id;
                        let hov_bg = state_hover(scheme.surface_container_high, scheme.on_surface);
                        let prs_bg = state_pressed(scheme.surface_container_high, scheme.on_surface);
                        let fg = if *enabled {
                            scheme.on_surface
                        } else {
                            crate::theme::with_alpha(scheme.on_surface_variant, 0.4)
                        };
                        let star_col = if is_fav {
                            scheme.primary
                        } else {
                            crate::theme::with_alpha(scheme.on_surface_variant, 0.45)
                        };
                        let fav_key_click = fav_key.clone();
                        let star_btn = div()
                            .id(("sh-fav", idx as u64))
                            .w(px(22.0 * scale))
                            .h(px(22.0 * scale))
                            .rounded(r(6.0, round))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .hover(move |s| s.bg(hov_bg))
                            .text_size(px(12.0 * scale))
                            .text_color(star_col)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.config.toggle_favorite_context_action(fav_key_click.clone());
                                this.config.save();
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(if is_fav { "★" } else { "☆" });

                        let mut row = div()
                            .id(("sh-mi", idx as u64))
                            .w_full()
                            .h(px(row_h))
                            .px(px(8.0 * scale))
                            .rounded(r(8.0, round))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if *hovered
                                    && let Some(m) = &mut this.context_menu
                                    && m.open_submenu.is_some()
                                {
                                    m.open_submenu = None;
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(icon_slot)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(px(font_px * 0.94))
                                            .text_color(fg)
                                            .child(label.clone()),
                                    ),
                            )
                            .child(star_btn);

                        if *enabled {
                            row = row
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(hov_bg))
                                .active(move |s| s.bg(prs_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(m) = &mut this.context_menu {
                                        m.shell_menu = None;
                                        m.open_submenu = None;
                                    }
                                    this.context_menu_anim.close();
                                    cx.spawn(async move |this, cx| {
                                        let _ = cx
                                            .background_executor()
                                            .spawn(async move {
                                                let res = sys::shell_menu_invoke(session, cmd_id, pt);
                                                sys::shell_menu_release(session);
                                                res
                                            })
                                            .await;
                                        let _ = this.update(cx, |shell, cx| {
                                            if let Some(loc) = shell
                                                .panes
                                                .get(&pid)
                                                .and_then(|p| p.active())
                                                .map(|t| t.location.clone())
                                            {
                                                shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                                            }
                                        });
                                    })
                                    .detach();
                                    cx.stop_propagation();
                                }));
                        }
                        if is_fav {
                            fav_rows.push(row.into_any_element());
                        } else {
                            normal_rows.push(row.into_any_element());
                        }
                    }
                    ShellMenuEntry::Submenu {
                        label,
                        enabled,
                        children,
                        lazy,
                        ..
                    } => {
                        last_was_sep = false;
                        let anchor_y = (normal_pos as f32) * (row_h + 2.0)
                            + if has_quick_bar { 46.0 * scale } else { 8.0 };
                        normal_pos += 1;
                        let is_sub_open = menu
                            .open_submenu
                            .as_ref()
                            .is_some_and(|s| s.index == idx);
                        let hov_bg = state_hover(scheme.surface_container_high, scheme.on_surface);
                        let fg = if !*enabled {
                            crate::theme::with_alpha(scheme.on_surface_variant, 0.4)
                        } else if is_sub_open {
                            scheme.on_primary_container
                        } else {
                            scheme.on_surface
                        };
                        let bg = if is_sub_open {
                            scheme.primary_container
                        } else {
                            crate::theme::with_alpha(scheme.surface, 0.0)
                        };
                        let sub_label_hov = label.clone();
                        let preloaded_hov = children.clone();
                        let lazy_idx_hov = *lazy;
                        let gen_id = menu.menu_gen;

                        let trigger_open = move |this: &mut Self, cx: &mut Context<Self>| {
                            let already = this
                                .context_menu
                                .as_ref()
                                .and_then(|m| m.open_submenu.as_ref())
                                .is_some_and(|s| s.index == idx);
                            if already {
                                return;
                            }
                            let Some(m) = &mut this.context_menu else {
                                return;
                            };
                            m.submenu_close_at = None;
                            m.closing_submenu = false;
                            this.submenu_anim.snap(0.0);
                            this.submenu_anim.open();
                            if !preloaded_hov.is_empty() {
                                let icons = cache_menu_icons(&preloaded_hov);
                                m.open_submenu = Some(ContextSubmenuState {
                                    index: idx,
                                    label: sub_label_hov.clone(),
                                    anchor_y,
                                    entries: preloaded_hov.clone(),
                                    icon_images: icons,
                                    loading: false,
                                });
                                cx.notify();
                                return;
                            }
                            if let Some(li) = lazy_idx_hov {
                                m.open_submenu = Some(ContextSubmenuState {
                                    index: idx,
                                    label: sub_label_hov.clone(),
                                    anchor_y,
                                    entries: Vec::new(),
                                    icon_images: Vec::new(),
                                    loading: true,
                                });
                                cx.notify();
                                cx.spawn(async move |this, cx| {
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move {
                                            sys::shell_menu_fill_submenu(session, li)
                                        })
                                        .await;
                                    let _ = this.update(cx, |shell, cx| {
                                        if let Some(m) = &mut shell.context_menu
                                            && m.menu_gen == gen_id
                                            && let Some(sub) = &mut m.open_submenu
                                            && sub.index == idx
                                        {
                                            sub.loading = false;
                                            if let Ok(list) = res {
                                                sub.icon_images = cache_menu_icons(&list);
                                                sub.entries = list;
                                            }
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                            }
                        };

                        let trigger_hov = trigger_open.clone();
                        let row_bounds_w = Rc::clone(&row_bounds_map);
                        let mut row = div()
                            .id(("sh-sub", idx as u64))
                            .relative()
                            .w_full()
                            .h(px(row_h))
                            .px(px(8.0 * scale))
                            .rounded(r(8.0, round))
                            .bg(bg)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        row_bounds_w.borrow_mut().insert(idx, bounds);
                                    },
                                    |_, (), _, _| {},
                                )
                                .absolute()
                                .inset_0()
                                .size_full(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(icon_slot)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(px(font_px * 0.94))
                                            .text_color(fg)
                                            .child(label.clone()),
                                    ),
                            )
                            .child(
                                svg()
                                    .path(Icon::ChevronRight.path())
                                    .size(px(12.0 * scale))
                                    .text_color(fg),
                            );
                        if *enabled {
                            row = row
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(hov_bg))
                                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                    if *hovered {
                                        trigger_hov(this, cx);
                                    }
                                }))
                                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                                    trigger_open(this, cx);
                                    cx.stop_propagation();
                                }));
                        }
                        normal_rows.push(row.into_any_element());
                    }
                }
            }

            if !fav_rows.is_empty() {
                rows.extend(fav_rows);
                sep_count += 1;
                rows.push(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .my(px(3.0))
                        .bg(crate::theme::with_alpha(scheme.outline_variant, 0.55))
                        .into_any_element(),
                );
            }
            rows.extend(normal_rows);
        }

        let item_count = rows.len().saturating_sub(sep_count);
        let gaps_h = (rows.len().saturating_sub(1) as f32) * 2.0;
        let list_content_h = ((item_count as f32) * row_h + (sep_count as f32) * 7.0 + gaps_h + 4.0)
            .max(row_h + 4.0);
        let chrome_h = 16.0 + if quick_bar.is_some() { 36.0 * scale + 6.0 } else { 0.0 };
        let max_card_h = (f32::from(vp.height) - 20.0).max(160.0);
        let max_scroll_h = (max_card_h - chrome_h).max(100.0).min(560.0 * scale);
        let scroll_area_h = list_content_h.min(max_scroll_h);
        let card_h = (scroll_area_h + chrome_h).min(max_card_h);
        let top_px = f32::from(menu.pos.y)
            .min((f32::from(vp.height) - card_h - 10.0).max(8.0))
            .max(8.0);

        let card = div()
            .id("pilot-context-menu")
            .occlude()
            .w(px(menu_w))
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if let Some(m) = &mut this.context_menu {
                    m.menu_hovered = *hovered;
                    if *hovered {
                        m.submenu_close_at = None;
                    } else if !m.submenu_hovered && m.open_submenu.is_some() {
                        m.submenu_close_at =
                            Some(Instant::now() + std::time::Duration::from_millis(220));
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(quick_bar, |d, qb| d.child(qb))
            .child(
                div()
                    .w_full()
                    .h(px(scroll_area_h))
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                div()
                                    .id("ctx-scroll")
                                    .track_scroll(&self.ctx_scroll)
                                    .size_full()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .children(rows),
                            )
                            .child(crate::widgets::capture_scroll_overlay(cx.listener(
                                move |this, ev: &gpui::ScrollEvent, _, cx| {
                                    let dy = match ev.delta {
                                        gpui::ScrollDelta::Lines(p) => p.y * 42.0,
                                        gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
                                    };
                                    let max_y = f32::from(this.ctx_scroll.max_offset().y).max(0.0);
                                    let cur_y = f32::from(this.ctx_scroll.offset().y);
                                    let base = if this.ctx_scroll_anim.is_running() {
                                        this.ctx_scroll_target
                                    } else {
                                        cur_y
                                    };
                                    let next = (base + dy).clamp(-max_y, 0.0);
                                    this.ctx_scroll_target = next;
                                    this.ctx_scroll_anim = AnimTrack::from_to(
                                        cur_y,
                                        next,
                                        220,
                                        CurveKind::EmphasizedDecelerate,
                                    );
                                    cx.notify();
                                },
                            ))),
                    )
                    .child(crate::widgets::m3_scrollbar(
                        "ctx-sb",
                        self.ctx_scroll.clone(),
                        round,
                        &scheme,
                    )),
            )
            .into_any_element();

        let submenu_el = menu.open_submenu.as_ref().and_then(|sub| {
            let sm = menu.shell_menu.as_ref()?;
            let session = sm.session;
            let pid = match &menu.target {
                ContextMenuTarget::Entry { pane_id, .. }
                | ContextMenuTarget::EmptyArea { pane_id, .. }
                | ContextMenuTarget::Tab { pane_id, .. } => *pane_id,
            };
            let pt = (f32::from(menu.pos.x) as i32, f32::from(menu.pos.y) as i32);
            let sub_w = 240.0 * scale;
            let gap = 6.0;
            let overlap = 4.0;
            let open_left = left_px + menu_w + sub_w + 12.0 > f32::from(vp.width);
            let measured_top = menu
                .submenu_row_bounds
                .borrow()
                .get(&sub.index)
                .map(|b| f32::from(b.top()) - 6.0);
            let scroll_off = f32::from(self.ctx_scroll.offset().y);
            let raw_top = measured_top.unwrap_or(top_px + sub.anchor_y + scroll_off);

            let mut sub_rows: Vec<AnyElement> = Vec::new();
            if sub.loading {
                sub_rows.push(
                    div()
                        .px(px(10.0))
                        .py(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(crate::widgets::m3_petal_loader(14.0 * scale, scheme.primary))
                        .child(
                            div()
                                .text_size(px(font_px * 0.9))
                                .text_color(scheme.on_surface_variant)
                                .child("读取子菜单..."),
                        )
                        .into_any_element(),
                );
            } else if sub.entries.is_empty() {
                sub_rows.push(
                    div()
                        .px(px(10.0))
                        .py(px(8.0))
                        .text_size(px(font_px * 0.9))
                        .text_color(scheme.on_surface_variant)
                        .child("暂无可用子项")
                        .into_any_element(),
                );
            } else {
                for (si, se) in sub.entries.iter().enumerate() {
                    if let ShellMenuEntry::Item {
                        id, label, enabled, ..
                    } = se
                    {
                        let cmd_id = *id;
                        let sub_icon = sub.icon_images.get(si).and_then(|o| o.clone());
                        let hov_bg = state_hover(scheme.surface_container_high, scheme.on_surface);
                        let fg = if *enabled {
                            scheme.on_surface
                        } else {
                            crate::theme::with_alpha(scheme.on_surface_variant, 0.4)
                        };
                        let mut r_el = div()
                            .id(("sh-sub-item", si as u64))
                            .w_full()
                            .h(px(row_h))
                            .px(px(8.0 * scale))
                            .rounded(r(8.0, round))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w(px(16.0 * scale))
                                    .h(px(16.0 * scale))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when_some(sub_icon, |d, ri| {
                                        d.child(img(ri).size(px(15.0 * scale)))
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(font_px * 0.92))
                                    .text_color(fg)
                                    .child(label.clone()),
                            );
                        if *enabled {
                            r_el = r_el
                                .cursor(CursorStyle::PointingHand)
                                .hover(move |s| s.bg(hov_bg))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(m) = &mut this.context_menu {
                                        m.shell_menu = None;
                                        m.open_submenu = None;
                                    }
                                    this.context_menu_anim.close();
                                    cx.spawn(async move |this, cx| {
                                        let _ = cx
                                            .background_executor()
                                            .spawn(async move {
                                                let res = sys::shell_menu_invoke(session, cmd_id, pt);
                                                sys::shell_menu_release(session);
                                                res
                                            })
                                            .await;
                                        let _ = this.update(cx, |shell, cx| {
                                            if let Some(loc) = shell
                                                .panes
                                                .get(&pid)
                                                .and_then(|p| p.active())
                                                .map(|t| t.location.clone())
                                            {
                                                shell.navigate_pane(pid, loc, NavKind::Refresh, cx);
                                            }
                                        });
                                    })
                                    .detach();
                                    cx.stop_propagation();
                                }));
                        }
                        sub_rows.push(r_el.into_any_element());
                    }
                }
            }

            let sub_p = self.submenu_anim.value();
            let sub_est_h = ((sub_rows.len().max(1).min(10) as f32) * (row_h + 2.0) + 14.0)
                .min(300.0 * scale);
            let sub_measure_key = format!("ctx-submenu-{}", sub.index);
            let sub_target_h = self
                .popover_heights
                .borrow()
                .get(&sub_measure_key)
                .copied()
                .unwrap_or(sub_est_h)
                .min(300.0 * scale);
            let sub_left = if open_left {
                (left_px - sub_w - gap).max(8.0)
            } else {
                left_px + menu_w - overlap + gap + overlap
            };
            let sub_top = raw_top.clamp(8.0, (f32::from(vp.height) - sub_target_h - 10.0).max(8.0));
            let sub_origin = menu
                .submenu_row_bounds
                .borrow()
                .get(&sub.index)
                .copied()
                .map(bounds_to_rect);
            let sub_card = div()
                .id("pilot-context-submenu")
                .occlude()
                .w(px(sub_w))
                .max_h(px(300.0 * scale))
                .overflow_y_scroll()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if let Some(m) = &mut this.context_menu {
                        m.submenu_hovered = *hovered;
                        if *hovered {
                            m.submenu_close_at = None;
                        } else if !m.menu_hovered && m.open_submenu.is_some() {
                            m.submenu_close_at =
                                Some(Instant::now() + std::time::Duration::from_millis(220));
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(sub_rows)
                .into_any_element();

            let bridge_left = if open_left {
                sub_left + sub_w
            } else {
                left_px + menu_w - overlap
            };
            let bridge_w = (gap + overlap).max(4.0);

            Some(
                div()
                    .absolute()
                    .inset_0()
                    .child(
                        div()
                            .id("pilot-context-submenu-bridge")
                            .absolute()
                            .left(px(bridge_left))
                            .top(px(sub_top))
                            .w(px(bridge_w))
                            .h(px(sub_target_h.max(28.0)))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if let Some(m) = &mut this.context_menu {
                                    m.submenu_hovered = *hovered;
                                    if *hovered {
                                        m.submenu_close_at = None;
                                    } else if !m.menu_hovered && m.open_submenu.is_some() {
                                        m.submenu_close_at = Some(
                                            Instant::now() + std::time::Duration::from_millis(220),
                                        );
                                        cx.notify();
                                    }
                                }
                            })),
                    )
                    .child(popover_transform_shell(
                        PopoverTransformSpec {
                            measure_key: sub_measure_key,
                            measured_heights: self.popover_heights.clone(),
                            origin: sub_origin,
                            origin_bg: scheme.primary_container,
                            target_x: sub_left,
                            target_y: sub_top,
                            target_w: sub_w,
                            target_h: sub_target_h,
                            target_bg: scheme.surface_container_high,
                            progress: sub_p,
                            round_corners: round,
                            border_color: Some(crate::theme::with_alpha(
                                scheme.outline_variant,
                                0.55,
                            )),
                            fixed_h: false,
                        },
                        sub_card,
                    ))
                    .into_any_element(),
            )
        });

        let origin_rect = (
            f32::from(menu.pos.x) - 12.0,
            f32::from(menu.pos.y) - 12.0,
            24.0,
            24.0,
        );

        div()
            .absolute()
            .inset_0()
            .child(popover_transform_shell(
                PopoverTransformSpec {
                    measure_key: "context-menu".to_owned(),
                    measured_heights: self.popover_heights.clone(),
                    origin: Some(origin_rect),
                    origin_bg: scheme.primary_container,
                    target_x: left_px,
                    target_y: top_px,
                    target_w: menu_w,
                    target_h: card_h,
                    target_bg: crate::theme::with_alpha(scheme.surface_container_high, 0.96),
                    progress,
                    round_corners: round,
                    border_color: Some(crate::theme::with_alpha(scheme.outline_variant, 0.55)),
                    fixed_h: true,
                },
                card,
            ))
            .when_some(submenu_el, |d, el| d.child(el))
            .into_any_element()
    }

    fn render_path_popup(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(pop) = &self.path_popup else {
            return div().into_any_element();
        };
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let p = self.path_popup_anim.value().clamp(0.0, 1.0);
        let pid = pop.pane_id;
        let can_back = pop.hist_idx > 0;
        let can_fwd = pop.hist_idx + 1 < pop.history.len();
        let can_up = pop.dir.parent().is_some();
        let vp = window.viewport_size();
        let vw = f32::from(vp.width);
        let vh = f32::from(vp.height);
        let popup_w = 540.0_f32.min((vw - 24.0).max(280.0));
        let est_h = 360.0_f32;
        let anchor_x = f32::from(pop.anchor.x);
        let anchor_y = f32::from(pop.anchor.y);
        let left = anchor_x.clamp(12.0, (vw - popup_w - 12.0).max(12.0));
        let measured_h = self
            .popover_heights
            .borrow()
            .get("path-popup")
            .copied()
            .unwrap_or(est_h);
        let origin = pop.origin_bounds.map(bounds_to_rect).unwrap_or((
            anchor_x,
            (anchor_y - 28.0).max(8.0),
            88.0,
            24.0,
        ));
        let (top, _) = place_popover_y(origin.1, origin.1 + origin.3, vh, measured_h);

        let rows: Vec<AnyElement> = pop
            .entries
            .iter()
            .take(80)
            .enumerate()
            .map(|(i, entry)| {
                let is_dir = entry.is_dir_like();
                let target = pop.dir.join(entry.name.as_ref());
                let hov = state_hover(scheme.surface_container_high, scheme.on_surface);
                div()
                    .id(("pp-row", i as u64))
                    .w_full()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(r(8.0, round))
                    .hover(move |s| s.bg(hov))
                    .cursor(CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if is_dir {
                            if ev.modifiers().control {
                                this.open_in_new_tab(pid, TabLocation::Folder(target.clone()), cx);
                                this.path_popup_anim.close();
                            } else {
                                this.navigate_pane(pid, TabLocation::Folder(target.clone()), NavKind::New, cx);
                                this.path_popup_anim.close();
                            }
                        } else {
                            sys::open_file(target.clone());
                            this.path_popup_anim.close();
                        }
                        this.focus_handle.focus(window, cx);
                    }))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(crate::widgets::m3_file_icon(entry, 16.0, &scheme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.5))
                            .text_color(scheme.on_surface)
                            .child(entry.shown_name().to_owned()),
                    )
                    .into_any_element()
            })
            .collect();

        let card = div()
            .id("path-popup-card")
            .occlude()
            .w(px(popup_w))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .w_full()
                    .h(px(34.0))
                    .px(px(8.0))
                    .rounded(r(10.0, round))
                    .bg(scheme.surface_container_highest)
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w_0().child(self.path_popup_input.clone()))
                    .child(crate::widgets::m3_icon_button(
                        "pp-back",
                        Icon::ArrowLeft,
                        false,
                        !can_back,
                        round,
                        &scheme,
                        cx.listener(|this, _, _, cx| {
                            if let Some(pop) = &mut this.path_popup
                                && pop.hist_idx > 0
                            {
                                pop.hist_idx -= 1;
                                let dir = pop.history[pop.hist_idx].clone();
                                pop.dir = dir.clone();
                                pop.loading = true;
                                pop.gen_id = pop.gen_id.wrapping_add(1);
                                let gid = pop.gen_id;
                                let ent = this.path_popup_input.clone();
                                ent.update(cx, |ti, cx| {
                                    ti.set_text(dir.to_string_lossy().into_owned(), cx);
                                });
                                this.load_path_popup_dir(dir, gid, cx);
                                cx.notify();
                            }
                        }),
                    ))
                    .child(crate::widgets::m3_icon_button(
                        "pp-fwd",
                        Icon::ArrowRight,
                        false,
                        !can_fwd,
                        round,
                        &scheme,
                        cx.listener(|this, _, _, cx| {
                            if let Some(pop) = &mut this.path_popup
                                && pop.hist_idx + 1 < pop.history.len()
                            {
                                pop.hist_idx += 1;
                                let dir = pop.history[pop.hist_idx].clone();
                                pop.dir = dir.clone();
                                pop.loading = true;
                                pop.gen_id = pop.gen_id.wrapping_add(1);
                                let gid = pop.gen_id;
                                let ent = this.path_popup_input.clone();
                                ent.update(cx, |ti, cx| {
                                    ti.set_text(dir.to_string_lossy().into_owned(), cx);
                                });
                                this.load_path_popup_dir(dir, gid, cx);
                                cx.notify();
                            }
                        }),
                    ))
                    .child(crate::widgets::m3_icon_button(
                        "pp-up",
                        Icon::ArrowUp,
                        false,
                        !can_up,
                        round,
                        &scheme,
                        cx.listener(|this, _, _, cx| {
                            if let Some(pop) = &mut this.path_popup
                                && let Some(parent) = pop.dir.parent().map(PathBuf::from)
                            {
                                pop.hist_idx += 1;
                                pop.history.truncate(pop.hist_idx);
                                pop.history.push(parent.clone());
                                pop.dir = parent.clone();
                                pop.loading = true;
                                pop.gen_id = pop.gen_id.wrapping_add(1);
                                let gid = pop.gen_id;
                                let ent = this.path_popup_input.clone();
                                ent.update(cx, |ti, cx| {
                                    ti.set_text(parent.to_string_lossy().into_owned(), cx);
                                });
                                this.load_path_popup_dir(parent, gid, cx);
                                cx.notify();
                            }
                        }),
                    ))
                    .child(crate::widgets::m3_icon_button(
                        "pp-close",
                        Icon::Close,
                        false,
                        false,
                        round,
                        &scheme,
                        cx.listener(|this, _, window, cx| {
                            this.path_popup_anim.close();
                            this.focus_handle.focus(window, cx);
                            cx.notify();
                        }),
                    )),
            )
            .child(
                div()
                    .id("pp-list")
                    .h(px(260.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .when(pop.loading, |d| {
                        d.child(
                            div()
                                .p(px(10.0))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(crate::widgets::m3_petal_loader(16.0, scheme.primary))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(scheme.on_surface_variant)
                                        .child("正在读取目录..."),
                                ),
                        )
                    })
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(12.0))
                    .text_size(px(11.0))
                    .text_color(scheme.on_surface_variant)
                    .child(div().flex().items_center().gap(px(4.0)).child(m3_keycap("Enter", round, &scheme)).child("跳转"))
                    .child(div().flex().items_center().gap(px(4.0)).child(m3_keycap("Ctrl+点击", round, &scheme)).child("新标签打开"))
                    .child(div().flex().items_center().gap(px(4.0)).child(m3_keycap("Esc", round, &scheme)).child("关闭")),
            )
            .into_any_element();

        popover_transform_shell(
            PopoverTransformSpec {
                measure_key: "path-popup".to_owned(),
                measured_heights: self.popover_heights.clone(),
                origin: Some(origin),
                origin_bg: scheme.surface_container_highest,
                target_x: left,
                target_y: top,
                target_w: popup_w,
                target_h: measured_h,
                target_bg: scheme.surface_container_high,
                progress: p,
                round_corners: round,
                border_color: Some(crate::theme::with_alpha(scheme.outline_variant, 0.45)),
                fixed_h: false,
            },
            card,
        )
    }

    fn render_workspace_menu(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let p = self.workspace_menu_anim.value().clamp(0.0, 1.0);
        let can_delete = self.config.workspaces.len() > 1;
        let hov_row = state_hover(scheme.surface_container_high, scheme.on_surface);
        let active_hov = state_hover(scheme.primary_container, scheme.on_primary_container);
        let btn_hov = state_hover(scheme.primary, scheme.on_primary);
        let sec_hov = state_hover(scheme.surface_container_highest, scheme.on_surface);

        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0));

        for ws in &self.config.workspaces {
            let ws_id = ws.id;
            let is_active = ws_id == self.active_workspace_id;
            let is_renaming = self.renaming_workspace == Some(ws_id);
            let pane_cnt = ws.panes.len();
            let tab_cnt: usize = ws.panes.iter().map(|pn| pn.tabs.len()).sum();
            let sub_text = format!("{pane_cnt} 分栏 · {tab_cnt} 标签");
            let bg = if is_active {
                scheme.primary_container
            } else {
                scheme.surface_container_low
            };
            let fg = if is_active {
                scheme.on_primary_container
            } else {
                scheme.on_surface
            };
            let fg_muted = if is_active {
                scheme.on_primary_container
            } else {
                scheme.on_surface_variant
            };
            let row_hov = if is_active { active_hov } else { hov_row };
            let ws_name_init = ws.name.clone();

            list = list.child(
                div()
                    .id(("ws-item", ws_id))
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(r(10.0, round))
                    .bg(bg)
                    .hover(move |s| s.bg(row_hov))
                    .cursor(CursorStyle::PointingHand)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.switch_workspace(ws_id, cx);
                    }))
                    .child(crate::widgets::workspace_window_icon(14.0, fg))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(if is_renaming {
                                div()
                                    .w_full()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(r(6.0, round))
                                    .bg(scheme.surface_container_highest)
                                    .border_1()
                                    .border_color(scheme.primary)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .child(self.workspace_rename_input.clone())
                                    .into_any_element()
                            } else {
                                div()
                                    .text_size(px(13.0))
                                    .text_color(fg)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(ws.name.clone())
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(fg_muted)
                                    .child(sub_text),
                            ),
                    )
                    .when(is_active && !is_renaming, |d| {
                        d.child(
                            svg()
                                .path(Icon::Check.path())
                                .size(px(14.0))
                                .text_color(scheme.primary),
                        )
                    })
                    .child(
                        div()
                            .id(("ws-ren", ws_id))
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(r(6.0, round))
                            .hover(move |s| s.bg(sec_hov))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.renaming_workspace = Some(ws_id);
                                let ent = this.workspace_rename_input.clone();
                                let init = ws_name_init.clone();
                                ent.update(cx, |ti, cx| {
                                    ti.set_text(init, cx);
                                    ti.select_all_text(cx);
                                });
                                ent.read(cx).focus_handle(cx).focus(window, cx);
                                cx.notify();
                                cx.stop_propagation();
                            }))
                            .child(
                                svg()
                                    .path(Icon::Rename.path())
                                    .size(px(13.0))
                                    .text_color(fg_muted),
                            ),
                    )
                    .when(can_delete, |d| {
                        d.child(
                            div()
                                .id(("ws-del", ws_id))
                                .w(px(24.0))
                                .h(px(24.0))
                                .rounded(r(6.0, round))
                                .hover(move |s| s.bg(sec_hov))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_workspace(ws_id, cx);
                                    cx.stop_propagation();
                                }))
                                .child(
                                    svg()
                                        .path(Icon::Close.path())
                                        .size(px(13.0))
                                        .text_color(fg_muted),
                                ),
                        )
                    }),
            );
        }

        let card = div()
            .id("pilot-workspace-menu")
            .w_full()
            .p(px(12.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(scheme.on_surface)
                            .child("工作区"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(scheme.on_surface_variant)
                            .child("关闭时自动保存最后状态"),
                    ),
            )
            .child(
                div()
                    .max_h(px(260.0))
                    .overflow_hidden()
                    .child(list),
            )
            .child(
                div()
                    .w_full()
                    .pt(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("ws-new-blank")
                            .flex_1()
                            .h(px(34.0))
                            .rounded(r(10.0, round))
                            .bg(scheme.primary)
                            .hover(move |s| s.bg(btn_hov))
                            .cursor(CursorStyle::PointingHand)
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .text_size(px(12.5))
                            .text_color(scheme.on_primary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.create_workspace(false, cx);
                            }))
                            .child(
                                svg()
                                    .path(Icon::Plus.path())
                                    .size(px(14.0))
                                    .text_color(scheme.on_primary),
                            )
                            .child("新建工作区"),
                    )
                    .child(
                        div()
                            .id("ws-new-clone")
                            .h(px(34.0))
                            .px(px(12.0))
                            .rounded(r(10.0, round))
                            .bg(scheme.surface_container_highest)
                            .hover(move |s| s.bg(sec_hov))
                            .cursor(CursorStyle::PointingHand)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.5))
                            .text_color(scheme.on_surface)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.create_workspace(true, cx);
                            }))
                            .child("复制当前"),
                    ),
            )
            .into_any_element();

        let vp = window.viewport_size();
        let vw = f32::from(vp.width);
        let vh = f32::from(vp.height);
        let target_w = 320.0_f32.min((vw - 24.0).max(240.0));
        let measured_h = self
            .popover_heights
            .borrow()
            .get("workspace-menu")
            .copied()
            .unwrap_or(280.0);
        let origin = self
            .anchor_bounds
            .borrow()
            .get("tb-workspace")
            .copied()
            .map(bounds_to_rect);
        let target_x = origin
            .map_or(78.0, |(ox, _, _, _)| ox)
            .clamp(10.0, (vw - target_w - 12.0).max(10.0));
        let (target_y, _) = if let Some((_, oy, _, oh)) = origin {
            place_popover_y(oy, oy + oh, vh, measured_h)
        } else {
            (44.0, measured_h)
        };

        popover_transform_shell(
            PopoverTransformSpec {
                measure_key: "workspace-menu".to_owned(),
                measured_heights: self.popover_heights.clone(),
                origin,
                origin_bg: if self.workspace_menu_anim.is_open() {
                    scheme.primary_container
                } else {
                    scheme.surface_container_lowest
                },
                target_x,
                target_y,
                target_w,
                target_h: measured_h,
                target_bg: scheme.surface_container_high,
                progress: p,
                round_corners: round,
                border_color: Some(scheme.outline_variant),
                fixed_h: false,
            },
            card,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::can_drop_paths_into_dir;
    use std::path::{Path, PathBuf};

    #[test]
    fn can_drop_paths_rejects_self_parent_and_descendant() {
        let dir = PathBuf::from("/tmp/folder");
        let child = PathBuf::from("/tmp/folder/a.txt");
        let nested = Path::new("/tmp/folder/sub/deep");
        assert!(!can_drop_paths_into_dir(std::slice::from_ref(&dir), &dir));
        assert!(!can_drop_paths_into_dir(&[child], &dir));
        assert!(!can_drop_paths_into_dir(&[dir], nested));
    }

    #[test]
    fn can_drop_paths_allows_external_and_mixed_sources() {
        let dest = Path::new("/tmp/dest");
        let same_parent = PathBuf::from("/tmp/dest/stay.txt");
        let outside = PathBuf::from("/tmp/other/move.txt");
        assert!(can_drop_paths_into_dir(&[outside.clone()], dest));
        assert!(can_drop_paths_into_dir(&[same_parent, outside], dest));
        assert!(!can_drop_paths_into_dir(&[], dest));
    }
}
