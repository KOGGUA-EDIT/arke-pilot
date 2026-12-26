//! Default application ("打开方式 / 默认打开设置") discovery, assignment, and launching.

use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};

/// Metadata for an installed desktop application entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DesktopAppInfo {
    /// Desktop entry ID, e.g. `"vlc.desktop"`.
    pub(crate) desktop_id: String,
    /// Localized display name (`Name[zh_CN]` → `Name[zh]` → `Name`).
    pub(crate) name: String,
    /// Optional localized description (`Comment[zh_CN]` → `Comment[zh]` → `Comment`).
    pub(crate) comment: Option<String>,
    /// Raw `Exec=` line from `[Desktop Entry]`.
    pub(crate) exec: String,
    /// Declared MIME types from `MimeType=`.
    pub(crate) mime_types: Vec<String>,
    /// True if this app matches the file's MIME type or is the current default.
    pub(crate) recommended: bool,
}

/// Result of inspecting the default app and installed candidates for a file.
#[derive(Clone, Debug)]
pub(crate) struct DefaultAppQuery {
    /// Target file path.
    #[expect(dead_code, reason = "kept for caller context and debugging")]
    pub(crate) path: PathBuf,
    /// Lowercase file extension without leading dot, if any.
    #[expect(dead_code, reason = "kept for caller context and debugging")]
    pub(crate) extension: Option<String>,
    /// Detected MIME type (e.g. `"video/mp4"`).
    pub(crate) mime_type: String,
    /// Desktop entry ID of the current default handler, if known.
    pub(crate) current_default_id: Option<String>,
    /// Display name of the current default handler, if resolved.
    pub(crate) current_default_name: Option<String>,
    /// Candidate apps sorted: current default, recommended, then others.
    pub(crate) apps: Vec<DesktopAppInfo>,
}

/// Resolves the MIME type for `path` using `xdg-mime`, `gio`, or extension fallback.
pub(crate) fn query_mime_type(path: &Path) -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(output) = Command::new("xdg-mime")
            .args(["query", "filetype"])
            .arg(path)
            .stderr(Stdio::null())
            .output()
            && output.status.success()
        {
            let mime = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if !mime.is_empty() && mime.contains('/') {
                return mime;
            }
        }

        if let Ok(output) = Command::new("gio")
            .args(["info", "-a", "standard::content-type"])
            .arg(path)
            .stderr(Stdio::null())
            .output()
            && output.status.success()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                if let Some(rest) = line.trim().strip_prefix("standard::content-type:") {
                    let mime = rest.trim();
                    if !mime.is_empty() && mime.contains('/') {
                        return mime.to_owned();
                    }
                }
            }
        }
    }

    guess_mime_from_extension(path)
        .unwrap_or("application/octet-stream")
        .to_owned()
}

/// Returns the current default desktop entry ID for `mime` (Linux only).
pub(crate) fn query_default_app_id(mime: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let output = Command::new("xdg-mime")
            .args(["query", "default", mime])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!id.is_empty()).then_some(id)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = mime;
        None
    }
}

/// Queries the MIME type, current default app, and installed desktop apps for `path`.
pub(crate) fn query_default_app_info(path: &Path) -> DefaultAppQuery {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|s| !s.is_empty());
    let mime_type = query_mime_type(path);
    let current_default_id = query_default_app_id(&mime_type);

    #[cfg(target_os = "linux")]
    let mut apps = scan_linux_desktop_apps(&mime_type, current_default_id.as_deref());
    #[cfg(not(target_os = "linux"))]
    let mut apps: Vec<DesktopAppInfo> = Vec::new();

    if let Some(def_id) = current_default_id.as_deref() {
        apps.sort_by(|a, b| {
            let a_def = a.desktop_id == def_id;
            let b_def = b.desktop_id == def_id;
            b_def
                .cmp(&a_def)
                .then_with(|| b.recommended.cmp(&a.recommended))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    } else {
        apps.sort_by(|a, b| {
            b.recommended
                .cmp(&a.recommended)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    }

    let current_default_name = current_default_id.as_deref().and_then(|id| {
        apps.iter()
            .find(|a| a.desktop_id == id)
            .map(|a| a.name.clone())
    });

    DefaultAppQuery {
        path: path.to_path_buf(),
        extension,
        mime_type,
        current_default_id,
        current_default_name,
        apps,
    }
}

/// Sets `desktop_id` as the default handler for `mime_type` via `xdg-mime`.
pub(crate) fn set_default_app(mime_type: &str, desktop_id: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        if mime_type.trim().is_empty() || desktop_id.trim().is_empty() {
            return Err("MIME 类型或应用 ID 为空".to_owned());
        }
        let status = Command::new("xdg-mime")
            .args(["default", desktop_id, mime_type])
            .status()
            .map_err(|e| format!("执行 xdg-mime 失败：{e}"))?;
        if !status.success() {
            return Err(format!("xdg-mime default 返回失败：{status}"));
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (mime_type, desktop_id);
        Err("当前平台不支持 xdg-mime".to_owned())
    }
}

/// Opens `path` once with the specified desktop application (without changing the default).
pub(crate) fn open_with_desktop_app(
    path: &Path,
    desktop_id: &str,
    exec: &str,
) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let launch_id = desktop_id.strip_suffix(".desktop").unwrap_or(desktop_id);
        if !launch_id.is_empty()
            && let Ok(mut child) = Command::new("gtk-launch")
                .arg(launch_id)
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }

        let argv = expand_desktop_exec(exec, path);
        let Some((prog, args)) = argv.split_first() else {
            return Err("无法解析应用启动命令".to_owned());
        };
        Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动应用失败：{e}"))?;
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (desktop_id, exec);
        crate::sys::open_file(path.to_path_buf());
        Ok(())
    }
}

/// Opens the OS-native "Open with / choose default app" dialog on Windows.
#[cfg_attr(not(windows), expect(dead_code, reason = "called only on Windows"))]
pub(crate) fn open_system_default_app_dialog(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("rundll32.exe")
            .args([
                "shell32.dll,OpenAs_RunDLL",
                &path.to_string_lossy(),
            ])
            .spawn()
            .map_err(|e| format!("打开系统默认应用对话框失败：{e}"))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("请使用应用内默认打开设置窗口".to_owned())
    }
}

/// Matches a desktop entry's `MimeType=` list against `target_mime` (exact or `<major>/*`).
fn mime_matches(mime_types: &[String], target_mime: &str) -> bool {
    let target = target_mime.trim().to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    let target_major = target.split('/').next().unwrap_or("");
    mime_types.iter().any(|raw| {
        let entry = raw.trim().to_ascii_lowercase();
        if entry == target {
            return true;
        }
        if let Some(major) = entry.strip_suffix("/*") {
            return !target_major.is_empty() && major == target_major;
        }
        false
    })
}

/// Parses a single `.desktop` file's `[Desktop Entry]` section into [`DesktopAppInfo`].
fn parse_desktop_entry(
    desktop_id: &str,
    raw: &str,
    target_mime: &str,
    current_default_id: Option<&str>,
) -> Option<DesktopAppInfo> {
    let mut in_entry = false;
    let mut entry_type: Option<String> = None;
    let mut name_plain: Option<String> = None;
    let mut name_zh: Option<String> = None;
    let mut name_zh_cn: Option<String> = None;
    let mut comment_plain: Option<String> = None;
    let mut comment_zh: Option<String> = None;
    let mut comment_zh_cn: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut mime_types: Vec<String> = Vec::new();
    let mut hidden = false;
    let mut no_display = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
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
            "Name" => name_plain = Some(val.to_owned()),
            "Name[zh]" => name_zh = Some(val.to_owned()),
            "Name[zh_CN]" | "Name[zh-CN]" => name_zh_cn = Some(val.to_owned()),
            "Comment" => comment_plain = Some(val.to_owned()),
            "Comment[zh]" => comment_zh = Some(val.to_owned()),
            "Comment[zh_CN]" | "Comment[zh-CN]" => comment_zh_cn = Some(val.to_owned()),
            "Exec" => exec = Some(val.to_owned()),
            "MimeType" => {
                mime_types.extend(
                    val.split(';')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                );
            }
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if entry_type.as_deref() != Some("Application") {
        return None;
    }

    let is_current_default = current_default_id == Some(desktop_id);
    if (hidden || no_display) && !is_current_default {
        return None;
    }

    let name = name_zh_cn
        .or(name_zh)
        .or(name_plain)
        .filter(|s| !s.trim().is_empty())?;
    let exec = exec.filter(|s| !s.trim().is_empty())?;
    let comment = comment_zh_cn
        .or(comment_zh)
        .or(comment_plain)
        .filter(|s| !s.trim().is_empty());
    let recommended = is_current_default || mime_matches(&mime_types, target_mime);

    Some(DesktopAppInfo {
        desktop_id: desktop_id.to_owned(),
        name,
        comment,
        exec,
        mime_types,
        recommended,
    })
}

#[cfg(target_os = "linux")]
fn xdg_application_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
        dirs.push(xdg.join("applications"));
    } else if let Some(ref h) = home {
        dirs.push(h.join(".local/share/applications"));
    }
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs.push(PathBuf::from("/usr/share/applications"));
    if let Some(ref h) = home {
        dirs.push(h.join(".local/share/flatpak/exports/share/applications"));
    }
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs.push(PathBuf::from("/var/lib/snapd/desktop/applications"));
    dirs
}

#[cfg(target_os = "linux")]
fn scan_linux_desktop_apps(target_mime: &str, current_default_id: Option<&str>) -> Vec<DesktopAppInfo> {
    use std::collections::HashSet;

    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for dir in xdg_application_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
            })
            .collect();
        files.sort();
        for file_path in files {
            let Some(desktop_id) = file_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !seen.insert(desktop_id.to_owned()) {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&file_path) else {
                continue;
            };
            if let Some(info) = parse_desktop_entry(desktop_id, &raw, target_mime, current_default_id)
            {
                apps.push(info);
            }
        }
    }
    apps
}

/// Splits a `.desktop` `Exec=` line, removes field codes, and substitutes/appends `path`.
fn expand_desktop_exec(exec_line: &str, path: &Path) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = exec_line.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if ch == '\\' && q == '"' {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                } else if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(ch),
            },
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let path_str = path.to_string_lossy().into_owned();
    let mut out = Vec::with_capacity(tokens.len() + 1);
    let mut inserted = false;
    for tok in tokens {
        match tok.as_str() {
            "%f" | "%F" | "%u" | "%U" => {
                out.push(path_str.clone());
                inserted = true;
            }
            "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => out.push(tok),
        }
    }
    if !inserted && !out.is_empty() {
        out.push(path_str);
    }
    out
}

fn guess_mime_from_extension(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" | "opus" => "audio/ogg",
        "m4a" | "aac" => "audio/mp4",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "heic" | "heif" => "image/heic",
        "pdf" => "application/pdf",
        "epub" => "application/epub+zip",
        "zip" => "application/zip",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "tar" => "application/x-tar",
        "gz" | "tgz" => "application/gzip",
        "xz" => "application/x-xz",
        "json" => "application/json",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "application/javascript",
        "md" => "text/markdown",
        "txt" | "log" | "rs" | "py" | "toml" | "yaml" | "yml" | "ini" | "cfg" => "text/plain",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "desktop" => "application/x-desktop",
        _ => return None,
    };
    Some(mime)
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests should fail directly"
)]
mod tests {
    use super::*;

    #[test]
    fn parses_localized_desktop_entry_and_mime_matching() {
        let raw = r#"
[Desktop Entry]
Type=Application
Name=Media Player
Name[zh]=播放器
Name[zh_CN]=媒体播放器
Comment=Play videos
Comment[zh_CN]=播放音视频文件
Exec="/usr/bin/player" --single %U
MimeType=video/*;audio/mpeg;
"#;
        let info = parse_desktop_entry("player.desktop", raw, "video/mp4", None)
            .expect("should parse application entry");
        assert_eq!(info.name, "媒体播放器");
        assert_eq!(info.comment.as_deref(), Some("播放音视频文件"));
        assert!(info.recommended);
        assert_eq!(info.desktop_id, "player.desktop");
    }

    #[test]
    fn skips_nodisplay_unless_current_default() {
        let raw = r#"
[Desktop Entry]
Type=Application
Name=Hidden Handler
Exec=hidden %f
NoDisplay=true
MimeType=text/plain;
"#;
        assert!(parse_desktop_entry("hidden.desktop", raw, "text/plain", None).is_none());
        let kept =
            parse_desktop_entry("hidden.desktop", raw, "text/plain", Some("hidden.desktop"))
                .expect("current default must stay visible");
        assert!(kept.recommended);
    }

    #[test]
    fn expands_desktop_exec_field_codes() {
        let path = Path::new("/tmp/my video.mp4");
        assert_eq!(
            expand_desktop_exec(r#""/usr/bin/vlc" --started-from-file %U"#, path),
            vec!["/usr/bin/vlc", "--started-from-file", "/tmp/my video.mp4"]
        );
        assert_eq!(
            expand_desktop_exec("mpv --no-terminal", path),
            vec!["mpv", "--no-terminal", "/tmp/my video.mp4"]
        );
        assert_eq!(
            expand_desktop_exec("code %i %c -r %F", path),
            vec!["code", "-r", "/tmp/my video.mp4"]
        );
    }
}
