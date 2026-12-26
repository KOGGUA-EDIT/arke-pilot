//! Customizable keyboard shortcuts, GPUI actions, and dynamic keymap rebinding.

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, OperatingSystem, actions};

use crate::config::PilotConfig;

/// Keybinding context name for the main `PilotShell` view.
pub const SHELL_CONTEXT: &str = "PilotShell";

#[cfg(windows)]
const OS: OperatingSystem = OperatingSystem::Windows;
#[cfg(target_os = "macos")]
const OS: OperatingSystem = OperatingSystem::Mac;
#[cfg(all(not(windows), not(target_os = "macos")))]
const OS: OperatingSystem = OperatingSystem::Linux;

actions!(
    pilot,
    [
        /// Open a new tab in the active pane.
        NewTab,
        /// Close the active tab in the active pane.
        CloseTab,
        /// Duplicate the active tab.
        DuplicateTab,
        /// Switch to the next tab in the active pane.
        NextTab,
        /// Switch to the previous tab in the active pane.
        PrevTab,
        /// Navigate back in history.
        NavBack,
        /// Navigate forward in history.
        NavForward,
        /// Navigate to the parent folder.
        NavUp,
        /// Refresh the current folder listing.
        Refresh,
        /// Focus the bottom fuzzy filter box.
        FocusFilter,
        /// Edit the address/path bar directly.
        FocusPathBar,
        /// Split the active pane horizontally (side by side).
        SplitRight,
        /// Split the active pane vertically (top and bottom).
        SplitDown,
        /// Close the active pane group (if more than one exists).
        ClosePane,
        /// Move focus to the next pane group.
        NextPane,
        /// Switch active tab to Details view.
        ViewDetails,
        /// Switch active tab to List view.
        ViewList,
        /// Switch active tab to inline File Tree view.
        ViewTree,
        /// Switch active tab to Medium Icons view.
        ViewMediumIcons,
        /// Switch active tab to Large Icons view.
        ViewLargeIcons,
        /// Switch active tab to Extra Large Icons view.
        ViewExtraLargeIcons,
        /// Toggle the left Quick Access sidebar.
        ToggleSidebar,
        /// Toggle hidden files visibility.
        ToggleHidden,
        /// Toggle dark / light Material 3 theme mode.
        ToggleThemeMode,
        /// Open Settings modal (General tab).
        OpenSettings,
        /// Open Settings modal (Shortcuts tab).
        OpenShortcuts,
        /// Open Settings modal (Color Customizer tab).
        OpenColorCustomizer,
        /// Move list cursor up.
        CursorUp,
        /// Move list cursor down.
        CursorDown,
        /// Extend selection upward by one item.
        SelectUp,
        /// Extend selection downward by one item.
        SelectDown,
        /// Jump cursor to the first item.
        CursorHome,
        /// Jump cursor to the last item.
        CursorEnd,
        /// Extend selection to the first item.
        SelectHome,
        /// Extend selection to the last item.
        SelectEnd,
        /// Expand folder in Tree view, or open selected folder.
        TreeExpandOrOpen,
        /// Collapse folder in Tree view, or jump to parent folder.
        TreeCollapseOrParent,
        /// Open the currently selected entry.
        OpenSelected,
        /// Select all visible entries.
        SelectAll,
        /// Move selected items to the Recycle Bin.
        DeleteSelected,
        /// Permanently delete selected items.
        PermanentDelete,
        /// Rename the currently selected item inline.
        RenameSelected,
        /// Copy selected items to the file clipboard.
        CopySelected,
        /// Cut selected items to the file clipboard.
        CutSelected,
        /// Paste items from the file clipboard into the active folder.
        PasteFiles,
        /// Create a new folder in the active directory.
        NewFolder,
        /// Copy full path of selected item or active folder.
        CopyFullPath,
        /// Undo the last file operation (rename, new folder, delete, copy, move).
        Undo,
        /// Open Properties dialog for the selected item or current folder.
        OpenProperties,
        /// Dismiss active modal, dropdown, or recording state.
        DismissOverlay,
    ]
);

/// Metadata for one bindable command.
pub struct CommandMeta {
    /// Stable identifier saved in `PilotConfig::shortcuts`.
    pub id: &'static str,
    /// Human-readable Chinese title.
    pub label: &'static str,
    /// Category label for grouping in the shortcut editor.
    pub category: &'static str,
    /// Default GPUI keystroke string.
    pub default_key: &'static str,
    /// Whether users can rebind this command in the shortcut editor.
    pub customizable: bool,
    make: fn() -> Box<dyn Action>,
}

impl CommandMeta {
    /// Creates a boxed GPUI action instance for this command.
    pub fn action(&self) -> Box<dyn Action> {
        (self.make)()
    }
}

macro_rules! cmd {
    ($id:literal, $label:literal, $cat:literal, $key:literal, $custom:expr, $action:expr) => {
        CommandMeta {
            id: $id,
            label: $label,
            category: $cat,
            default_key: $key,
            customizable: $custom,
            make: || Box::new($action),
        }
    };
}

/// Complete registry of all `arke-pilot` commands.
pub static COMMANDS: &[CommandMeta] = &[
    cmd!("new_tab", "新建标签页", "标签与分组", "ctrl-t", true, NewTab),
    cmd!("close_tab", "关闭标签页", "标签与分组", "ctrl-w", true, CloseTab),
    cmd!("duplicate_tab", "复制当前标签页", "标签与分组", "ctrl-shift-d", true, DuplicateTab),
    cmd!("next_tab", "下一个标签页", "标签与分组", "ctrl-tab", true, NextTab),
    cmd!("prev_tab", "上一个标签页", "标签与分组", "ctrl-shift-tab", true, PrevTab),
    cmd!("split_right", "向右拆分窗格", "标签与分组", "ctrl-\\", true, SplitRight),
    cmd!("split_down", "向下拆分窗格", "标签与分组", "ctrl-shift-\\", true, SplitDown),
    cmd!("close_pane", "关闭当前分组", "标签与分组", "ctrl-shift-w", true, ClosePane),
    cmd!("next_pane", "切换下一个分组", "标签与分组", "f6", true, NextPane),
    cmd!("nav_back", "后退", "导航", "alt-left", true, NavBack),
    cmd!("nav_forward", "前进", "导航", "alt-right", true, NavForward),
    cmd!("nav_up", "返回上级目录", "导航", "alt-up", true, NavUp),
    cmd!("refresh", "刷新当前目录", "导航", "f5", true, Refresh),
    cmd!("focus_filter", "聚焦底部过滤框", "导航", "ctrl-f", true, FocusFilter),
    cmd!("focus_path", "编辑路径栏", "导航", "ctrl-l", true, FocusPathBar),
    cmd!("view_details", "详细信息视图", "视图", "ctrl-1", true, ViewDetails),
    cmd!("view_list", "列表视图", "视图", "ctrl-2", true, ViewList),
    cmd!("view_tree", "文件树视图", "视图", "ctrl-3", true, ViewTree),
    cmd!("view_m_icons", "中图标视图", "视图", "ctrl-4", true, ViewMediumIcons),
    cmd!("view_l_icons", "大图标视图", "视图", "ctrl-5", true, ViewLargeIcons),
    cmd!("view_xl_icons", "超大图标视图", "视图", "ctrl-6", true, ViewExtraLargeIcons),
    cmd!("toggle_sidebar", "折叠/展开侧边栏", "外观与面板", "ctrl-b", true, ToggleSidebar),
    cmd!("toggle_hidden", "显示/隐藏隐藏文件", "外观与面板", "ctrl-h", true, ToggleHidden),
    cmd!("toggle_theme", "切换深色/浅色模式", "外观与面板", "ctrl-shift-t", true, ToggleThemeMode),
    cmd!("open_settings", "打开设置面板", "外观与面板", "ctrl-,", true, OpenSettings),
    cmd!("open_shortcuts", "自定义快捷键", "外观与面板", "ctrl-k", true, OpenShortcuts),
    cmd!("open_colors", "自定义主题颜色", "外观与面板", "ctrl-shift-c", true, OpenColorCustomizer),
    cmd!("select_all", "全选当前列表", "文件列表", "ctrl-a", true, SelectAll),
    cmd!("delete_selected", "删除到回收站", "文件操作", "delete", true, DeleteSelected),
    cmd!("permanent_delete", "永久删除", "文件操作", "shift-delete", true, PermanentDelete),
    cmd!("rename_selected", "重命名", "文件操作", "f2", true, RenameSelected),
    cmd!("copy_selected", "复制", "文件操作", "ctrl-c", true, CopySelected),
    cmd!("cut_selected", "剪切", "文件操作", "ctrl-x", true, CutSelected),
    cmd!("paste_files", "粘贴", "文件操作", "ctrl-v", true, PasteFiles),
    cmd!("new_folder", "新建文件夹", "文件操作", "ctrl-shift-n", true, NewFolder),
    cmd!("copy_full_path", "复制完整路径", "文件操作", "ctrl-alt-c", true, CopyFullPath),
    cmd!("undo", "撤销上一步文件操作", "文件操作", "ctrl-z", true, Undo),
    cmd!("open_properties", "查看属性", "文件操作", "alt-enter", true, OpenProperties),
    cmd!("cursor_up", "向上移动光标", "文件列表", "up", false, CursorUp),
    cmd!("cursor_down", "向下移动光标", "文件列表", "down", false, CursorDown),
    cmd!("select_up", "向上扩展选择", "文件列表", "shift-up", false, SelectUp),
    cmd!("select_down", "向下扩展选择", "文件列表", "shift-down", false, SelectDown),
    cmd!("cursor_home", "跳到首项", "文件列表", "home", false, CursorHome),
    cmd!("cursor_end", "跳到末项", "文件列表", "end", false, CursorEnd),
    cmd!("select_home", "向上扩展至首项", "文件列表", "shift-home", false, SelectHome),
    cmd!("select_end", "向下扩展至末项", "文件列表", "shift-end", false, SelectEnd),
    cmd!("tree_expand", "展开目录 / 进入", "文件列表", "right", false, TreeExpandOrOpen),
    cmd!("tree_collapse", "折叠目录 / 返回上级", "文件列表", "left", false, TreeCollapseOrParent),
    cmd!("open_selected", "打开选中项", "文件列表", "enter", false, OpenSelected),
    cmd!("dismiss", "关闭浮层", "全局", "escape", false, DismissOverlay),
];

/// Returns the effective keybinding string for `cmd_id` (custom override or default).
pub fn effective_key(config: &PilotConfig, cmd_id: &str) -> String {
    if let Some(custom) = config.shortcuts.get(cmd_id)
        && !custom.trim().is_empty()
    {
        return custom.clone();
    }
    COMMANDS
        .iter()
        .find(|c| c.id == cmd_id)
        .map(|c| c.default_key.to_owned())
        .unwrap_or_default()
}

/// Finds another command that already uses `binding`, excluding `except_id`.
pub fn find_conflict(
    config: &PilotConfig,
    except_id: &str,
    binding: &str,
) -> Option<&'static CommandMeta> {
    let target = canonical_binding(binding)?;
    COMMANDS.iter().find(|c| {
        c.id != except_id
            && canonical_binding(&effective_key(config, c.id)).as_deref() == Some(target.as_str())
    })
}

/// Normalizes a GPUI keystroke string for comparison.
pub fn canonical_binding(raw: &str) -> Option<String> {
    Keystroke::parse_with_os(raw.trim(), OS)
        .ok()
        .map(|k| k.unparse(OS))
}

/// Converts a recorded `Keystroke` from a `KeyDownEvent` into a bindable shortcut string.
///
/// Rejects bare modifier keys and plain printable characters without modifiers (unless function key).
pub fn keystroke_to_binding(ks: &Keystroke) -> Option<String> {
    if ks.is_modifier_key() {
        return None;
    }
    let m = ks.modifiers;
    let is_fn = ks
        .key
        .strip_prefix('f')
        .is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)));
    let is_special = matches!(
        ks.key.as_str(),
        "delete" | "backspace" | "tab" | "insert" | "home" | "end" | "pageup" | "pagedown"
    );
    if !m.control && !m.alt && !m.platform && !is_fn && !is_special {
        return None;
    }
    canonical_binding(&ks.unparse(OS))
}

/// Formats a GPUI keystroke string into a user-friendly capsule label like `Ctrl+Shift+T`.
pub fn display_key(binding: &str) -> String {
    if binding.is_empty() {
        return "未绑定".to_owned();
    }
    binding
        .split('-')
        .map(|part| match part {
            "ctrl" => "Ctrl".to_owned(),
            "shift" => "Shift".to_owned(),
            "alt" => "Alt".to_owned(),
            "win" | "cmd" | "super" => {
                #[cfg(windows)]
                {
                    "Win".to_owned()
                }
                #[cfg(not(windows))]
                {
                    "Super".to_owned()
                }
            }
            "\\" => "\\".to_owned(),
            "," => ",".to_owned(),
            "left" => "←".to_owned(),
            "right" => "→".to_owned(),
            "up" => "↑".to_owned(),
            "down" => "↓".to_owned(),
            "escape" => "Esc".to_owned(),
            "enter" => "Enter".to_owned(),
            "tab" => "Tab".to_owned(),
            "delete" => "Del".to_owned(),
            "backspace" => "Backspace".to_owned(),
            other => {
                let mut chars = other.chars();
                match chars.next() {
                    Some(first) => {
                        let mut out = first.to_uppercase().to_string();
                        out.push_str(chars.as_str());
                        out
                    }
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Clears and rebuilds all GPUI keybindings for `arke-ui` `TextInput` and `PilotShell`.
pub fn rebind_keys(config: &PilotConfig, cx: &mut App) {
    cx.clear_key_bindings();
    arke_ui::text_input::bind_keys(cx);

    let predicate = KeyBindingContextPredicate::parse(SHELL_CONTEXT)
        .ok()
        .map(std::rc::Rc::new);
    let mut bindings = Vec::with_capacity(COMMANDS.len());
    for cmd in COMMANDS {
        let key = effective_key(config, cmd.id);
        if key.trim().is_empty() {
            continue;
        }
        if let Ok(binding) = KeyBinding::load(&key, cmd.action(), predicate.clone(), false, None, cx)
        {
            bindings.push(binding);
        }
    }
    cx.bind_keys(bindings);
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn commands_have_unique_ids_and_valid_default_keys() {
        let mut ids = HashSet::new();
        for cmd in COMMANDS {
            assert!(ids.insert(cmd.id), "duplicate command id: {}", cmd.id);
            assert!(
                canonical_binding(cmd.default_key).is_some(),
                "invalid default key {} for {}",
                cmd.default_key,
                cmd.id
            );
        }
    }

    #[test]
    fn conflict_detection_and_display() {
        let cfg = PilotConfig::default();
        let conflict = find_conflict(&cfg, "close_tab", "ctrl-t");
        assert_eq!(conflict.map(|c| c.id), Some("new_tab"));
        assert_eq!(find_conflict(&cfg, "new_tab", "ctrl-t").map(|c| c.id), None);
        assert_eq!(display_key("ctrl-shift-t"), "Ctrl+Shift+T");
    }
}
