//! `arke-pilot`: Material Design 3 File Pilot shell built on Arke's core.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
mod default_app;
mod ipc;
mod keymap;
mod layout;
mod metadata;
mod motion;
mod pane;
mod picker;
mod shell;
mod sys;
mod theme;
mod widgets;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use arke_ui::assets::Assets;
use gpui::{
    App, AppContext, Bounds, QuitMode, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowOptions, px, size,
};
use gpui_platform::application;

use crate::config::PilotConfig;
use crate::ipc::{IpcLocation, IpcRequest};
use crate::pane::TabLocation;
use crate::picker::PickerConfig;
use crate::shell::PilotShell;

static RESIDENT_ENABLED: AtomicBool = AtomicBool::new(false);

/// Updates whether closing the last window keeps the resident process alive.
pub(crate) fn set_resident_enabled(enabled: bool) {
    RESIDENT_ENABLED.store(enabled, Ordering::Release);
}

fn to_ipc_location(loc: &Option<TabLocation>) -> Option<IpcLocation> {
    loc.as_ref().map(|l| match l {
        TabLocation::ThisPc => IpcLocation::ThisPc,
        TabLocation::Trash => IpcLocation::Trash,
        TabLocation::Folder(p) => IpcLocation::Folder(p.clone()),
    })
}

fn from_ipc_location(loc: Option<IpcLocation>) -> Option<TabLocation> {
    loc.map(|l| match l {
        IpcLocation::ThisPc => TabLocation::ThisPc,
        IpcLocation::Trash => TabLocation::Trash,
        IpcLocation::Folder(p) => TabLocation::Folder(p),
    })
}

fn open_pilot_window(
    config: PilotConfig,
    initial_loc: Option<TabLocation>,
    picker: Option<PickerConfig>,
    cx: &mut App,
) {
    let (win_size, min_size, win_title, app_id) = if let Some(ref p) = picker {
        (
            size(px(1080.0), px(720.0)),
            size(px(680.0), px(440.0)),
            p.title.clone(),
            "arke-pilot-picker".to_owned(),
        )
    } else {
        (
            size(px(1360.0), px(840.0)),
            size(px(820.0), px(520.0)),
            "Arke Pilot".to_owned(),
            "arke-pilot".to_owned(),
        )
    };

    let bounds = Bounds::centered(None, win_size, cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_decorations: Some(WindowDecorations::Client),
            titlebar: Some(TitlebarOptions {
                title: Some(win_title.into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus: true,
            // Linux (Wayland/X11) groups the window, matches its .desktop entry and
            // picks its taskbar icon by app_id; Windows/macOS ignore it.
            app_id: Some(app_id),
            window_min_size: Some(min_size),
            ..Default::default()
        },
        move |window, cx| cx.new(|cx| PilotShell::new(config, initial_loc, picker, window, cx)),
    );

    if let Err(err) = opened {
        log::error!("failed to open pilot window: {err:#}");
    }
}

fn main() {
    let t0 = Instant::now();
    env_logger::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--restore-explorer") {
        let _ = sys::sync_default_file_manager(false, false);
        return;
    }
    if args.iter().any(|a| a == "--quit") {
        let _ = ipc::try_send(&IpcRequest::Quit);
        return;
    }

    let daemon_mode = args.iter().any(|a| a == "--daemon");
    let no_single_instance = args.iter().any(|a| a == "--no-single-instance");
    let picker = picker::PickerConfig::parse_args(&args);

    let initial_loc = if let Some(ref p) = picker {
        p.initial_dir
            .as_ref()
            .filter(|d| d.is_dir())
            .cloned()
            .map(TabLocation::Folder)
    } else if args.iter().any(|a| a == "--home") {
        Some(TabLocation::ThisPc)
    } else if let Some(raw_arg) = args.iter().find(|a| !a.starts_with('-')) {
        let trimmed = raw_arg.trim_matches('"');
        if trimmed.starts_with("::") || trimmed.to_ascii_lowercase().starts_with("shell:") {
            #[cfg(windows)]
            {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(trimmed)
                    .spawn();
            }
            return;
        }
        if crate::pane::is_trash_path_str(trimmed) {
            Some(TabLocation::Trash)
        } else {
            Some(TabLocation::Folder(resolve_cli_path(trimmed)))
        }
    } else {
        None
    };

    if picker.is_none() && !daemon_mode && !no_single_instance {
        let req = IpcRequest::Open {
            location: to_ipc_location(&initial_loc),
        };
        if ipc::try_send(&req) {
            log::info!(
                "forwarded launch to resident instance in {:.1} ms",
                t0.elapsed().as_secs_f64() * 1000.0
            );
            return;
        }
    }

    let config = PilotConfig::load();
    set_resident_enabled(config.background_resident);
    motion::set_animations_enabled(config.animations);
    theme::sync_arke_ui(config.dark_mode, config.seed_color);

    let (ipc_tx, ipc_rx) = flume::unbounded::<IpcRequest>();
    let _ipc_guard = if picker.is_none() && !no_single_instance {
        ipc::start_server(ipc_tx)
    } else {
        None
    };
    let is_picker = picker.is_some();

    let app = application()
        .with_assets(Assets)
        .with_quit_mode(QuitMode::Explicit);
    log::info!(
        "application init prepared at {:.1} ms",
        t0.elapsed().as_secs_f64() * 1000.0
    );
    app.run(move |cx: &mut App| {
        log::info!(
            "app.run entered at {:.1} ms",
            t0.elapsed().as_secs_f64() * 1000.0
        );
        keymap::rebind_keys(&config, cx);
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() && (is_picker || !RESIDENT_ENABLED.load(Ordering::Acquire)) {
                cx.quit();
            }
        })
        .detach();

        if picker.is_none() && !no_single_instance {
            cx.spawn(async move |cx| {
                while let Ok(req) = ipc_rx.recv_async().await {
                    let should_quit = cx.update(|cx| match req {
                        IpcRequest::Open { location } => {
                            let cfg = PilotConfig::load();
                            set_resident_enabled(cfg.background_resident);
                            keymap::rebind_keys(&cfg, cx);
                            motion::set_animations_enabled(cfg.animations);
                            theme::sync_arke_ui(cfg.dark_mode, cfg.seed_color);
                            open_pilot_window(cfg, from_ipc_location(location), None, cx);
                            false
                        }
                        IpcRequest::Quit => {
                            cx.quit();
                            true
                        }
                    });
                    if should_quit {
                        break;
                    }
                }
            })
            .detach();
        }

        if !daemon_mode {
            open_pilot_window(config, initial_loc, picker, cx);
            log::info!(
                "initial window opened at {:.1} ms",
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
    });
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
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

fn resolve_cli_path(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim().trim_matches('"');
    let path_str = if let Some(rest) = trimmed.strip_prefix("file://localhost") {
        percent_decode_utf8(rest)
    } else if let Some(rest) = trimmed.strip_prefix("file://") {
        percent_decode_utf8(rest)
    } else {
        trimmed.to_owned()
    };
    let path = std::path::PathBuf::from(path_str);
    if path.is_file()
        && let Some(parent) = path.parent()
    {
        return parent.to_path_buf();
    }
    path
}

#[cfg(test)]
mod tests {
    use super::resolve_cli_path;
    use std::path::PathBuf;

    #[test]
    fn resolves_file_uri_with_percent_encoding() {
        assert_eq!(
            resolve_cli_path("file:///home/koggua/My%20Folder/sub%2B1"),
            PathBuf::from("/home/koggua/My Folder/sub+1")
        );
        assert_eq!(
            resolve_cli_path("file://localhost/tmp/arke-nonexistent-dir"),
            PathBuf::from("/tmp/arke-nonexistent-dir")
        );
        assert!(crate::pane::is_trash_path_str("trash:/"));
        assert!(crate::pane::is_trash_path_str("trash:///"));
        assert!(crate::pane::is_trash_path_str("TRASH:/"));
        assert!(crate::pane::is_trash_path_str("回收站"));
        assert!(!crate::pane::is_trash_path_str("/tmp/trash"));
    }
}
