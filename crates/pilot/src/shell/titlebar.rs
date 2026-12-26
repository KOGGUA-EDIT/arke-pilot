//! Custom frameless Material 3 titlebar (left hamburger menu + sidebar toggle, right caption controls)
//! and per-pane draggable folder tab strip.

use std::rc::Rc;

use arke_ui::assets::Icon;
use gpui::{
    AnyElement, Context, CursorStyle, MouseButton, MouseDownEvent, SharedString,
    StatefulInteractiveElement, Window, WindowControlArea, canvas, div, hsla, prelude::*, px,
    svg,
};

use super::{ContextMenuTarget, DragTabGhost, DragTabPayload, HoverTip, PilotShell, SettingsTab};
use crate::layout::PaneId;
use crate::motion::{AnimTrack, CurveKind};
use crate::pane::TabLocation;
use crate::theme::{state_hover, with_alpha};
use crate::widgets::{
    bounds_to_rect, hamburger_icon, m3_icon_button, r, record_anchor_bounds, workspace_window_icon,
};

impl PilotShell {
    /// Renders the 40px custom titlebar (no tabs here — tabs always live in each pane's own top bar).
    pub fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let is_max = window.is_maximized();
        let menu_hov = state_hover(scheme.surface_container_lowest, scheme.on_surface);

        div()
            .id("pilot-titlebar")
            .w_full()
            .h(px(42.0))
            .px(px(10.0))
            .bg(scheme.surface_container_lowest)
            .flex()
            .items_center()
            .gap(px(6.0))
            // Top-left three-bar hamburger menu button
            .child(
                div()
                    .id("tb-menu")
                    .relative()
                    .w(px(32.0))
                    .h(px(30.0))
                    .rounded(r(10.0, round))
                    .hover(move |s| s.bg(menu_hov))
                    .cursor(CursorStyle::PointingHand)
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        let origin = this
                            .anchor_bounds
                            .borrow()
                            .get("tb-menu")
                            .copied()
                            .map(bounds_to_rect);
                        this.open_settings_modal_from(SettingsTab::General, origin, window, cx);
                    }))
                    .child(record_anchor_bounds("tb-menu", self.anchor_bounds.clone()))
                    .child(hamburger_icon(14.0, scheme.on_surface_variant)),
            )
            // Sidebar toggle
            .child(m3_icon_button(
                "tb-sidebar",
                Icon::Sidebar,
                self.config.sidebar_open,
                false,
                round,
                &scheme,
                cx.listener(|this, _, _, cx| {
                    this.config.sidebar_open = !this.config.sidebar_open;
                    if this.config.sidebar_open {
                        this.sidebar_anim.open();
                    } else {
                        this.sidebar_anim.close();
                    }
                    this.config.save();
                    cx.notify();
                }),
            ))
            // Workspace switcher / creator button
            .child({
                let ws_open = self.workspace_menu_anim.is_open();
                let ws_bg = if ws_open {
                    scheme.primary_container
                } else {
                    gpui::hsla(0.0, 0.0, 0.0, 0.0)
                };
                let ws_fg = if ws_open {
                    scheme.on_primary_container
                } else {
                    scheme.on_surface_variant
                };
                let ws_hov = state_hover(
                    if ws_open {
                        scheme.primary_container
                    } else {
                        scheme.surface_container_lowest
                    },
                    scheme.on_surface,
                );
                let ws_name = self.active_workspace_name();
                let tip = HoverTip {
                    title: format!("工作区：{ws_name}"),
                    lines: Vec::new(),
                    shortcuts: vec![("管理 / 新建工作区".to_owned(), "左键单击".to_owned())],
                    anchor: None,
                };
                div()
                    .id("tb-workspace")
                    .relative()
                    .w(px(32.0))
                    .h(px(30.0))
                    .rounded(r(10.0, round))
                    .bg(ws_bg)
                    .hover(move |s| s.bg(ws_hov))
                    .cursor(CursorStyle::PointingHand)
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_workspace_menu(cx);
                    }))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.hover_tip = Some(tip.clone());
                        } else if this
                            .hover_tip
                            .as_ref()
                            .is_some_and(|t| t.title.starts_with("工作区："))
                        {
                            this.hover_tip = None;
                        }
                        cx.notify();
                    }))
                    .child(record_anchor_bounds(
                        "tb-workspace",
                        self.anchor_bounds.clone(),
                    ))
                    .child(workspace_window_icon(14.5, ws_fg))
            })
            // Draggable empty spacer
            .child({
                let drag_space = div()
                    .id("tb-drag-space")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag);
                #[cfg(not(windows))]
                let drag_space = drag_space.on_mouse_down(MouseButton::Left, |ev, window, _| {
                    if ev.click_count >= 2 {
                        window.zoom_window();
                    } else {
                        window.start_window_move();
                    }
                });
                drag_space
            })
            // Right: only window controls (minimize, maximize/restore, close)
            .child(self.caption_btn("tb-min", Icon::WinMin, WindowControlArea::Min, false, round))
            .child(self.caption_btn(
                "tb-max",
                if is_max { Icon::WinRestore } else { Icon::WinMax },
                WindowControlArea::Max,
                false,
                round,
            ))
            .child(self.caption_btn("tb-close", Icon::WinClose, WindowControlArea::Close, true, round))
            .into_any_element()
    }

    fn caption_btn(
        &self,
        id: &'static str,
        icon: Icon,
        area: WindowControlArea,
        is_close: bool,
        round: bool,
    ) -> AnyElement {
        let hover_bg = if is_close {
            self.scheme.error
        } else {
            state_hover(self.scheme.surface_container_lowest, self.scheme.on_surface)
        };
        let fg = self.scheme.on_surface_variant;

        let mut btn = div()
            .id(id)
            .w(px(46.0))
            .h(px(34.0))
            .rounded(r(10.0, round))
            .cursor(CursorStyle::PointingHand)
            .flex()
            .items_center()
            .justify_center()
            .window_control_area(area)
            .hover(move |s| s.bg(hover_bg))
            .child(svg().path(icon.path()).size(px(15.0)).text_color(fg));
        #[cfg(not(windows))]
        {
            btn = btn
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    match area {
                        WindowControlArea::Min => window.minimize_window(),
                        WindowControlArea::Max => window.zoom_window(),
                        WindowControlArea::Close => window.remove_window(),
                        _ => {}
                    }
                    cx.stop_propagation();
                });
        }
        btn.into_any_element()
    }

    /// Renders a horizontal draggable tab strip inside a pane's own top bar.
    pub fn render_tab_strip(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let scale = self.ui_scale();

        let tab_h = 30.0 * scale.min(1.25);
        let strip_left_cell = Rc::clone(&pane.tab_strip_left);
        let tab_bounds_map = Rc::clone(&pane.tab_bounds);
        let tab_scroll = pane.tab_scroll.clone();
        let tab_scroll_auto = pane.tab_scroll.clone();
        let auto_end = Rc::clone(&pane.tab_scroll_to_end);
        let scroll_x = f32::from(tab_scroll.offset().x);
        let max_x = f32::from(tab_scroll.max_offset().x).max(0.0);
        let show_left_fade = scroll_x < -1.0;
        let show_right_fade = -scroll_x < max_x - 1.0;
        let fade_solid = if self.active_pane == pane_id {
            scheme.surface_container_low
        } else {
            scheme.surface_container_lowest
        };
        let fade_clear = with_alpha(fade_solid, 0.0);

        let mut inner = div()
            .id(("tab-scroll-inner", pane_id.0))
            .relative()
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                canvas(
                    move |bounds, _, _| {
                        strip_left_cell.set(f32::from(bounds.left()));
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .when(pane.tab_pill_ready, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(pane.tab_pill_x.value()))
                        .top_0()
                        .w(px(pane.tab_pill_w.value().max(1.0)))
                        .h(px(tab_h))
                        .rounded(r(12.0, round))
                        .bg(scheme.primary_container),
                )
            });

        for (idx, tab) in pane.tabs.iter().enumerate() {
            let is_active = idx == pane.active_tab;
            let title: SharedString = tab.title().into();
            let is_this_pc = matches!(tab.location, TabLocation::ThisPc);
            let is_trash = matches!(tab.location, TabLocation::Trash);
            let tab_drop_folder = match &tab.location {
                TabLocation::Folder(p) => Some(p.clone()),
                TabLocation::ThisPc | TabLocation::Trash => None,
            };
            let tab_id = tab.id;
            let bg = if is_active && !pane.tab_pill_ready {
                scheme.primary_container
            } else {
                hsla(0.0, 0.0, 0.0, 0.0)
            };
            let fg = if is_active {
                scheme.on_primary_container
            } else {
                scheme.on_surface_variant
            };
            let hov_bg = state_hover(scheme.surface_container_low, scheme.on_surface);
            let close_hov = state_hover(
                if is_active {
                    scheme.primary_container
                } else {
                    scheme.surface_container_high
                },
                scheme.on_surface,
            );
            let per_tab_bounds = Rc::clone(&tab_bounds_map);

            let payload = DragTabPayload {
                from_pane: pane_id,
                tab_id,
                title: title.clone(),
                is_this_pc,
            };

            let ghost_scheme = scheme;
            let shell_handle = cx.entity().downgrade();
            let tab_p = tab.enter_anim.value().clamp(0.0, 1.0);
            let tab_dx = tab.slide_x.value();
            let pill = div()
                .id(("tab-pill", tab_id.0))
                .relative()
                .left(px(tab_dx))
                .top(px(-10.0 * (1.0 - tab_p)))
                .h(px(tab_h))
                .min_w(px(96.0))
                .max_w(px(200.0))
                .flex_shrink_0()
                .px(px(10.0))
                .rounded(r(12.0, round))
                .bg(bg)
                .when(!is_active, |d| d.hover(move |s| s.bg(hov_bg)))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor(CursorStyle::PointingHand)
                .child(
                    canvas(
                        move |bounds, _, _| {
                            per_tab_bounds.borrow_mut().insert(tab_id, bounds);
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    if ev.modifiers().shift {
                        return;
                    }
                    this.active_pane = pane_id;
                    this.dismiss_popups_and_blur(window, cx);
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.active_tab = idx;
                        if let Some(tab) = p.active_mut() {
                            tab.ensure_loaded(this.config.show_hidden);
                        }
                        let ft = p
                            .active()
                            .map(|t| t.filter_text.clone())
                            .unwrap_or_default();
                        let ent = p.filter_input.clone();
                        ent.update(cx, |ti, cx| ti.set_text(ft, cx));
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| {
                        this.close_tab_at(pane_id, idx, cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.open_context_menu(
                            ev.position,
                            ContextMenuTarget::Tab {
                                pane_id,
                                tab_index: idx,
                            },
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
                .on_drag(payload.clone(), move |p, grab, _, cx| {
                    let _ = shell_handle.update(cx, |this, cx| {
                        this.dragging_tab = Some(p.clone());
                        this.hover_tip = None;
                        this.dock_anim.open();
                        cx.notify();
                    });
                    cx.new(|_| DragTabGhost {
                        title: p.title.clone(),
                        grab,
                        scheme: ghost_scheme,
                        round_corners: round,
                    })
                })
                .when_some(tab_drop_folder, |d, dest| {
                    let dest_check = dest.clone();
                    let dest_int = dest.clone();
                    let dest_ext = dest;
                    d.can_drop(move |any, _, _| {
                        if let Some(p) = any.downcast_ref::<super::DragFilesPayload>() {
                            super::can_drop_paths_into_dir(&p.paths(), &dest_check)
                        } else if let Some(p) = any.downcast_ref::<gpui::ExternalPaths>() {
                            super::can_drop_paths_into_dir(p.paths(), &dest_check)
                        } else {
                            true
                        }
                    })
                    .drag_over::<super::DragFilesPayload>(move |s, _, _, _| {
                        s.bg(scheme.primary_container)
                    })
                    .on_drop(cx.listener(
                        move |this, payload: &super::DragFilesPayload, window, cx| {
                            this.drop_files_into_dir(
                                payload.paths(),
                                dest_int.clone(),
                                !window.modifiers().control,
                                cx,
                            );
                        },
                    ))
                    .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| {
                        s.bg(scheme.primary_container)
                    })
                    .on_drop(cx.listener(
                        move |this, paths: &gpui::ExternalPaths, window, cx| {
                            this.drop_files_into_dir(
                                paths.paths().to_vec(),
                                dest_ext.clone(),
                                window.modifiers().shift,
                                cx,
                            );
                        },
                    ))
                })
                .drag_over::<DragTabPayload>(move |s, _, _, _| {
                    s.bg(scheme.secondary_container)
                })
                .on_drop(cx.listener(move |this, dragged: &DragTabPayload, window, cx| {
                    this.drop_tab_on_bar(
                        dragged,
                        pane_id,
                        Some(idx),
                        window.modifiers().control,
                        cx,
                    );
                }))
                .child(
                    svg()
                        .path(if is_this_pc {
                            Icon::Window.path()
                        } else if is_trash {
                            Icon::Trash.path()
                        } else {
                            Icon::Folder.path()
                        })
                        .size(px(14.0))
                        .text_color(if is_active { scheme.primary } else { fg }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.5 * scale.min(1.25)))
                        .text_color(fg)
                        .child(title),
                )
                .child(
                    div()
                        .id(("tab-close", tab_id.0))
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(r(6.0, round))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(move |s| s.bg(close_hov))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_tab_at(pane_id, idx, cx);
                            cx.stop_propagation();
                        }))
                        .child(svg().path(Icon::Close.path()).size(px(10.0)).text_color(fg)),
                );

            inner = inner.child(pill);
        }

        inner = inner.child(
            canvas(
                move |_, _, _| (),
                move |_, (), window, _| {
                    if auto_end.get() {
                        let max_x = f32::from(tab_scroll_auto.max_offset().x).max(0.0);
                        let cur_w = f32::from(tab_scroll_auto.bounds().size.width);
                        if cur_w > 0.0 || max_x > 0.5 {
                            tab_scroll_auto.set_offset(gpui::point(px(-max_x), px(0.0)));
                            auto_end.set(false);
                            if max_x > 0.5 {
                                window.refresh();
                            }
                        }
                    }
                },
            )
            .absolute()
            .size_0(),
        );

        let scroll_wrap = div()
            .id(("tab-scroll-wrap", pane_id.0))
            .relative()
            .min_w_0()
            .max_w_full()
            .h_full()
            .overflow_hidden()
            .drag_over::<DragTabPayload>(move |s, _, _, _| s.bg(scheme.surface_container_high))
            .on_drop(cx.listener(move |this, dragged: &DragTabPayload, window, cx| {
                this.drop_tab_on_bar(dragged, pane_id, None, window.modifiers().control, cx);
            }))
            .child(
                div()
                    .id(("tab-scroll", pane_id.0))
                    .w_full()
                    .h_full()
                    .flex()
                    .items_center()
                    .overflow_x_scroll()
                    .track_scroll(&tab_scroll)
                    .child(inner),
            )
            .when(show_left_fade, |d| {
                d.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(22.0))
                        .bg(gpui::linear_gradient(
                            90.0,
                            gpui::linear_color_stop(fade_solid, 0.0),
                            gpui::linear_color_stop(fade_clear, 1.0),
                        )),
                )
            })
            .when(show_right_fade, |d| {
                d.child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(px(22.0))
                        .bg(gpui::linear_gradient(
                            270.0,
                            gpui::linear_color_stop(fade_solid, 0.0),
                            gpui::linear_color_stop(fade_clear, 1.0),
                        )),
                )
            })
            .child(crate::widgets::capture_scroll_overlay(cx.listener(
                move |this, ev: &gpui::ScrollEvent, _, cx| {
                    let dx = match ev.delta {
                        gpui::ScrollDelta::Lines(p) => {
                            let v = if p.x.abs() > 0.001 { p.x } else { p.y };
                            v * 72.0
                        }
                        gpui::ScrollDelta::Pixels(p) => {
                            let px_x = f32::from(p.x);
                            let px_y = f32::from(p.y);
                            if px_x.abs() > 0.5 { px_x } else { px_y }
                        }
                    };
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.tab_scroll_to_end.set(false);
                        let max_x = f32::from(p.tab_scroll.max_offset().x).max(0.0);
                        if max_x <= 0.5 {
                            return;
                        }
                        let cur_x = f32::from(p.tab_scroll.offset().x);
                        let start = if p.tab_scroll_anim.is_running() {
                            p.tab_scroll_target
                        } else {
                            cur_x
                        };
                        let next = (start + dx).clamp(-max_x, 0.0);
                        p.tab_scroll_target = next;
                        p.tab_scroll_anim =
                            AnimTrack::from_to(cur_x, next, 200, CurveKind::EmphasizedDecelerate);
                        cx.notify();
                    }
                },
            )));

        div()
            .id(("tab-strip", pane_id.0))
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(tab_h))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(scroll_wrap)
            .child(div().flex_shrink_0().child(m3_icon_button(
                ("tab-add", pane_id.0),
                Icon::Plus,
                false,
                false,
                round,
                &scheme,
                cx.listener(move |this, _, _, cx| {
                    let loc = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .map_or(TabLocation::ThisPc, |t| t.location.clone());
                    this.open_in_new_tab(pane_id, loc, cx);
                }),
            )))
            .into_any_element()
    }
}
