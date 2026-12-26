//! Command-line configuration and output writer for `arke-pilot --picker` dialog mode.

use std::io::Write;
use std::path::PathBuf;

/// What kind of filesystem target the picker dialog is asking for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerMode {
    OpenFile,
    OpenFolder,
    SaveFile,
}

/// Configuration for running `arke-pilot` as a modal file/folder chooser dialog.
#[derive(Debug, Clone)]
pub struct PickerConfig {
    pub mode: PickerMode,
    pub multiple: bool,
    pub title: String,
    pub accept_label: String,
    pub initial_dir: Option<PathBuf>,
    pub suggested_name: Option<String>,
    pub out_path: Option<PathBuf>,
}

impl PickerConfig {
    /// Parses picker flags from CLI arguments (excluding argv[0]).
    /// Returns `None` when neither `--picker` nor `--pick-mode` is present.
    pub fn parse_args(args: &[String]) -> Option<Self> {
        let has_picker = args
            .iter()
            .any(|a| a == "--picker" || a == "--pick-mode" || a.starts_with("--pick-mode="));
        if !has_picker {
            return None;
        }

        let mut mode = PickerMode::OpenFile;
        let mut multiple = false;
        let mut title: Option<String> = None;
        let mut accept_label: Option<String> = None;
        let mut initial_dir: Option<PathBuf> = None;
        let mut suggested_name: Option<String> = None;
        let mut out_path: Option<PathBuf> = None;

        let mut i = 0;
        while i < args.len() {
            let arg = args[i].as_str();
            if let Some(val) = arg.strip_prefix("--pick-mode=") {
                mode = parse_mode(val);
            } else if arg == "--pick-mode" {
                if let Some(val) = args.get(i + 1) {
                    mode = parse_mode(val);
                    i += 1;
                }
            } else if arg == "--multiple" {
                multiple = true;
            } else if let Some(val) = arg.strip_prefix("--title=") {
                if !val.trim().is_empty() {
                    title = Some(val.to_owned());
                }
            } else if arg == "--title" {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        title = Some(val.clone());
                    }
                    i += 1;
                }
            } else if let Some(val) = arg.strip_prefix("--accept-label=") {
                if !val.trim().is_empty() {
                    accept_label = Some(val.to_owned());
                }
            } else if arg == "--accept-label" {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        accept_label = Some(val.clone());
                    }
                    i += 1;
                }
            } else if let Some(val) = arg.strip_prefix("--dir=") {
                if !val.trim().is_empty() {
                    initial_dir = Some(crate::resolve_cli_path(val));
                }
            } else if arg == "--dir" {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        initial_dir = Some(crate::resolve_cli_path(val));
                    }
                    i += 1;
                }
            } else if let Some(val) = arg.strip_prefix("--save-name=") {
                if !val.trim().is_empty() {
                    suggested_name = Some(val.to_owned());
                }
            } else if arg == "--save-name" {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        suggested_name = Some(val.clone());
                    }
                    i += 1;
                }
            } else if let Some(val) = arg.strip_prefix("--out=") {
                if !val.trim().is_empty() {
                    out_path = Some(PathBuf::from(val));
                }
            } else if arg == "--out" {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        out_path = Some(PathBuf::from(val));
                    }
                    i += 1;
                }
            }
            i += 1;
        }

        let default_title = match mode {
            PickerMode::OpenFile => "打开文件",
            PickerMode::OpenFolder => "选择文件夹",
            PickerMode::SaveFile => "保存文件",
        };
        let default_accept = match mode {
            PickerMode::OpenFile => "打开",
            PickerMode::OpenFolder => "选择",
            PickerMode::SaveFile => "保存",
        };

        Some(Self {
            mode,
            multiple,
            title: title.unwrap_or_else(|| default_title.to_owned()),
            accept_label: accept_label.unwrap_or_else(|| default_accept.to_owned()),
            initial_dir,
            suggested_name,
            out_path,
        })
    }

    /// Writes picked paths one per line to `out_path` if set, otherwise stdout.
    pub fn write_result(&self, paths: &[PathBuf]) -> std::io::Result<()> {
        let mut buf = String::new();
        for p in paths {
            buf.push_str(&p.to_string_lossy());
            buf.push('\n');
        }
        if let Some(out) = &self.out_path {
            std::fs::write(out, buf.as_bytes())
        } else {
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(buf.as_bytes())?;
            stdout.flush()
        }
    }
}

fn parse_mode(raw: &str) -> PickerMode {
    match raw.trim().to_ascii_lowercase().as_str() {
        "folder" | "dir" | "directory" => PickerMode::OpenFolder,
        "save" | "save-file" => PickerMode::SaveFile,
        _ => PickerMode::OpenFile,
    }
}

#[cfg(test)]
mod tests {
    use super::{PickerConfig, PickerMode};
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn returns_none_without_picker_flag() {
        assert!(PickerConfig::parse_args(&args(&["/tmp"])).is_none());
        assert!(PickerConfig::parse_args(&args(&["--home"])).is_none());
    }

    #[test]
    fn parses_open_folder_and_file_uri_dir() {
        let cfg = PickerConfig::parse_args(&args(&[
            "--pick-mode",
            "folder",
            "--multiple",
            "--title",
            "Open workspace",
            "--accept-label",
            "Select",
            "--dir",
            "file:///tmp/arke%20test",
            "--out",
            "/tmp/out.txt",
        ]))
        .expect("picker config");

        assert_eq!(cfg.mode, PickerMode::OpenFolder);
        assert!(cfg.multiple);
        assert_eq!(cfg.title, "Open workspace");
        assert_eq!(cfg.accept_label, "Select");
        assert_eq!(cfg.initial_dir, Some(PathBuf::from("/tmp/arke test")));
        assert_eq!(cfg.out_path, Some(PathBuf::from("/tmp/out.txt")));
    }

    #[test]
    fn parses_save_mode_with_defaults() {
        let cfg = PickerConfig::parse_args(&args(&[
            "--pick-mode=save",
            "--save-name=demo.txt",
        ]))
        .expect("picker config");

        assert_eq!(cfg.mode, PickerMode::SaveFile);
        assert!(!cfg.multiple);
        assert_eq!(cfg.title, "保存文件");
        assert_eq!(cfg.accept_label, "保存");
        assert_eq!(cfg.suggested_name.as_deref(), Some("demo.txt"));
    }

    #[test]
    fn writes_newline_delimited_paths_to_out_file() {
        let out = std::env::temp_dir().join(format!(
            "arke_picker_test_{}.txt",
            std::process::id()
        ));
        let cfg = PickerConfig {
            mode: PickerMode::OpenFile,
            multiple: true,
            title: "Open".to_owned(),
            accept_label: "Open".to_owned(),
            initial_dir: None,
            suggested_name: None,
            out_path: Some(out.clone()),
        };

        cfg.write_result(&[PathBuf::from("/tmp/a.txt"), PathBuf::from("/tmp/b.txt")])
            .expect("write_result");
        let content = std::fs::read_to_string(&out).expect("read out");
        let _ = std::fs::remove_file(&out);
        assert_eq!(content, "/tmp/a.txt\n/tmp/b.txt\n");
    }
}
