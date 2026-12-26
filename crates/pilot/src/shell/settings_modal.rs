//! Command-palette style Material 3 Settings modal: General, Custom Colors, Custom Shortcuts.

use arke_core::NavKind;
use arke_ui::assets::Icon;
use gpui::{
    AnyElement, Context, CursorStyle, StatefulInteractiveElement, Window, div, prelude::*, px, svg,
};

use super::{OverlayState, PilotShell, SettingsTab};
use crate::keymap::{self, COMMANDS};
use crate::motion::{AnimTrack, CurveKind};
use crate::theme::{self, PRESETS, state_hover, state_pressed};
use crate::widgets::{
    PopoverTransformSpec, m3_keycap, m3_pill_button, m3_scrollbar, m3_segmented_group, m3_slider,
    m3_switch, popover_transform_shell, r,
};

impl PilotShell {
    /// Renders the centered Settings modal using Popover Container Transform (`1.0/680`).
    pub fn render_settings_modal(
        &self,
        active_tab: SettingsTab,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;

        let body = match active_tab {
            SettingsTab::General => self.render_general_tab(cx),
            SettingsTab::Colors => self.render_colors_tab(cx),
            SettingsTab::Shortcuts => self.render_shortcuts_tab(cx),
        };

        let tab_w = 116.0;
        let tab_gap = 6.0;
        let tab_stride = tab_w + tab_gap;
        let pill_x = self.settings_tab_pill.value() * tab_stride;
        let content_p = self.settings_content_anim.value().clamp(0.0, 1.0);
        let content_dx = self.settings_slide_dir * 18.0 * (1.0 - content_p);

        let tab_pill = |tab: SettingsTab, idx: usize, label: &'static str| {
            let selected = active_tab == tab;
            let fg = if selected {
                scheme.on_primary
            } else {
                scheme.on_surface_variant
            };
            let hov = state_hover(scheme.surface_container_low, scheme.on_surface);

            div()
                .id(("settings-tab", tab as u64))
                .w(px(tab_w))
                .h(px(32.0))
                .rounded(r(999.0, round))
                .when(!selected, |d| d.hover(move |s| s.bg(hov)))
                .cursor(CursorStyle::PointingHand)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .text_color(fg)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let prev_idx = match this.overlay {
                        OverlayState::Settings(t) => t as usize,
                        OverlayState::None => idx,
                    };
                    if prev_idx != idx {
                        this.settings_slide_dir = if idx > prev_idx { 1.0 } else { -1.0 };
                        this.settings_tab_pill.set_target(
                            idx as f32,
                            260,
                            CurveKind::EmphasizedDecelerate,
                        );
                        this.settings_content_anim = AnimTrack::from_to(
                            0.0,
                            1.0,
                            240,
                            CurveKind::EmphasizedDecelerate,
                        );
                    }
                    this.overlay = OverlayState::Settings(tab);
                    this.recording_cmd = None;
                    cx.notify();
                }))
                .child(label)
        };

        let modal_p = self.settings_anim.value().clamp(0.0, 1.0);
        let search_morph = self.settings_search_morph.value().clamp(0.0, 1.0);
        let search_r = r(16.0 - 8.0 * search_morph, round);
        let modal = div()
            .id("settings-modal-card")
            .occlude()
            .w_full()
            .h_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Search & Close header
            .child(
                div()
                    .w_full()
                    .h(px(52.0))
                    .px(px(16.0))
                    .bg(scheme.surface_container)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(34.0))
                            .px(px(10.0))
                            .rounded(search_r)
                            .bg(scheme.surface_container_highest)
                            .when(search_morph > 0.05, |d| {
                                d.border_1().border_color(scheme.primary)
                            })
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path(Icon::Search.path())
                                    .size(px(15.0))
                                    .text_color(scheme.on_surface_variant),
                            )
                            .child(div().flex_1().min_w_0().child(self.settings_search_input.clone())),
                    )
                    .child(
                        div()
                            .id("settings-close")
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded(r(999.0, round))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor(CursorStyle::PointingHand)
                            .hover(move |s| s.bg(state_hover(scheme.surface_container, scheme.on_surface)))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_settings_modal(window, cx);
                            }))
                            .child(
                                svg()
                                    .path(Icon::Close.path())
                                    .size(px(14.0))
                                    .text_color(scheme.on_surface_variant),
                            ),
                    ),
            )
            // Shared sliding-pill segmented section switcher
            .child(
                div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .child(
                        div()
                            .relative()
                            .h(px(32.0))
                            .flex()
                            .items_center()
                            .gap(px(tab_gap))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(pill_x))
                                    .top_0()
                                    .w(px(tab_w))
                                    .h(px(32.0))
                                    .rounded(r(999.0, round))
                                    .bg(scheme.primary),
                            )
                            .child(tab_pill(SettingsTab::General, 0, "常规设置"))
                            .child(tab_pill(SettingsTab::Colors, 1, "自定义颜色"))
                            .child(tab_pill(SettingsTab::Shortcuts, 2, "自定义快捷键")),
                    ),
            )
            // Scrollable body + M3 vertical scrollbar
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .id("settings-body-scroll")
                            .track_scroll(&self.settings_scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(16.0))
                            .pb(px(16.0))
                            .child(
                                div()
                                    .relative()
                                    .left(px(content_dx))
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.0))
                                    .child(body),
                            ),
                    )
                    .child(m3_scrollbar(
                        "settings-sb",
                        self.settings_scroll.clone(),
                        round,
                        &scheme,
                    ))
                    .child(crate::widgets::capture_scroll_overlay(cx.listener(
                        |this, ev: &gpui::ScrollEvent, _, cx| {
                            let dy = match ev.delta {
                                gpui::ScrollDelta::Lines(p) => p.y * 44.0,
                                gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
                            };
                            let max_y = f32::from(this.settings_scroll.max_offset().y).max(0.0);
                            let cur_y = f32::from(this.settings_scroll.offset().y);
                            let base = if this.settings_scroll_anim.is_running() {
                                this.settings_scroll_target
                            } else {
                                cur_y
                            };
                            let next = (base + dy).clamp(-max_y, 0.0);
                            this.settings_scroll_target = next;
                            this.settings_scroll_anim = AnimTrack::from_to(
                                cur_y,
                                next,
                                240,
                                CurveKind::EmphasizedDecelerate,
                            );
                            cx.notify();
                        },
                    ))),
            )
            // Bottom keycap hint strip
            .child(
                div()
                    .h(px(34.0))
                    .px(px(16.0))
                    .bg(scheme.surface_container_lowest)
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(16.0))
                    .text_size(px(11.5))
                    .text_color(scheme.on_surface_variant)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(m3_keycap("Esc", round, &scheme))
                            .child("关闭面板"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(m3_keycap("Ctrl+Shift+C", round, &scheme))
                            .child("快速配色"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(m3_keycap("Ctrl+K", round, &scheme))
                            .child("快捷键设置"),
                    ),
            );

        let vp = window.viewport_size();
        let vw = f32::from(vp.width);
        let vh = f32::from(vp.height);
        let target_w = 740.0_f32.min((vw - 24.0).max(320.0));
        let target_h = 580.0_f32.min((vh - 24.0).max(280.0));
        let target_x = ((vw - target_w) * 0.5).max(12.0);
        let target_y = ((vh - target_h) * 0.5).max(12.0);

        div()
            .id("settings-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .bg(gpui::hsla(0.0, 0.0, 0.0, 0.34 * modal_p))
            .child(crate::widgets::capture_scroll_overlay(|_, _, _| {}))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_settings_modal(window, cx);
                }),
            )
            .child(popover_transform_shell(
                PopoverTransformSpec {
                    measure_key: "settings-modal".to_owned(),
                    measured_heights: self.popover_heights.clone(),
                    origin: self.settings_origin,
                    origin_bg: scheme.surface_container_lowest,
                    target_x,
                    target_y,
                    target_w,
                    target_h,
                    target_bg: scheme.surface_container_low,
                    progress: modal_p,
                    round_corners: round,
                    border_color: Some(scheme.outline_variant),
                    fixed_h: true,
                },
                modal.into_any_element(),
            ))
            .into_any_element()
    }

    fn setting_row(&self, label: &'static str, control: AnyElement) -> AnyElement {
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(self.scheme.on_surface)
                    .child(label),
            )
            .child(control)
            .into_any_element()
    }

    fn render_general_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let q = self.settings_search.trim().to_ascii_lowercase();
        let matches = |s: &str| q.is_empty() || s.to_ascii_lowercase().contains(&q);

        let mut appearance_rows = Vec::new();
        if matches("字体大小 font") {
            let fs = self.config.font_size;
            appearance_rows.push(self.setting_row(
                "界面字体大小",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(m3_pill_button(
                        "fs-dec",
                        "-",
                        None,
                        false,
                        round,
                        &scheme,
                        cx.listener(|this, _, _, cx| {
                            this.config.font_size = (this.config.font_size - 1.0).max(10.0);
                            this.config.save();
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .w(px(36.0))
                            .text_center()
                            .text_color(scheme.on_surface)
                            .child(format!("{fs:.0}")),
                    )
                    .child(m3_pill_button(
                        "fs-inc",
                        "+",
                        None,
                        false,
                        round,
                        &scheme,
                        cx.listener(|this, _, _, cx| {
                            this.config.font_size = (this.config.font_size + 1.0).min(20.0);
                            this.config.save();
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            ));
        }
        if matches("行间距 spacing") {
            let norm = (self.config.row_spacing - 2.0) / 14.0;
            appearance_rows.push(self.setting_row(
                "列表行间距",
                div()
                    .w(px(180.0))
                    .child(m3_slider(
                        "row-spacing-slider",
                        self.slider_anim_val("row-spacing-slider", norm),
                        round,
                        &scheme,
                        cx.listener(|this, v: &f32, _, cx| {
                            this.animate_slider("row-spacing-slider", *v);
                            this.config.row_spacing = (2.0 + v * 14.0).round();
                            this.config.save();
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            ));
        }
        if matches("强调曲线动画 animations") {
            appearance_rows.push(self.setting_row(
                "强调曲线动效 (Emphasized)",
                m3_switch(
                    "sw-anim",
                    self.switch_anim_val("sw-anim", self.config.animations),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.animations = !this.config.animations;
                        this.animate_switch("sw-anim", this.config.animations);
                        this.refresh_theme(cx);
                        this.config.save();
                    }),
                ),
            ));
        }
        if matches("圆角 round corners") {
            appearance_rows.push(self.setting_row(
                "Material 3 圆角",
                m3_switch(
                    "sw-round",
                    self.switch_anim_val("sw-round", self.config.round_corners),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.round_corners = !this.config.round_corners;
                        this.animate_switch("sw-round", this.config.round_corners);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));
        }
        if matches("深色模式 dark mode") {
            appearance_rows.push(self.setting_row(
                "深色外观",
                m3_switch(
                    "sw-dark",
                    self.switch_anim_val("sw-dark", self.config.dark_mode),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.dark_mode = !this.config.dark_mode;
                        this.animate_switch("sw-dark", this.config.dark_mode);
                        this.refresh_theme(cx);
                        this.config.save();
                    }),
                ),
            ));
        }
        if matches("交替行颜色 alternating") {
            appearance_rows.push(self.setting_row(
                "交替行底色",
                m3_switch(
                    "sw-alt",
                    self.switch_anim_val("sw-alt", self.config.alternating_rows),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.alternating_rows = !this.config.alternating_rows;
                        this.animate_switch("sw-alt", this.config.alternating_rows);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));
        }
        if matches("非活动窗格透明度 opacity") {
            let norm = (self.config.inactive_pane_opacity - 0.4) / 0.6;
            appearance_rows.push(self.setting_row(
                "非活动分组透明度",
                div()
                    .w(px(180.0))
                    .child(m3_slider(
                        "inactive-op-slider",
                        self.slider_anim_val("inactive-op-slider", norm),
                        round,
                        &scheme,
                        cx.listener(|this, v: &f32, _, cx| {
                            this.animate_slider("inactive-op-slider", *v);
                            this.config.inactive_pane_opacity = (0.4 + v * 0.6).clamp(0.4, 1.0);
                            this.config.save();
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            ));
        }

        let mut browse_rows = Vec::new();
        if matches("扩展名 extensions") {
            browse_rows.push(self.setting_row(
                "显示文件扩展名",
                m3_switch(
                    "sw-ext",
                    self.switch_anim_val("sw-ext", self.config.show_extensions),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.show_extensions = !this.config.show_extensions;
                        this.animate_switch("sw-ext", this.config.show_extensions);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));
        }
        if matches("面包屑 breadcrumbs") {
            browse_rows.push(self.setting_row(
                "显示可点击路径面包屑",
                m3_switch(
                    "sw-crumbs",
                    self.switch_anim_val("sw-crumbs", self.config.show_breadcrumbs),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.show_breadcrumbs = !this.config.show_breadcrumbs;
                        this.animate_switch("sw-crumbs", this.config.show_breadcrumbs);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));
        }
        if matches("隐藏文件 hidden") {
            browse_rows.push(self.setting_row(
                "显示隐藏文件",
                m3_switch(
                    "sw-hidden",
                    self.switch_anim_val("sw-hidden", self.config.show_hidden),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.show_hidden = !this.config.show_hidden;
                        this.animate_switch("sw-hidden", this.config.show_hidden);
                        this.config.save();
                        let show_hidden = this.config.show_hidden;
                        for pane in this.panes.values_mut() {
                            for tab in &mut pane.tabs {
                                let loc = tab.location.clone();
                                tab.navigate(loc, NavKind::Refresh, show_hidden);
                            }
                        }
                        cx.notify();
                    }),
                ),
            ));
        }
        if matches("悬停提示 tooltips") {
            browse_rows.push(self.setting_row(
                "显示快捷键与磁盘悬停浮卡",
                m3_switch(
                    "sw-tips",
                    self.switch_anim_val("sw-tips", self.config.show_tooltips),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        this.config.show_tooltips = !this.config.show_tooltips;
                        this.animate_switch("sw-tips", this.config.show_tooltips);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));
        }
        if matches("书签 bookmarks file pilot 导入") {
            browse_rows.push(self.setting_row(
                "软件书签（已接入 File Pilot）",
                m3_pill_button(
                    "import-fp-bm",
                    "重新同步 File Pilot 书签",
                    Some(Icon::Pin),
                    false,
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        let imported = crate::sys::load_file_pilot_bookmarks();
                        for p in imported {
                            if !this.config.bookmarks.contains(&p) {
                                this.config.bookmarks.push(p);
                            }
                        }
                        this.config.save();
                        this.refresh_bookmark_kinds(cx);
                        cx.notify();
                    }),
                ),
            ));
        }

        let mut integration_rows: Vec<AnyElement> = Vec::new();
        if matches("接管系统文件管理器 默认资源管理器 win+e super+e 还原 mime") {
            #[cfg(windows)]
            let (label_takeover, label_win_e, label_restore, btn_restore, group_title) = (
                "接管系统文件管理器（双击文件夹用 Arke Pilot 打开）",
                "同时接管 Win+E 快捷键（需先开启接管）",
                "恢复默认资源管理器（清空注册表接管项）",
                "一键还原 Windows 资源管理器",
                "系统集成（Windows）",
            );
            #[cfg(not(windows))]
            let (label_takeover, label_win_e, label_restore, btn_restore, group_title) = (
                "接管系统文件管理器（系统默认用 Arke Pilot 打开文件夹）",
                "同时接管 Super+E（Win+E）快捷键（需先开启接管）",
                "恢复系统默认文件管理器（还原 MIME 关联与快捷键）",
                "一键还原默认文件管理器",
                "系统集成（Linux）",
            );

            integration_rows.push(self.setting_row(
                label_takeover,
                m3_switch(
                    "sw-default-fm",
                    self.switch_anim_val("sw-default-fm", self.config.default_file_manager),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.config.default_file_manager;
                        match crate::sys::sync_default_file_manager(next, this.config.takeover_win_e)
                        {
                            Ok(()) => {
                                this.config.default_file_manager = next;
                                this.animate_switch("sw-default-fm", next);
                                this.config.save();
                            }
                            Err(err) => {
                                log::warn!("sync_default_file_manager failed: {err}");
                            }
                        }
                        cx.notify();
                    }),
                ),
            ));
            integration_rows.push(self.setting_row(
                label_win_e,
                m3_switch(
                    "sw-win-e",
                    self.switch_anim_val("sw-win-e", self.config.takeover_win_e),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.config.takeover_win_e;
                        if this.config.default_file_manager {
                            if let Err(err) = crate::sys::sync_default_file_manager(true, next) {
                                log::warn!("sync_default_file_manager win+e failed: {err}");
                                cx.notify();
                                return;
                            }
                        }
                        this.config.takeover_win_e = next;
                        this.animate_switch("sw-win-e", next);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));
            integration_rows.push(self.setting_row(
                "关闭窗口后后台常驻（再次打开秒开）",
                m3_switch(
                    "sw-bg-resident",
                    self.switch_anim_val("sw-bg-resident", self.config.background_resident),
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.config.background_resident;
                        this.config.background_resident = next;
                        crate::set_resident_enabled(next);
                        this.animate_switch("sw-bg-resident", next);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));
            integration_rows.push(self.setting_row(
                label_restore,
                m3_pill_button(
                    "btn-restore-explorer",
                    btn_restore,
                    Some(Icon::Refresh),
                    false,
                    round,
                    &scheme,
                    cx.listener(|this, _, _, cx| {
                        if let Err(err) = crate::sys::sync_default_file_manager(false, false) {
                            log::warn!("restore explorer failed: {err}");
                        }
                        this.config.default_file_manager = false;
                        this.config.takeover_win_e = false;
                        this.animate_switch("sw-default-fm", false);
                        this.animate_switch("sw-win-e", false);
                        this.config.save();
                        cx.notify();
                    }),
                ),
            ));

            return div()
                .flex()
                .flex_col()
                .gap(px(16.0))
                .when(!appearance_rows.is_empty(), |d| {
                    d.child(m3_segmented_group("外观与动效", appearance_rows, round, &scheme))
                })
                .when(!browse_rows.is_empty(), |d| {
                    d.child(m3_segmented_group("浏览行为", browse_rows, round, &scheme))
                })
                .child(m3_segmented_group(group_title, integration_rows, round, &scheme))
                .into_any_element();
        }

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .when(!appearance_rows.is_empty(), |d| {
                d.child(m3_segmented_group("外观与动效", appearance_rows, round, &scheme))
            })
            .when(!browse_rows.is_empty(), |d| {
                d.child(m3_segmented_group("浏览行为", browse_rows, round, &scheme))
            })
            .into_any_element()
    }

    fn render_colors_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let (h, s, l) = theme::rgb_to_hsl(self.config.seed_color);

        // 1. Presets grid
        let preset_cards: Vec<AnyElement> = PRESETS
            .iter()
            .enumerate()
            .map(|(idx, preset)| {
                let active = self.config.preset_id == preset.id;
                let preview = theme::rgb_to_hsla(preset.seed_rgb);
                let bg = if active {
                    scheme.primary_container
                } else {
                    scheme.surface_container
                };
                let hov_bg = state_hover(bg, scheme.on_surface);
                let prs_bg = state_pressed(bg, scheme.on_surface);
                div()
                    .id(("preset", idx as u64))
                    .w(px(210.0))
                    .p(px(10.0))
                    .rounded(r(14.0, round))
                    .bg(bg)
                    .hover(move |st| st.bg(hov_bg))
                    .active(move |st| st.bg(prs_bg).rounded(r(10.0, round)))
                    .cursor(CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.config.preset_id = preset.id.to_owned();
                        this.config.dark_mode = preset.dark;
                        this.config.seed_color = preset.seed_rgb;
                        this.config.color_overrides = theme::ColorOverrides::default();
                        let hex = theme::rgb_to_hex(preset.seed_rgb);
                        this.hex_input.update(cx, |ti, cx| ti.set_text(hex, cx));
                        this.refresh_theme(cx);
                        this.config.save();
                    }))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(r(999.0, round))
                            .bg(preview),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(if active {
                                scheme.on_primary_container
                            } else {
                                scheme.on_surface
                            })
                            .child(preset.name),
                    )
                    .into_any_element()
            })
            .collect();

        // 2. Seed HSL + Hex
        let seed_rows = vec![
            self.setting_row(
                "种子色 Hex",
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(r(999.0, round))
                            .bg(theme::rgb_to_hsla(self.config.seed_color)),
                    )
                    .child(
                        div()
                            .w(px(110.0))
                            .h(px(30.0))
                            .px(px(10.0))
                            .rounded(r(10.0, round))
                            .bg(scheme.surface_container_highest)
                            .flex()
                            .items_center()
                            .child(self.hex_input.clone()),
                    )
                    .into_any_element(),
            ),
            self.setting_row(
                "色相 (Hue)",
                div()
                    .w(px(260.0))
                    .child(m3_slider(
                        "seed-h",
                        self.slider_anim_val("seed-h", h),
                        round,
                        &scheme,
                        cx.listener(move |this, val: &f32, _, cx| {
                            this.animate_slider("seed-h", *val);
                            let (_, cur_s, cur_l) = theme::rgb_to_hsl(this.config.seed_color);
                            let next = theme::hsl_to_rgb(*val, cur_s.max(0.45), cur_l.clamp(0.35, 0.65));
                            this.config.seed_color = next;
                            this.config.preset_id = "custom".to_owned();
                            let hex = theme::rgb_to_hex(next);
                            this.hex_input.update(cx, |ti, cx| ti.set_text(hex, cx));
                            this.refresh_theme(cx);
                            this.config.save();
                        }),
                    ))
                    .into_any_element(),
            ),
            self.setting_row(
                "饱和度 (Saturation)",
                div()
                    .w(px(260.0))
                    .child(m3_slider(
                        "seed-s",
                        self.slider_anim_val("seed-s", s),
                        round,
                        &scheme,
                        cx.listener(move |this, val: &f32, _, cx| {
                            this.animate_slider("seed-s", *val);
                            let (cur_h, _, cur_l) = theme::rgb_to_hsl(this.config.seed_color);
                            let next = theme::hsl_to_rgb(cur_h, *val, cur_l.clamp(0.35, 0.65));
                            this.config.seed_color = next;
                            this.config.preset_id = "custom".to_owned();
                            let hex = theme::rgb_to_hex(next);
                            this.hex_input.update(cx, |ti, cx| ti.set_text(hex, cx));
                            this.refresh_theme(cx);
                            this.config.save();
                        }),
                    ))
                    .into_any_element(),
            ),
            self.setting_row(
                "界面深度（最右 100% 纯黑）",
                div()
                    .w(px(260.0))
                    .child(m3_slider(
                        "surface-depth",
                        self.slider_anim_val("surface-depth", self.config.surface_depth),
                        round,
                        &scheme,
                        cx.listener(move |this, val: &f32, _, cx| {
                            this.animate_slider("surface-depth", *val);
                            this.config.surface_depth = val.clamp(0.0, 1.0);
                            this.refresh_theme(cx);
                            this.config.save();
                        }),
                    ))
                    .into_any_element(),
            ),
            self.setting_row(
                "亮度 (Lightness)",
                div()
                    .w(px(260.0))
                    .child(m3_slider(
                        "seed-l",
                        self.slider_anim_val("seed-l", l),
                        round,
                        &scheme,
                        cx.listener(move |this, val: &f32, _, cx| {
                            this.animate_slider("seed-l", *val);
                            let (cur_h, cur_s, _) = theme::rgb_to_hsl(this.config.seed_color);
                            let next = theme::hsl_to_rgb(cur_h, cur_s.max(0.40), *val);
                            this.config.seed_color = next;
                            this.config.preset_id = "custom".to_owned();
                            let hex = theme::rgb_to_hex(next);
                            this.hex_input.update(cx, |ti, cx| ti.set_text(hex, cx));
                            this.refresh_theme(cx);
                            this.config.save();
                        }),
                    ))
                    .into_any_element(),
            ),
        ];

        // 3. Semantic role swatch overrides
        let override_rows = vec![
            self.render_role_row(
                "ov-pri",
                "主强调色 (Primary)",
                self.config.color_overrides.primary,
                |o, v| o.primary = v,
                cx,
            ),
            self.render_role_row(
                "ov-surf",
                "主画布底色 (Surface)",
                self.config.color_overrides.surface,
                |o, v| o.surface = v,
                cx,
            ),
            self.render_role_row(
                "ov-cont",
                "容器色阶 (Surface Container)",
                self.config.color_overrides.surface_container,
                |o, v| o.surface_container = v,
                cx,
            ),
            self.render_role_row(
                "ov-sel",
                "选中高亮底色 (Primary Container)",
                self.config.color_overrides.primary_container,
                |o, v| o.primary_container = v,
                cx,
            ),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(scheme.primary)
                            .px(px(4.0))
                            .child("主题预设"),
                    )
                    .child(div().flex().flex_wrap().gap(px(8.0)).children(preset_cards)),
            )
            .child(m3_segmented_group("动态种子色 (Material You)", seed_rows, round, &scheme))
            .child(m3_segmented_group("语义角色微调", override_rows, round, &scheme))
            .into_any_element()
    }

    fn render_role_row(
        &self,
        id_prefix: &'static str,
        label: &'static str,
        current: Option<u32>,
        setter: fn(&mut theme::ColorOverrides, Option<u32>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let swatches: [u32; 6] = [0x0095D5, 0x6750A4, 0x2E9E6B, 0xD96B38, 0xE5484D, 0x181A1F];

        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(scheme.on_surface)
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .children(swatches.iter().enumerate().map(|(i, &rgb)| {
                        let selected = current == Some(rgb);
                        div()
                            .id((id_prefix, i as u64))
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(r(999.0, round))
                            .bg(theme::rgb_to_hsla(rgb))
                            .when(selected, |d| d.border_2().border_color(scheme.on_surface))
                            .cursor(CursorStyle::PointingHand)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                setter(&mut this.config.color_overrides, Some(rgb));
                                this.refresh_theme(cx);
                                this.config.save();
                            }))
                    }))
                    .when(current.is_some(), |d| {
                        d.child(m3_pill_button(
                            (id_prefix, 99u64),
                            "还原",
                            None,
                            false,
                            round,
                            &scheme,
                            cx.listener(move |this, _, _, cx| {
                                setter(&mut this.config.color_overrides, None);
                                this.refresh_theme(cx);
                                this.config.save();
                            }),
                        ))
                    }),
            )
            .into_any_element()
    }

    fn render_shortcuts_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let q = self.settings_search.trim().to_ascii_lowercase();

        let mut rows = Vec::new();
        for (i, cmd) in COMMANDS.iter().enumerate() {
            if !cmd.customizable {
                continue;
            }
            if !q.is_empty()
                && !cmd.label.to_ascii_lowercase().contains(&q)
                && !cmd.category.to_ascii_lowercase().contains(&q)
                && !cmd.id.to_ascii_lowercase().contains(&q)
            {
                continue;
            }
            let current_key = keymap::effective_key(&self.config, cmd.id);
            let is_recording = self.recording_cmd == Some(cmd.id);
            let conflict = keymap::find_conflict(&self.config, cmd.id, &current_key);
            let is_modified = self.config.shortcuts.contains_key(cmd.id);

            let pill_bg = if is_recording {
                scheme.primary
            } else if conflict.is_some() {
                scheme.error_container
            } else {
                scheme.surface_container_highest
            };
            let pill_fg = if is_recording {
                scheme.on_primary
            } else if conflict.is_some() {
                scheme.on_error_container
            } else {
                scheme.on_surface
            };
            let cmd_id = cmd.id;

            let right = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .when_some(conflict, |d, c| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(scheme.error)
                            .child(format!("与「{}」冲突", c.label)),
                    )
                })
                .child(
                    div()
                        .id(("sc-rec", i as u64))
                        .px(px(12.0))
                        .py(px(4.0))
                        .rounded(r(999.0, round))
                        .bg(pill_bg)
                        .hover(move |s| s.bg(state_hover(pill_bg, pill_fg)))
                        .active(move |s| {
                            s.bg(state_pressed(pill_bg, pill_fg))
                                .rounded(r(8.0, round))
                        })
                        .text_size(px(12.0))
                        .text_color(pill_fg)
                        .cursor(CursorStyle::PointingHand)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.recording_cmd = Some(cmd_id);
                            this.focus_handle.focus(window, cx);
                            cx.notify();
                        }))
                        .child(if is_recording {
                            "请按下新快捷键... (Esc 取消)".to_owned()
                        } else {
                            keymap::display_key(&current_key)
                        }),
                )
                .when(is_modified, |d| {
                    d.child(m3_pill_button(
                        ("sc-rst", i as u64),
                        "重置",
                        None,
                        false,
                        round,
                        &scheme,
                        cx.listener(move |this, _, _, cx| {
                            this.config.shortcuts.remove(cmd_id);
                            keymap::rebind_keys(&this.config, cx);
                            this.config.save();
                            cx.notify();
                        }),
                    ))
                });

            rows.push(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(r(6.0, round))
                                    .bg(scheme.surface_container_high)
                                    .text_size(px(11.0))
                                    .text_color(scheme.on_surface_variant)
                                    .child(cmd.category),
                            )
                            .child(div().text_size(px(13.0)).text_color(scheme.on_surface).child(cmd.label)),
                    )
                    .child(right)
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(scheme.on_surface_variant)
                            .child("点击右侧快捷键胶囊即可录制新的组合键"),
                    )
                    .child(m3_pill_button(
                        "sc-reset-all",
                        "全部恢复默认",
                        None,
                        false,
                        round,
                        &scheme,
                        cx.listener(|this, _, _, cx| {
                            this.config.shortcuts.clear();
                            keymap::rebind_keys(&this.config, cx);
                            this.config.save();
                            cx.notify();
                        }),
                    )),
            )
            .child(m3_segmented_group("快捷键列表", rows, round, &scheme))
            .into_any_element()
    }
}
