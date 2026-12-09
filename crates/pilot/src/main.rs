//! `arke-pilot`: Material Design 3 File Pilot shell built on Arke's core.

#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
mod keymap;
mod layout;
mod motion;
mod pane;
mod shell;
mod sys;
mod theme;
mod widgets;

use arke_ui::assets::Assets;
use gpui::{
    App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size,
};
use gpui_platform::application;

use crate::config::PilotConfig;
use crate::shell::PilotShell;

fn main() {
    env_logger::init();
    let config = PilotConfig::load();
    motion::set_animations_enabled(config.animations);
    theme::sync_arke_ui(config.dark_mode, config.seed_color);

    let app = application().with_assets(Assets);
    app.run(move |cx: &mut App| {
        keymap::rebind_keys(&config, cx);

        let bounds = Bounds::centered(None, size(px(1360.0), px(840.0)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Arke Pilot".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                focus: true,
                window_min_size: Some(size(px(820.0), px(520.0))),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| PilotShell::new(config, window, cx)),
        );

        if let Err(err) = opened {
            log::error!("failed to open pilot window: {err:#}");
        }
    });
}
