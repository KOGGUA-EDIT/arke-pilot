//! Tab, pane group, and inline folder tree state backed by `arke_core`.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Component, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use arke_core::filter::filter_entries;
use arke_core::tree::{self as core_tree, Expansion, Flat};
use arke_core::{
    DeltaOutcome, DirModel, DirService, Entry, Fs, Gen, History, IoEvent, ListOptions, Location,
    NavKind, NavPage, SortColumn, SortSpec,
};
use arke_ui::text_input::TextInput;
use gpui::{
    Bounds, Entity, Pixels, ScrollHandle, ScrollStrategy, UniformListScrollHandle, point, px,
};

use crate::layout::{PaneId, TabId};
use crate::motion::{AnimTrack, CurveKind, SpringState};

/// Message delivered from background `DirService` threads to the UI loop.
#[derive(Debug)]
pub struct KernelMsg {
    /// Target pane group.
    pub pane_id: PaneId,
    /// Target tab.
    pub tab_id: TabId,
    /// `None` for the tab's root listing; `Some(rel_name)` for an expanded tree node.
    pub tree_node: Option<Arc<str>>,
    /// Core directory event.
    pub event: IoEvent,
}

/// Six-level view mode matching File Pilot's bottom-right view selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewMode {
    /// Multi-column details table.
    Details,
    /// Inline expandable folder tree.
    Tree,
    /// Compact single-column list.
    List,
    /// Medium icon grid.
    MediumIcons,
    /// Large icon grid.
    LargeIcons,
    /// Extra-large icon grid.
    ExtraLargeIcons,
}

impl ViewMode {
    /// Human-readable label for the status bar & popup.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Details => "详细信息",
            Self::Tree => "文件树",
            Self::List => "列表",
            Self::MediumIcons => "中图标",
            Self::LargeIcons => "大图标",
            Self::ExtraLargeIcons => "超大图标",
        }
    }

    /// Default zoom percentage associated with each mode.
    pub const fn default_zoom_pct(self) -> u8 {
        match self {
            Self::Details => 10,
            Self::Tree => 16,
            Self::List => 24,
            Self::MediumIcons => 47,
            Self::LargeIcons => 74,
            Self::ExtraLargeIcons => 100,
        }
    }

    /// Maps a slider zoom percentage `0..=100` to the corresponding view mode.
    pub const fn from_zoom_pct(pct: u8) -> Self {
        match pct {
            0..=13 => Self::Details,
            14..=20 => Self::Tree,
            21..=35 => Self::List,
            36..=60 => Self::MediumIcons,
            61..=85 => Self::LargeIcons,
            _ => Self::ExtraLargeIcons,
        }
    }

    /// Whether this mode renders an icon grid rather than rows.
    pub const fn is_grid(self) -> bool {
        matches!(
            self,
            Self::MediumIcons | Self::LargeIcons | Self::ExtraLargeIcons
        )
    }

    /// Tile/icon size in pixels for grid modes.
    pub const fn icon_px(self) -> f32 {
        match self {
            Self::MediumIcons => 52.0,
            Self::LargeIcons => 76.0,
            Self::ExtraLargeIcons => 104.0,
            _ => 18.0,
        }
    }

    /// Continuous smooth icon size in pixels from a zoom percentage (`35..=100`).
    pub fn icon_px_for_zoom(zoom_pct: f32) -> f32 {
        let t = ((zoom_pct - 35.0) / 65.0).clamp(0.0, 1.0);
        44.0 + t * 80.0
    }

    /// Continuous row/icon scale factor within list-style zoom ranges (`0..=35%`).
    pub fn row_scale_for_zoom(zoom_pct: f32) -> f32 {
        if zoom_pct <= 13.0 {
            0.88 + (zoom_pct / 13.0).clamp(0.0, 1.0) * 0.34
        } else if zoom_pct <= 20.0 {
            0.95 + ((zoom_pct - 13.0) / 7.0).clamp(0.0, 1.0) * 0.30
        } else if zoom_pct <= 35.0 {
            1.00 + ((zoom_pct - 20.0) / 15.0).clamp(0.0, 1.0) * 0.40
        } else {
            1.0
        }
    }
}

/// Sort column for the virtual "This PC" drive overview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveSortColumn {
    /// Drive letter / label.
    Name,
    /// Drive type (`本地磁盘`, etc.).
    Kind,
    /// Filesystem name (`NTFS`, `exFAT`, etc.).
    Fs,
    /// Free bytes available.
    Free,
    /// Total capacity in bytes.
    Total,
    /// Used percentage.
    UsedPct,
}

/// Returns `true` when `raw` refers to the virtual Trash location (`trash:/`, `回收站`, etc.).
pub fn is_trash_path_str(raw: &str) -> bool {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed == "回收站" {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower == "trash:" || lower.starts_with("trash:/")
}

/// Where a tab is currently navigated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabLocation {
    /// Virtual "This PC" overview showing mounted drives.
    ThisPc,
    /// Virtual aggregated FreeDesktop Trash view.
    Trash,
    /// A real filesystem folder.
    Folder(PathBuf),
}

impl TabLocation {
    /// Converts to `arke_core::Location` for history tracking.
    pub fn to_core(&self) -> Location {
        match self {
            Self::ThisPc => Location::Page(NavPage::Home),
            Self::Trash => Location::Folder(PathBuf::from("trash:/")),
            Self::Folder(p) => Location::Folder(p.clone()),
        }
    }

    /// Converts from `arke_core::Location`.
    pub fn from_core(loc: &Location) -> Self {
        match loc {
            Location::Page(_) => Self::ThisPc,
            Location::Folder(p) if p.to_str().is_some_and(is_trash_path_str) => Self::Trash,
            Location::Folder(p) => Self::Folder(p.clone()),
        }
    }
}

/// One expanded folder node inside [`InlineTree`].
pub struct TreeNode {
    /// Background listing service for this subfolder.
    pub service: DirService,
    /// Current sorted entries for this subfolder.
    pub model: DirModel,
}

/// Manages all expanded subfolders for a tab's `Tree` view.
pub struct InlineTree {
    nodes: HashMap<Arc<str>, TreeNode>,
    cached_flat: RefCell<Option<Rc<Flat>>>,
}

impl Default for InlineTree {
    fn default() -> Self {
        Self::new()
    }
}

impl InlineTree {
    /// Creates an empty tree state.
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            cached_flat: RefCell::new(None),
        }
    }

    /// Clears all expanded nodes (e.g. on folder navigation).
    pub fn clear(&mut self) {
        for (_, node) in self.nodes.drain() {
            node.service.cancel();
        }
        *self.cached_flat.borrow_mut() = None;
    }

    /// Marks the flattened cache dirty so the next read recomputes it.
    pub fn invalidate(&mut self) {
        *self.cached_flat.borrow_mut() = None;
    }

    /// Returns whether `rel_name` is currently expanded.
    pub fn is_expanded(&self, rel_name: &str) -> bool {
        self.nodes.contains_key(rel_name)
    }

    /// Returns the `Expansion` state of `rel_name` for read-only tree flattening.
    pub fn expansion_of(&self, rel_name: &str) -> Expansion<'_> {
        match self.nodes.get(rel_name) {
            None => Expansion::Collapsed,
            Some(node) if !node.model.complete && node.model.entries.is_empty() => {
                Expansion::Loading
            }
            Some(node) => Expansion::Open(&node.model.entries),
        }
    }

    /// Toggles expansion for `rel_name` inside `root_folder`.
    pub fn toggle(
        &mut self,
        rel_name: Arc<str>,
        root_folder: &PathBuf,
        fs: &Arc<dyn Fs>,
        pane_id: PaneId,
        tab_id: TabId,
        tx: &flume::Sender<KernelMsg>,
        opts: ListOptions,
    ) {
        if self.nodes.contains_key(&rel_name) {
            self.collapse(&rel_name);
        } else {
            self.expand(rel_name, root_folder, fs, pane_id, tab_id, tx, opts);
        }
    }

    /// Expands `rel_name` and starts background listing + watching.
    #[expect(clippy::too_many_arguments, reason = "spawns background DirService")]
    pub fn expand(
        &mut self,
        rel_name: Arc<str>,
        root_folder: &PathBuf,
        fs: &Arc<dyn Fs>,
        pane_id: PaneId,
        tab_id: TabId,
        tx: &flume::Sender<KernelMsg>,
        opts: ListOptions,
    ) {
        if self.nodes.contains_key(&rel_name) {
            return;
        }
        let full_path = root_folder.join(rel_name.as_ref());
        let tx_clone = tx.clone();
        let node_key = Arc::clone(&rel_name);
        let service = DirService::new(
            Arc::clone(fs),
            Arc::new(move |event| {
                let _ = tx_clone.send(KernelMsg {
                    pane_id,
                    tab_id,
                    tree_node: Some(Arc::clone(&node_key)),
                    event,
                });
            }),
        );
        let generation = service.navigate(full_path.clone(), opts);
        let model = DirModel::new(full_path, generation, opts.sort);
        self.nodes.insert(rel_name, TreeNode { service, model });
        *self.cached_flat.borrow_mut() = None;
    }

    /// Collapses `rel_name` and all its expanded descendants.
    pub fn collapse(&mut self, rel_name: &str) {
        let to_remove: Vec<Arc<str>> = self
            .nodes
            .keys()
            .filter(|k| k.as_ref() == rel_name || core_tree::is_within(k, rel_name))
            .cloned()
            .collect();
        for k in to_remove {
            if let Some(node) = self.nodes.remove(&k) {
                node.service.cancel();
            }
        }
        *self.cached_flat.borrow_mut() = None;
    }

    /// Applies an incoming `IoEvent` for a specific expanded `rel_name`.
    pub fn handle_event(&mut self, rel_name: &str, event: IoEvent) -> bool {
        let Some(node) = self.nodes.get_mut(rel_name) else {
            return false;
        };
        match event {
            IoEvent::Listing {
                generation,
                entries,
                sorted_by,
                complete,
                ..
            } if generation == node.model.generation => {
                node.model.set_snapshot(entries, sorted_by, complete);
                *self.cached_flat.borrow_mut() = None;
                true
            }
            IoEvent::Delta { generation, delta } if generation == node.model.generation => {
                if node.model.apply_delta(delta) == DeltaOutcome::NeedsRescan {
                    // Keep existing entries; user can refresh if massive external change happened.
                }
                *self.cached_flat.borrow_mut() = None;
                true
            }
            IoEvent::ListFailed { generation, .. } if generation == node.model.generation => {
                self.nodes.remove(rel_name);
                *self.cached_flat.borrow_mut() = None;
                true
            }
            _ => false,
        }
    }

    /// Re-sorts or relists all expanded nodes when the tab's sort/hidden options change.
    pub fn refresh_all(&mut self, opts: ListOptions) {
        for node in self.nodes.values_mut() {
            let path = node.model.path.clone();
            let generation = node.service.navigate(path, opts);
            node.model.generation = generation;
            node.model.complete = false;
        }
        *self.cached_flat.borrow_mut() = None;
    }

    /// Returns the cached or freshly flattened tree for `top` (shared via `Rc` with zero cloning).
    pub fn flat_cached(&self, top: &[Entry]) -> Rc<Flat> {
        if let Some(existing) = self.cached_flat.borrow().as_ref() {
            return Rc::clone(existing);
        }
        let computed = Rc::new(core_tree::flatten(top, |name| match self.nodes.get(name) {
            None => Expansion::Collapsed,
            Some(node) if !node.model.complete && node.model.entries.is_empty() => {
                Expansion::Loading
            }
            Some(node) => Expansion::Open(&node.model.entries),
        }));
        *self.cached_flat.borrow_mut() = Some(Rc::clone(&computed));
        computed
    }

    /// Returns the cached or freshly flattened tree for `top`.
    pub fn flat(&mut self, top: &[Entry]) -> Rc<Flat> {
        self.flat_cached(top)
    }
}

/// State of one folder tab inside a [`PaneState`].
pub struct TabState {
    /// Unique tab identifier.
    pub id: TabId,
    /// Current location (`ThisPc` or filesystem folder).
    pub location: TabLocation,
    /// Back/forward navigation history.
    pub history: History,
    /// Background listing and watching service.
    pub service: DirService,
    /// Current root directory model.
    pub model: DirModel,
    /// Inline folder tree state (used in `ViewMode::Tree`).
    pub tree: InlineTree,
    /// Active sort specification.
    pub sort: SortSpec,
    /// Active view mode.
    pub view_mode: ViewMode,
    /// Zoom slider percentage (`0..=100`).
    pub zoom_pct: u8,
    /// Animated zoom percentage for smooth icon scaling.
    pub visual_zoom: AnimTrack,
    /// Animation track for newly expanded inline tree children.
    pub tree_anim: AnimTrack,
    /// Per-folder `0° ↔ 90°` chevron rotation tracks in Tree view.
    pub chevron_anims: HashMap<Arc<str>, AnimTrack>,
    /// Prefix of the most recently expanded folder in Tree view.
    pub last_expanded_prefix: Option<Arc<str>>,
    /// Live filter text from the bottom filter box.
    pub filter_text: String,
    /// Whether live filter recursively searches subfolders.
    pub filter_subfolders: bool,
    /// Cached filtered entries when `filter_text` is non-empty.
    pub filtered_entries: Option<Vec<Entry>>,
    /// Cached recursive filtered entries when `filter_subfolders` is active.
    pub recursive_entries: Option<Vec<Entry>>,
    /// Generation counter to discard stale background recursive filter results.
    pub recursive_gen: u64,
    /// True while a background recursive filter walk is running.
    pub recursive_loading: bool,
    /// Selected row names (relative names in Tree mode, plain names otherwise).
    pub selected: HashSet<Arc<str>>,
    /// Anchor index for Shift+click and Shift+arrow range selection.
    pub selection_anchor: Option<usize>,
    /// Window-space bounds of rendered visible entries for marquee box selection.
    pub item_bounds: Rc<RefCell<HashMap<usize, (Arc<str>, Bounds<Pixels>)>>>,
    /// Keyboard cursor index in the visible list.
    pub cursor: Option<usize>,
    /// Error message if listing failed.
    pub error: Option<String>,
    /// True while initial listing is still running.
    pub loading: bool,
    /// Scroll handle for virtualized list.
    pub list_scroll: UniformListScrollHandle,
    /// Scroll handle for icon grid view.
    pub grid_scroll: ScrollHandle,
    /// Entry key temporarily pinned to index 0 (e.g. a newly created folder while naming).
    pub pinned_top_entry: Option<Arc<str>>,
    /// Generation of the most recent navigation request.
    pub pending_gen: Gen,
    /// True once initial listing has been triggered (or unnecessary, e.g. `ThisPc`).
    pub loaded: bool,
    /// Entrance animation track when a new tab is opened.
    pub enter_anim: AnimTrack,
    /// Emphasized smooth vertical scroll track for `list_scroll`.
    pub scroll_anim: AnimTrack,
    /// Target Y scroll offset (`<= 0.0`) for `scroll_anim`.
    pub scroll_target_y: f32,
    /// Horizontal slide offset animated when a preceding tab is closed.
    pub slide_x: AnimTrack,
    /// Selected drive row index when viewing `ThisPc`.
    pub selected_drive: Option<usize>,
    /// Active sort column when viewing `ThisPc`.
    pub drive_sort_col: DriveSortColumn,
    /// Ascending flag when viewing `ThisPc`.
    pub drive_sort_asc: bool,
    /// Retained deepest descendant path along the current branch (preserved when navigating up).
    pub trail_path: Option<PathBuf>,
    /// Cached total directory count in `base_entries()`.
    pub cached_total_dirs: usize,
    /// Cached total file count in `base_entries()`.
    pub cached_total_files: usize,
}

impl TabState {
    /// Creates a new tab and immediately starts listing `location` (unless `ThisPc`).
    #[expect(clippy::too_many_arguments, reason = "constructs tab with service")]
    pub fn new(
        id: TabId,
        pane_id: PaneId,
        location: TabLocation,
        fs: &Arc<dyn Fs>,
        tx: &flume::Sender<KernelMsg>,
        show_hidden: bool,
    ) -> Self {
        Self::new_with_load(id, pane_id, location, fs, tx, show_hidden, true, true)
    }

    /// Creates a new tab, optionally deferring directory listing until the tab becomes active.
    #[expect(clippy::too_many_arguments, reason = "constructs tab with service and load options")]
    pub fn new_with_load(
        id: TabId,
        pane_id: PaneId,
        location: TabLocation,
        fs: &Arc<dyn Fs>,
        tx: &flume::Sender<KernelMsg>,
        show_hidden: bool,
        load_now: bool,
        animate_enter: bool,
    ) -> Self {
        let tx_clone = tx.clone();
        let service = DirService::new(
            Arc::clone(fs),
            Arc::new(move |event| {
                let _ = tx_clone.send(KernelMsg {
                    pane_id,
                    tab_id: id,
                    tree_node: None,
                    event,
                });
            }),
        );
        let sort = SortSpec {
            column: SortColumn::Name,
            ascending: true,
            mixed: false,
            always_first: false,
            then: [None, None],
            sections: None,
        };
        let initial_model_path = match &location {
            TabLocation::Folder(p) => p.clone(),
            TabLocation::ThisPc | TabLocation::Trash => PathBuf::new(),
        };
        let mut tab = Self {
            id,
            location: location.clone(),
            history: History::default(),
            service,
            model: DirModel::new(initial_model_path, 0, sort),
            tree: InlineTree::new(),
            sort,
            view_mode: ViewMode::Details,
            zoom_pct: ViewMode::Details.default_zoom_pct(),
            visual_zoom: AnimTrack::settled(f32::from(ViewMode::Details.default_zoom_pct())),
            tree_anim: AnimTrack::settled(1.0),
            chevron_anims: HashMap::new(),
            last_expanded_prefix: None,
            filter_text: String::new(),
            filter_subfolders: false,
            filtered_entries: None,
            recursive_entries: None,
            recursive_gen: 0,
            recursive_loading: false,
            selected: HashSet::new(),
            selection_anchor: None,
            item_bounds: Rc::new(RefCell::new(HashMap::new())),
            cursor: None,
            error: None,
            loading: false,
            list_scroll: UniformListScrollHandle::new(),
            grid_scroll: ScrollHandle::new(),
            pinned_top_entry: None,
            pending_gen: 0,
            loaded: matches!(location, TabLocation::ThisPc | TabLocation::Trash),
            enter_anim: if animate_enter {
                AnimTrack::from_to(0.0, 1.0, 260, CurveKind::EmphasizedDecelerate)
            } else {
                AnimTrack::settled(1.0)
            },
            scroll_anim: AnimTrack::settled(0.0),
            scroll_target_y: 0.0,
            slide_x: AnimTrack::settled(0.0),
            selected_drive: None,
            drive_sort_col: DriveSortColumn::Name,
            drive_sort_asc: true,
            trail_path: None,
            cached_total_dirs: 0,
            cached_total_files: 0,
        };
        if load_now {
            tab.navigate(location, NavKind::New, show_hidden);
        }
        tab
    }

    /// Triggers the initial directory listing if this tab was created lazily.
    pub fn ensure_loaded(&mut self, show_hidden: bool) {
        if self.loaded {
            return;
        }
        let loc = self.location.clone();
        self.navigate(loc, NavKind::Refresh, show_hidden);
    }

    /// Rebinds this tab's `DirService` sink when moved to another `PaneId`.
    pub fn rebind_pane(&mut self, new_pane_id: PaneId, fs: &Arc<dyn Fs>, tx: &flume::Sender<KernelMsg>, show_hidden: bool) {
        self.service.cancel();
        self.tree.clear();
        self.chevron_anims.clear();
        let tx_clone = tx.clone();
        let tab_id = self.id;
        self.service = DirService::new(
            Arc::clone(fs),
            Arc::new(move |event| {
                let _ = tx_clone.send(KernelMsg {
                    pane_id: new_pane_id,
                    tab_id,
                    tree_node: None,
                    event,
                });
            }),
        );
        if let TabLocation::Folder(path) = &self.location {
            let opts = self.list_options(show_hidden);
            let generation = self.service.navigate(path.clone(), opts);
            self.pending_gen = generation;
            self.model = DirModel::new(path.clone(), generation, self.sort);
            self.loading = true;
            self.loaded = true;
        } else {
            self.loaded = true;
        }
    }

    /// Returns the `ListOptions` for this tab.
    pub const fn list_options(&self, show_hidden: bool) -> ListOptions {
        ListOptions {
            sort: self.sort,
            show_hidden,
            watch: true,
            follow_shortcut: true,
        }
    }

    /// Navigates this tab to `target`.
    pub fn navigate(&mut self, target: TabLocation, kind: NavKind, show_hidden: bool) {
        self.loaded = true;
        let prev = self.location.to_core();
        let next = target.to_core();
        let is_same_refresh = kind == NavKind::Refresh && prev == next;
        if kind != NavKind::Refresh && prev != next {
            self.history.commit(kind, Some(prev), &next);
        }
        self.location = target.clone();
        self.error = None;
        if !is_same_refresh {
            self.tree.clear();
            self.chevron_anims.clear();
            self.selected.clear();
            self.selection_anchor = None;
            self.item_bounds.borrow_mut().clear();
            self.cursor = None;
            self.filter_text.clear();
            self.filtered_entries = None;
            self.recursive_entries = None;
            self.recursive_loading = false;
            self.recursive_gen = self.recursive_gen.wrapping_add(1);
            self.scroll_anim.snap(0.0);
            self.scroll_target_y = 0.0;
            self.pinned_top_entry = None;
            self.grid_scroll.set_offset(point(px(0.0), px(0.0)));
        }

        if kind != NavKind::Refresh {
            match &target {
                TabLocation::Folder(path) => {
                    let keep_trail = self
                        .trail_path
                        .as_ref()
                        .is_some_and(|tp| tp.starts_with(path));
                    if !keep_trail {
                        self.trail_path = Some(path.clone());
                    }
                }
                TabLocation::ThisPc | TabLocation::Trash => {}
            }
        }

        match target {
            TabLocation::ThisPc | TabLocation::Trash => {
                self.service.cancel();
                self.pending_gen = 0;
                self.loading = false;
                self.model = DirModel::new(PathBuf::new(), 0, self.sort);
                self.recompute_counts();
            }
            TabLocation::Folder(path) => {
                let opts = self.list_options(show_hidden);
                let generation = self.service.navigate(path.clone(), opts);
                self.pending_gen = generation;
                self.loading = true;
                if is_same_refresh {
                    self.model.generation = generation;
                    self.model.complete = false;
                    self.tree.refresh_all(opts);
                } else {
                    self.model = DirModel::new(path, generation, self.sort);
                }
            }
        }
    }

    /// Updates filter text and recomputes `filtered_entries`.
    pub fn set_filter(&mut self, query: String) {
        self.filter_text = query;
        self.recompute_filter();
    }

    /// Recomputes `filtered_entries` against the current `model.entries`.
    pub fn recompute_filter(&mut self) {
        if self.filter_text.trim().is_empty() {
            self.filtered_entries = None;
        } else {
            self.filtered_entries = filter_entries(&self.model.entries, &self.filter_text);
        }
        self.apply_pinned_top();
        self.tree.invalidate();
        self.recompute_counts();
    }

    /// Moves `pinned_top_entry` (if set) to index 0 in the active entry lists so a newly created
    /// folder stays at the top while being named regardless of sort order or filter.
    pub fn apply_pinned_top(&mut self) {
        let Some(ref pin) = self.pinned_top_entry else {
            return;
        };
        if let Some(pos) = self.model.entries.iter().position(|e| e.name.as_ref() == pin.as_ref())
            && pos > 0
        {
            let entries = Arc::make_mut(&mut self.model.entries);
            let item = entries.remove(pos);
            entries.insert(0, item);
        }
        let top_entry = self
            .model
            .entries
            .first()
            .filter(|e| e.name.as_ref() == pin.as_ref())
            .cloned();
        if let Some(ref mut filtered) = self.filtered_entries {
            pin_entry_to_top(filtered, pin, top_entry.as_ref());
        }
        if let Some(ref mut rec) = self.recursive_entries {
            pin_entry_to_top(rec, pin, top_entry.as_ref());
        }
    }

    /// Scrolls both list and icon-grid views to the top immediately.
    pub fn scroll_to_top(&mut self) {
        self.scroll_anim.snap(0.0);
        self.scroll_target_y = 0.0;
        self.list_scroll.scroll_to_item(0, ScrollStrategy::Top);
        let base = self.list_scroll.0.borrow().base_handle.clone();
        base.set_offset(point(px(0.0), px(0.0)));
        self.grid_scroll.set_offset(point(px(0.0), px(0.0)));
    }

    /// Recomputes cached directory/file totals for O(1) status bar queries.
    pub fn recompute_counts(&mut self) {
        let mut dirs = 0usize;
        let mut files = 0usize;
        for e in self.base_entries() {
            if e.is_dir_like() {
                dirs += 1;
            } else {
                files += 1;
            }
        }
        self.cached_total_dirs = dirs;
        self.cached_total_files = files;
    }

    /// Applies an incoming `IoEvent` from `DirService`.
    pub fn handle_event(&mut self, msg: KernelMsg, show_hidden: bool) -> bool {
        if let Some(rel_name) = msg.tree_node {
            return self.tree.handle_event(&rel_name, msg.event);
        }

        match msg.event {
            IoEvent::Listing {
                generation,
                entries,
                sorted_by,
                complete,
                ..
            } if generation == self.pending_gen => {
                self.model.set_snapshot(entries, sorted_by, complete);
                self.loading = !complete;
                self.error = None;
                self.recompute_filter();
                true
            }
            IoEvent::Delta { generation, delta } if generation == self.pending_gen => {
                if self.model.apply_delta(delta) == DeltaOutcome::NeedsRescan {
                    self.navigate(self.location.clone(), NavKind::Refresh, show_hidden);
                } else {
                    self.recompute_filter();
                }
                true
            }
            IoEvent::ListFailed {
                generation, error, ..
            } if generation == self.pending_gen => {
                self.loading = false;
                self.error = Some(error);
                true
            }
            IoEvent::NeedsRescan { generation } if generation == self.pending_gen => {
                self.navigate(self.location.clone(), NavKind::Refresh, show_hidden);
                true
            }
            IoEvent::FolderShortcut { generation, path } if generation == self.pending_gen => {
                self.loading = false;
                self.error = Some(format!("快捷方式文件夹: {}", path.display()));
                true
            }
            _ => false,
        }
    }

    /// Display title for the tab pill.
    pub fn title(&self) -> String {
        match &self.location {
            TabLocation::ThisPc => "此电脑".to_owned(),
            TabLocation::Trash => "回收站".to_owned(),
            TabLocation::Folder(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| path.to_string_lossy().into_owned()),
        }
    }

    /// Clickable breadcrumb segments from `此电脑` along the retained branch trail, plus `active_index`.
    pub fn breadcrumbs(&self) -> (Vec<(String, TabLocation)>, usize) {
        let mut crumbs = vec![("此电脑".to_owned(), TabLocation::ThisPc)];
        if matches!(self.location, TabLocation::Trash) {
            crumbs.push(("回收站".to_owned(), TabLocation::Trash));
            return (crumbs, 1);
        }
        let display_path: Option<&PathBuf> = match (&self.location, &self.trail_path) {
            (TabLocation::ThisPc, Some(tp)) => Some(tp),
            (TabLocation::Folder(cur), Some(tp)) if tp.starts_with(cur) => Some(tp),
            (TabLocation::Folder(cur), _) => Some(cur),
            (TabLocation::ThisPc, None) | (TabLocation::Trash, _) => None,
        };
        let Some(path) = display_path else {
            return (crumbs, 0);
        };
        let mut acc = PathBuf::new();
        for comp in path.components() {
            match comp {
                Component::Prefix(p) => {
                    acc.push(p.as_os_str());
                }
                Component::RootDir => {
                    acc.push(comp.as_os_str());
                    let label = acc.to_string_lossy().trim_end_matches('\\').to_owned();
                    crumbs.push((label, TabLocation::Folder(acc.clone())));
                }
                Component::Normal(part) => {
                    acc.push(part);
                    crumbs.push((
                        part.to_string_lossy().into_owned(),
                        TabLocation::Folder(acc.clone()),
                    ));
                }
                _ => {}
            }
        }
        let active_ix = crumbs
            .iter()
            .position(|(_, loc)| *loc == self.location)
            .unwrap_or_else(|| crumbs.len().saturating_sub(1));
        (crumbs, active_ix)
    }

    /// Returns the base entries (filtered if filter box is non-empty).
    pub fn base_entries(&self) -> &[Entry] {
        if self.filter_subfolders
            && !self.filter_text.trim().is_empty()
            && let Some(rec) = &self.recursive_entries
        {
            return rec.as_slice();
        }
        self.filtered_entries
            .as_deref()
            .unwrap_or(&self.model.entries)
    }

    /// Counts `(selected_dirs, total_dirs, selected_files, total_files)` for status bar.
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        if self.selected.is_empty() {
            return (0, self.cached_total_dirs, 0, self.cached_total_files);
        }
        let mut sel_dirs = 0;
        let mut sel_files = 0;
        for e in self.base_entries() {
            if self.selected.contains(&e.name) {
                if e.is_dir_like() {
                    sel_dirs += 1;
                } else {
                    sel_files += 1;
                }
            }
        }
        (sel_dirs, self.cached_total_dirs, sel_files, self.cached_total_files)
    }
}

/// One pane group holding one or more folder tabs.
pub struct PaneState {
    /// Pane identifier.
    pub id: PaneId,
    /// Tabs inside this group.
    pub tabs: Vec<TabState>,
    /// Index of the active tab inside `tabs`.
    pub active_tab: usize,
    /// Bottom filter input entity.
    pub filter_input: Entity<TextInput>,
    /// Address bar edit input entity.
    pub path_input: Entity<TextInput>,
    /// Whether the address bar is currently in text-editing mode.
    pub editing_path: bool,
    /// Whether the bottom-right view/zoom popup is open.
    pub view_menu_open: bool,
    /// Interruptible spring (`1.0/680`) for the bottom-right view/zoom popup Container Transform.
    pub view_popup_anim: SpringState,
    /// Interruptible spring (`1.0/680`) for the breadcrumb bar's `⋮` folder menu Container Transform.
    pub folder_menu_anim: SpringState,
    /// Measured window-space bounds of this pane root (for pane-local popover origins).
    pub pane_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Measured window-space bounds of the `⋮` folder menu trigger button.
    pub more_btn_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Measured window-space bounds of the bottom-right view/zoom trigger capsule.
    pub view_btn_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Entrance animation track when this pane is newly split into the layout.
    pub enter_anim: AnimTrack,
    /// Entrance offset `(dx, dy)` in pixels for newly split panes.
    pub enter_from: (f32, f32),
    /// Measured tab bounds relative to window for shared sliding pill.
    pub tab_bounds: Rc<RefCell<HashMap<TabId, Bounds<Pixels>>>>,
    /// Measured left edge of the tab strip container.
    pub tab_strip_left: Rc<Cell<f32>>,
    /// Horizontal scroll handle for the per-pane tab strip.
    pub tab_scroll: ScrollHandle,
    /// Smooth horizontal scroll animation track for the per-pane tab strip.
    pub tab_scroll_anim: AnimTrack,
    /// Target X scroll offset (`<= 0.0`) for `tab_scroll_anim`.
    pub tab_scroll_target: f32,
    /// Pending flag to scroll the tab strip to the rightmost tab after layout (e.g. new tab).
    pub tab_scroll_to_end: Rc<Cell<bool>>,
    /// Measured bounds of breadcrumb segments for adaptive double-click path popup anchoring.
    pub crumb_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Horizontal scroll handle for the breadcrumb address bar.
    pub crumbs_scroll: ScrollHandle,
    /// Smooth horizontal scroll animation track for the breadcrumb address bar.
    pub crumbs_scroll_anim: AnimTrack,
    /// Target X scroll offset (`<= 0.0`) for `crumbs_scroll_anim`.
    pub crumbs_scroll_target: f32,
    /// Pending flag to scroll the breadcrumb bar to the rightmost (active) segment after layout.
    pub crumbs_scroll_to_end: Rc<Cell<bool>>,
    /// Measured inner width of the Details header container for responsive column scaling.
    pub details_width: Rc<Cell<f32>>,
    /// Animated X offset of the active tab's shared sliding pill.
    pub tab_pill_x: AnimTrack,
    /// Animated width of the active tab's shared sliding pill.
    pub tab_pill_w: AnimTrack,
    /// Whether the tab strip pill has been initialized from measured bounds.
    pub tab_pill_ready: bool,
    /// TabId that the sliding pill was last targeted at.
    pub last_pill_tab: Option<TabId>,
    /// Focus shape morph (`0.0` pill -> `1.0` rounded square) for the bottom filter box.
    pub filter_morph: AnimTrack,
    /// Focus shape morph (`0.0` pill -> `1.0` rounded square) for the path bar.
    pub path_morph: AnimTrack,
    /// Per-pane Details view Type column width.
    pub col_type_w: f32,
    /// Per-pane Details view Date Modified column width.
    pub col_mod_w: f32,
    /// Per-pane Details view Date Created column width.
    pub col_created_w: f32,
    /// Per-pane Details view Size column width.
    pub col_size_w: f32,
}

impl PaneState {
    /// Returns a reference to the active tab.
    pub fn active(&self) -> Option<&TabState> {
        self.tabs.get(self.active_tab)
    }

    /// Returns a mutable reference to the active tab.
    pub fn active_mut(&mut self) -> Option<&mut TabState> {
        self.tabs.get_mut(self.active_tab)
    }

    /// Computes effective Details/Tree column widths `(type, mod, created, size, scale)` so `名称` never collapses.
    pub fn effective_details_cols(&self) -> (f32, f32, f32, f32, f32) {
        compute_effective_details_cols(
            self.details_width.get(),
            (
                self.col_type_w,
                self.col_mod_w,
                self.col_created_w,
                self.col_size_w,
            ),
        )
    }
}

/// Moves `pin` to index 0 of `entries`, or prepends `fallback` if `pin` is absent.
fn pin_entry_to_top(entries: &mut Vec<Entry>, pin: &str, fallback: Option<&Entry>) {
    if let Some(pos) = entries.iter().position(|e| e.name.as_ref() == pin) {
        if pos > 0 {
            let item = entries.remove(pos);
            entries.insert(0, item);
        }
    } else if let Some(entry) = fallback {
        entries.insert(0, entry.clone());
    }
}

/// Scales right-side Details columns proportionally when a pane is narrow so `名称` retains readable width.
pub fn compute_effective_details_cols(
    measured_inner_w: f32,
    raw: (f32, f32, f32, f32),
) -> (f32, f32, f32, f32, f32) {
    const INNER_PAD_X: f32 = 16.0;
    const DIVIDERS_W: f32 = 32.0;

    let content_w = (measured_inner_w - INNER_PAD_X).max(0.0);
    if content_w <= 1.0 {
        return (raw.0, raw.1, raw.2, raw.3, 1.0);
    }
    let raw_right = raw.0 + raw.1 + raw.2 + raw.3;
    let min_name_w = (content_w * 0.38)
        .clamp(150.0, 220.0)
        .min((content_w - DIVIDERS_W).max(0.0));
    let max_right = (content_w - DIVIDERS_W - min_name_w).max(0.0);
    let scale = if raw_right > max_right && raw_right > 1.0 {
        (max_right / raw_right).clamp(0.0, 1.0)
    } else {
        1.0
    };
    (
        raw.0 * scale,
        raw.1 * scale,
        raw.2 * scale,
        raw.3 * scale,
        scale,
    )
}

#[cfg(test)]
mod tests {
    use arke_core::{Entry, EntryKind};

    use super::{compute_effective_details_cols, pin_entry_to_top};

    fn make_dir(name: &str) -> Entry {
        Entry::new(name, EntryKind::Dir, 0, None, 0x10)
    }

    #[test]
    fn pin_entry_moves_later_entry_to_front() {
        let mut entries = vec![make_dir("a"), make_dir("b"), make_dir("新建文件夹")];
        pin_entry_to_top(&mut entries, "新建文件夹", None);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_ref()).collect();
        assert_eq!(names, ["新建文件夹", "a", "b"]);
    }

    #[test]
    fn pin_entry_leaves_front_entry_unchanged() {
        let mut entries = vec![make_dir("新建文件夹"), make_dir("a"), make_dir("b")];
        pin_entry_to_top(&mut entries, "新建文件夹", None);
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_ref()).collect();
        assert_eq!(names, ["新建文件夹", "a", "b"]);
    }

    #[test]
    fn pin_entry_prepends_fallback_when_absent() {
        let mut entries = vec![make_dir("a"), make_dir("b")];
        let fallback = make_dir("新建文件夹");
        pin_entry_to_top(&mut entries, "新建文件夹", Some(&fallback));
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_ref()).collect();
        assert_eq!(names, ["新建文件夹", "a", "b"]);
    }

    #[test]
    fn unmeasured_width_keeps_raw_columns() {
        let raw = (110.0, 146.0, 146.0, 92.0);
        let (t, m, c, s, scale) = compute_effective_details_cols(0.0, raw);
        assert!((scale - 1.0).abs() < 1e-5);
        assert_eq!((t, m, c, s), raw);
    }

    #[test]
    fn wide_pane_keeps_raw_columns() {
        let raw = (110.0, 146.0, 146.0, 92.0);
        let (t, m, c, s, scale) = compute_effective_details_cols(833.0, raw);
        assert!((scale - 1.0).abs() < 1e-5);
        assert_eq!((t, m, c, s), raw);
    }

    #[test]
    fn narrow_split_pane_preserves_name_column_width() {
        let raw = (110.0, 146.0, 146.0, 92.0);
        let measured = 448.0;
        let (t, m, c, s, scale) = compute_effective_details_cols(measured, raw);
        assert!(scale < 1.0);
        let content_w = measured - 16.0;
        let eff_right = t + m + c + s;
        let name_w = content_w - 32.0 - eff_right;
        assert!(name_w >= 150.0 - 1e-3);
        assert!((eff_right + 32.0 + name_w - content_w).abs() < 1e-3);
    }
}
