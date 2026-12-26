//! Windows system queries (drives, known folders, shell open, formatting).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use arke_core::{Entry, EntryKind};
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
    /// Display title like `本地磁盘 (C:)` on Windows or volume label on Unix.
    pub fn display_title(&self) -> String {
        #[cfg(windows)]
        {
            format!("{} ({}:)", self.label, self.letter)
        }
        #[cfg(not(windows))]
        {
            if self.root == Path::new("/") {
                format!("{} (/)", self.label)
            } else {
                self.label.clone()
            }
        }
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

/// One deleted item aggregated from FreeDesktop Trash directories.
#[derive(Clone, Debug)]
pub struct TrashItem {
    /// Display filename.
    pub name: String,
    /// Original full path before deletion, if recorded in `.trashinfo`.
    pub orig_path: Option<PathBuf>,
    /// Formatted deletion timestamp (`YYYY-MM-DD HH:MM:SS`).
    pub deleted_at: String,
    /// File size in bytes (`0` for directories).
    pub size_bytes: u64,
    /// Whether the trashed item is a directory.
    pub is_dir: bool,
    /// Actual item path under `<trash_root>/files`.
    pub trashed_path: PathBuf,
    /// Corresponding metadata path under `<trash_root>/info`.
    pub info_path: Option<PathBuf>,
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

#[cfg(unix)]
fn statvfs_bytes(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;

    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut vfs = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c_path` is a NUL-terminated path string and `vfs` is a valid out buffer.
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), vfs.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    // SAFETY: `libc::statvfs` returned 0 and initialized `vfs`.
    let vfs = unsafe { vfs.assume_init() };
    let block_size = u128::from(if vfs.f_frsize > 0 {
        vfs.f_frsize
    } else {
        vfs.f_bsize
    });
    let total = u128::from(vfs.f_blocks).saturating_mul(block_size);
    let free = u128::from(vfs.f_bavail).saturating_mul(block_size);
    Some((
        u64::try_from(total).unwrap_or(u64::MAX),
        u64::try_from(free).unwrap_or(u64::MAX),
    ))
}

#[cfg(target_os = "linux")]
fn unescape_proc_mount(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && (b'0'..=b'7').contains(&bytes[i + 1])
            && (b'0'..=b'7').contains(&bytes[i + 2])
            && (b'0'..=b'7').contains(&bytes[i + 3])
        {
            let val = ((bytes[i + 1] - b'0') << 6)
                | ((bytes[i + 2] - b'0') << 3)
                | (bytes[i + 3] - b'0');
            out.push(val);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(target_os = "linux")]
fn linux_disk_labels() -> std::collections::HashMap<PathBuf, String> {
    let mut map = std::collections::HashMap::new();
    let Ok(entries) = std::fs::read_dir("/dev/disk/by-label") else {
        return map;
    };
    for entry in entries.flatten() {
        let link_path = entry.path();
        if let Ok(target) = std::fs::canonicalize(&link_path) {
            let label = unescape_proc_mount(&entry.file_name().to_string_lossy());
            if !label.is_empty() {
                map.insert(target, label);
            }
        }
    }
    map
}

#[cfg(target_os = "linux")]
fn is_ignored_linux_fs(fstype: &str) -> bool {
    matches!(
        fstype,
        "tmpfs"
            | "devtmpfs"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "squashfs"
            | "overlay"
            | "efivarfs"
            | "autofs"
            | "mqueue"
            | "hugetlbfs"
            | "debugfs"
            | "tracefs"
            | "pstore"
            | "securityfs"
            | "fusectl"
            | "configfs"
            | "nsfs"
            | "ramfs"
            | "devpts"
            | "binfmt_misc"
            | "rpc_pipefs"
            | "bpf"
    )
}

#[cfg(target_os = "linux")]
fn is_network_linux_fs(fstype: &str) -> bool {
    matches!(fstype, "cifs" | "smb3" | "nfs" | "nfs4" | "sshfs" | "fuse.rclone" | "fuse.sshfs")
}

/// Enumerates mounted drives on Unix/Linux with real `statvfs` capacities.
#[cfg(not(windows))]
pub fn query_drives() -> Vec<DriveInfo> {
    #[cfg(target_os = "linux")]
    {
        let labels = linux_disk_labels();
        let mut seen = std::collections::HashSet::new();
        let mut drives = Vec::new();

        if let Ok(contents) = std::fs::read_to_string("/proc/mounts") {
            for line in contents.lines() {
                let mut parts = line.split_whitespace();
                let Some(dev_raw) = parts.next() else {
                    continue;
                };
                let Some(mount_raw) = parts.next() else {
                    continue;
                };
                let Some(fstype) = parts.next() else {
                    continue;
                };

                if is_ignored_linux_fs(fstype) {
                    continue;
                }
                let mount_str = unescape_proc_mount(mount_raw);
                let mount_path = PathBuf::from(&mount_str);
                let is_root = mount_path == Path::new("/");
                let is_net = is_network_linux_fs(fstype);
                let is_dev = dev_raw.starts_with("/dev/");
                if !is_root && !is_dev && !is_net {
                    continue;
                }
                if mount_str == "/boot"
                    || mount_str.starts_with("/boot/")
                    || mount_str.starts_with("/snap/")
                    || mount_str.starts_with("/var/snap/")
                    || mount_str.starts_with("/var/lib/docker/")
                {
                    continue;
                }
                if !seen.insert(mount_path.clone()) {
                    continue;
                }

                let (total_bytes, free_bytes) = statvfs_bytes(&mount_path).unwrap_or((0, 0));
                let dev_canon = std::fs::canonicalize(unescape_proc_mount(dev_raw)).ok();
                let dev_label = dev_canon.as_ref().and_then(|d| labels.get(d)).cloned();

                let label = if is_root {
                    dev_label.unwrap_or_else(|| "系统根分区".to_owned())
                } else if let Some(lbl) = dev_label {
                    lbl
                } else {
                    mount_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| mount_str.clone())
                };
                let letter = if is_root {
                    '/'
                } else {
                    label.chars().next().unwrap_or('M')
                };
                let drive_kind = if is_net {
                    "网络驱动器"
                } else if mount_str.starts_with("/run/media/") || mount_str.starts_with("/media/") {
                    "可移动磁盘"
                } else {
                    "本地磁盘"
                };

                drives.push(DriveInfo {
                    root: mount_path,
                    letter,
                    label,
                    fs_name: fstype.to_ascii_uppercase(),
                    drive_kind: drive_kind.to_owned(),
                    total_bytes,
                    free_bytes,
                });
            }
        }

        if drives.is_empty() {
            let (total_bytes, free_bytes) = statvfs_bytes(Path::new("/")).unwrap_or((0, 0));
            drives.push(DriveInfo {
                root: PathBuf::from("/"),
                letter: '/',
                label: "系统根分区".to_owned(),
                fs_name: "ROOTFS".to_owned(),
                drive_kind: "本地磁盘".to_owned(),
                total_bytes,
                free_bytes,
            });
        } else {
            drives.sort_by(|a, b| {
                let a_root = a.root == Path::new("/");
                let b_root = b.root == Path::new("/");
                b_root.cmp(&a_root).then_with(|| a.root.cmp(&b.root))
            });
        }
        drives
    }

    #[cfg(not(target_os = "linux"))]
    {
        let (root_total, root_free) = statvfs_bytes(Path::new("/")).unwrap_or((0, 0));
        let mut drives = vec![DriveInfo {
            root: PathBuf::from("/"),
            letter: '/',
            label: "系统根分区".to_owned(),
            fs_name: "ROOTFS".to_owned(),
            drive_kind: "本地磁盘".to_owned(),
            total_bytes: root_total,
            free_bytes: root_free,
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
                let (total_bytes, free_bytes) = statvfs_bytes(&p).unwrap_or((0, 0));
                drives.push(DriveInfo {
                    root: p,
                    letter,
                    label,
                    fs_name: "挂载卷".to_owned(),
                    drive_kind: "可移动磁盘".to_owned(),
                    total_bytes,
                    free_bytes,
                });
            }
        }
        drives
    }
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
    out.push(PlaceItem {
        name: "回收站".to_owned(),
        path: Some(PathBuf::from("trash:/")),
        icon: Icon::Trash,
    });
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

#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxLaunchKind {
    ElfExecutable,
    ShebangScript,
    DesktopEntry,
    XdgOpen,
}

#[cfg(all(unix, not(target_os = "macos")))]
fn is_shared_library_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".so") || lower.contains(".so.")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read_elf_u16(buf: &[u8], off: usize, le: bool) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(if le {
        u16::from_le_bytes(bytes)
    } else {
        u16::from_be_bytes(bytes)
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read_elf_u32(buf: &[u8], off: usize, le: bool) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(if le {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read_elf_u64(buf: &[u8], off: usize, le: bool) -> Option<u64> {
    let bytes: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(if le {
        u64::from_le_bytes(bytes)
    } else {
        u64::from_be_bytes(bytes)
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn is_elf_executable(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut hdr = [0u8; 64];
    let Ok(n) = file.read(&mut hdr) else {
        return false;
    };
    if n < 52 || &hdr[0..4] != b"\x7FELF" {
        return false;
    }

    let ei_class = hdr[4]; // 1 = ELF32, 2 = ELF64
    let ei_data = hdr[5]; // 1 = LSB, 2 = MSB
    let is_64 = match ei_class {
        1 => false,
        2 => {
            if n < 64 {
                return false;
            }
            true
        }
        _ => return false,
    };
    let le = match ei_data {
        1 => true,
        2 => false,
        _ => return false,
    };

    let Some(e_type) = read_elf_u16(&hdr, 16, le) else {
        return false;
    };
    const ET_EXEC: u16 = 2;
    const ET_DYN: u16 = 3;
    if e_type == ET_EXEC {
        return true;
    }
    if e_type != ET_DYN {
        return false;
    }

    // Type-1 / Type-2 AppImages place "AI\x01" or "AI\x02" at e_ident[8..11], or use .AppImage.
    if matches!(&hdr[8..11], b"AI\x01" | b"AI\x02")
        || path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("appimage"))
    {
        return true;
    }

    let (e_phoff, e_phentsize, e_phnum) = if is_64 {
        let Some(phoff) = read_elf_u64(&hdr, 32, le) else {
            return false;
        };
        let Some(phentsize) = read_elf_u16(&hdr, 54, le) else {
            return false;
        };
        let Some(phnum) = read_elf_u16(&hdr, 56, le) else {
            return false;
        };
        (phoff, phentsize, phnum)
    } else {
        let Some(phoff) = read_elf_u32(&hdr, 28, le) else {
            return false;
        };
        let Some(phentsize) = read_elf_u16(&hdr, 42, le) else {
            return false;
        };
        let Some(phnum) = read_elf_u16(&hdr, 44, le) else {
            return false;
        };
        (u64::from(phoff), phentsize, phnum)
    };

    let min_phentsize = if is_64 { 56usize } else { 32usize };
    let entsize = usize::from(e_phentsize);
    if e_phoff == 0 || e_phnum == 0 || entsize < min_phentsize || entsize > 4096 {
        return false;
    }

    const PT_DYNAMIC: u32 = 2;
    const PT_INTERP: u32 = 3;
    const DT_NULL: u64 = 0;
    const DT_FLAGS_1: u64 = 0x6fff_fffb;
    const DF_1_PIE: u64 = 0x0800_0000;

    let count = usize::from(e_phnum).min(128);
    let Some(table_bytes) = count.checked_mul(entsize) else {
        return false;
    };
    if file.seek(SeekFrom::Start(e_phoff)).is_err() {
        return false;
    }
    let mut ph_buf = vec![0u8; table_bytes];
    if file.read_exact(&mut ph_buf).is_err() {
        return false;
    }

    let mut dynamic_span: Option<(u64, u64)> = None;
    for chunk in ph_buf.chunks_exact(entsize) {
        let Some(p_type) = read_elf_u32(chunk, 0, le) else {
            continue;
        };
        if p_type == PT_INTERP {
            return true;
        }
        if p_type == PT_DYNAMIC && dynamic_span.is_none() {
            let span = if is_64 {
                read_elf_u64(chunk, 8, le).zip(read_elf_u64(chunk, 32, le))
            } else {
                read_elf_u32(chunk, 4, le)
                    .map(u64::from)
                    .zip(read_elf_u32(chunk, 16, le).map(u64::from))
            };
            if let Some((off, size)) = span
                && off > 0
                && size > 0
            {
                dynamic_span = Some((off, size));
            }
        }
    }

    // Static-PIE binaries (such as modern static-pie AppImage runtimes) have ET_DYN without
    // PT_INTERP, so check PT_DYNAMIC for DF_1_PIE.
    if let Some((dyn_off, dyn_size)) = dynamic_span {
        let dyn_entsize = if is_64 { 16usize } else { 8usize };
        let max_bytes = 1024usize * dyn_entsize;
        let to_read = usize::try_from(dyn_size).unwrap_or(max_bytes).min(max_bytes);
        let entry_count = to_read / dyn_entsize;
        if entry_count > 0 && file.seek(SeekFrom::Start(dyn_off)).is_ok() {
            let mut dyn_buf = vec![0u8; entry_count * dyn_entsize];
            if file.read_exact(&mut dyn_buf).is_ok() {
                for entry in dyn_buf.chunks_exact(dyn_entsize) {
                    let (tag, val) = if is_64 {
                        let Some(t) = read_elf_u64(entry, 0, le) else {
                            break;
                        };
                        let Some(v) = read_elf_u64(entry, 8, le) else {
                            break;
                        };
                        (t, v)
                    } else {
                        let Some(t) = read_elf_u32(entry, 0, le).map(u64::from) else {
                            break;
                        };
                        let Some(v) = read_elf_u32(entry, 4, le).map(u64::from) else {
                            break;
                        };
                        (t, v)
                    };
                    if tag == DT_NULL {
                        break;
                    }
                    if tag == DT_FLAGS_1 && (val & DF_1_PIE) != 0 {
                        return true;
                    }
                }
            }
        }
    }

    false
}

#[cfg(all(unix, not(target_os = "macos")))]
fn is_shebang_script(path: &Path) -> bool {
    use std::io::Read;

    let allowed_ext = match path.extension().and_then(|e| e.to_str()) {
        None => true,
        Some(ext) => matches!(
            ext.to_ascii_lowercase().as_str(),
            "sh" | "bash" | "zsh" | "run" | "command"
        ),
    };
    if !allowed_ext {
        return false;
    }

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 256];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    if n < 3 || &buf[..2] != b"#!" {
        return false;
    }
    let line_bytes = buf[2..n]
        .iter()
        .position(|&b| b == b'\n' || b == b'\r')
        .map_or(&buf[2..n], |pos| &buf[2..2 + pos]);
    if line_bytes.contains(&0) {
        return false;
    }
    std::str::from_utf8(line_bytes)
        .ok()
        .is_some_and(|s| !s.trim().is_empty())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn detect_linux_launch_kind(path: &Path) -> LinuxLaunchKind {
    use std::os::unix::fs::PermissionsExt;

    let Ok(meta) = std::fs::metadata(path) else {
        return LinuxLaunchKind::XdgOpen;
    };
    if !meta.is_file() {
        return LinuxLaunchKind::XdgOpen;
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
    {
        return LinuxLaunchKind::DesktopEntry;
    }
    if (meta.permissions().mode() & 0o111) == 0 {
        return LinuxLaunchKind::XdgOpen;
    }
    if !is_shared_library_name(path) && is_elf_executable(path) {
        return LinuxLaunchKind::ElfExecutable;
    }
    if is_shebang_script(path) {
        return LinuxLaunchKind::ShebangScript;
    }
    LinuxLaunchKind::XdgOpen
}

#[cfg(all(unix, not(target_os = "macos")))]
#[derive(Debug, PartialEq, Eq)]
enum DesktopLaunchSpec {
    Command {
        program: String,
        args: Vec<String>,
        workdir: Option<PathBuf>,
        terminal: bool,
    },
    Link(String),
}

#[cfg(all(unix, not(target_os = "macos")))]
fn split_desktop_exec_args(exec_line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = exec_line.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                in_token = true;
            }
            Some('"') if ch == '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
                in_token = true;
            }
            Some(_) => {
                current.push(ch);
                in_token = true;
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                in_token = true;
            }
            None if ch == '\\' => {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
                in_token = true;
            }
            None if ch.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            None => {
                current.push(ch);
                in_token = true;
            }
        }
    }
    if in_token {
        tokens.push(current);
    }

    let mut out = Vec::with_capacity(tokens.len());
    for tok in tokens {
        let mut cleaned = String::with_capacity(tok.len());
        let mut it = tok.chars().peekable();
        while let Some(ch) = it.next() {
            if ch == '%' {
                match it.peek().copied() {
                    Some('%') => {
                        it.next();
                        cleaned.push('%');
                    }
                    Some(
                        'f' | 'F' | 'u' | 'U' | 'i' | 'c' | 'k' | 'd' | 'D' | 'n' | 'N' | 'v'
                        | 'm',
                    ) => {
                        it.next();
                    }
                    _ => cleaned.push('%'),
                }
            } else {
                cleaned.push(ch);
            }
        }
        if !cleaned.is_empty() {
            out.push(cleaned);
        }
    }
    out
}

#[cfg(all(unix, not(target_os = "macos")))]
fn parse_desktop_launch_spec(raw: &str) -> Option<DesktopLaunchSpec> {
    let mut in_entry = false;
    let mut entry_type: Option<String> = None;
    let mut exec_line: Option<String> = None;
    let mut url: Option<String> = None;
    let mut workdir: Option<PathBuf> = None;
    let mut terminal = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_entry {
                break;
            }
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "Type" => entry_type = Some(val.to_owned()),
            "Exec" => exec_line = Some(val.to_owned()),
            "URL" => url = Some(val.to_owned()),
            "Path" if !val.is_empty() => workdir = Some(PathBuf::from(val)),
            "Terminal" => terminal = val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if entry_type.as_deref() == Some("Link")
        && let Some(link) = url.filter(|u| !u.is_empty())
    {
        return Some(DesktopLaunchSpec::Link(link));
    }

    let exec = exec_line?;
    let mut parts = split_desktop_exec_args(&exec);
    if parts.is_empty() {
        return None;
    }
    let program = parts.remove(0);
    Some(DesktopLaunchSpec::Command {
        program,
        args: parts,
        workdir,
        terminal,
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_detached_command(mut cmd: std::process::Command, workdir: Option<&Path>) -> std::io::Result<()> {
    use std::process::Stdio;
    if let Some(dir) = workdir.filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch_linux_executable(path: &Path) {
    let cmd = std::process::Command::new(path);
    if let Err(err) = spawn_detached_command(cmd, path.parent()) {
        log::warn!("failed to execute {}: {err}", path.display());
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn launch_linux_desktop_entry(path: &Path) {
    let spec = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| parse_desktop_launch_spec(&raw));
    match spec {
        Some(DesktopLaunchSpec::Link(url)) => {
            if let Err(err) = std::process::Command::new("xdg-open").arg(&url).spawn() {
                log::warn!("failed to open desktop link {url}: {err}");
            }
        }
        Some(DesktopLaunchSpec::Command {
            program,
            args,
            workdir,
            terminal,
        }) => {
            let effective_dir = workdir.as_deref().or_else(|| path.parent());
            if terminal {
                let attempts: [(&str, &[&str]); 6] = [
                    ("konsole", &["-e"]),
                    ("kitty", &["--"]),
                    ("alacritty", &["-e"]),
                    ("wezterm", &["start", "--"]),
                    ("gnome-terminal", &["--"]),
                    ("x-terminal-emulator", &["-e"]),
                ];
                for (bin, flags) in attempts {
                    let mut cmd = std::process::Command::new(bin);
                    cmd.args(flags).arg(&program).args(&args);
                    if spawn_detached_command(cmd, effective_dir).is_ok() {
                        return;
                    }
                }
                log::warn!("no terminal emulator found to launch {}", path.display());
                return;
            }
            let mut cmd = std::process::Command::new(&program);
            cmd.args(&args);
            if let Err(err) = spawn_detached_command(cmd, effective_dir) {
                log::warn!("failed to launch desktop entry {}: {err}", path.display());
            }
        }
        None => {
            if let Err(err) = std::process::Command::new("xdg-open").arg(path).spawn() {
                log::warn!("failed to open {}: {err}", path.display());
            }
        }
    }
}

#[cfg(not(windows))]
pub fn open_file(path: PathBuf) {
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            if let Err(err) = std::process::Command::new("open").arg(&path).spawn() {
                log::warn!("failed to open {}: {err}", path.display());
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            match detect_linux_launch_kind(&path) {
                LinuxLaunchKind::ElfExecutable | LinuxLaunchKind::ShebangScript => {
                    launch_linux_executable(&path);
                }
                LinuxLaunchKind::DesktopEntry => {
                    launch_linux_desktop_entry(&path);
                }
                LinuxLaunchKind::XdgOpen => {
                    if let Err(err) = std::process::Command::new("xdg-open").arg(&path).spawn() {
                        log::warn!("failed to open {}: {err}", path.display());
                    }
                }
            }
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
        {
            let mut cmd = std::process::Command::new("open");
            if select {
                cmd.arg("-R");
            }
            if let Err(err) = cmd.arg(&path).spawn() {
                log::warn!("failed to reveal {}: {err}", path.display());
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let dir_target = if select {
                path.parent().unwrap_or(&path)
            } else {
                &path
            };
            // Prefer native system file managers directly so Arke Pilot does not re-open itself
            // when it is registered as the default `inode/directory` handler.
            for fm in ["dolphin", "nautilus", "nemo", "thunar", "pcmanfm-qt", "pcmanfm"] {
                let mut cmd = std::process::Command::new(fm);
                if select && matches!(fm, "dolphin" | "nautilus") {
                    cmd.arg("--select").arg(&path);
                } else {
                    cmd.arg(dir_target);
                }
                if cmd.spawn().is_ok() {
                    return;
                }
            }
            if let Err(err) = std::process::Command::new("xdg-open").arg(dir_target).spawn() {
                log::warn!("failed to reveal {}: {err}", path.display());
            }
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
            let attempts: [(&str, &[&str]); 6] = [
                ("konsole", &["--workdir"]),
                ("kitty", &["--directory"]),
                ("alacritty", &["--working-directory"]),
                ("wezterm", &["start", "--cwd"]),
                ("gnome-terminal", &["--working-directory"]),
                ("x-terminal-emulator", &[]),
            ];
            for (bin, flags) in attempts {
                let mut cmd = std::process::Command::new(bin);
                for f in flags {
                    cmd.arg(f);
                }
                if flags.is_empty() {
                    cmd.current_dir(&dir);
                } else {
                    cmd.arg(&dir);
                }
                if cmd.spawn().is_ok() {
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
fn remove_entry_permanently(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(not(windows))]
fn xdg_home_trash_dir() -> Option<PathBuf> {
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(data_home).join("Trash"));
    }
    std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(|h| PathBuf::from(h).join(".local/share/Trash"))
}

#[cfg(not(windows))]
fn trash_percent_encode(path: &Path) -> String {
    let bytes = path.to_string_lossy();
    let mut out = String::with_capacity(bytes.len());
    for b in bytes.as_bytes() {
        let safe = matches!(
            b,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/'
        );
        if safe {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[cfg(not(windows))]
fn trash_percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(not(windows))]
fn trash_deletion_timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0);
    if let Ok(ts) = jiff::Timestamp::from_second(secs) {
        let dt = ts.to_zoned(jiff::tz::TimeZone::system());
        return format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second()
        );
    }
    "1970-01-01T00:00:00".to_owned()
}

#[cfg(not(windows))]
fn move_to_trash_dir(path: &Path, trash_root: &Path) -> std::io::Result<()> {
    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    std::fs::create_dir_all(&files_dir)?;
    std::fs::create_dir_all(&info_dir)?;

    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let base_name = abs_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "item".to_owned());

    let mut trash_name = base_name.clone();
    let mut counter = 2usize;
    while files_dir.join(&trash_name).symlink_metadata().is_ok()
        || info_dir
            .join(format!("{trash_name}.trashinfo"))
            .symlink_metadata()
            .is_ok()
    {
        trash_name = format!("{base_name}.{counter}");
        counter += 1;
    }

    let info_path = info_dir.join(format!("{trash_name}.trashinfo"));
    let dest_path = files_dir.join(&trash_name);
    let info_body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        trash_percent_encode(&abs_path),
        trash_deletion_timestamp()
    );
    std::fs::write(&info_path, info_body)?;

    if std::fs::rename(&abs_path, &dest_path).is_err() {
        if let Err(err) = copy_recursive(&abs_path, &dest_path)
            .and_then(|()| remove_entry_permanently(&abs_path))
        {
            let _ = std::fs::remove_file(&info_path);
            let _ = remove_entry_permanently(&dest_path);
            return Err(err);
        }
    }
    Ok(())
}

/// Deletes `paths` to the FreeDesktop Trash (or permanently when `permanent == true`).
#[cfg(not(windows))]
pub fn delete_paths(paths: &[PathBuf], permanent: bool) -> std::io::Result<()> {
    for p in paths {
        if permanent {
            remove_entry_permanently(p)?;
            continue;
        }
        let gio_ok = std::process::Command::new("gio")
            .arg("trash")
            .arg("--")
            .arg(p)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if gio_ok {
            continue;
        }
        let Some(trash_root) = xdg_home_trash_dir() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "HOME/XDG_DATA_HOME not set for Trash",
            ));
        };
        move_to_trash_dir(p, &trash_root)?;
    }
    Ok(())
}

/// Copies or moves `sources` into `dest_dir` with automatic collision renaming.
#[cfg(windows)]
pub fn copy_or_move_paths(
    sources: &[PathBuf],
    dest_dir: &Path,
    is_cut: bool,
) -> std::io::Result<Vec<(PathBuf, PathBuf)>> {
    use windows::Win32::UI::Shell::{
        FO_COPY, FO_MOVE, FOF_ALLOWUNDO, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI,
        FOF_RENAMEONCOLLISION, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    use windows::core::PCWSTR;

    if sources.is_empty() {
        return Ok(Vec::new());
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
        let done = sources
            .iter()
            .filter_map(|src| {
                if is_cut && src.parent() == Some(dest_dir) {
                    return None;
                }
                let name = src.file_name()?;
                Some((src.clone(), dest_dir.join(name)))
            })
            .collect();
        Ok(done)
    } else {
        Err(std::io::Error::other(format!("SHFileOperationW copy/move failed: {rc}")))
    }
}

#[cfg(not(windows))]
fn copy_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        #[cfg(unix)]
        {
            let target = std::fs::read_link(src)?;
            std::os::unix::fs::symlink(target, dst)?;
            return Ok(());
        }
        #[cfg(not(unix))]
        {
            std::fs::copy(src, dst)?;
            return Ok(());
        }
    }
    if ft.is_dir() {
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
fn unique_dest_path(dest_dir: &Path, name: &std::ffi::OsStr, is_dir: bool) -> PathBuf {
    let candidate = dest_dir.join(name);
    if candidate.symlink_metadata().is_err() {
        return candidate;
    }
    let name_str = name.to_string_lossy();
    let (stem, ext) = if is_dir {
        (name_str.as_ref(), None)
    } else if let Some((s, e)) = name_str.rsplit_once('.')
        && !s.is_empty()
    {
        (s, Some(e))
    } else {
        (name_str.as_ref(), None)
    };
    for n in 2..=9999 {
        let next_name = match ext {
            Some(e) => format!("{stem} ({n}).{e}"),
            None => format!("{stem} ({n})"),
        };
        let next = dest_dir.join(next_name);
        if next.symlink_metadata().is_err() {
            return next;
        }
    }
    dest_dir.join(format!("{name_str}.copy"))
}

#[cfg(not(windows))]
pub fn copy_or_move_paths(
    sources: &[PathBuf],
    dest_dir: &Path,
    is_cut: bool,
) -> std::io::Result<Vec<(PathBuf, PathBuf)>> {
    let mut done = Vec::new();
    for src in sources {
        let Some(name) = src.file_name() else {
            continue;
        };
        if is_cut && src.parent() == Some(dest_dir) {
            continue;
        }
        let is_dir_src = std::fs::symlink_metadata(src).is_ok_and(|m| m.file_type().is_dir());
        let dst = unique_dest_path(dest_dir, name, is_dir_src);
        if is_cut {
            if std::fs::rename(src, &dst).is_err() {
                copy_recursive(src, &dst)?;
                remove_entry_permanently(src)?;
            }
        } else {
            copy_recursive(src, &dst)?;
        }
        done.push((src.clone(), dst));
    }
    Ok(done)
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
        let cfg_dir = cfg_path.parent().unwrap_or_else(|| Path::new("."));
        let backup_path = cfg_dir.join("pilot-folder-handler-backup.json");
        let dir_drive_backup = cfg_dir.join("pilot-dir-drive-backup.json");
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
            .map_err(|e| e.to_string())?;
            sync_dir_and_drive_handlers(&reg, &dir_drive_backup, &exe, true)?;
        } else {
            arke_core::folder_handler::restore(&reg, &backup)
                .map(|_| ())
                .map_err(|e| e.to_string())?;
            sync_dir_and_drive_handlers(&reg, &dir_drive_backup, &exe, false)?;
        }
        // SAFETY: SHChangeNotify with SHCNE_ASSOCCHANGED and null pointers is a thread-safe Shell notification.
        unsafe {
            windows::Win32::UI::Shell::SHChangeNotify(
                windows::Win32::UI::Shell::SHCNE_ASSOCCHANGED,
                windows::Win32::UI::Shell::SHCNF_IDLIST,
                None,
                None,
            );
        }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        sync_linux_default_file_manager(enable, win_e)
    }
    #[cfg(all(not(windows), not(target_os = "linux")))]
    {
        let _ = (enable, win_e);
        Err("当前系统暂不支持接管默认文件管理器".to_owned())
    }
}

#[cfg(target_os = "linux")]
#[derive(serde::Serialize, serde::Deserialize)]
struct LinuxFmBackup {
    prev_desktop: Option<String>,
}

#[cfg(target_os = "linux")]
const HYPR_WIN_E_START: &str = "-- [arke-pilot-win-e]";
#[cfg(target_os = "linux")]
const HYPR_WIN_E_END: &str = "-- [/arke-pilot-win-e]";

#[cfg(target_os = "linux")]
fn remove_hypr_win_e_block(src: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed == HYPR_WIN_E_START {
            skipping = true;
            continue;
        }
        if skipping {
            if trimmed == HYPR_WIN_E_END {
                skipping = false;
            }
            continue;
        }
        out.push(line);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    let mut joined = out.join("\n");
    if !joined.is_empty() {
        joined.push('\n');
    }
    joined
}

#[cfg(target_os = "linux")]
fn upsert_hypr_win_e_block(src: &str, exe: &Path) -> String {
    let cleaned = remove_hypr_win_e_block(src);
    let exe_str = exe.to_string_lossy();
    let cmd = if exe_str.contains(' ') {
        format!("\"{exe_str}\" --home")
    } else {
        format!("{exe_str} --home")
    };
    let escaped = cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let block = format!(
        "{HYPR_WIN_E_START}\nhl.unbind(\"SUPER + E\")\nhl.bind(\"SUPER + E\", hl.dsp.exec_cmd(\"{escaped}\"))\n{HYPR_WIN_E_END}\n"
    );
    if cleaned.is_empty() {
        block
    } else {
        format!("{cleaned}\n{block}")
    }
}

#[cfg(target_os = "linux")]
fn detect_fallback_linux_fm() -> Option<&'static str> {
    const CANDIDATES: [&str; 6] = [
        "org.kde.dolphin.desktop",
        "org.gnome.Nautilus.desktop",
        "thunar.desktop",
        "nemo.desktop",
        "pcmanfm-qt.desktop",
        "pcmanfm.desktop",
    ];
    for id in CANDIDATES {
        if Path::new("/usr/share/applications").join(id).exists() {
            return Some(id);
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn ensure_linux_desktop_entry(exe: &Path) -> Result<(), String> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Err("未找到 HOME 环境变量".to_owned());
    };
    let apps_dir = home.join(".local/share/applications");
    let desktop_path = apps_dir.join("arke-pilot.desktop");
    if let Ok(existing) = std::fs::read_to_string(&desktop_path)
        && existing.contains("x-scheme-handler/trash")
    {
        return Ok(());
    }
    std::fs::create_dir_all(&apps_dir).map_err(|e| e.to_string())?;
    let exe_str = exe.to_string_lossy();
    let exec_line = if exe_str.contains(' ') {
        format!("\"{exe_str}\" %U")
    } else {
        format!("{exe_str} %U")
    };
    let body = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Arke Pilot\n\
         Name[zh_CN]=Arke Pilot 文件管理器\n\
         GenericName=File Manager\n\
         GenericName[zh_CN]=文件管理器\n\
         Comment=Material 3 file manager built on the Arke core\n\
         Comment[zh_CN]=基于 Arke 内核的 Material Design 3 高速文件管理器\n\
         Exec={exec_line}\n\
         Icon=arke-pilot\n\
         Terminal=false\n\
         Categories=System;FileManager;\n\
         Keywords=files;folder;explorer;manager;file;文件;文件夹;管理器;\n\
         MimeType=inode/directory;x-scheme-handler/trash;\n\
         StartupNotify=true\n\
         StartupWMClass=arke-pilot\n"
    );
    std::fs::write(&desktop_path, body).map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
fn sync_hypr_win_e(enable: bool, exe: &Path) -> Result<(), String> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(());
    };
    let dms_dir = home.join(".config/hypr/dms");
    if !dms_dir.exists() {
        return Ok(());
    }
    let binds_path = dms_dir.join("binds-user.lua");
    let existing = if binds_path.exists() {
        std::fs::read_to_string(&binds_path).map_err(|e| e.to_string())?
    } else {
        String::new()
    };
    let next = if enable {
        upsert_hypr_win_e_block(&existing, exe)
    } else {
        if !existing.contains(HYPR_WIN_E_START) {
            return Ok(());
        }
        remove_hypr_win_e_block(&existing)
    };
    if next != existing {
        std::fs::write(&binds_path, next).map_err(|e| e.to_string())?;
        let _ = std::process::Command::new("hyprctl").arg("reload").status();
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn build_dbus_fm1_script(exe: &Path) -> String {
    let exe_escaped = exe
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let template = r#"#!/usr/bin/env python3
import os
import signal
import subprocess
from urllib.parse import unquote, urlparse
import gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib

signal.signal(signal.SIGCHLD, signal.SIG_IGN)
EXE = "__EXE__"
IFACE_XML = """
<node>
  <interface name="org.freedesktop.FileManager1">
    <method name="ShowFolders">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItems">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
    <method name="ShowItemProperties">
      <arg type="as" name="URIs" direction="in"/>
      <arg type="s" name="StartupId" direction="in"/>
    </method>
  </interface>
</node>
"""


def uri_to_dir(raw, parent_for_files):
    if raw.startswith("file://"):
        path = unquote(urlparse(raw).path)
    else:
        path = raw
    if not path:
        return None
    if parent_for_files or os.path.isfile(path):
        parent = os.path.dirname(path.rstrip("/"))
        return parent or "/"
    return path


def launch(uris, parent_for_files):
    seen = []
    for u in uris:
        d = uri_to_dir(u, parent_for_files)
        if d and d not in seen:
            seen.append(d)
    devnull = subprocess.DEVNULL
    if not seen:
        subprocess.Popen(
            [EXE, "--home"],
            start_new_session=True,
            stdin=devnull,
            stdout=devnull,
            stderr=devnull,
        )
        return
    for d in seen:
        subprocess.Popen(
            [EXE, d],
            start_new_session=True,
            stdin=devnull,
            stdout=devnull,
            stderr=devnull,
        )


def on_method_call(conn, sender, obj_path, iface, method, params, invocation):
    uris, _startup_id = params.unpack()
    if method == "ShowFolders":
        launch(uris, False)
    elif method in ("ShowItems", "ShowItemProperties"):
        launch(uris, True)
    invocation.return_value(None)


def on_bus_acquired(conn, name):
    node = Gio.DBusNodeInfo.new_for_xml(IFACE_XML)
    conn.register_object(
        "/org/freedesktop/FileManager1",
        node.interfaces[0],
        on_method_call,
        None,
        None,
    )


def on_name_lost(conn, name):
    loop.quit()


loop = GLib.MainLoop()
flags = Gio.BusNameOwnerFlags.ALLOW_REPLACEMENT | Gio.BusNameOwnerFlags.REPLACE
Gio.bus_own_name(
    Gio.BusType.SESSION,
    "org.freedesktop.FileManager1",
    flags,
    on_bus_acquired,
    None,
    on_name_lost,
)
loop.run()
"#;
    template.replace("__EXE__", &exe_escaped)
}

#[cfg(target_os = "linux")]
fn reload_session_dbus() {
    let _ = std::process::Command::new("dbus-send")
        .args([
            "--session",
            "--type=method_call",
            "--dest=org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus.ReloadConfig",
        ])
        .status();
}

#[cfg(target_os = "linux")]
fn sync_linux_dbus_filemanager1(enable: bool, exe: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Ok(());
    };
    let libexec_dir = home.join(".local/libexec");
    let script_path = libexec_dir.join("arke-pilot-fm1.py");
    let dbus_dir = home.join(".local/share/dbus-1/services");
    let service_path = dbus_dir.join("org.freedesktop.FileManager1.service");

    if enable {
        std::fs::create_dir_all(&libexec_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dbus_dir).map_err(|e| e.to_string())?;

        let script_body = build_dbus_fm1_script(exe);
        let script_changed = std::fs::read_to_string(&script_path).ok().as_deref() != Some(&script_body);
        if script_changed {
            std::fs::write(&script_path, script_body).map_err(|e| e.to_string())?;
            let mut perms = std::fs::metadata(&script_path)
                .map_err(|e| e.to_string())?
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).map_err(|e| e.to_string())?;
        }

        let service_body = format!(
            "[D-BUS Service]\nName=org.freedesktop.FileManager1\nExec={}\n",
            script_path.display()
        );
        let service_changed = std::fs::read_to_string(&service_path).ok().as_deref() != Some(&service_body);
        if service_changed {
            std::fs::write(&service_path, service_body).map_err(|e| e.to_string())?;
        }

        if script_changed || service_changed {
            reload_session_dbus();
        }

        let already_running = std::process::Command::new("pgrep")
            .args(["-f", "arke-pilot-fm1.py"])
            .status()
            .is_ok_and(|s| s.success());
        if script_changed || !already_running {
            let _ = std::process::Command::new("systemctl")
                .args(["--user", "stop", "plasma-dolphin.service"])
                .status();
            let _ = std::process::Command::new("pkill")
                .args(["-f", "dolphin --daemon"])
                .status();
            let _ = std::process::Command::new("pkill")
                .args(["-f", "arke-pilot-fm1.py"])
                .status();
            let _ = std::process::Command::new(&script_path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
    } else {
        let _ = std::fs::remove_file(&service_path);
        let _ = std::fs::remove_file(&script_path);
        let _ = std::process::Command::new("pkill")
            .args(["-f", "arke-pilot-fm1.py"])
            .status();
        reload_session_dbus();
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn mimeapps_has_arke_pilot_for(contents: &str, mime: &str) -> bool {
    let prefix = format!("{mime}=");
    let mut in_default_apps = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_default_apps = trimmed == "[Default Applications]";
            continue;
        }
        if in_default_apps && let Some(val) = trimmed.strip_prefix(&prefix) {
            return val
                .split(';')
                .next()
                .is_some_and(|first| first.trim() == "arke-pilot.desktop");
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn linux_mime_is_arke_pilot(mime: &str) -> bool {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
    let Some(dir) = config_dir else {
        return false;
    };
    let mimeapps = dir.join("mimeapps.list");
    std::fs::read_to_string(mimeapps)
        .ok()
        .is_some_and(|raw| mimeapps_has_arke_pilot_for(&raw, mime))
}

#[cfg(target_os = "linux")]
fn sync_linux_default_file_manager(enable: bool, win_e: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let cfg_path = crate::config::config_path();
    let cfg_dir = cfg_path.parent().unwrap_or_else(|| Path::new("."));
    let backup_path = cfg_dir.join("pilot-linux-fm-backup.json");

    if enable {
        if !backup_path.exists() {
            let current = std::process::Command::new("xdg-mime")
                .args(["query", "default", "inode/directory"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                .filter(|s| !s.is_empty() && s != "arke-pilot.desktop");
            if let Some(parent) = backup_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let json = serde_json::to_string_pretty(&LinuxFmBackup {
                prev_desktop: current,
            })
            .map_err(|e| e.to_string())?;
            std::fs::write(&backup_path, json).map_err(|e| e.to_string())?;
        }
        ensure_linux_desktop_entry(&exe)?;
        if !linux_mime_is_arke_pilot("inode/directory") {
            let status = std::process::Command::new("xdg-mime")
                .args(["default", "arke-pilot.desktop", "inode/directory"])
                .status()
                .map_err(|e| format!("执行 xdg-mime 失败: {e}"))?;
            if !status.success() {
                return Err(format!("xdg-mime default 返回失败: {status}"));
            }
        }
        if !linux_mime_is_arke_pilot("x-scheme-handler/trash") {
            let _ = std::process::Command::new("xdg-mime")
                .args(["default", "arke-pilot.desktop", "x-scheme-handler/trash"])
                .status();
        }
        sync_linux_dbus_filemanager1(true, &exe)?;
        sync_hypr_win_e(win_e, &exe)?;
        Ok(())
    } else {
        let prev = if backup_path.exists() {
            std::fs::read_to_string(&backup_path)
                .ok()
                .and_then(|raw| serde_json::from_str::<LinuxFmBackup>(&raw).ok())
                .and_then(|b| b.prev_desktop)
        } else {
            None
        };
        let restore_desktop = prev
            .filter(|s| !s.is_empty() && s != "arke-pilot.desktop")
            .or_else(|| detect_fallback_linux_fm().map(str::to_owned));
        if let Some(target) = restore_desktop {
            let status = std::process::Command::new("xdg-mime")
                .args(["default", &target, "inode/directory"])
                .status()
                .map_err(|e| format!("执行 xdg-mime 还原失败: {e}"))?;
            if !status.success() {
                return Err(format!("xdg-mime 还原返回失败: {status}"));
            }
        }
        let _ = std::fs::remove_file(&backup_path);
        sync_linux_dbus_filemanager1(false, &exe)?;
        sync_hypr_win_e(false, &exe)?;
        Ok(())
    }
}

/// Overrides/restores `HKCU\Software\Classes\Directory` and `Drive` `open` verbs, which take
/// precedence over `Folder` when another file manager (such as File Pilot) has claimed them.
#[cfg(windows)]
fn sync_dir_and_drive_handlers(
    reg: &impl arke_core::folder_handler::Registry,
    backup_path: &Path,
    exe: &Path,
    enable: bool,
) -> Result<(), String> {
    use arke_core::folder_handler::{CLASSES, RegValue};

    let targets: [(String, &'static str); 6] = [
        (format!(r"{CLASSES}\Directory\shell"), ""),
        (format!(r"{CLASSES}\Directory\shell\open\command"), ""),
        (format!(r"{CLASSES}\Directory\shell\open\command"), "DelegateExecute"),
        (format!(r"{CLASSES}\Drive\shell"), ""),
        (format!(r"{CLASSES}\Drive\shell\open\command"), ""),
        (format!(r"{CLASSES}\Drive\shell\open\command"), "DelegateExecute"),
    ];

    if enable {
        if !backup_path.exists() {
            let mut entries: Vec<(String, String, Option<RegValue>)> =
                Vec::with_capacity(targets.len());
            for (k, v) in &targets {
                let prev = reg.read(k, v).map_err(|e| e.to_string())?;
                entries.push((k.clone(), (*v).to_owned(), prev));
            }
            if let Some(parent) = backup_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let json = serde_json::to_string_pretty(&entries).map_err(|e| e.to_string())?;
            std::fs::write(backup_path, json).map_err(|e| e.to_string())?;
        }
        let cmd = RegValue::sz(&format!("\"{}\" \"%1\"", exe.display()));
        let empty = RegValue::sz("");
        let open = RegValue::sz("open");
        reg.write(&targets[0].0, targets[0].1, &open)
            .map_err(|e| e.to_string())?;
        reg.write(&targets[1].0, targets[1].1, &cmd)
            .map_err(|e| e.to_string())?;
        reg.write(&targets[2].0, targets[2].1, &empty)
            .map_err(|e| e.to_string())?;
        reg.write(&targets[3].0, targets[3].1, &open)
            .map_err(|e| e.to_string())?;
        reg.write(&targets[4].0, targets[4].1, &cmd)
            .map_err(|e| e.to_string())?;
        reg.write(&targets[5].0, targets[5].1, &empty)
            .map_err(|e| e.to_string())?;
    } else {
        if backup_path.exists() {
            let raw = std::fs::read_to_string(backup_path).map_err(|e| e.to_string())?;
            let entries: Vec<(String, String, Option<RegValue>)> =
                serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            for (k, v, prev) in entries {
                match prev {
                    Some(val) => reg.write(&k, &v, &val).map_err(|e| e.to_string())?,
                    None => reg.delete_value(&k, &v).map_err(|e| e.to_string())?,
                }
            }
            let _ = std::fs::remove_file(backup_path);
        }
        for cmd_key in [&targets[1].0, &targets[4].0] {
            if let Ok(Some(val)) = reg.read(cmd_key, "")
                && val
                    .as_sz()
                    .is_some_and(|s| s.to_ascii_lowercase().contains("arke-pilot.exe"))
            {
                let _ = reg.delete_value(cmd_key, "");
                let _ = reg.delete_value(cmd_key, "DelegateExecute");
            }
        }
        for key in [
            format!(r"{CLASSES}\Directory\shell\open\command"),
            format!(r"{CLASSES}\Directory\shell\open"),
            format!(r"{CLASSES}\Directory\shell"),
            format!(r"{CLASSES}\Drive\shell\open\command"),
            format!(r"{CLASSES}\Drive\shell\open"),
            format!(r"{CLASSES}\Drive\shell"),
        ] {
            let _ = reg.delete_key_if_empty(&key);
        }
    }
    Ok(())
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
fn candidate_trash_roots(orig_path: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home_trash) = xdg_home_trash_dir() {
        roots.push(home_trash);
    }
    #[cfg(unix)]
    {
        // SAFETY: geteuid() takes no pointers and always succeeds.
        let uid = unsafe { libc::geteuid() };
        let trash_name = format!(".Trash-{uid}");
        for anc in orig_path.ancestors().skip(1) {
            let cand = anc.join(&trash_name);
            if cand.is_dir() && !roots.contains(&cand) {
                roots.push(cand);
            }
        }
    }
    roots
}

#[cfg(not(windows))]
fn restore_from_trash_roots(orig_path: &Path, roots: &[PathBuf]) -> std::io::Result<()> {
    let mut best: Option<(String, PathBuf, PathBuf)> = None;
    for trash_root in roots {
        let info_dir = trash_root.join("info");
        let files_dir = trash_root.join("files");
        let Ok(iter) = std::fs::read_dir(&info_dir) else {
            continue;
        };
        for item in iter.flatten() {
            let info_path = item.path();
            let fname = item.file_name();
            let Some(fname_str) = fname.to_str() else {
                continue;
            };
            let Some(stem) = fname_str.strip_suffix(".trashinfo") else {
                continue;
            };
            let Ok(raw) = std::fs::read_to_string(&info_path) else {
                continue;
            };
            let mut parsed_path: Option<PathBuf> = None;
            let mut deletion_date = String::new();
            for line in raw.lines() {
                let t = line.trim();
                if let Some(v) = t.strip_prefix("Path=") {
                    let decoded = trash_percent_decode(v);
                    let pb = PathBuf::from(&decoded);
                    parsed_path = if pb.is_absolute() {
                        Some(pb)
                    } else {
                        trash_root.parent().map(|mount| mount.join(pb))
                    };
                } else if let Some(v) = t.strip_prefix("DeletionDate=") {
                    deletion_date = v.to_owned();
                }
            }
            if parsed_path.as_deref() == Some(orig_path) {
                let trashed_item = files_dir.join(stem);
                if trashed_item.symlink_metadata().is_ok()
                    && best
                        .as_ref()
                        .is_none_or(|(best_dt, _, _)| deletion_date > *best_dt)
                {
                    best = Some((deletion_date, trashed_item, info_path));
                }
            }
        }
    }

    let Some((_, trashed_item, info_path)) = best else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "在回收站中未找到该项目的可还原记录",
        ));
    };
    move_path_back(&trashed_item, orig_path)?;
    let _ = std::fs::remove_file(&info_path);
    Ok(())
}

#[cfg(not(windows))]
fn all_trash_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(home_trash) = xdg_home_trash_dir() {
        roots.push(home_trash);
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: geteuid() takes no pointers and always succeeds.
        let uid = unsafe { libc::geteuid() };
        let per_user = format!(".Trash-{uid}");
        let uid_str = uid.to_string();
        if let Ok(contents) = std::fs::read_to_string("/proc/mounts") {
            for line in contents.lines() {
                let mut parts = line.split_whitespace();
                let Some(_dev_raw) = parts.next() else {
                    continue;
                };
                let Some(mount_raw) = parts.next() else {
                    continue;
                };
                let Some(fstype) = parts.next() else {
                    continue;
                };
                if is_ignored_linux_fs(fstype) {
                    continue;
                }
                let mount_str = unescape_proc_mount(mount_raw);
                if mount_str == "/boot"
                    || mount_str.starts_with("/boot/")
                    || mount_str.starts_with("/snap/")
                    || mount_str.starts_with("/var/snap/")
                    || mount_str.starts_with("/var/lib/docker/")
                {
                    continue;
                }
                let mount_path = PathBuf::from(&mount_str);
                for cand in [
                    mount_path.join(&per_user),
                    mount_path.join(".Trash").join(&uid_str),
                ] {
                    if cand.join("files").is_dir() && !roots.contains(&cand) {
                        roots.push(cand);
                    }
                }
            }
        }
    }
    roots
}

#[cfg(not(windows))]
fn parse_trashinfo_file(trash_root: &Path, info_path: &Path) -> (Option<PathBuf>, String) {
    let Ok(raw) = std::fs::read_to_string(info_path) else {
        return (None, String::new());
    };
    let mut parsed_path: Option<PathBuf> = None;
    let mut deletion_date = String::new();
    for line in raw.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("Path=") {
            let decoded = trash_percent_decode(v);
            let pb = PathBuf::from(&decoded);
            parsed_path = if pb.is_absolute() {
                Some(pb)
            } else {
                trash_root.parent().map(|mount| mount.join(pb))
            };
        } else if let Some(v) = t.strip_prefix("DeletionDate=") {
            deletion_date = v.replace('T', " ");
        }
    }
    (parsed_path, deletion_date)
}

#[cfg(not(windows))]
fn list_trash_items_from_roots(roots: &[PathBuf]) -> Vec<TrashItem> {
    let mut items = Vec::new();
    for trash_root in roots {
        let files_dir = trash_root.join("files");
        let info_dir = trash_root.join("info");
        let Ok(iter) = std::fs::read_dir(&files_dir) else {
            continue;
        };
        for entry in iter.flatten() {
            let trashed_path = entry.path();
            let fname = entry.file_name();
            let fname_lossy = fname.to_string_lossy();
            let candidate_info = info_dir.join(format!("{fname_lossy}.trashinfo"));
            let (info_path, orig_path, deleted_at) = if candidate_info.is_file() {
                let (orig, dt) = parse_trashinfo_file(trash_root, &candidate_info);
                (Some(candidate_info), orig, dt)
            } else {
                (None, None, String::new())
            };
            let name = orig_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fname_lossy.into_owned());
            let meta = trashed_path.symlink_metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            let size_bytes = if is_dir {
                0
            } else {
                meta.as_ref().map_or(0, std::fs::Metadata::len)
            };
            items.push(TrashItem {
                name,
                orig_path,
                deleted_at,
                size_bytes,
                is_dir,
                trashed_path,
                info_path,
            });
        }
    }
    items.sort_by(|a, b| {
        b.deleted_at
            .cmp(&a.deleted_at)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    items
}

/// Lists all items currently stored across user and mounted-volume FreeDesktop Trash directories.
pub fn list_trash_items() -> Vec<TrashItem> {
    #[cfg(not(windows))]
    {
        list_trash_items_from_roots(&all_trash_roots())
    }
    #[cfg(windows)]
    {
        Vec::new()
    }
}

/// Restores a [`TrashItem`] back to its recorded original path (avoiding overwrites).
pub fn restore_trash_item(item: &TrashItem) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let Some(orig_path) = &item.orig_path else {
            return Err("缺少原路径记录，无法还原".to_owned());
        };
        let dest = if orig_path.symlink_metadata().is_ok() {
            let parent = orig_path.parent().unwrap_or_else(|| Path::new("/"));
            let file_name = orig_path
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new(&item.name));
            unique_dest_path(parent, file_name, item.is_dir)
        } else {
            orig_path.clone()
        };
        move_path_back(&item.trashed_path, &dest).map_err(|e| e.to_string())?;
        if let Some(info_path) = &item.info_path {
            let _ = std::fs::remove_file(info_path);
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = item;
        Err("Windows 暂未实现回收站视图操作".to_owned())
    }
}

/// Permanently deletes a single [`TrashItem`] and its `.trashinfo` metadata.
pub fn delete_trash_item_permanently(item: &TrashItem) -> Result<(), String> {
    #[cfg(not(windows))]
    {
        let meta = std::fs::symlink_metadata(&item.trashed_path).map_err(|e| e.to_string())?;
        let ft = meta.file_type();
        if ft.is_dir() && !ft.is_symlink() {
            std::fs::remove_dir_all(&item.trashed_path).map_err(|e| e.to_string())?;
        } else {
            std::fs::remove_file(&item.trashed_path).map_err(|e| e.to_string())?;
        }
        if let Some(info_path) = &item.info_path {
            let _ = std::fs::remove_file(info_path);
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = item;
        Err("Windows 暂未实现回收站视图操作".to_owned())
    }
}

/// Empties all FreeDesktop Trash directories, returning the count of removed items.
pub fn empty_trash() -> Result<usize, String> {
    #[cfg(not(windows))]
    {
        let roots = all_trash_roots();
        let items = list_trash_items_from_roots(&roots);
        let mut removed = 0usize;
        for item in &items {
            delete_trash_item_permanently(item)?;
            removed += 1;
        }
        for root in &roots {
            let info_dir = root.join("info");
            if let Ok(entries) = std::fs::read_dir(&info_dir) {
                for entry in entries.flatten() {
                    if entry
                        .file_name()
                        .to_str()
                        .is_some_and(|n| n.ends_with(".trashinfo"))
                    {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
        Ok(removed)
    }
    #[cfg(windows)]
    {
        Err("Windows 暂未实现回收站视图操作".to_owned())
    }
}

/// Restores `orig_path` from the FreeDesktop Trash (`~/.local/share/Trash` or mount `.Trash-<uid>`).
#[cfg(not(windows))]
pub fn restore_from_recycle_bin(orig_path: &Path) -> std::io::Result<()> {
    let roots = candidate_trash_roots(orig_path);
    restore_from_trash_roots(orig_path, &roots)
}

/// Moves `from` back to `to`, falling back to `SHFileOperationW` across volumes.
pub fn move_path_back(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        return copy_or_move_paths(&[from.to_path_buf()], parent, true).map(|_| ());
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

/// Metadata shown in the file/folder Properties modal.
#[derive(Clone, Debug)]
pub struct FileProperties {
    /// Full path on disk.
    pub path: PathBuf,
    /// Display file or folder name.
    pub name: String,
    /// Parent directory display string.
    pub parent: String,
    /// Localized type label.
    pub type_label: String,
    /// Whether the target is a directory (following symlinks).
    pub is_dir: bool,
    /// Whether the path itself is a symbolic link.
    pub is_symlink: bool,
    /// Symbolic link target, if any.
    pub symlink_target: Option<String>,
    /// File size in bytes (for non-directory entries).
    pub size_bytes: u64,
    /// Formatted modified timestamp.
    pub modified: String,
    /// Formatted creation timestamp.
    pub created: String,
    /// Formatted last access timestamp.
    pub accessed: String,
    /// Human-readable permission summary.
    pub permissions_text: String,
    /// Whether any Unix execute bit is set (`false` for directories/symlinks/Windows).
    pub is_executable: bool,
}

#[cfg(unix)]
fn format_unix_mode(mode: u32) -> String {
    let bit = |mask: u32, ch: char| if mode & mask != 0 { ch } else { '-' };
    let rwx: String = [
        bit(0o400, 'r'),
        bit(0o200, 'w'),
        bit(0o100, 'x'),
        bit(0o040, 'r'),
        bit(0o020, 'w'),
        bit(0o010, 'x'),
        bit(0o004, 'r'),
        bit(0o002, 'w'),
        bit(0o001, 'x'),
    ]
    .into_iter()
    .collect();
    format!("0{:03o} ({rwx})", mode & 0o777)
}

/// Queries detailed metadata for the Properties modal.
pub fn query_file_properties(path: &Path) -> Result<FileProperties, String> {
    let lstat = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    let is_symlink = lstat.file_type().is_symlink();
    let symlink_target = if is_symlink {
        std::fs::read_link(path)
            .ok()
            .map(|t| t.to_string_lossy().into_owned())
    } else {
        None
    };
    let target_meta = std::fs::metadata(path).ok();
    let eff = target_meta.as_ref().unwrap_or(&lstat);
    let is_dir = eff.is_dir();
    let size_bytes = if is_dir { 0 } else { eff.len() };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let parent = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "—".to_owned());

    let entry = Entry::new(
        name.as_str(),
        if is_dir {
            EntryKind::Dir
        } else {
            EntryKind::File
        },
        size_bytes,
        eff.modified().ok(),
        0,
    );
    let mut type_label = entry_type_label(&entry);
    if is_symlink {
        type_label = format!("{type_label}（符号链接）");
    }

    #[cfg(unix)]
    let (permissions_text, is_executable) = {
        use std::os::unix::fs::PermissionsExt;
        let mode = eff.permissions().mode();
        (
            format_unix_mode(mode),
            !is_dir && !is_symlink && (mode & 0o111 != 0),
        )
    };
    #[cfg(not(unix))]
    let (permissions_text, is_executable) = (
        if eff.permissions().readonly() {
            "只读".to_owned()
        } else {
            "读写".to_owned()
        },
        false,
    );

    Ok(FileProperties {
        path: path.to_path_buf(),
        name,
        parent,
        type_label,
        is_dir,
        is_symlink,
        symlink_target,
        size_bytes,
        modified: format_modified(eff.modified().ok()),
        created: format_modified(eff.created().ok()),
        accessed: format_modified(eff.accessed().ok()),
        permissions_text,
        is_executable,
    })
}

/// Counts `(subfolders, files, total_bytes)` inside `dir` (bounded to 50,000 entries).
pub fn query_dir_stats(dir: &Path) -> (u64, u64, u64) {
    let mut dirs = 0u64;
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut visited = 0usize;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(iter) = std::fs::read_dir(&cur) else {
            continue;
        };
        for item in iter.flatten() {
            visited += 1;
            if visited > 50_000 {
                return (dirs, files, bytes);
            }
            let Ok(ft) = item.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                dirs += 1;
                stack.push(item.path());
            } else {
                files += 1;
                if let Ok(m) = item.metadata() {
                    bytes = bytes.saturating_add(m.len());
                }
            }
        }
    }
    (dirs, files, bytes)
}

/// Sets or clears the Unix executable bits (`+x` / `-x`) on `path`.
#[cfg(unix)]
pub fn set_executable_bit(path: &Path, executable: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::metadata(path)?;
    let mut perms = meta.permissions();
    let mode = perms.mode();
    let next = if executable {
        mode | 0o111
    } else {
        mode & !0o111
    };
    perms.set_mode(next);
    std::fs::set_permissions(path, perms)
}

/// Resolves a raster icon file path (`png`/`webp`/`jpg`/`ico`) for a Linux `.desktop` file.
#[cfg(target_os = "linux")]
pub fn resolve_desktop_icon_path(desktop_path: &Path) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(desktop_path).ok()?;
    let mut in_entry = false;
    let mut icon_val: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_entry {
                break;
            }
            in_entry = trimmed == "[Desktop Entry]";
            continue;
        }
        if in_entry && let Some(val) = trimmed.strip_prefix("Icon=") {
            let v = val.trim().trim_matches('"').to_owned();
            if !v.is_empty() {
                icon_val = Some(v);
                break;
            }
        }
    }
    let icon_name = icon_val?;
    let raster_exts = ["png", "webp", "jpg", "jpeg", "ico"];
    let direct = Path::new(&icon_name);
    if direct.is_absolute() {
        if direct.is_file()
            && direct
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| raster_exts.iter().any(|r| ext.eq_ignore_ascii_case(r)))
        {
            return Some(direct.to_path_buf());
        }
        return None;
    }

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    let sizes = ["256x256", "512x512", "128x128", "64x64", "48x48", "32x32"];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for sz in sizes {
            search_dirs.push(home.join(".local/share/icons/hicolor").join(sz).join("apps"));
        }
        search_dirs.push(home.join(".local/share/icons"));
    }
    for sz in sizes {
        search_dirs.push(PathBuf::from("/usr/share/icons/hicolor").join(sz).join("apps"));
    }
    search_dirs.push(PathBuf::from("/usr/share/pixmaps"));
    search_dirs.push(PathBuf::from("/var/lib/snapd/desktop/icons"));

    for dir in search_dirs {
        let exact = dir.join(&icon_name);
        if exact.is_file()
            && exact
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| raster_exts.iter().any(|r| ext.eq_ignore_ascii_case(r)))
        {
            return Some(exact);
        }
        for ext in raster_exts {
            let cand = dir.join(format!("{icon_name}.{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Imports `PathBookmarks` from `%APPDATA%\Voidstar\FilePilot\FPilot-UserData.json` if present (Windows only).
#[cfg(windows)]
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

/// Returns empty bookmarks on non-Windows platforms (no Windows File Pilot config).
#[cfg(not(windows))]
pub fn load_file_pilot_bookmarks() -> Vec<PathBuf> {
    Vec::new()
}

/// Finds an installed `7z` / `7zz` / `7za` CLI binary on Linux/Unix.
#[cfg(not(windows))]
pub fn find_7z_bin() -> Option<PathBuf> {
    const CANDIDATES: &[&str] = &["7z", "7zz", "7za"];
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for bin in CANDIDATES {
                let candidate = dir.join(bin);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for bin in ["/usr/bin/7z", "/usr/bin/7zz", "/usr/bin/7za", "/usr/local/bin/7z"] {
        let p = PathBuf::from(bin);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Common multi-part archive suffixes checked before single extensions.
#[cfg(not(windows))]
const MULTI_ARCHIVE_EXTS: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tar.lz4"];

/// Returns `true` if `path` has a recognized archive extension.
#[cfg(not(windows))]
pub fn is_archive_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if MULTI_ARCHIVE_EXTS.iter().any(|suffix| name.ends_with(suffix)) {
        return true;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
            | "bz2"
            | "xz"
            | "zst"
            | "tgz"
            | "tbz2"
            | "txz"
            | "cab"
            | "iso"
            | "whl"
            | "jar"
            | "lzma"
            | "arj"
    )
}

/// Returns the archive base name with compound suffixes (like `.tar.gz`) stripped.
#[cfg(not(windows))]
pub fn archive_stem(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".to_owned());
    let lower = name.to_ascii_lowercase();
    for suffix in MULTI_ARCHIVE_EXTS {
        if lower.ends_with(suffix) {
            let keep = name.len().saturating_sub(suffix.len());
            let stem = &name[..keep];
            if !stem.is_empty() {
                return stem.to_owned();
            }
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
}

/// Builds a non-colliding path inside `dir`, appending ` (2)`, ` (3)`, ... if needed.
fn unique_path_in_dir(dir: &Path, stem: &str, ext: Option<&str>) -> PathBuf {
    let make = |n: usize| -> PathBuf {
        let base = if n == 0 {
            stem.to_owned()
        } else {
            format!("{stem} ({n})")
        };
        match ext {
            Some(e) if !e.is_empty() => dir.join(format!("{base}.{e}")),
            _ => dir.join(base),
        }
    };
    let first = make(0);
    if !first.exists() && std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    for n in 2..1000 {
        let cand = make(n);
        if !cand.exists() && std::fs::symlink_metadata(&cand).is_err() {
            return cand;
        }
    }
    first
}

/// Extracts `archive` into its parent directory using `7z` / `7zz` / `7za`.
#[cfg(not(windows))]
pub fn extract_archive_here(archive: &Path) -> Result<PathBuf, String> {
    let dest = archive
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "无法确定目标文件夹".to_owned())?;
    run_7z_extract(archive, &dest)?;
    Ok(dest)
}

/// Extracts `archive` into a dedicated subfolder `<parent>/<stem>` using `7z` / `7zz` / `7za`.
#[cfg(not(windows))]
pub fn extract_archive_to_folder(archive: &Path) -> Result<PathBuf, String> {
    let parent = archive
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "无法确定目标文件夹".to_owned())?;
    let stem = archive_stem(archive);
    let dest = unique_path_in_dir(&parent, &stem, None);
    std::fs::create_dir_all(&dest).map_err(|e| format!("创建目标文件夹失败：{e}"))?;
    if let Err(err) = run_7z_extract(archive, &dest) {
        let _ = std::fs::remove_dir(&dest);
        return Err(err);
    }
    Ok(dest)
}

#[cfg(not(windows))]
fn run_7z_extract(archive: &Path, dest: &Path) -> Result<(), String> {
    let bin = find_7z_bin().ok_or_else(|| "未找到 7z / 7zz / 7za 命令".to_owned())?;
    let mut out_arg = std::ffi::OsString::from("-o");
    out_arg.push(dest.as_os_str());
    let output = std::process::Command::new(bin)
        .arg("x")
        .arg("-y")
        .arg(out_arg)
        .arg(archive)
        .output()
        .map_err(|e| format!("启动 7z 失败：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let msg = stderr.trim();
        let fallback = stdout.trim();
        let detail = if !msg.is_empty() { msg } else { fallback };
        return Err(if detail.is_empty() {
            format!("7z 退出码 {:?}", output.status.code())
        } else {
            detail.lines().last().unwrap_or(detail).to_owned()
        });
    }
    Ok(())
}

/// Compresses `sources` into a `.7z` or `.zip` archive in the parent directory of the first source.
#[cfg(not(windows))]
pub fn compress_paths(sources: &[PathBuf], ext: &str) -> Result<PathBuf, String> {
    let bin = find_7z_bin().ok_or_else(|| "未找到 7z / 7zz / 7za 命令".to_owned())?;
    let first = sources.first().ok_or_else(|| "未选中任何文件".to_owned())?;
    let parent = first
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| "无法确定目标文件夹".to_owned())?;
    let stem = if sources.len() == 1 {
        if first.is_dir() {
            first
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "archive".to_owned())
        } else {
            first
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "archive".to_owned())
        }
    } else {
        parent
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "archive".to_owned())
    };
    let dest = unique_path_in_dir(&parent, &stem, Some(ext));
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("a").arg("-y").arg(&dest);
    cmd.current_dir(&parent);
    for src in sources {
        if let Some(rel) = src.strip_prefix(&parent).ok().filter(|r| !r.as_os_str().is_empty()) {
            cmd.arg(rel);
        } else {
            cmd.arg(src);
        }
    }
    let output = cmd.output().map_err(|e| format!("启动 7z 失败：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let msg = stderr.trim();
        let fallback = stdout.trim();
        let detail = if !msg.is_empty() { msg } else { fallback };
        return Err(if detail.is_empty() {
            format!("7z 退出码 {:?}", output.status.code())
        } else {
            detail.lines().last().unwrap_or(detail).to_owned()
        });
    }
    Ok(dest)
}

/// Resolves the user's Desktop directory on Linux (`xdg-user-dir DESKTOP` or `$HOME/Desktop`).
#[cfg(not(windows))]
pub fn desktop_dir() -> Option<PathBuf> {
    if let Ok(output) = std::process::Command::new("xdg-user-dir")
        .arg("DESKTOP")
        .output()
        && output.status.success()
    {
        let p = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !p.is_empty() {
            let pb = PathBuf::from(p);
            if pb.is_dir() {
                return Some(pb);
            }
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join("Desktop"))
        .filter(|p| p.is_dir())
}

/// Creates desktop shortcuts (symlinks on Unix) pointing to each path in `sources`.
#[cfg(not(windows))]
pub fn send_to_desktop(sources: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let desktop = desktop_dir().ok_or_else(|| "未找到桌面目录".to_owned())?;
    let mut created = Vec::with_capacity(sources.len());
    for src in sources {
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| "无效的文件路径".to_owned())?;
        let (stem, ext) = if src.is_dir() {
            (name.as_str(), None)
        } else {
            match name.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => (s, Some(e)),
                _ => (name.as_str(), None),
            }
        };
        let target = unique_path_in_dir(&desktop, stem, ext);
        std::os::unix::fs::symlink(src, &target)
            .map_err(|e| format!("发送到桌面失败：{e}"))?;
        created.push(target);
    }
    Ok(created)
}

/// Target formats for built-in image conversion (JPG / PNG / WebP).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageConvertFormat {
    Jpg,
    Png,
    Webp,
}

impl ImageConvertFormat {
    pub const ALL: [Self; 3] = [Self::Jpg, Self::Png, Self::Webp];

    pub fn ext(self) -> &'static str {
        match self {
            Self::Jpg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Jpg => "JPG",
            Self::Png => "PNG",
            Self::Webp => "WebP",
        }
    }

    pub fn menu_label(self) -> &'static str {
        match self {
            Self::Jpg => "转换为 JPG",
            Self::Png => "转换为 PNG",
            Self::Webp => "转换为 WebP",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        match ext.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Some(Self::Jpg),
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }
}

/// Returns the target conversion formats applicable to `sources`.
///
/// For a single image (or multiple images of the same format), omits the format they already have.
/// Returns an empty vector if `sources` contains no convertible JPG/PNG/WebP files.
pub fn convertible_target_formats(sources: &[PathBuf]) -> Vec<ImageConvertFormat> {
    let mut seen_src = [false; 3];
    let mut any = false;
    for path in sources {
        if path.is_dir() {
            continue;
        }
        if let Some(fmt) = ImageConvertFormat::from_path(path) {
            any = true;
            match fmt {
                ImageConvertFormat::Jpg => seen_src[0] = true,
                ImageConvertFormat::Png => seen_src[1] = true,
                ImageConvertFormat::Webp => seen_src[2] = true,
            }
        }
    }
    if !any {
        return Vec::new();
    }
    let kind_count = seen_src.iter().filter(|&&v| v).count();
    ImageConvertFormat::ALL
        .into_iter()
        .enumerate()
        .filter(|(idx, _)| kind_count > 1 || !seen_src[*idx])
        .map(|(_, fmt)| fmt)
        .collect()
}

/// Converts a single image file to `target`, saving alongside the source without overwriting.
pub fn convert_image_file(src: &Path, target: ImageConvertFormat) -> Result<PathBuf, String> {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| src.to_string_lossy().into_owned());
    let parent = src
        .parent()
        .ok_or_else(|| format!("无法确定文件夹：{name}"))?;
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "image".to_owned());
    let img = image::open(src).map_err(|e| format!("读取 {name} 失败：{e}"))?;
    let dest = unique_path_in_dir(parent, &stem, Some(target.ext()));

    let write_res = match target {
        ImageConvertFormat::Jpg => {
            // Composite transparent pixels over white before encoding to JPEG.
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let mut rgb = image::RgbImage::new(w, h);
            for (x, y, px) in rgba.enumerate_pixels() {
                let a = f32::from(px[3]) / 255.0;
                let inv = 1.0 - a;
                let r = (f32::from(px[0]) * a + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
                let g = (f32::from(px[1]) * a + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
                let b = (f32::from(px[2]) * a + 255.0 * inv).round().clamp(0.0, 255.0) as u8;
                rgb.put_pixel(x, y, image::Rgb([r, g, b]));
            }
            let file = std::fs::File::create(&dest)
                .map_err(|e| format!("创建目标文件失败：{e}"))?;
            let mut writer = std::io::BufWriter::new(file);
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut writer, 92);
            encoder
                .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("编码 JPG 失败：{e}"))
        }
        ImageConvertFormat::Png => img
            .save_with_format(&dest, image::ImageFormat::Png)
            .map_err(|e| format!("编码 PNG 失败：{e}")),
        ImageConvertFormat::Webp => img
            .save_with_format(&dest, image::ImageFormat::WebP)
            .map_err(|e| format!("编码 WebP 失败：{e}")),
    };

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&dest);
        return Err(err);
    }
    Ok(dest)
}

/// Result summary for batch image format conversion.
#[derive(Debug, Default)]
pub struct ImageConvertBatchResult {
    pub converted: Vec<PathBuf>,
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// Converts every convertible JPG/PNG/WebP file in `sources` that isn't already `target`.
pub fn convert_image_files(
    sources: &[PathBuf],
    target: ImageConvertFormat,
) -> ImageConvertBatchResult {
    let mut out = ImageConvertBatchResult::default();
    for src in sources {
        if src.is_dir() {
            continue;
        }
        let Some(src_fmt) = ImageConvertFormat::from_path(src) else {
            continue;
        };
        if src_fmt == target {
            out.skipped += 1;
            continue;
        }
        match convert_image_file(src, target) {
            Ok(dest) => out.converted.push(dest),
            Err(err) => out.errors.push(err),
        }
    }
    out
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::{query_drives, statvfs_bytes, unescape_proc_mount};
    use std::path::Path;

    #[test]
    fn unescapes_proc_mount_octal_sequences() {
        assert_eq!(
            unescape_proc_mount(r"/run/media/koggua/My\040Drive\011A"),
            "/run/media/koggua/My Drive\tA"
        );
    }

    #[test]
    fn statvfs_reports_nonzero_root_capacity() {
        let (total, free) = statvfs_bytes(Path::new("/")).expect("statvfs /");
        assert!(total > 0);
        assert!(free <= total);
    }

    #[test]
    fn query_drives_includes_root_with_capacity() {
        let drives = query_drives();
        let root = drives.iter().find(|d| d.root == Path::new("/")).expect("root drive");
        assert!(root.total_bytes > 0);
        assert!(!root.fs_name.is_empty());
    }

    #[test]
    fn hypr_win_e_block_upsert_and_remove_is_idempotent() {
        use super::{remove_hypr_win_e_block, upsert_hypr_win_e_block};
        let base = "hl.bind(\"SUPER + D\", hl.dsp.exec_cmd(\"hypr-show-desktop\"))\n";
        let exe = Path::new("/home/koggua/.local/bin/arke-pilot");
        let once = upsert_hypr_win_e_block(base, exe);
        assert!(once.contains("hl.unbind(\"SUPER + E\")"));
        assert!(once.contains("/home/koggua/.local/bin/arke-pilot --home"));
        let twice = upsert_hypr_win_e_block(&once, exe);
        assert_eq!(once, twice);
        let removed = remove_hypr_win_e_block(&twice);
        assert_eq!(removed, base);
    }

    #[test]
    fn dbus_fm1_script_preserves_python_indentation() {
        let script = super::build_dbus_fm1_script(Path::new("/home/koggua/.local/bin/arke-pilot"));
        assert!(script.contains("    if raw.startswith(\"file://\"):"));
        assert!(script.contains("signal.signal(signal.SIGCHLD, signal.SIG_IGN)"));
        assert!(script.contains("EXE = \"/home/koggua/.local/bin/arke-pilot\""));
    }

    #[test]
    fn converts_between_jpg_png_and_webp() {
        use super::{ImageConvertFormat, convert_image_file, convertible_target_formats};
        let dir = std::env::temp_dir().join(format!("arke-pilot-img-conv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        // Create a 16x16 PNG with a transparent 8x8 corner block (matches JPEG MCU size)
        // to verify white compositing for JPG.
        let mut rgba = image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 120, 220, 255]));
        for y in 0..8 {
            for x in 0..8 {
                rgba.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
            }
        }
        let src_png = dir.join("sample.png");
        rgba.save(&src_png).expect("save png");

        assert_eq!(
            convertible_target_formats(&[src_png.clone()]),
            vec![ImageConvertFormat::Jpg, ImageConvertFormat::Webp]
        );

        let out_jpg = convert_image_file(&src_png, ImageConvertFormat::Jpg).expect("png->jpg");
        assert_eq!(out_jpg.extension().and_then(|s| s.to_str()), Some("jpg"));
        let decoded_jpg = image::open(&out_jpg).expect("open jpg").to_rgb8();
        let corner = decoded_jpg.get_pixel(2, 2);
        assert!(corner[0] > 235 && corner[1] > 235 && corner[2] > 235, "got {corner:?}");

        let out_webp = convert_image_file(&src_png, ImageConvertFormat::Webp).expect("png->webp");
        assert_eq!(out_webp.extension().and_then(|s| s.to_str()), Some("webp"));
        assert_eq!(
            image::open(&out_webp).expect("open webp").to_rgba8().dimensions(),
            (16, 16)
        );

        let out_png_from_jpg =
            convert_image_file(&out_jpg, ImageConvertFormat::Png).expect("jpg->png");
        // Must not overwrite original sample.png
        assert_ne!(out_png_from_jpg, src_png);
        assert!(out_png_from_jpg.exists());

        let out_webp_from_jpg =
            convert_image_file(&out_jpg, ImageConvertFormat::Webp).expect("jpg->webp");
        assert!(out_webp_from_jpg.exists());

        let out_jpg_from_webp =
            convert_image_file(&out_webp, ImageConvertFormat::Jpg).expect("webp->jpg");
        assert!(out_jpg_from_webp.exists());

        let out_png_from_webp =
            convert_image_file(&out_webp, ImageConvertFormat::Png).expect("webp->png");
        assert!(out_png_from_webp.exists());

        assert_eq!(
            convertible_target_formats(&[src_png.clone(), out_jpg.clone()]),
            vec![
                ImageConvertFormat::Jpg,
                ImageConvertFormat::Png,
                ImageConvertFormat::Webp,
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_desktop_icon_from_entry_section() {
        let dir = std::env::temp_dir().join(format!("arke-pilot-icon-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let icon = dir.join("app.png");
        std::fs::write(&icon, b"fake").expect("write icon");
        let desktop = dir.join("test.desktop");
        std::fs::write(
            &desktop,
            format!(
                "[Desktop Entry]\nName=Test\nIcon={}\n[Desktop Action New]\nIcon=ignored\n",
                icon.display()
            ),
        )
        .expect("write desktop");
        assert_eq!(super::resolve_desktop_icon_path(&desktop), Some(icon));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queries_file_properties_and_dir_stats() {
        let dir = std::env::temp_dir().join(format!("arke-pilot-prop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let file = dir.join("sample.txt");
        std::fs::write(&file, b"abcde").expect("write");
        let props = super::query_file_properties(&file).expect("props");
        assert_eq!(props.name, "sample.txt");
        assert_eq!(props.size_bytes, 5);
        assert!(!props.is_dir);
        let (dirs, files, bytes) = super::query_dir_stats(&dir);
        assert_eq!((dirs, files, bytes), (0, 1, 5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unique_dest_path_avoids_overwrite_collisions() {
        let dir = std::env::temp_dir().join(format!("arke-pilot-uniq-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("note.txt"), b"hi").expect("write");
        std::fs::create_dir(dir.join("folder")).expect("mkdir folder");

        let next_file = super::unique_dest_path(&dir, std::ffi::OsStr::new("note.txt"), false);
        assert_eq!(next_file, dir.join("note (2).txt"));

        let next_dir = super::unique_dest_path(&dir, std::ffi::OsStr::new("folder"), true);
        assert_eq!(next_dir, dir.join("folder (2)"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trash_move_and_restore_roundtrip() {
        let root = std::env::temp_dir().join(format!("arke-pilot-trash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        let trash = root.join("Trash");
        std::fs::create_dir_all(&work).expect("mkdir work");
        let sample = work.join("hello world.txt");
        std::fs::write(&sample, b"keep me").expect("write sample");

        super::move_to_trash_dir(&sample, &trash).expect("trash");
        assert!(!sample.exists());
        assert!(trash.join("files/hello world.txt").exists());
        assert!(trash.join("info/hello world.txt.trashinfo").exists());

        super::restore_from_trash_roots(&sample, &[trash.clone()]).expect("restore");
        assert_eq!(std::fs::read(&sample).expect("read"), b"keep me");
        assert!(!trash.join("info/hello world.txt.trashinfo").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn delete_paths_permanent_removes_symlink_without_target() {
        let dir = std::env::temp_dir().join(format!("arke-pilot-symdel-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target_dir = dir.join("real_dir");
        std::fs::create_dir_all(&target_dir).expect("mkdir");
        let guard = target_dir.join("guard.txt");
        std::fs::write(&guard, b"safe").expect("write");
        let link = dir.join("link_dir");
        std::os::unix::fs::symlink(&target_dir, &link).expect("symlink");

        super::delete_paths(&[link.clone()], true).expect("delete link");
        assert!(link.symlink_metadata().is_err());
        assert!(guard.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mimeapps_checks_default_applications_only() {
        let sample = "\
[Added Associations]
inode/directory=org.kde.dolphin.desktop;

[Default Applications]
inode/directory=arke-pilot.desktop;org.kde.dolphin.desktop;
";
        assert!(super::mimeapps_has_arke_pilot_for(sample, "inode/directory"));

        let other = "\
[Added Associations]
inode/directory=arke-pilot.desktop;

[Default Applications]
inode/directory=org.kde.dolphin.desktop;
";
        assert!(!super::mimeapps_has_arke_pilot_for(other, "inode/directory"));
    }

    #[test]
    fn trash_list_restore_and_delete_roundtrip() {
        let root = std::env::temp_dir().join(format!("arke-pilot-trash-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        let trash = root.join("Trash");
        std::fs::create_dir_all(&work).expect("mkdir work");
        let a = work.join("alpha.txt");
        let b = work.join("beta.txt");
        std::fs::write(&a, b"one").expect("write a");
        std::fs::write(&b, b"two").expect("write b");

        super::move_to_trash_dir(&a, &trash).expect("trash a");
        super::move_to_trash_dir(&b, &trash).expect("trash b");

        let listed = super::list_trash_items_from_roots(std::slice::from_ref(&trash));
        assert_eq!(listed.len(), 2);
        let item_a = listed.iter().find(|it| it.name == "alpha.txt").expect("find a");
        let item_b = listed.iter().find(|it| it.name == "beta.txt").expect("find b");
        assert_eq!(item_a.orig_path.as_deref(), Some(a.as_path()));
        assert_eq!(item_a.size_bytes, 3);

        super::restore_trash_item(item_a).expect("restore a");
        assert_eq!(std::fs::read(&a).expect("read a"), b"one");

        super::delete_trash_item_permanently(item_b).expect("delete b");
        let remaining = super::list_trash_items_from_roots(std::slice::from_ref(&trash));
        assert!(remaining.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_test_elf64(
        path: &Path,
        e_type: u16,
        with_interp: bool,
        with_dynamic_pie: bool,
        executable: bool,
    ) {
        use std::os::unix::fs::PermissionsExt;

        let mut buf = vec![0u8; 512];
        buf[0..4].copy_from_slice(b"\x7FELF");
        buf[4] = 2; // ELF64
        buf[5] = 1; // little-endian
        buf[6] = 1; // EV_CURRENT
        buf[16..18].copy_from_slice(&e_type.to_le_bytes());
        buf[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86_64
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());

        let phoff = 64u64;
        let phentsize = 56u16;
        let mut ph_count = 0u16;

        if with_interp {
            let off = phoff as usize + usize::from(ph_count) * usize::from(phentsize);
            buf[off..off + 4].copy_from_slice(&3u32.to_le_bytes()); // PT_INTERP
            ph_count += 1;
        }
        if with_dynamic_pie {
            let dyn_off = 256u64;
            let dyn_size = 32u64;
            let off = phoff as usize + usize::from(ph_count) * usize::from(phentsize);
            buf[off..off + 4].copy_from_slice(&2u32.to_le_bytes()); // PT_DYNAMIC
            buf[off + 8..off + 16].copy_from_slice(&dyn_off.to_le_bytes());
            buf[off + 32..off + 40].copy_from_slice(&dyn_size.to_le_bytes());
            ph_count += 1;

            let d = dyn_off as usize;
            buf[d..d + 8].copy_from_slice(&0x6fff_fffbu64.to_le_bytes()); // DT_FLAGS_1
            buf[d + 8..d + 16].copy_from_slice(&0x0800_0000u64.to_le_bytes()); // DF_1_PIE
            buf[d + 16..d + 24].copy_from_slice(&0u64.to_le_bytes()); // DT_NULL
        }

        buf[32..40].copy_from_slice(&phoff.to_le_bytes());
        buf[54..56].copy_from_slice(&phentsize.to_le_bytes());
        buf[56..58].copy_from_slice(&ph_count.to_le_bytes());

        std::fs::write(path, &buf).expect("write elf");
        let mode = if executable { 0o755 } else { 0o644 };
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    }

    #[test]
    fn detects_linux_launch_kinds_for_elf_scripts_and_desktop() {
        use super::{DesktopLaunchSpec, LinuxLaunchKind, detect_linux_launch_kind, parse_desktop_launch_spec};
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("arke-pilot-launch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");

        let et_exec = dir.join("app_exec");
        write_test_elf64(&et_exec, 2, false, false, true);
        assert_eq!(detect_linux_launch_kind(&et_exec), LinuxLaunchKind::ElfExecutable);

        let et_exec_nox = dir.join("app_exec_nox");
        write_test_elf64(&et_exec_nox, 2, false, false, false);
        assert_eq!(detect_linux_launch_kind(&et_exec_nox), LinuxLaunchKind::XdgOpen);

        let pie_interp = dir.join("app_pie");
        write_test_elf64(&pie_interp, 3, true, false, true);
        assert_eq!(detect_linux_launch_kind(&pie_interp), LinuxLaunchKind::ElfExecutable);

        let static_pie = dir.join("app_static_pie");
        write_test_elf64(&static_pie, 3, false, true, true);
        assert_eq!(detect_linux_launch_kind(&static_pie), LinuxLaunchKind::ElfExecutable);

        let shared_dyn = dir.join("plain_dyn");
        write_test_elf64(&shared_dyn, 3, false, false, true);
        assert_eq!(detect_linux_launch_kind(&shared_dyn), LinuxLaunchKind::XdgOpen);

        let so_named = dir.join("libfake.so.1");
        write_test_elf64(&so_named, 3, true, false, true);
        assert_eq!(detect_linux_launch_kind(&so_named), LinuxLaunchKind::XdgOpen);

        let launcher = dir.join("bilidesk-m3");
        std::fs::write(&launcher, "#!/usr/bin/env bash\necho ok\n").expect("write script");
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(detect_linux_launch_kind(&launcher), LinuxLaunchKind::ShebangScript);

        let ntfs_md = dir.join("README.md");
        std::fs::write(&ntfs_md, "#!/bin/sh\nnot a script\n").expect("write md");
        std::fs::set_permissions(&ntfs_md, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(detect_linux_launch_kind(&ntfs_md), LinuxLaunchKind::XdgOpen);

        let ntfs_py = dir.join("helper.py");
        std::fs::write(&ntfs_py, "#!/usr/bin/env python3\nprint(1)\n").expect("write py");
        std::fs::set_permissions(&ntfs_py, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(detect_linux_launch_kind(&ntfs_py), LinuxLaunchKind::XdgOpen);

        let desktop = dir.join("sample.desktop");
        let desktop_body = "[Desktop Entry]\nType=Application\nExec=\"/opt/my app/bin\" --flag %U %%literal\nPath=/tmp\nTerminal=false\n";
        std::fs::write(&desktop, desktop_body).expect("write desktop");
        assert_eq!(detect_linux_launch_kind(&desktop), LinuxLaunchKind::DesktopEntry);
        assert_eq!(
            parse_desktop_launch_spec(desktop_body),
            Some(DesktopLaunchSpec::Command {
                program: "/opt/my app/bin".to_owned(),
                args: vec!["--flag".to_owned(), "%literal".to_owned()],
                workdir: Some(std::path::PathBuf::from("/tmp")),
                terminal: false,
            })
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn classifies_existing_user_binaries_when_present() {
        use super::{LinuxLaunchKind, detect_linux_launch_kind};

        let samples = [
            (
                "/run/media/koggua/43B58C294509EAD9/ruanjian/Formatmos/formatmos",
                LinuxLaunchKind::ElfExecutable,
            ),
            (
                "/run/media/koggua/43B58C294509EAD9/ruanjian/effectcraft-0.26.0-linux-x86_64.AppImage",
                LinuxLaunchKind::ElfExecutable,
            ),
            (
                "/run/media/koggua/43B58C294509EAD9/ruanjian/Ayatsuri2D/ayatsuri",
                LinuxLaunchKind::ElfExecutable,
            ),
            (
                "/run/media/koggua/43B58C294509EAD9/ruanjian/BiliDesk-M3/bilidesk-m3",
                LinuxLaunchKind::ShebangScript,
            ),
            (
                "/run/media/koggua/43B58C294509EAD9/ruanjian/Formatmos/README.md",
                LinuxLaunchKind::XdgOpen,
            ),
        ];
        for (p, expected) in samples {
            let path = Path::new(p);
            if path.is_file() {
                assert_eq!(detect_linux_launch_kind(path), expected, "path {}", path.display());
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::sync_dir_and_drive_handlers;
    use arke_core::folder_handler::{CLASSES, MemoryRegistry, RegValue, Registry};
    use std::path::Path;

    #[test]
    fn dir_and_drive_handlers_override_and_restore() {
        let reg = MemoryRegistry::default();
        let dir_cmd_key = format!(r"{CLASSES}\Directory\shell\open\command");
        let drive_cmd_key = format!(r"{CLASSES}\Drive\shell\open\command");
        let fpilot = RegValue::sz(r#""D:\ruanjian\FPilot.exe" "%1""#);
        reg.write(&dir_cmd_key, "", &fpilot).expect("write dir");
        reg.write(&drive_cmd_key, "", &fpilot).expect("write drive");

        let backup = std::env::temp_dir().join("pilot-dir-drive-backup-test.json");
        let _ = std::fs::remove_file(&backup);
        let exe = Path::new(r"D:\ruanjian\ArkePilot\arke-pilot.exe");

        sync_dir_and_drive_handlers(&reg, &backup, exe, true).expect("enable");
        assert!(backup.exists());
        assert_eq!(
            reg.read(&dir_cmd_key, "").expect("read dir").and_then(|v| v.as_sz()),
            Some(r#""D:\ruanjian\ArkePilot\arke-pilot.exe" "%1""#.to_owned())
        );
        assert_eq!(
            reg.read(&drive_cmd_key, "").expect("read drive").and_then(|v| v.as_sz()),
            Some(r#""D:\ruanjian\ArkePilot\arke-pilot.exe" "%1""#.to_owned())
        );
        assert_eq!(
            reg.read(&dir_cmd_key, "DelegateExecute")
                .expect("read del")
                .and_then(|v| v.as_sz()),
            Some(String::new())
        );

        sync_dir_and_drive_handlers(&reg, &backup, exe, false).expect("disable");
        assert!(!backup.exists());
        assert_eq!(
            reg.read(&dir_cmd_key, "").expect("read dir").and_then(|v| v.as_sz()),
            Some(r#""D:\ruanjian\FPilot.exe" "%1""#.to_owned())
        );
        assert_eq!(
            reg.read(&drive_cmd_key, "").expect("read drive").and_then(|v| v.as_sz()),
            Some(r#""D:\ruanjian\FPilot.exe" "%1""#.to_owned())
        );
    }
}
