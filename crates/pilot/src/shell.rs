//! Main `PilotShell` view, state machine, frame animations, drag-and-drop docking, and context menu.

mod pane_view;
mod settings_modal;
mod sidebar;
mod titlebar;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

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

use crate::config::PilotConfig;
use crate::keymap::{
    self, ClosePane, CloseTab, CopyFullPath, CopySelected, CursorDown, CursorUp, CutSelected,
    DeleteSelected, DismissOverlay, DuplicateTab, FocusFilter, FocusPathBar, NavBack, NavForward,
    NavUp, NewFolder, NewTab, NextPane, NextTab, OpenColorCustomizer, OpenSelected, OpenSettings,
    OpenShortcuts, PasteFiles, PermanentDelete, PrevTab, Refresh, RenameSelected, SHELL_CONTEXT,
    SelectAll, SplitDown, SplitRight, ToggleHidden, ToggleSidebar, ToggleThemeMode,
    TreeCollapseOrParent, TreeExpandOrOpen, Undo, ViewDetails, ViewExtraLargeIcons,
    ViewLargeIcons, ViewList, ViewMediumIcons, ViewTree,
};
use crate::layout::{DockZone, LayoutNode, PaneId, SplitAxis, TabId};
use crate::motion::{self, AnimTrack, CurveKind};
use crate::pane::{KernelMsg, PaneState, TabLocation, TabState, ViewMode};
use crate::sys::{self, DriveInfo, PlaceItem};
use crate::theme::{self, M3Scheme, state_hover, state_pressed};
use crate::widgets::{DrawerDirection, drawer_shell, m3_keycap, r};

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
    scheme: M3Scheme,
    round_corners: bool,
}

impl Render for DragTabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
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
            )
    }
}

/// Payload carried when dragging one or more files/folders.
#[derive(Clone, Debug)]
pub struct DragFilesPayload {
    /// Full local paths being dragged.
    pub paths: Vec<PathBuf>,
    /// Display label for the first item.
    pub label: SharedString,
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
    /// Active theme scheme.
    pub scheme: M3Scheme,
    /// Rounded corner preference.
    pub round_corners: bool,
}

impl Render for DragFilesGhost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if cx.has_global::<DraggingFilesOutside>() {
            return div().into_any_element();
        }
        div()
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
            .child(
                svg()
                    .path(Icon::Folder.path())
                    .size(px(15.0))
                    .text_color(self.scheme.primary),
            )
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
}

/// Tracks the vertical shared sliding pill inside one sidebar section.
#[derive(Clone, Debug)]
pub struct GroupPillState {
    /// Currently selected row index inside the visible group.
    pub active_idx: Option<usize>,
    /// Animated Y offset in pixels inside the group container.
    pub y: AnimTrack,
    /// Previous frame Y offset for velocity calculation.
    pub prev_y: f32,
    /// Instantaneous vertical velocity in px/s (for M3 indicator dot stretch).
    pub vel: f32,
    /// Measured top coordinate of the group's inner items container.
    pub container_top: Rc<Cell<f32>>,
    /// Measured window-space bounds of each item inside the group.
    pub item_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Measured height of the active item (`0.0` until first paint).
    pub h: f32,
}

impl GroupPillState {
    fn new() -> Self {
        Self {
            active_idx: None,
            y: AnimTrack::settled(0.0),
            prev_y: 0.0,
            vel: 0.0,
            container_top: Rc::new(Cell::new(0.0)),
            item_bounds: Rc::new(RefCell::new(HashMap::new())),
            h: 0.0,
        }
    }

    fn sync(&mut self, next_idx: Option<usize>, fallback_stride_px: f32) {
        if let Some(idx) = next_idx {
            let measured = self.item_bounds.borrow().get(&idx).copied();
            let c_top = self.container_top.get();
            let target_y = if let Some(b) = measured
                && c_top > 0.0
            {
                self.h = f32::from(b.size.height);
                (f32::from(b.top()) - c_top).max(0.0)
            } else {
                idx as f32 * fallback_stride_px
            };
            if self.active_idx.is_none() {
                self.y.snap(target_y);
                self.prev_y = target_y;
                self.vel = 0.0;
            } else {
                self.y.set_target(target_y, 260, CurveKind::EmphasizedDecelerate);
            }
        }
        self.active_idx = next_idx;
    }

    fn tick_with_dt(&mut self, now: Instant, dt_secs: f32) -> bool {
        let running = self.y.tick(now);
        let cur = self.y.value();
        if running && dt_secs > 0.0005 {
            let inst_vel = (cur - self.prev_y) / dt_secs;
            self.vel = self.vel * 0.45 + inst_vel * 0.55;
        } else {
            self.vel = 0.0;
        }
        self.prev_y = cur;
        running
    }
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
    /// Settings modal open/retract animation track.
    pub settings_anim: AnimTrack,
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
    /// Context menu pop-in/retract animation track.
    pub context_menu_anim: AnimTrack,
    /// Context submenu pop-in animation track.
    pub submenu_anim: AnimTrack,
    /// Sidebar Recents shared sliding pill state.
    pub sb_recents_pill: GroupPillState,
    /// Sidebar Bookmarks shared sliding pill state.
    pub sb_bookmarks_pill: GroupPillState,
    /// Sidebar Storage shared sliding pill state.
    pub sb_storage_pill: GroupPillState,
    /// Sidebar Places shared sliding pill state.
    pub sb_places_pill: GroupPillState,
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
    /// Queue of image paths requested during `render_icon_grid` to decode on background threads.
    pub thumb_queue: Rc<RefCell<Vec<PathBuf>>>,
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
    /// Inline rename text input.
    pub rename_input: Entity<TextInput>,
    /// Active double-click breadcrumb path popup.
    pub path_popup: Option<PathPopupState>,
    /// Path popup open/retract animation track.
    pub path_popup_anim: AnimTrack,
    /// Editable path input inside `path_popup`.
    pub path_popup_input: Entity<TextInput>,
    /// Cached `is_dir` status for bookmarked paths (populated off-thread).
    pub bookmark_is_dir: HashMap<PathBuf, bool>,
    /// Monotonic context menu query generation.
    pub menu_gen: u64,
    /// Stack of reversible file operations (`Ctrl+Z`).
    pub undo_stack: Vec<UndoAction>,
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

        let (kernel_tx, kernel_rx) = flume::unbounded::<KernelMsg>();
        let fs: Arc<dyn Fs> = Arc::new(RealFs);

        let sidebar_filter_input = cx.new(|cx| TextInput::new("过滤快速访问...", cx));
        let settings_search_input = cx.new(|cx| TextInput::new("搜索设置、颜色或快捷键...", cx));
        let rename_input = cx.new(|cx| TextInput::new("输入新名称...", cx));
        let path_popup_input = cx.new(|cx| TextInput::new("输入路径并回车...", cx));
        let hex_input = cx.new(|cx| {
            let mut input = TextInput::new("#0095D5", cx);
            input.set_text(theme::rgb_to_hex(config.seed_color), cx);
            input
        });

        cx.subscribe(&rename_input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Confirm => {
                this.commit_rename(cx);
            }
            InputEvent::Cancel => {
                this.renaming = None;
                cx.notify();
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
                    this.navigate_pane(pid, TabLocation::Folder(PathBuf::from(raw)), NavKind::New, cx);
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

        let sidebar_open = config.sidebar_open;

        Self {
            config,
            scheme,
            focus_handle,
            fs,
            kernel_tx,
            layout: LayoutNode::Leaf(first_pane_id),
            split_bounds: Rc::new(RefCell::new(HashMap::new())),
            panes,
            active_pane: first_pane_id,
            next_id: 3,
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
            settings_anim: AnimTrack::settled(0.0),
            recording_cmd: None,
            dragging_tab: None,
            dock_anim: AnimTrack::settled(0.0),
            hovered_dock: None,
            hovered_pane_for_dock: None,
            drive_row_bounds: Rc::new(RefCell::new(HashMap::new())),
            divider_drag: None,
            hover_tip: None,
            context_menu: None,
            context_menu_anim: AnimTrack::settled(0.0),
            submenu_anim: AnimTrack::settled(0.0),
            sb_recents_pill: GroupPillState::new(),
            sb_bookmarks_pill: GroupPillState::new(),
            sb_storage_pill: GroupPillState::new(),
            sb_places_pill: GroupPillState::new(),
            settings_tab_pill: AnimTrack::settled(0.0),
            settings_content_anim: AnimTrack::settled(1.0),
            settings_slide_dir: 1.0,
            switch_anims: HashMap::new(),
            slider_anims: HashMap::new(),
            window_enter_anim: AnimTrack::from_to(0.0, 1.0, 320, CurveKind::EmphasizedDecelerate),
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
            ctx_scroll: ScrollHandle::new(),
            ctx_scroll_anim: AnimTrack::settled(0.0),
            ctx_scroll_target: 0.0,
            col_resize: None,
            file_clipboard: None,
            renaming: None,
            rename_input,
            path_popup: None,
            path_popup_anim: AnimTrack::settled(0.0),
            path_popup_input,
            bookmark_is_dir: HashMap::new(),
            menu_gen: 0,
            undo_stack: Vec::new(),
        }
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

        let tab = TabState::new(tab_id, pane_id, location, fs, tx, show_hidden);
        PaneState {
            id: pane_id,
            tabs: vec![tab],
            active_tab: 0,
            filter_input,
            path_input,
            editing_path: false,
            view_menu_open: false,
            view_popup_anim: AnimTrack::settled(0.0),
            folder_menu_anim: AnimTrack::settled(0.0),
            enter_anim: if animate_enter {
                AnimTrack::from_to(0.0, 1.0, 320, CurveKind::EmphasizedDecelerate)
            } else {
                AnimTrack::settled(1.0)
            },
            enter_from,
            tab_bounds: Rc::new(RefCell::new(HashMap::new())),
            tab_strip_left: Rc::new(Cell::new(0.0)),
            crumb_bounds: Rc::new(RefCell::new(HashMap::new())),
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

    /// Returns the animated `0.0..=1.0` value for an M3 Switch.
    pub fn switch_anim_val(&self, id: &'static str, checked: bool) -> f32 {
        self.switch_anims
            .get(id)
            .map_or(if checked { 1.0 } else { 0.0 }, AnimTrack::value)
    }

    /// Animates an M3 Switch toward `checked` along the Emphasized curve.
    pub fn animate_switch(&mut self, id: &'static str, checked: bool) {
        let target = if checked { 1.0 } else { 0.0 };
        let start = if checked { 0.0 } else { 1.0 };
        let track = self
            .switch_anims
            .entry(id)
            .or_insert_with(|| AnimTrack::settled(start));
        track.set_target(target, 220, CurveKind::EmphasizedDecelerate);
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
            TabLocation::ThisPc => None,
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
                                format!("{prefix}\\{}", e.name)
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
                pane.tab_pill_x
                    .set_target(target_x, 260, CurveKind::EmphasizedDecelerate);
                pane.tab_pill_w
                    .set_target(target_w, 260, CurveKind::EmphasizedDecelerate);
                pane.last_pill_tab = Some(active_id);
            }
        }
    }

    fn sync_sidebar_pills(&mut self) {
        let scale = self.ui_scale();
        let nav_stride = 34.0 * scale + 2.0;
        let drive_stride = 46.0 * scale + 2.0;
        let query = self.sidebar_filter.trim().to_ascii_lowercase();
        let active_loc = self
            .panes
            .get(&self.active_pane)
            .and_then(|p| p.active())
            .map(|t| t.location.clone());

        let matches_query =
            |text: &str| -> bool { query.is_empty() || text.to_ascii_lowercase().contains(&query) };

        let recents_idx = active_loc.as_ref().and_then(|cur| {
            self.config
                .recents
                .iter()
                .filter(|p| {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.to_string_lossy().into_owned());
                    matches_query(&name)
                })
                .take(6)
                .position(|p| *cur == TabLocation::Folder(p.clone()))
        });
        self.sb_recents_pill.sync(recents_idx, nav_stride);

        let bookmarks_idx = active_loc.as_ref().and_then(|cur| {
            self.config
                .bookmarks
                .iter()
                .filter(|p| {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.to_string_lossy().into_owned());
                    matches_query(&name)
                })
                .position(|p| *cur == TabLocation::Folder(p.clone()))
        });
        self.sb_bookmarks_pill.sync(bookmarks_idx, nav_stride);

        let storage_idx = active_loc.as_ref().and_then(|cur| {
            self.drives
                .iter()
                .filter(|d| matches_query(&d.display_title()))
                .position(|d| *cur == TabLocation::Folder(d.root.clone()))
        });
        self.sb_storage_pill.sync(storage_idx, drive_stride);

        let places_idx = active_loc.as_ref().and_then(|cur| {
            self.places
                .iter()
                .filter(|p| matches_query(&p.name))
                .position(|p| {
                    let loc = match &p.path {
                        Some(path) => TabLocation::Folder(path.clone()),
                        None => TabLocation::ThisPc,
                    };
                    *cur == loc
                })
        });
        self.sb_places_pill.sync(places_idx, nav_stride);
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
        self.sync_sidebar_pills();
        self.sync_focus_morphs(window, cx);

        let now = Instant::now();
        let mut active = false;
        active |= self.window_enter_anim.tick(now);
        active |= self.sidebar_anim.tick(now);
        active |= self.sec_recents_anim.tick(now);
        active |= self.sec_bookmarks_anim.tick(now);
        active |= self.sec_storage_anim.tick(now);
        active |= self.sec_places_anim.tick(now);
        active |= self.dock_anim.tick(now);
        active |= self.settings_anim.tick(now);
        active |= self.context_menu_anim.tick(now);
        active |= self.submenu_anim.tick(now);
        active |= self.path_popup_anim.tick(now);
        let dt_secs = 1.0 / 60.0;
        active |= self.sb_recents_pill.tick_with_dt(now, dt_secs);
        active |= self.sb_bookmarks_pill.tick_with_dt(now, dt_secs);
        active |= self.sb_storage_pill.tick_with_dt(now, dt_secs);
        active |= self.sb_places_pill.tick_with_dt(now, dt_secs);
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
            active |= pane.view_popup_anim.tick(now);
            active |= pane.folder_menu_anim.tick(now);
            active |= pane.enter_anim.tick(now);
            active |= pane.tab_pill_x.tick(now);
            active |= pane.tab_pill_w.tick(now);
            active |= pane.filter_morph.tick(now);
            active |= pane.path_morph.tick(now);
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
        if let Some(m) = &mut self.context_menu
            && let Some(deadline) = m.submenu_close_at
        {
            if m.menu_hovered || m.submenu_hovered {
                m.submenu_close_at = None;
            } else if now >= deadline {
                m.submenu_close_at = None;
                m.open_submenu = None;
            } else {
                active = true;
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
        }
        self.active_pane = pane_id;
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
            filter_ent.update(cx, |ti, cx| ti.set_text("", cx));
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
            let filter_ent = pane.filter_input.clone();
            filter_ent.update(cx, |ti, cx| ti.set_text("", cx));
        }
        self.active_pane = pane_id;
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
        let filter_text = pane
            .active()
            .map(|t| t.filter_text.clone())
            .unwrap_or_default();
        let filter_ent = pane.filter_input.clone();
        filter_ent.update(cx, |ti, cx| ti.set_text(filter_text, cx));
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
        cx.notify();
    }

    /// Switches view mode on the active tab of `pane_id`.
    pub fn set_view_mode(&mut self, pane_id: PaneId, mode: ViewMode, cx: &mut Context<Self>) {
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

    /// Opens Settings modal on `tab` with smooth pop-in animation.
    pub fn open_settings_modal(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = OverlayState::Settings(tab);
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

    /// Closes Settings modal smoothly via Emphasized Accelerate retract.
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

        self.ctx_scroll.set_offset(point(px(0.0), px(0.0)));
        self.ctx_scroll_anim.snap(0.0);
        self.ctx_scroll_target = 0.0;
        self.submenu_anim = AnimTrack::settled(0.0);
        self.context_menu = Some(ContextMenuState {
            pos,
            target,
            shell_menu: None,
            icon_images: Vec::new(),
            shell_loading: query_arg.is_some(),
            menu_gen: gen_id,
            open_submenu: None,
            submenu_row_bounds: Rc::new(RefCell::new(HashMap::new())),
            menu_hovered: false,
            submenu_hovered: false,
            submenu_close_at: None,
        });
        self.context_menu_anim =
            AnimTrack::from_to(0.0, 1.0, 220, CurveKind::EmphasizedDecelerate);

        if let Some((paths, is_bg)) = query_arg {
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
        if let Some(m) = &mut self.context_menu
            && let Some(sm) = m.shell_menu.take()
        {
            sys::shell_menu_release(sm.session);
        }
    }

    /// Closes all transient popups and returns focus to `PilotShell` (commits active rename).
    pub fn dismiss_popups_and_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for pane in self.panes.values_mut() {
            pane.editing_path = false;
            pane.view_popup_anim.close();
            pane.folder_menu_anim.close();
        }
        self.commit_rename(cx);
        self.path_popup_anim.close();
        self.close_context_menu();
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn push_undo(&mut self, action: UndoAction) {
        self.undo_stack.push(action);
        if self.undo_stack.len() > 50 {
            let excess = self.undo_stack.len() - 50;
            self.undo_stack.drain(0..excess);
        }
    }

    /// Commits any active inline rename and records an undo entry on success.
    pub fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(st) = self.renaming.take() else {
            return;
        };
        let new_name = self.rename_input.read(cx).text().trim().to_owned();
        if new_name.is_empty()
            || st
                .path
                .file_name()
                .is_some_and(|n| n.to_string_lossy() == new_name)
        {
            cx.notify();
            return;
        }
        let pane_id = st.pane_id;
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
            if let Err(err) = res {
                log::warn!("undo_last_action failed: {err}");
            }
            let _ = this.update(cx, |shell, cx| {
                let refresh_targets: Vec<(PaneId, TabLocation)> = shell
                    .panes
                    .iter()
                    .filter_map(|(&pid, p)| {
                        p.active().and_then(|t| match &t.location {
                            TabLocation::Folder(_) => Some((pid, t.location.clone())),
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

    /// Begins inline rename for the first selected entry in `pane_id`.
    pub fn start_rename(&mut self, pane_id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let target = {
            let Some(pane) = self.panes.get(&pane_id) else {
                return;
            };
            let Some(tab) = pane.active() else {
                return;
            };
            let TabLocation::Folder(root) = &tab.location else {
                return;
            };
            tab.selected.iter().next().map(|rel| {
                let leaf = arke_core::tree::leaf(rel.as_ref()).to_owned();
                (root.join(rel.as_ref()), Arc::clone(rel), leaf)
            })
        };
        if let Some((path, rel_name, leaf)) = target {
            self.renaming = Some(RenameState {
                pane_id,
                path,
                rel_name,
            });
            let ent = self.rename_input.clone();
            ent.update(cx, |ti, cx| {
                ti.set_text(leaf, cx);
                ti.select_all_text(cx);
            });
            ent.read(cx).focus_handle(cx).focus(window, cx);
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
                    Ok(()) => {
                        if is_cut {
                            let pairs: Vec<(PathBuf, PathBuf)> = sources
                                .into_iter()
                                .filter_map(|src| {
                                    let name = src.file_name()?.to_owned();
                                    let dst = dest_dir.join(name);
                                    Some((src, dst))
                                })
                                .collect();
                            if !pairs.is_empty() {
                                shell.push_undo(UndoAction::Move { pairs });
                            }
                        } else {
                            let created: Vec<PathBuf> = sources
                                .into_iter()
                                .filter_map(|src| {
                                    let name = src.file_name()?.to_owned();
                                    Some(dest_dir.join(name))
                                })
                                .collect();
                            if !created.is_empty() {
                                shell.push_undo(UndoAction::Copy { created });
                            }
                        }
                    }
                    Err(err) => {
                        log::warn!("paste failed: {err}");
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
                tab.recompute_filter();
            }
            tab.selected.clear();
            tab.selected.insert(Arc::clone(&rel_name));
            tab.cursor = Some(0);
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
        });
        self.path_popup_anim =
            AnimTrack::from_to(0.0, 1.0, 240, CurveKind::EmphasizedDecelerate);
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
        if self.dragging_tab.is_some() && !cx.has_active_drag() {
            self.dragging_tab = None;
            self.hovered_dock = None;
            self.hovered_pane_for_dock = None;
            self.dock_anim.close();
        }
        self.drain_thumb_queue(cx);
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
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if let Some(drag) = this.divider_drag {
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
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| {
                    this.divider_drag = None;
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
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &PrevTab, _, cx| {
                if let Some(pane) = this.panes.get_mut(&this.active_pane)
                    && !pane.tabs.is_empty()
                {
                    pane.active_tab = (pane.active_tab + pane.tabs.len() - 1) % pane.tabs.len();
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
                this.config.show_hidden = !this.config.show_hidden;
                this.config.save();
                let show_hidden = this.config.show_hidden;
                for pane in this.panes.values_mut() {
                    for tab in &mut pane.tabs {
                        let loc = tab.location.clone();
                        tab.navigate(loc, NavKind::Refresh, show_hidden);
                    }
                }
                cx.notify();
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
                if let Some(pane) = this.panes.get_mut(&this.active_pane)
                    && let Some(tab) = pane.active_mut()
                {
                    let all: HashSet<Arc<str>> =
                        tab.base_entries().iter().map(|e| Arc::clone(&e.name)).collect();
                    tab.selected = all;
                    cx.notify();
                }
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
            .on_action(cx.listener(|this, _: &CopyFullPath, _, cx| {
                this.copy_full_path_in_pane(this.active_pane, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorUp, _, cx| {
                this.move_cursor(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &CursorDown, _, cx| {
                this.move_cursor(1, cx);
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
                    this.renaming = None;
                    this.focus_handle.focus(window, cx);
                } else if this.overlay != OverlayState::None {
                    this.close_settings_modal(window, cx);
                    return;
                } else {
                    this.dismiss_popups_and_blur(window, cx);
                    return;
                }
                cx.notify();
            }));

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
                            .child(self.render_layout(&self.layout, cx))
                            .when(self.dragging_tab.is_some() && self.dock_anim.is_visible(), |d| {
                                d.child(self.render_global_dock_wings(cx))
                            }),
                    ),
            );

        if let Some(tip) = &self.hover_tip
            && self.config.show_tooltips
        {
            root = root.child(self.render_hover_tip(tip, window));
        }

        if self.path_popup.is_some() && self.path_popup_anim.is_visible() {
            root = root.child(self.render_path_popup(window, cx));
        }

        if let Some(menu) = &self.context_menu
            && self.context_menu_anim.is_visible()
        {
            root = root.child(self.render_context_menu(menu, window, cx));
        }

        if let OverlayState::Settings(tab) = self.overlay
            && self.settings_anim.is_visible()
        {
            root = root.child(self.render_settings_modal(tab, cx));
        }

        root.children(self.render_file_drag_out_watch(cx))
    }
}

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
                            TabLocation::Folder(_) => Some((pid, t.location.clone())),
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
                    Ok(()) => {
                        if is_move {
                            let pairs: Vec<(PathBuf, PathBuf)> = valid
                                .into_iter()
                                .filter_map(|src| {
                                    let name = src.file_name()?.to_owned();
                                    Some((src, dest_dir.join(name)))
                                })
                                .collect();
                            if !pairs.is_empty() {
                                shell.push_undo(UndoAction::Move { pairs });
                            }
                        } else {
                            let created: Vec<PathBuf> = valid
                                .into_iter()
                                .filter_map(|src| Some(dest_dir.join(src.file_name()?)))
                                .collect();
                            if !created.is_empty() {
                                shell.push_undo(UndoAction::Copy { created });
                            }
                        }
                    }
                    Err(err) => log::warn!("drop_files_into_dir failed: {err}"),
                }
                let refresh_targets: Vec<(PaneId, TabLocation)> = shell
                    .panes
                    .iter()
                    .filter_map(|(&pid, p)| {
                        p.active().and_then(|t| match &t.location {
                            TabLocation::Folder(_) => Some((pid, t.location.clone())),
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

    fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(pane) = self.panes.get_mut(&self.active_pane) else {
            return;
        };
        let Some(tab) = pane.active_mut() else {
            return;
        };
        if matches!(tab.location, TabLocation::ThisPc) {
            return;
        }
        let entries_len = if tab.view_mode == ViewMode::Tree {
            let base = tab.filtered_entries.clone();
            let top = base.as_deref().unwrap_or(&tab.model.entries);
            tab.tree.flat(top).entries.len()
        } else {
            tab.base_entries().len()
        };
        if entries_len == 0 {
            return;
        }
        let next = match tab.cursor {
            None => 0,
            Some(cur) => {
                (cur.cast_signed() + delta).clamp(0, entries_len.cast_signed() - 1) as usize
            }
        };
        tab.cursor = Some(next);
        tab.list_scroll
            .scroll_to_item(next, gpui::ScrollStrategy::Nearest);
        let name = if tab.view_mode == ViewMode::Tree {
            let base = tab.filtered_entries.clone();
            let top = base.as_deref().unwrap_or(&tab.model.entries);
            tab.tree
                .flat(top)
                .entries
                .get(next)
                .map(|e| Arc::clone(&e.name))
        } else {
            tab.base_entries().get(next).map(|e| Arc::clone(&e.name))
        };
        if let Some(n) = name {
            tab.selected.clear();
            tab.selected.insert(n);
        }
        cx.notify();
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
                sys::open_file(path);
            }
        }
    }

    fn drain_thumb_queue(&mut self, cx: &mut Context<Self>) {
        let queued: Vec<PathBuf> = self.thumb_queue.borrow_mut().drain(..).collect();
        if queued.is_empty() {
            return;
        }
        if self.thumb_cache.len() > 256 {
            self.thumb_cache.clear();
        }
        for path in queued {
            if self.thumb_cache.contains_key(&path) {
                continue;
            }
            self.thumb_cache.insert(path.clone(), None);
            let p_bg = path.clone();
            cx.spawn(async move |this, cx| {
                let decoded = cx
                    .background_executor()
                    .spawn(async move {
                        let dyn_img = image::open(&p_bg).ok()?;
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
        let top_px = f32::from(menu.pos.y).min((f32::from(vp.height) - 420.0 * scale).max(8.0));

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
                    {
                        m.open_submenu = None;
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

        if let ContextMenuTarget::Entry {
            path,
            is_dir: false,
            ..
        } = &menu.target
        {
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
                            this.submenu_anim = AnimTrack::from_to(
                                0.0,
                                1.0,
                                220,
                                CurveKind::EmphasizedDecelerate,
                            );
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

        let max_scroll_h = 360.0 * scale;
        let list_content_h = (rows.len().max(1) as f32) * (row_h + 2.0);
        let scroll_area_h = list_content_h.min(max_scroll_h);
        let est_h = scroll_area_h + if quick_bar.is_some() { 54.0 * scale } else { 16.0 };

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
            let wrap_left = if open_left {
                (left_px - sub_w - gap).max(8.0)
            } else {
                left_px + menu_w - overlap
            };
            let measured_top = menu
                .submenu_row_bounds
                .borrow()
                .get(&sub.index)
                .map(|b| f32::from(b.top()) - 6.0);
            let scroll_off = f32::from(self.ctx_scroll.offset().y);
            let raw_top = measured_top.unwrap_or(top_px + sub.anchor_y + scroll_off);
            let sub_top = raw_top.clamp(8.0, (f32::from(vp.height) - 260.0 * scale).max(8.0));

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
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .children(sub_rows)
                .into_any_element();

            let mut wrap = div()
                .id("pilot-context-submenu-wrap")
                .absolute()
                .left(px(wrap_left))
                .top(px(sub_top))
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
                }));
            if open_left {
                wrap = wrap.pr(px(gap + overlap));
            } else {
                wrap = wrap.pl(px(gap + overlap));
            }

            Some(
                wrap.child(drawer_shell(
                    sub_p,
                    sub_est_h,
                    DrawerDirection::Down,
                    round,
                    &scheme,
                    sub_card,
                ))
                .into_any_element(),
            )
        });

        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .left(px(left_px))
                    .top(px(top_px))
                    .child(drawer_shell(
                        progress,
                        est_h.min(430.0 * scale),
                        DrawerDirection::Down,
                        round,
                        &scheme,
                        card,
                    )),
            )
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
        let (dir_anim, top) = if anchor_y + est_h + 12.0 > vh && anchor_y > est_h + 24.0 {
            (DrawerDirection::Up, (anchor_y - 32.0 - est_h).max(12.0))
        } else {
            (
                DrawerDirection::Down,
                anchor_y.clamp(12.0, (vh - est_h - 12.0).max(12.0)),
            )
        };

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

        div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .child(drawer_shell(
                p,
                est_h,
                dir_anim,
                round,
                &scheme,
                card,
            ))
            .into_any_element()
    }
}
