//! Windows system queries (drives, known folders, shell open, formatting).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use arke_core::Entry;
use arke_core::filetype::{FileKind, file_kind};
use arke_ui::assets::Icon;

/// Information about a mounted drive volume.
#[derive(Clone, Debug)]
pub struct DriveInfo {
    /// Root path such as `C:\`.
    pub root: PathBuf,
    /// Drive letter (`'C'`, `'D'`, etc.).
    pub letter: char,
    /// Volume label or fallback name (`本地磁盘`).
    pub label: String,
    /// File system name (`NTFS`, `exFAT`, etc.).
    pub fs_name: String,
    /// Human-readable drive type (`本地磁盘`, `网络驱动器`, etc.).
    pub drive_kind: String,
    /// Total capacity in bytes.
    pub total_bytes: u64,
    /// Free bytes available to the user.
    pub free_bytes: u64,
}

impl DriveInfo {
    /// Display title like `本地磁盘 (C:)`.
    pub fn display_title(&self) -> String {
        format!("{} ({}:)", self.label, self.letter)
    }

    /// Percentage of disk space used in `0.0..=100.0`.
    pub fn used_pct(&self) -> f32 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        let used = self.total_bytes.saturating_sub(self.free_bytes);
        ((used as f64 / self.total_bytes as f64) * 100.0) as f32
    }
}

/// A pinned or known location shown in the sidebar.
#[derive(Clone, Debug)]
pub struct PlaceItem {
    /// Display name.
    pub name: String,
    /// Target directory path (`None` for "This PC").
    pub path: Option<PathBuf>,
    /// Sidebar icon.
    pub icon: Icon,
}

/// Enumerates mounted Windows drives on a background thread.
#[cfg(windows)]
pub fn query_drives() -> Vec<DriveInfo> {
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    use windows::core::PCWSTR;

    // SAFETY: GetLogicalDrives takes no pointers and returns a bitmask of drives.
    let mask = unsafe { GetLogicalDrives() };
    let mut drives = Vec::new();

    for idx in 0..26u8 {
        if (mask & (1 << idx)) == 0 {
            continue;
        }
        let letter = char::from(b'A' + idx);
        let root_str = format!("{letter}:\\");
        let root_wide = arke_core::wide(std::ffi::OsStr::new(&root_str));

        // SAFETY: root_wide is a NUL-terminated UTF-16 drive root path.
        let dtype = unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) };
        let drive_kind = match dtype {
            2 => "可移动磁盘",
            3 => "本地磁盘",
            4 => "网络驱动器",
            5 => "光盘驱动器",
            _ => continue,
        };

        let mut vol_name = [0u16; 261];
        let mut fs_buf = [0u16; 64];
        // SAFETY: root_wide is NUL-terminated; output buffers are sized for MAX_PATH+1.
        let vol_ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(root_wide.as_ptr()),
                Some(&mut vol_name),
                None,
                None,
                None,
                Some(&mut fs_buf),
            )
        }
        .is_ok();

        let label = if vol_ok {
            let s = wide_slice_to_string(&vol_name);
            if s.is_empty() {
                drive_kind.to_owned()
            } else {
                s
            }
        } else {
            drive_kind.to_owned()
        };

        let fs_name = if vol_ok {
            let s = wide_slice_to_string(&fs_buf);
            if s.is_empty() { "—".to_owned() } else { s }
        } else {
            "—".to_owned()
        };

        let mut free_avail = 0u64;
        let mut total = 0u64;
        // SAFETY: root_wide is NUL-terminated and out pointers are valid stack locals.
        let space_ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(root_wide.as_ptr()),
                Some(&raw mut free_avail),
                Some(&raw mut total),
                None,
            )
        }
        .is_ok();

        drives.push(DriveInfo {
            root: PathBuf::from(root_str),
            letter,
            label,
            fs_name,
            drive_kind: drive_kind.to_owned(),
            total_bytes: if space_ok { total } else { 0 },
            free_bytes: if space_ok { free_avail } else { 0 },
        });
    }

    drives
}

#[cfg(not(windows))]
pub fn query_drives() -> Vec<DriveInfo> {
    let mut drives = vec![DriveInfo {
        root: PathBuf::from("/"),
        letter: '/',
        label: "系统根分区".to_owned(),
        fs_name: "rootfs".to_owned(),
        drive_kind: "本地磁盘".to_owned(),
        total_bytes: 0,
        free_bytes: 0,
    }];
    let mount_roots = ["/Volumes", "/mnt", "/media", "/run/media"];
    for base in mount_roots {
        let Ok(iter) = std::fs::read_dir(base) else {
            continue;
        };
        for entry in iter.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let label = entry.file_name().to_string_lossy().into_owned();
            let letter = label.chars().next().unwrap_or('M');
            drives.push(DriveInfo {
                root: p,
                letter,
                label,
                fs_name: "挂载卷".to_owned(),
                drive_kind: "可移动磁盘".to_owned(),
                total_bytes: 0,
                free_bytes: 0,
            });
        }
    }
    drives
}

#[cfg(windows)]
fn wide_slice_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Queries standard user known folders on Windows.
#[cfg(windows)]
pub fn query_places() -> Vec<PlaceItem> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
        FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_Videos, KF_FLAG_DONT_VERIFY,
        SHGetKnownFolderPath,
    };
    use windows::core::GUID;

    fn known(id: &GUID) -> Option<PathBuf> {
        // SAFETY: `id` is a static FOLDERID constant; returned PWSTR is freed below.
        let pwstr = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None) }.ok()?;
        // SAFETY: `pwstr` is a valid NUL-terminated UTF-16 string from SHGetKnownFolderPath.
        let text = unsafe { pwstr.to_string() }.ok().map(PathBuf::from);
        // SAFETY: `pwstr` was allocated by the Shell COM allocator.
        unsafe { CoTaskMemFree(Some(pwstr.0 as *const _)) };
        text
    }

    let mut out = vec![PlaceItem {
        name: "此电脑".to_owned(),
        path: None,
        icon: Icon::KfHome,
    }];

    let defs: [(&str, &GUID, Icon); 7] = [
        ("用户目录", &FOLDERID_Profile, Icon::KfUser),
        ("桌面", &FOLDERID_Desktop, Icon::KfDesktop),
        ("下载", &FOLDERID_Downloads, Icon::KfDownload),
        ("文档", &FOLDERID_Documents, Icon::KfDocuments),
        ("音乐", &FOLDERID_Music, Icon::KfMusic),
        ("图片", &FOLDERID_Pictures, Icon::KfPictures),
        ("视频", &FOLDERID_Videos, Icon::KfVideos),
    ];

    for (name, guid, icon) in defs {
        if let Some(path) = known(guid)
            && path.exists()
        {
            out.push(PlaceItem {
                name: name.to_owned(),
                path: Some(path),
                icon,
            });
        }
    }
    out
}

#[cfg(not(windows))]
pub fn query_places() -> Vec<PlaceItem> {
    let mut out = vec![PlaceItem {
        name: "此电脑".to_owned(),
        path: None,
        icon: Icon::KfHome,
    }];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && home.exists()
    {
        out.push(PlaceItem {
            name: "用户目录".to_owned(),
            path: Some(home.clone()),
            icon: Icon::KfUser,
        });
        let defs = [
            ("桌面", "Desktop", Icon::KfDesktop),
            ("下载", "Downloads", Icon::KfDownload),
            ("文档", "Documents", Icon::KfDocuments),
            ("音乐", "Music", Icon::KfMusic),
            ("图片", "Pictures", Icon::KfPictures),
            ("视频", "Videos", Icon::KfVideos),
        ];
        for (label, sub, icon) in defs {
            let p = home.join(sub);
            if p.exists() {
                out.push(PlaceItem {
                    name: label.to_owned(),
                    path: Some(p),
                    icon,
                });
            }
        }
    }
    out
}

/// Opens a file with its default Windows association on a background thread.
#[cfg(windows)]
pub fn open_file(path: PathBuf) {
    std::thread::spawn(move || {
        use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::PCWSTR;

        let verb = arke_core::wide(std::ffi::OsStr::new("open"));
        let target = arke_core::wide(path.as_os_str());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
            fMask: SEE_MASK_NOASYNC,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(target.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `info` points to valid NUL-terminated UTF-16 strings for this call.
        if let Err(err) = unsafe { ShellExecuteExW(&raw mut info) } {
            log::warn!("ShellExecuteExW failed for {}: {err}", path.display());
        }
    });
}

#[cfg(not(windows))]
pub fn open_file(path: PathBuf) {
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        let cmd = std::process::Command::new("open").arg(&path).spawn();
        #[cfg(not(target_os = "macos"))]
        let cmd = std::process::Command::new("xdg-open").arg(&path).spawn();
        if let Err(err) = cmd {
            log::warn!("failed to open {}: {err}", path.display());
        }
    });
}

/// Launches `path` elevated ("runas") via `ShellExecuteExW` on a background thread.
#[cfg(windows)]
pub fn run_as_admin(path: PathBuf) {
    std::thread::spawn(move || {
        use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::PCWSTR;

        let verb = arke_core::wide(std::ffi::OsStr::new("runas"));
        let target = arke_core::wide(path.as_os_str());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
            fMask: SEE_MASK_NOASYNC,
            lpVerb: PCWSTR(verb.as_ptr()),
            lpFile: PCWSTR(target.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `info` points to valid NUL-terminated UTF-16 strings for this call.
        if let Err(err) = unsafe { ShellExecuteExW(&raw mut info) } {
            log::warn!("ShellExecuteExW runas failed for {}: {err}", path.display());
        }
    });
}

#[cfg(not(windows))]
pub fn run_as_admin(_path: PathBuf) {}

/// Opens `path` in Windows File Explorer, optionally selecting the item.
#[cfg(windows)]
pub fn open_in_explorer(path: PathBuf, select: bool) {
    std::thread::spawn(move || {
        let mut cmd = std::process::Command::new("explorer.exe");
        if select {
            cmd.arg(format!("/select,{}", path.display()));
        } else {
            cmd.arg(&path);
        }
        if let Err(err) = cmd.spawn() {
            log::warn!("failed to launch explorer.exe: {err}");
        }
    });
}

#[cfg(not(windows))]
pub fn open_in_explorer(path: PathBuf, select: bool) {
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        let res = {
            let mut cmd = std::process::Command::new("open");
            if select {
                cmd.arg("-R");
            }
            cmd.arg(&path).spawn()
        };
        #[cfg(not(target_os = "macos"))]
        let res = {
            let target = if select {
                path.parent().unwrap_or(&path)
            } else {
                &path
            };
            std::process::Command::new("xdg-open").arg(target).spawn()
        };
        if let Err(err) = res {
            log::warn!("failed to reveal {}: {err}", path.display());
        }
    });
}

/// Opens a terminal (`wt.exe` with fallback to `powershell.exe`) in `dir`.
#[cfg(windows)]
pub fn open_terminal(dir: PathBuf) {
    std::thread::spawn(move || {
        let wt = std::process::Command::new("wt.exe")
            .arg("-d")
            .arg(&dir)
            .spawn();
        if wt.is_err() {
            let ps_cmd = format!(
                "Set-Location -LiteralPath '{}'",
                dir.display().to_string().replace('\'', "''")
            );
            if let Err(err) = std::process::Command::new("powershell.exe")
                .args(["-NoExit", "-Command", &ps_cmd])
                .spawn()
            {
                log::warn!("failed to launch terminal: {err}");
            }
        }
    });
}

#[cfg(not(windows))]
pub fn open_terminal(dir: PathBuf) {
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            if let Err(err) = std::process::Command::new("open")
                .args(["-a", "Terminal"])
                .arg(&dir)
                .spawn()
            {
                log::warn!("failed to launch Terminal: {err}");
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            for term in [
                "x-terminal-emulator",
                "gnome-terminal",
                "konsole",
                "alacritty",
                "kitty",
            ] {
                if std::process::Command::new(term)
                    .current_dir(&dir)
                    .spawn()
                    .is_ok()
                {
                    return;
                }
            }
            log::warn!("no terminal emulator found for {}", dir.display());
        }
    });
}

/// Creates a uniquely named `新建文件夹` inside `parent`.
pub fn create_new_folder(parent: &Path) -> std::io::Result<PathBuf> {
    let base = parent.join("新建文件夹");
    if !base.exists() {
        std::fs::create_dir(&base)?;
        return Ok(base);
    }
    for n in 2..=999 {
        let candidate = parent.join(format!("新建文件夹 ({n})"));
        if !candidate.exists() {
            std::fs::create_dir(&candidate)?;
            return Ok(candidate);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "too many new folders",
    ))
}

/// Renames `from` to `new_name` in the same parent folder.
pub fn rename_path(from: &Path, new_name: &str) -> std::io::Result<PathBuf> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('/') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid file name",
        ));
    }
    let Some(parent) = from.parent() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no parent folder",
        ));
    };
    let dest = parent.join(trimmed);
    if dest != from {
        std::fs::rename(from, &dest)?;
    }
    Ok(dest)
}

#[cfg(windows)]
fn encode_double_nul(paths: &[PathBuf]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide = Vec::new();
    for p in paths {
        wide.extend(p.as_os_str().encode_wide());
        wide.push(0);
    }
    wide.push(0);
    wide
}

/// Deletes `paths` to the Recycle Bin (or permanently when `permanent == true`).
#[cfg(windows)]
pub fn delete_paths(paths: &[PathBuf], permanent: bool) -> std::io::Result<()> {
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    use windows::core::PCWSTR;

    if paths.is_empty() {
        return Ok(());
    }
    let from = encode_double_nul(paths);
    let mut flags = FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI;
    if !permanent {
        flags |= FOF_ALLOWUNDO;
    }
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: u16::try_from(flags.0).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: `op.pFrom` points to a valid double-NUL-terminated UTF-16 buffer for the duration of this call.
    let rc = unsafe { SHFileOperationW(&raw mut op) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("SHFileOperationW delete failed: {rc}")))
    }
}

#[cfg(not(windows))]
pub fn delete_paths(paths: &[PathBuf], _permanent: bool) -> std::io::Result<()> {
    for p in paths {
        if p.is_dir() {
            std::fs::remove_dir_all(p)?;
        } else {
            std::fs::remove_file(p)?;
        }
    }
    Ok(())
}

/// Copies or moves `sources` into `dest_dir` with automatic collision renaming.
#[cfg(windows)]
pub fn copy_or_move_paths(
    sources: &[PathBuf],
    dest_dir: &Path,
    is_cut: bool,
) -> std::io::Result<()> {
    use windows::Win32::UI::Shell::{
        FO_COPY, FO_MOVE, FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI,
        FOF_RENAMEONCOLLISION, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    use windows::core::PCWSTR;

    if sources.is_empty() {
        return Ok(());
    }
    let from = encode_double_nul(sources);
    let to = encode_double_nul(&[dest_dir.to_path_buf()]);
    let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR | FOF_RENAMEONCOLLISION | FOF_SILENT | FOF_NOERRORUI;
    let mut op = SHFILEOPSTRUCTW {
        wFunc: if is_cut { FO_MOVE } else { FO_COPY },
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR(to.as_ptr()),
        fFlags: u16::try_from(flags.0).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: `pFrom` and `pTo` point to valid double-NUL-terminated UTF-16 buffers for this call.
    let rc = unsafe { SHFileOperationW(&raw mut op) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!("SHFileOperationW copy/move failed: {rc}")))
    }
}

#[cfg(not(windows))]
fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn copy_or_move_paths(
    sources: &[PathBuf],
    dest_dir: &Path,
    is_cut: bool,
) -> std::io::Result<()> {
    for src in sources {
        let Some(name) = src.file_name() else {
            continue;
        };
        let dst = dest_dir.join(name);
        if is_cut {
            if std::fs::rename(src, &dst).is_err() {
                copy_recursive(src, &dst)?;
                if src.is_dir() {
                    std::fs::remove_dir_all(src)?;
                } else {
                    std::fs::remove_file(src)?;
                }
            }
        } else {
            copy_recursive(src, &dst)?;
        }
    }
    Ok(())
}

/// Queries the native OS context menu for `paths` (Windows Shell; unsupported elsewhere).
pub fn shell_menu_query(
    paths: &[PathBuf],
    is_bg: bool,
) -> Result<arke_platform::types::ShellMenu, String> {
    #[cfg(windows)]
    {
        arke_platform::windows::menu::query(paths, is_bg, false).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = (paths, is_bg);
        Err("native shell menu is only available on Windows".to_owned())
    }
}

/// Releases an active native shell context menu session.
pub fn shell_menu_release(session: u64) {
    #[cfg(windows)]
    arke_platform::windows::menu::release(session);
    #[cfg(not(windows))]
    let _ = session;
}

/// Invokes a native shell context menu item by command id.
pub fn shell_menu_invoke(session: u64, cmd_id: u32, pos: (i32, i32)) -> Result<(), String> {
    #[cfg(windows)]
    {
        arke_platform::windows::menu::invoke(session, cmd_id, pos, None).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = (session, cmd_id, pos);
        Ok(())
    }
}

/// Lazily populates a native shell submenu's entries.
pub fn shell_menu_fill_submenu(
    session: u64,
    item_index: u32,
) -> Result<Vec<arke_platform::types::ShellMenuEntry>, String> {
    #[cfg(windows)]
    {
        arke_platform::windows::menu::fill_submenu(session, item_index).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = (session, item_index);
        Ok(Vec::new())
    }
}

/// Registers or restores Arke Pilot as the Windows per-user folder handler (`Open folders in Arke Pilot`).
pub fn sync_default_file_manager(enable: bool, win_e: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cfg_path = crate::config::config_path();
        let backup_path = cfg_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("pilot-folder-handler-backup.json");
        let backup = arke_core::folder_handler::FileBackup(backup_path);
        let reg = arke_platform::windows::registry::UserRegistry;
        if enable {
            arke_core::folder_handler::apply_mode(
                &reg,
                &backup,
                &exe,
                win_e,
                arke_core::folder_handler::VerbMode::Command,
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
        } else {
            arke_core::folder_handler::restore(&reg, &backup)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (enable, win_e);
        Err("仅 Windows 支持接管系统文件管理器".to_owned())
    }
}

/// Hands dragged local file paths to the OS drag-and-drop loop (Windows OLE `DoDragDrop`).
/// Returns `Ok(true)` if items were moved out (caller should refresh), `Ok(false)` otherwise.
pub fn drag_files_out(paths: &[PathBuf], after_lost_press: bool) -> Result<bool, String> {
    #[cfg(windows)]
    {
        arke_platform::windows::fileops::drag_out(
            paths,
            arke_platform::types::DragOffers::ALL,
            None,
            after_lost_press,
        )
        .map(|out| matches!(out, Some(arke_platform::windows::fileops::DragOutcome::Moved)))
        .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = (paths, after_lost_press);
        Ok(false)
    }
}

/// Restores `orig_path` from the Windows `$Recycle.Bin` on its volume if found.
#[cfg(windows)]
pub fn restore_from_recycle_bin(orig_path: &Path) -> std::io::Result<()> {
    fn normalize_win(p: &Path) -> String {
        let s = p.to_string_lossy();
        let trimmed = s.strip_prefix(r"\\?\").unwrap_or(&s);
        trimmed.trim_end_matches(['\\', '/']).to_ascii_lowercase()
    }

    fn parse_recycle_meta(buf: &[u8]) -> Option<(u64, String)> {
        if buf.len() < 24 {
            return None;
        }
        let ver = u64::from_le_bytes(buf[0..8].try_into().ok()?);
        let filetime = u64::from_le_bytes(buf[16..24].try_into().ok()?);
        if ver == 2 && buf.len() >= 28 {
            let char_len = u32::from_le_bytes(buf[24..28].try_into().ok()?) as usize;
            let byte_end = 28usize.saturating_add(char_len.saturating_mul(2)).min(buf.len());
            let mut u16s = Vec::with_capacity(char_len);
            for chunk in buf[28..byte_end].chunks_exact(2) {
                let c = u16::from_le_bytes([chunk[0], chunk[1]]);
                if c == 0 {
                    break;
                }
                u16s.push(c);
            }
            return Some((filetime, String::from_utf16_lossy(&u16s)));
        }
        if ver == 1 && buf.len() >= 544 {
            let mut u16s = Vec::new();
            for chunk in buf[24..544].chunks_exact(2) {
                let c = u16::from_le_bytes([chunk[0], chunk[1]]);
                if c == 0 {
                    break;
                }
                u16s.push(c);
            }
            return Some((filetime, String::from_utf16_lossy(&u16s)));
        }
        None
    }

    let target_norm = normalize_win(orig_path);
    let mut comps = orig_path.components();
    let Some(std::path::Component::Prefix(prefix)) = comps.next() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "missing drive prefix",
        ));
    };
    let mut recycle_root = PathBuf::from(prefix.as_os_str());
    recycle_root.push("\\$Recycle.Bin");

    let mut best: Option<(u64, PathBuf, PathBuf)> = None;
    let Ok(sid_dirs) = std::fs::read_dir(&recycle_root) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "recycle bin not accessible",
        ));
    };
    for sid_entry in sid_dirs.flatten() {
        let sid_path = sid_entry.path();
        let Ok(items) = std::fs::read_dir(&sid_path) else {
            continue;
        };
        for item in items.flatten() {
            let fname = item.file_name();
            let Some(name_str) = fname.to_str() else {
                continue;
            };
            if let Some(suffix) = name_str.strip_prefix("$I")
                && let Ok(buf) = std::fs::read(item.path())
                && let Some((ft, rec_path)) = parse_recycle_meta(&buf)
                && normalize_win(Path::new(&rec_path)) == target_norm
            {
                let r_path = sid_path.join(format!("$R{suffix}"));
                if r_path.exists() && best.as_ref().is_none_or(|(bft, _, _)| ft > *bft) {
                    best = Some((ft, r_path, item.path()));
                }
            }
        }
    }

    let Some((_, r_path, i_path)) = best else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "deleted item not found in recycle bin",
        ));
    };
    if let Some(parent) = orig_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&r_path, orig_path)?;
    let _ = std::fs::remove_file(&i_path);
    Ok(())
}

#[cfg(not(windows))]
pub fn restore_from_recycle_bin(_orig_path: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "recycle bin restore is windows-only",
    ))
}

/// Moves `from` back to `to`, falling back to `SHFileOperationW` across volumes.
pub fn move_path_back(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        return copy_or_move_paths(&[from.to_path_buf()], parent, true);
    }
    std::fs::rename(from, to)
}

/// Formats a `SystemTime` into `YYYY/MM/DD HH:MM`.
pub fn format_modified(time: Option<SystemTime>) -> String {
    let Some(t) = time else {
        return "--".to_owned();
    };
    let Ok(dur) = t.duration_since(UNIX_EPOCH) else {
        return "--".to_owned();
    };
    let Ok(secs) = i64::try_from(dur.as_secs()) else {
        return "--".to_owned();
    };
    let Ok(ts) = jiff::Timestamp::from_second(secs) else {
        return "--".to_owned();
    };
    static SYSTEM_TZ: std::sync::OnceLock<jiff::tz::TimeZone> = std::sync::OnceLock::new();
    let tz = SYSTEM_TZ.get_or_init(jiff::tz::TimeZone::system);
    let dt = ts.to_zoned(tz.clone());
    format!(
        "{:04}/{:02}/{:02} {:02}:{:02}",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute()
    )
}

/// Returns a concise Chinese type label for a directory entry.
pub fn entry_type_label(entry: &Entry) -> String {
    if entry.is_dir_like() {
        return "文件夹".to_owned();
    }
    let ext = entry.extension();
    if !ext.is_empty() && matches!(file_kind(entry), FileKind::Other | FileKind::Code) {
        return format!("{} 文件", ext.to_ascii_uppercase());
    }
    match file_kind(entry) {
        FileKind::Folder => "文件夹".to_owned(),
        FileKind::Image => "图像".to_owned(),
        FileKind::Video => "视频".to_owned(),
        FileKind::Audio => "音频".to_owned(),
        FileKind::Archive => "压缩包".to_owned(),
        FileKind::Code => "代码文件".to_owned(),
        FileKind::Text => "文本文档".to_owned(),
        FileKind::Pdf => "PDF 文档".to_owned(),
        FileKind::Document => "文档".to_owned(),
        FileKind::Spreadsheet => "表格".to_owned(),
        FileKind::Presentation => "演示文稿".to_owned(),
        FileKind::Executable => "应用程序".to_owned(),
        FileKind::Shortcut => "快捷方式".to_owned(),
        FileKind::Font => "字体文件".to_owned(),
        FileKind::DiskImage => "磁盘映像".to_owned(),
        FileKind::Other => "文件".to_owned(),
    }
}

/// Imports `PathBookmarks` from `%APPDATA%\Voidstar\FilePilot\FPilot-UserData.json` if present.
pub fn load_file_pilot_bookmarks() -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let path = PathBuf::from(appdata)
        .join("Voidstar")
        .join("FilePilot")
        .join("FPilot-UserData.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let Some(arr) = json.get("PathBookmarks").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let Some(p) = item.get("Path").and_then(|v| v.as_str()) else {
            continue;
        };
        let normalized = p.trim().replace('/', "\\");
        if normalized.is_empty() {
            continue;
        }
        let pb = PathBuf::from(normalized);
        if !out.contains(&pb) {
            out.push(pb);
        }
    }
    out
}
