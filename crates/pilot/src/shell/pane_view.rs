//! Pane group view: per-pane tab strip, breadcrumb bar + `⋮` folder menu,
//! Details/Tree/List/Icons/ThisPC with outline hover, continuous zoom,
//! phone-style popups, right-click context menu triggers, and text-free dock targets.

use std::ops::Range;
use std::sync::Arc;

use arke_core::filetype::{FileKind, file_kind};
use arke_core::format::format_size;
use arke_core::{Entry, NavKind, SortColumn};
use arke_ui::assets::Icon;
use gpui::{
    AnyElement, Context, CursorStyle, MouseButton, MouseDownEvent, ObjectFit,
    StatefulInteractiveElement, div, img, prelude::*, px, svg, uniform_list,
};

use super::{
    ColKind, ColResizeDrag, ContextMenuTarget, DragFilesGhost, DragFilesPayload, DragTabPayload,
    HoverTip, PendingFileDragOut, PilotShell, SettingsTab,
};
use crate::layout::{DockZone, PaneId, SplitAxis};
use crate::motion::{AnimTrack, CurveKind};
use crate::pane::{DriveSortColumn, TabLocation, ViewMode};
use crate::sys;
use crate::theme::{blend, state_hover, state_pressed, with_alpha};
use crate::widgets::{
    PopoverTransformSpec, bounds_to_local_rect, bounds_to_rect, hover_outline_bg, m3_drive_bar,
    m3_file_icon, m3_icon_button, m3_keycap, m3_slider, place_popover_y, popover_transform_shell,
    r, record_bounds_cell,
};

impl PilotShell {
    /// Renders a single pane group (`PaneId`), always keeping its tab strip at the top of the pane.
    pub fn render_pane(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let Some(tab) = pane.active() else {
            return div().into_any_element();
        };

        let is_active_pane = self.active_pane == pane_id;
        let multi_pane = self.layout.pane_count() > 1;
        let round = self.config.round_corners;
        let enter_p = pane.enter_anim.value().clamp(0.0, 1.0);
        let (ex, ey) = pane.enter_from;
        let is_dragging = self.dragging_tab.is_some();
        let show_pane_dock = self.dock_anim.is_visible()
            && is_dragging
            && self.hovered_pane_for_dock == Some(pane_id);
        let tab_bar_bg = if is_active_pane {
            self.scheme.surface_container_low
        } else {
            self.scheme.surface_container_lowest
        };

        let is_this_pc = matches!(tab.location, TabLocation::ThisPc);
        let is_trash = matches!(tab.location, TabLocation::Trash);
        let can_back = tab.history.can_go_back();
        let can_fwd = tab.history.can_go_forward();
        let can_up = !is_this_pc;
        let is_bookmarked = match &tab.location {
            TabLocation::Folder(p) => self.config.bookmarks.contains(p),
            TabLocation::ThisPc | TabLocation::Trash => false,
        };

        let drop_folder_ext = match &tab.location {
            TabLocation::Folder(p) => Some(p.clone()),
            TabLocation::ThisPc | TabLocation::Trash => None,
        };
        let drop_folder_int = drop_folder_ext.clone();
        let drop_folder_check = drop_folder_ext.clone();
        let drop_border = self.scheme.primary;

        let mut root = div()
            .id(("pane-box", pane_id.0))
            .relative()
            .left(px(ex * (1.0 - enter_p)))
            .top(px(ey * (1.0 - enter_p)))
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .m(px(2.0))
            .rounded(r(14.0, round))
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(self.scheme.surface)
            .border_2()
            .border_color(with_alpha(self.scheme.surface, 0.0))
            .when_some(drop_folder_check, |d, dest_check| {
                d.can_drop(move |any, _, _| {
                    if let Some(p) = any.downcast_ref::<DragFilesPayload>() {
                        super::can_drop_paths_into_dir(&p.paths(), &dest_check)
                    } else if let Some(p) = any.downcast_ref::<gpui::ExternalPaths>() {
                        super::can_drop_paths_into_dir(p.paths(), &dest_check)
                    } else {
                        true
                    }
                })
            })
            .when_some(drop_folder_ext, |d, dest| {
                d.drag_over::<gpui::ExternalPaths>(move |s, _, _, _| {
                    s.border_color(drop_border)
                })
                .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, window, cx| {
                    this.drop_files_into_dir(
                        paths.paths().to_vec(),
                        dest.clone(),
                        window.modifiers().shift,
                        cx,
                    );
                }))
            })
            .when_some(drop_folder_int, |d, dest| {
                d.drag_over::<DragFilesPayload>(move |s, _, _, _| {
                    s.border_color(drop_border)
                })
                .on_drop(cx.listener(move |this, payload: &DragFilesPayload, window, cx| {
                    this.drop_files_into_dir(
                        payload.paths(),
                        dest.clone(),
                        !window.modifiers().control,
                        cx,
                    );
                }))
            })
            .on_drag_move::<DragTabPayload>(cx.listener(
                move |this, ev: &gpui::DragMoveEvent<DragTabPayload>, _, cx| {
                    if ev.bounds.contains(&ev.event.position) {
                        if this.hovered_pane_for_dock != Some(pane_id) {
                            this.hovered_pane_for_dock = Some(pane_id);
                            cx.notify();
                        }
                    } else if this.hovered_pane_for_dock == Some(pane_id) {
                        this.hovered_pane_for_dock = None;
                        cx.notify();
                    }
                },
            ))
            .drag_over::<DragTabPayload>(move |s, _, _, _| s)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.active_pane != pane_id {
                        this.active_pane = pane_id;
                        cx.notify();
                    }
                }),
            );

        // Tabs ALWAYS live at the top of their own pane group.
        root = root.child(
            div()
                .w_full()
                .h(px(38.0))
                .px(px(8.0))
                .bg(tab_bar_bg)
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(self.render_tab_strip(pane_id, cx))
                .when(multi_pane, |d| {
                    d.child(m3_icon_button(
                        ("pane-close", pane_id.0),
                        Icon::Close,
                        false,
                        false,
                        round,
                        &self.scheme,
                        cx.listener(move |this, _, _, cx| {
                            this.close_pane_group(pane_id, cx);
                        }),
                    ))
                }),
        );

        // Navigation + Breadcrumb bar + `⋮` folder menu trigger
        root = root.child(self.render_nav_bar(
            pane_id,
            can_back,
            can_fwd,
            can_up,
            is_bookmarked,
            cx,
        ));

        // Main content area
        let content_el = if is_this_pc {
            self.render_this_pc(pane_id, cx)
        } else if is_trash {
            self.render_trash_view(pane_id, cx)
        } else if let Some(err) = &tab.error {
            self.render_error_state(err.clone())
        } else if tab.loading && tab.model.entries.is_empty() {
            self.render_loading_state(&tab.location)
        } else {
            match tab.view_mode {
                ViewMode::Details | ViewMode::Tree | ViewMode::List => {
                    self.render_details_or_tree(pane_id, cx)
                }
                ViewMode::MediumIcons | ViewMode::LargeIcons | ViewMode::ExtraLargeIcons => {
                    self.render_icon_grid(pane_id, cx)
                }
            }
        };

        let content_wrap = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(content_el);

        root = root.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .child(content_wrap)
                .child(self.render_status_bar(pane_id, cx))
                .when(show_pane_dock, |d| {
                    d.child(self.render_dock_overlay(pane_id, cx))
                }),
        );

        // Record pane bounds for pane-local popover origins.
        root = root.child(record_bounds_cell(pane.pane_bounds.clone()));

        // Popover Container Transform overlays
        if pane.view_popup_anim.is_visible() {
            root = root.child(self.render_view_popup(pane_id, cx));
        }
        if pane.folder_menu_anim.is_visible() {
            root = root.child(self.render_folder_menu(pane_id, cx));
        }

        root.into_any_element()
    }

    fn render_nav_bar(
        &self,
        pane_id: PaneId,
        can_back: bool,
        can_fwd: bool,
        can_up: bool,
        is_bookmarked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let Some(tab) = pane.active() else {
            return div().into_any_element();
        };
        let round = self.config.round_corners;
        let scheme = self.scheme;

        let p_morph = pane.path_morph.value().clamp(0.0, 1.0);
        let path_r = r(15.0 - 7.0 * p_morph, round);

        let path_area = if pane.editing_path {
            div()
                .flex_1()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(path_r)
                .bg(scheme.surface_container_highest)
                .border_1()
                .border_color(scheme.primary)
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(pane.path_input.clone())
                .into_any_element()
        } else if self.config.show_breadcrumbs {
            let (crumbs, active_ix) = tab.breadcrumbs();
            let last_ix = crumbs.len().saturating_sub(1);
            let trail_hov = blend(scheme.surface_container_low, scheme.primary, 0.22);
            let crumbs_scroll = pane.crumbs_scroll.clone();
            let crumbs_scroll_auto = pane.crumbs_scroll.clone();
            let auto_end = std::rc::Rc::clone(&pane.crumbs_scroll_to_end);
            let scroll_x = f32::from(crumbs_scroll.offset().x);
            let max_x = f32::from(crumbs_scroll.max_offset().x).max(0.0);
            let show_left_fade = scroll_x < -1.0;
            let show_right_fade = -scroll_x < max_x - 1.0;
            let fade_solid = scheme.surface_container_low;
            let fade_clear = with_alpha(fade_solid, 0.0);

            let mut scroll_row = div()
                .id(("crumbs-scroll", pane_id.0))
                .size_full()
                .px(px(6.0))
                .flex()
                .items_center()
                .gap(px(2.0))
                .overflow_x_scroll()
                .track_scroll(&crumbs_scroll)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        let s = match p.active().map(|t| &t.location) {
                            Some(TabLocation::Folder(path)) => path.to_string_lossy().into_owned(),
                            Some(TabLocation::Trash) => "trash:/".to_owned(),
                            _ => String::new(),
                        };
                        p.editing_path = true;
                        let ent = p.path_input.clone();
                        ent.update(cx, |ti, cx| {
                            ti.set_text(s, cx);
                            ti.select_all_text(cx);
                        });
                        use gpui::Focusable as _;
                        ent.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }
                }));

            for (i, (label, loc)) in crumbs.into_iter().enumerate() {
                let is_last = i == last_ix;
                let is_active = i == active_ix;
                let bg = if is_active {
                    scheme.primary_container
                } else {
                    with_alpha(scheme.surface, 0.0)
                };
                let fg = if is_active {
                    scheme.on_primary_container
                } else if i > active_ix {
                    with_alpha(scheme.on_surface_variant, 0.58)
                } else {
                    scheme.on_surface_variant
                };
                let hov = state_hover(scheme.surface_container_high, scheme.on_surface);
                let loc_mid = loc.clone();
                let tip_title = match &loc {
                    TabLocation::ThisPc => "此电脑".to_owned(),
                    TabLocation::Trash => "回收站".to_owned(),
                    TabLocation::Folder(p) => p.to_string_lossy().into_owned(),
                };
                let tip = HoverTip {
                    title: tip_title.clone(),
                    lines: Vec::new(),
                    shortcuts: vec![
                        ("弹出路径浏览".to_owned(), "左键双击".to_owned()),
                        ("在新标签页打开".to_owned(), "鼠标中键".to_owned()),
                    ],
                    anchor: None,
                };
                let cb_w = std::rc::Rc::clone(&pane.crumb_bounds);
                let cb_r = std::rc::Rc::clone(&pane.crumb_bounds);
                let crumb_drop = match &loc {
                    TabLocation::Folder(dir) => Some(dir.clone()),
                    TabLocation::ThisPc | TabLocation::Trash => None,
                };
                scroll_row = scroll_row.child(
                    div()
                        .id(("crumb", (pane_id.0 << 12) | i as u64))
                        .relative()
                        .flex_shrink_0()
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(r(999.0, round))
                        .bg(bg)
                        .border_1()
                        .border_color(with_alpha(scheme.surface, 0.0))
                        .hover(move |s| s.bg(hov))
                        .cursor(CursorStyle::PointingHand)
                        .when_some(crumb_drop, |d, dest| {
                            let dest_check = dest.clone();
                            let dest_int = dest.clone();
                            let dest_ext = dest;
                            d.can_drop(move |any, _, _| {
                                if let Some(p) = any.downcast_ref::<DragFilesPayload>() {
                                    super::can_drop_paths_into_dir(&p.paths(), &dest_check)
                                } else if let Some(p) = any.downcast_ref::<gpui::ExternalPaths>() {
                                    super::can_drop_paths_into_dir(p.paths(), &dest_check)
                                } else {
                                    true
                                }
                            })
                            .drag_over::<DragFilesPayload>(move |s, _, _, _| {
                                s.border_color(scheme.primary).bg(scheme.primary_container)
                            })
                            .on_drop(cx.listener(
                                move |this, payload: &DragFilesPayload, window, cx| {
                                    this.drop_files_into_dir(
                                        payload.paths(),
                                        dest_int.clone(),
                                        !window.modifiers().control,
                                        cx,
                                    );
                                },
                            ))
                            .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| {
                                s.border_color(scheme.primary).bg(scheme.primary_container)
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
                        .whitespace_nowrap()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.5))
                        .text_color(fg)
                        .child(
                            gpui::canvas(
                                move |bounds, _, _| {
                                    cb_w.borrow_mut().insert(i, bounds);
                                },
                                |_, (), _, _| {},
                            )
                            .absolute()
                            .inset_0()
                            .size_full(),
                        )
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.hover_tip = Some(tip.clone());
                            } else if this
                                .hover_tip
                                .as_ref()
                                .is_some_and(|t| t.title == tip_title)
                            {
                                this.hover_tip = None;
                            }
                            cx.notify();
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, _, cx| {
                                this.open_in_new_tab(pane_id, loc_mid.clone(), cx);
                                cx.stop_propagation();
                            }),
                        )
                        .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                            if ev.click_count() >= 2
                                && let TabLocation::Folder(dir) = &loc
                            {
                                let origin_bounds = cb_r.borrow().get(&i).copied();
                                let anchor = origin_bounds.map_or_else(
                                    || gpui::point(ev.position().x - px(40.0), ev.position().y + px(14.0)),
                                    |b| gpui::point(b.left(), b.bottom() + px(6.0)),
                                );
                                this.open_path_popup(
                                    pane_id,
                                    dir.clone(),
                                    anchor,
                                    origin_bounds,
                                    window,
                                    cx,
                                );
                            } else {
                                this.dismiss_popups_and_blur(window, cx);
                                this.navigate_pane(pane_id, loc.clone(), NavKind::New, cx);
                            }
                            cx.stop_propagation();
                        }))
                        .child(label),
                );
                if !is_last {
                    scroll_row = scroll_row.child(
                        svg()
                            .path(Icon::ChevronRight.path())
                            .size(px(11.0))
                            .flex_shrink_0()
                            .text_color(with_alpha(scheme.on_surface_variant, 0.6)),
                    );
                }
            }
            scroll_row = scroll_row
                .child(
                    div()
                        .id(("crumbs-trail", pane_id.0))
                        .flex_1()
                        .min_w(px(18.0))
                        .h(px(24.0))
                        .rounded(r(999.0, round))
                        .hover(move |s| s.bg(trail_hov))
                        .cursor(CursorStyle::IBeam),
                )
                .child(
                    gpui::canvas(
                        move |_, _, _| (),
                        move |_, (), window, _| {
                            if auto_end.get() {
                                let max_x = f32::from(crumbs_scroll_auto.max_offset().x).max(0.0);
                                let cur_w = f32::from(crumbs_scroll_auto.bounds().size.width);
                                if cur_w > 0.0 || max_x > 0.5 {
                                    crumbs_scroll_auto.set_offset(gpui::point(px(-max_x), px(0.0)));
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

            div()
                .id(("crumbs-bar", pane_id.0))
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(32.0))
                .rounded(r(999.0, round))
                .bg(scheme.surface_container_low)
                .overflow_hidden()
                .child(scroll_row)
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
                                v * 56.0
                            }
                            gpui::ScrollDelta::Pixels(p) => {
                                let px_x = f32::from(p.x);
                                let px_y = f32::from(p.y);
                                if px_x.abs() > 0.5 { px_x } else { px_y }
                            }
                        };
                        if let Some(p) = this.panes.get_mut(&pane_id) {
                            p.crumbs_scroll_to_end.set(false);
                            let max_x = f32::from(p.crumbs_scroll.max_offset().x).max(0.0);
                            if max_x <= 0.5 {
                                return;
                            }
                            let cur_x = f32::from(p.crumbs_scroll.offset().x);
                            let start = if p.crumbs_scroll_anim.is_running() {
                                p.crumbs_scroll_target
                            } else {
                                cur_x
                            };
                            let next = (start + dx).clamp(-max_x, 0.0);
                            p.crumbs_scroll_target = next;
                            p.crumbs_scroll_anim = AnimTrack::from_to(
                                cur_x,
                                next,
                                200,
                                CurveKind::EmphasizedDecelerate,
                            );
                            cx.notify();
                        }
                    },
                )))
                .into_any_element()
        } else {
            let text = match &tab.location {
                TabLocation::ThisPc => "此电脑".to_owned(),
                TabLocation::Trash => "trash:/".to_owned(),
                TabLocation::Folder(p) => p.to_string_lossy().into_owned(),
            };
            div()
                .id(("plain-path", pane_id.0))
                .flex_1()
                .h(px(32.0))
                .px(px(12.0))
                .rounded(r(999.0, round))
                .bg(scheme.surface_container_low)
                .flex()
                .items_center()
                .text_size(px(12.5))
                .text_color(scheme.on_surface)
                .cursor(CursorStyle::IBeam)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        let s = match p.active().map(|t| &t.location) {
                            Some(TabLocation::Folder(path)) => path.to_string_lossy().into_owned(),
                            Some(TabLocation::Trash) => "trash:/".to_owned(),
                            _ => String::new(),
                        };
                        p.editing_path = true;
                        let ent = p.path_input.clone();
                        ent.update(cx, |ti, cx| {
                            ti.set_text(s, cx);
                            ti.select_all_text(cx);
                        });
                        use gpui::Focusable as _;
                        ent.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }
                }))
                .child(text)
                .into_any_element()
        };

        div()
            .w_full()
            .h(px(42.0))
            .px(px(10.0))
            .bg(scheme.surface)
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(m3_icon_button(
                ("nav-back", pane_id.0),
                Icon::ArrowLeft,
                false,
                !can_back,
                round,
                &scheme,
                cx.listener(move |this, _, _, cx| {
                    let target = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .and_then(|t| t.history.back_target().cloned())
                        .map(|l| TabLocation::from_core(&l));
                    if let Some(loc) = target {
                        this.navigate_pane(pane_id, loc, NavKind::Back, cx);
                    }
                }),
            ))
            .child(m3_icon_button(
                ("nav-fwd", pane_id.0),
                Icon::ArrowRight,
                false,
                !can_fwd,
                round,
                &scheme,
                cx.listener(move |this, _, _, cx| {
                    let target = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .and_then(|t| t.history.forward_target().cloned())
                        .map(|l| TabLocation::from_core(&l));
                    if let Some(loc) = target {
                        this.navigate_pane(pane_id, loc, NavKind::Forward, cx);
                    }
                }),
            ))
            .child(m3_icon_button(
                ("nav-up", pane_id.0),
                Icon::ArrowUp,
                false,
                !can_up,
                round,
                &scheme,
                cx.listener(move |this, _, _, cx| {
                    let parent = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .and_then(|t| match &t.location {
                            TabLocation::ThisPc => None,
                            TabLocation::Trash => Some(TabLocation::ThisPc),
                            TabLocation::Folder(p) => {
                                Some(p.parent().map_or(TabLocation::ThisPc, |par| {
                                    TabLocation::Folder(par.to_path_buf())
                                }))
                            }
                        });
                    if let Some(loc) = parent {
                        this.navigate_pane(pane_id, loc, NavKind::New, cx);
                    }
                }),
            ))
            .child(m3_icon_button(
                ("nav-ref", pane_id.0),
                Icon::Refresh,
                false,
                false,
                round,
                &scheme,
                cx.listener(move |this, _, _, cx| {
                    let loc = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .map(|t| t.location.clone());
                    if let Some(loc) = loc {
                        this.navigate_pane(pane_id, loc, NavKind::Refresh, cx);
                    }
                }),
            ))
            .child(m3_icon_button(
                ("nav-bm", pane_id.0),
                Icon::Pin,
                is_bookmarked,
                !can_up,
                round,
                &scheme,
                cx.listener(move |this, _, _, cx| {
                    let path = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .and_then(|t| match &t.location {
                            TabLocation::Folder(p) => Some(p.clone()),
                            TabLocation::ThisPc | TabLocation::Trash => None,
                        });
                    if let Some(p) = path {
                        this.config.toggle_bookmark(p);
                        this.config.save();
                        this.refresh_bookmark_kinds(cx);
                        cx.notify();
                    }
                }),
            ))
            .child(path_area)
            // Rightmost `⋮` folder settings menu button (matches File Pilot screenshot #9)
            .child(
                div()
                    .relative()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(record_bounds_cell(pane.more_btn_bounds.clone()))
                    .child(m3_icon_button(
                        ("nav-more", pane_id.0),
                        Icon::More,
                        pane.folder_menu_anim.is_open(),
                        false,
                        round,
                        &scheme,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.panes.get_mut(&pane_id) {
                                if p.folder_menu_anim.is_open() {
                                    p.folder_menu_anim.close();
                                } else {
                                    p.folder_menu_anim.open();
                                }
                                cx.notify();
                            }
                        }),
                    )),
            )
            .into_any_element()
    }

    fn render_this_pc(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let alt = self.config.alternating_rows;
        let (selected_drive, sort_col, sort_asc) = self
            .panes
            .get(&pane_id)
            .and_then(|p| p.active())
            .map_or((None, DriveSortColumn::Name, true), |t| {
                (t.selected_drive, t.drive_sort_col, t.drive_sort_asc)
            });

        let hdr_hov = state_hover(scheme.surface_container_low, scheme.on_surface);
        let hdr_btn = |id_suffix: &'static str,
                       label: &'static str,
                       col: DriveSortColumn,
                       width_opt: Option<f32>| {
            let active = sort_col == col;
            let arrow = if active {
                if sort_asc { " ↑" } else { " ↓" }
            } else {
                ""
            };
            let mut d = div()
                .id((id_suffix, pane_id.0))
                .h(px(26.0))
                .px(px(6.0))
                .rounded(r(8.0, round))
                .hover(move |s| s.bg(hdr_hov))
                .cursor(CursorStyle::PointingHand)
                .flex()
                .items_center()
                .text_color(if active {
                    scheme.primary
                } else {
                    scheme.on_surface_variant
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.panes.get_mut(&pane_id)
                        && let Some(t) = p.active_mut()
                    {
                        if t.drive_sort_col == col {
                            t.drive_sort_asc = !t.drive_sort_asc;
                        } else {
                            t.drive_sort_col = col;
                            t.drive_sort_asc = true;
                        }
                        t.selected_drive = None;
                        cx.notify();
                    }
                }))
                .child(format!("{label}{arrow}"));
            if let Some(w) = width_opt {
                d = d.w(px(w)).flex_shrink_0();
            } else {
                d = d.flex_1().min_w_0();
            }
            d.into_any_element()
        };

        let header = div()
            .w_full()
            .h(px(34.0))
            .px(px(14.0))
            .bg(scheme.surface_container_low)
            .flex()
            .items_center()
            .text_size(px(12.0))
            .text_color(scheme.on_surface_variant)
            .child(hdr_btn("pc-hdr-name", "名称", DriveSortColumn::Name, None))
            .child(hdr_btn("pc-hdr-kind", "类型", DriveSortColumn::Kind, Some(110.0)))
            .child(hdr_btn("pc-hdr-fs", "文件系统", DriveSortColumn::Fs, Some(90.0)))
            .child(hdr_btn("pc-hdr-free", "可用空间", DriveSortColumn::Free, Some(100.0)))
            .child(hdr_btn("pc-hdr-total", "总容量", DriveSortColumn::Total, Some(100.0)))
            .child(hdr_btn("pc-hdr-used", "占用率", DriveSortColumn::UsedPct, Some(200.0)));

        let mut drives: Vec<&crate::sys::DriveInfo> = self.drives.iter().collect();
        drives.sort_by(|a, b| {
            let ord = match sort_col {
                DriveSortColumn::Name => a
                    .letter
                    .cmp(&b.letter)
                    .then_with(|| a.display_title().cmp(&b.display_title())),
                DriveSortColumn::Kind => a
                    .drive_kind
                    .cmp(&b.drive_kind)
                    .then_with(|| a.letter.cmp(&b.letter)),
                DriveSortColumn::Fs => a
                    .fs_name
                    .cmp(&b.fs_name)
                    .then_with(|| a.letter.cmp(&b.letter)),
                DriveSortColumn::Free => a
                    .free_bytes
                    .cmp(&b.free_bytes)
                    .then_with(|| a.letter.cmp(&b.letter)),
                DriveSortColumn::Total => a
                    .total_bytes
                    .cmp(&b.total_bytes)
                    .then_with(|| a.letter.cmp(&b.letter)),
                DriveSortColumn::UsedPct => a
                    .used_pct()
                    .total_cmp(&b.used_pct())
                    .then_with(|| a.letter.cmp(&b.letter)),
            };
            if sort_asc { ord } else { ord.reverse() }
        });

        let rows = drives.into_iter().enumerate().map(|(i, drive)| {
            let loc = TabLocation::Folder(drive.root.clone());
            let loc_mid = loc.clone();
            let path_ctx = drive.root.clone();
            let title_ctx = drive.display_title();
            let is_sel = selected_drive == Some(i);
            let base = if is_sel {
                scheme.primary_container
            } else if alt && i % 2 == 1 {
                scheme.row_alt
            } else {
                scheme.surface
            };
            let fg = if is_sel {
                scheme.on_primary_container
            } else {
                scheme.on_surface
            };
            let fg_muted = if is_sel {
                scheme.on_primary_container
            } else {
                scheme.on_surface_variant
            };
            let hov_bg = hover_outline_bg(&scheme);
            let sel_hov_bg = state_hover(scheme.primary_container, scheme.on_primary_container);

            let mut row = div()
                .id(("pc-drive", (pane_id.0 << 8) | i as u64))
                .w_full()
                .h(px(40.0))
                .px(px(14.0))
                .rounded(r(10.0, round))
                .bg(base);
            if is_sel {
                row = row.hover(move |s| s.bg(sel_hov_bg));
            } else {
                row = row
                    .border_1()
                    .border_color(with_alpha(scheme.surface, 0.0))
                    .hover(move |s| s.bg(hov_bg).border_color(scheme.primary));
            }
            row.cursor(CursorStyle::PointingHand)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    this.active_pane = pane_id;
                    if ev.modifiers().control {
                        this.open_in_new_tab(pane_id, loc.clone(), cx);
                    } else if ev.click_count() >= 2 {
                        this.navigate_pane(pane_id, loc.clone(), NavKind::New, cx);
                    } else if let Some(p) = this.panes.get_mut(&pane_id)
                        && let Some(t) = p.active_mut()
                    {
                        t.selected_drive = Some(i);
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| {
                        this.open_in_new_tab(pane_id, loc_mid.clone(), cx);
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.open_context_menu(
                            ev.position,
                            ContextMenuTarget::Entry {
                                pane_id,
                                path: path_ctx.clone(),
                                name: title_ctx.clone(),
                                is_dir: true,
                            },
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
                .flex()
                .items_center()
                .text_size(px(self.config.font_size))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg()
                                .path(Icon::Drive.path())
                                .size(px(16.0))
                                .text_color(scheme.primary),
                        )
                        .child(div().text_color(fg).child(drive.display_title())),
                )
                .child(div().w(px(110.0)).text_color(fg_muted).child(drive.drive_kind.clone()))
                .child(div().w(px(90.0)).text_color(fg_muted).child(drive.fs_name.clone()))
                .child(
                    div()
                        .w(px(100.0))
                        .text_color(fg_muted)
                        .child(format_size(drive.free_bytes)),
                )
                .child(
                    div()
                        .w(px(100.0))
                        .text_color(fg_muted)
                        .child(format_size(drive.total_bytes)),
                )
                .child(
                    div()
                        .w(px(200.0))
                        .child(m3_drive_bar(drive.used_pct(), 18.0, round, &scheme, true)),
                )
        });

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id(("pc-scroll", pane_id.0))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.0))
                    .pt(px(4.0))
                    .pb(px(46.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_trash_view(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let alt = self.config.alternating_rows;
        let query = self
            .panes
            .get(&pane_id)
            .and_then(|p| p.active())
            .map(|t| t.filter_text.trim().to_lowercase())
            .unwrap_or_default();

        let filtered: Vec<crate::sys::TrashItem> = self
            .trash_items
            .iter()
            .filter(|it| {
                if query.is_empty() {
                    return true;
                }
                it.name.to_lowercase().contains(&query)
                    || it.orig_path
                        .as_ref()
                        .is_some_and(|p| p.to_string_lossy().to_lowercase().contains(&query))
            })
            .cloned()
            .collect();

        let selected_items: Vec<crate::sys::TrashItem> = filtered
            .iter()
            .filter(|it| self.trash_selected.contains(&it.trashed_path))
            .cloned()
            .collect();
        let has_sel = !selected_items.is_empty();
        let has_any = !self.trash_items.is_empty();

        let summary = if self.trash_loading && self.trash_items.is_empty() {
            "正在扫描各分区回收站...".to_owned()
        } else if self.trash_items.is_empty() {
            "回收站是空的".to_owned()
        } else if query.is_empty() {
            format!("回收站 · 共 {} 项", self.trash_items.len())
        } else {
            format!(
                "回收站 · 匹配 {} / {} 项",
                filtered.len(),
                self.trash_items.len()
            )
        };

        let sel_for_restore = selected_items.clone();
        let sel_for_delete = selected_items;

        let toolbar = div()
            .w_full()
            .px(px(14.0))
            .py(px(8.0))
            .bg(scheme.surface_container_lowest)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(scheme.on_surface)
                    .child(summary),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(has_sel, |d| {
                        d.child(crate::widgets::m3_pill_button(
                            ("trash-restore-sel", pane_id.0),
                            "还原选中",
                            Some(Icon::Restore),
                            true,
                            round,
                            &scheme,
                            cx.listener(move |this, _, _, cx| {
                                this.restore_trash_items(sel_for_restore.clone(), cx);
                            }),
                        ))
                        .child(crate::widgets::m3_pill_button(
                            ("trash-delete-sel", pane_id.0),
                            "永久删除",
                            Some(Icon::Close),
                            false,
                            round,
                            &scheme,
                            cx.listener(move |this, _, _, cx| {
                                this.delete_trash_items(sel_for_delete.clone(), cx);
                            }),
                        ))
                    })
                    .when(has_any, |d| {
                        d.child(crate::widgets::m3_pill_button(
                            ("trash-empty-all", pane_id.0),
                            "清空回收站",
                            Some(Icon::Trash),
                            false,
                            round,
                            &scheme,
                            cx.listener(move |this, _, _, cx| {
                                this.empty_trash_all(cx);
                            }),
                        ))
                    })
                    .child(crate::widgets::m3_pill_button(
                        ("trash-refresh", pane_id.0),
                        "刷新",
                        Some(Icon::Refresh),
                        false,
                        round,
                        &scheme,
                        cx.listener(move |this, _, _, cx| {
                            this.refresh_trash(cx);
                        }),
                    )),
            );

        let header = div()
            .w_full()
            .h(px(34.0))
            .px(px(14.0))
            .bg(scheme.surface_container_low)
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(scheme.on_surface_variant)
            .child(div().w(px(240.0)).flex_shrink_0().child("名称"))
            .child(div().flex_1().min_w_0().child("原路径"))
            .child(div().w(px(146.0)).flex_shrink_0().child("删除时间"))
            .child(div().w(px(82.0)).flex_shrink_0().child("大小"))
            .child(div().w(px(110.0)).flex_shrink_0().child("操作"));

        let list_len = filtered.len();
        let filtered_rc = std::rc::Rc::new(filtered);
        let list_el = if self.trash_loading && self.trash_items.is_empty() {
            self.render_loading_state(&TabLocation::Trash)
        } else if list_len == 0 {
            div()
                .flex_1()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(
                    svg()
                        .path(Icon::Trash.path())
                        .size(px(36.0))
                        .text_color(with_alpha(scheme.on_surface_variant, 0.55)),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .text_color(scheme.on_surface_variant)
                        .child("回收站里没有匹配项目"),
                )
                .into_any_element()
        } else {
            let view = cx.entity();
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .px(px(6.0))
                .pt(px(4.0))
                .pb(px(46.0))
                .child(
                    uniform_list(
                        ("trash-list", pane_id.0),
                        list_len,
                        move |range: Range<usize>, _window, cx| {
                            let items_ref = std::rc::Rc::clone(&filtered_rc);
                            let mut out = Vec::with_capacity(range.len());
                            view.update(cx, |this, cx| {
                                let hov_bg = hover_outline_bg(&scheme);
                                let sel_hov_bg = state_hover(
                                    scheme.primary_container,
                                    scheme.on_primary_container,
                                );
                                let btn_hov = state_hover(
                                    scheme.surface_container_high,
                                    scheme.on_surface,
                                );
                                for idx in range {
                                    let Some(item) = items_ref.get(idx) else {
                                        continue;
                                    };
                                    let is_sel =
                                        this.trash_selected.contains(&item.trashed_path);
                                    let base = if is_sel {
                                        scheme.primary_container
                                    } else if alt && idx % 2 == 1 {
                                        scheme.row_alt
                                    } else {
                                        scheme.surface
                                    };
                                    let fg = if is_sel {
                                        scheme.on_primary_container
                                    } else {
                                        scheme.on_surface
                                    };
                                    let fg_muted = if is_sel {
                                        scheme.on_primary_container
                                    } else {
                                        scheme.on_surface_variant
                                    };
                                    let orig_parent = item
                                        .orig_path
                                        .as_ref()
                                        .and_then(|p| p.parent())
                                        .map(|p| p.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| "未知原路径".to_owned());
                                    let size_text = if item.is_dir {
                                        "—".to_owned()
                                    } else {
                                        format_size(item.size_bytes)
                                    };
                                    let dt_text = if item.deleted_at.is_empty() {
                                        "—".to_owned()
                                    } else {
                                        item.deleted_at.clone()
                                    };

                                    let sel_key = item.trashed_path.clone();
                                    let item_restore = item.clone();
                                    let item_delete = item.clone();

                                    let icon_el = if item.is_dir {
                                        svg()
                                            .path(Icon::Folder.path())
                                            .size(px(17.0))
                                            .text_color(scheme.primary)
                                            .into_any_element()
                                    } else {
                                        svg()
                                            .path(Icon::PageLine.path())
                                            .size(px(16.0))
                                            .text_color(fg_muted)
                                            .into_any_element()
                                    };

                                    let mut row = div()
                                        .id(("trash-row", (pane_id.0 << 20) | idx as u64))
                                        .w_full()
                                        .h(px(36.0))
                                        .px(px(8.0))
                                        .rounded(r(9.0, round))
                                        .bg(base);
                                    if is_sel {
                                        row = row.hover(move |s| s.bg(sel_hov_bg));
                                    } else {
                                        row = row
                                            .border_1()
                                            .border_color(with_alpha(scheme.surface, 0.0))
                                            .hover(move |s| s.bg(hov_bg).border_color(scheme.primary));
                                    }
                                    out.push(
                                        row.cursor(CursorStyle::PointingHand)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(
                                                move |this, ev: &gpui::ClickEvent, _, cx| {
                                                    this.active_pane = pane_id;
                                                    if ev.modifiers().control {
                                                        if !this.trash_selected.remove(&sel_key) {
                                                            this.trash_selected
                                                                .insert(sel_key.clone());
                                                        }
                                                    } else {
                                                        this.trash_selected.clear();
                                                        this.trash_selected.insert(sel_key.clone());
                                                    }
                                                    cx.notify();
                                                },
                                            ))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .text_size(px(this.config.font_size))
                                            .child(
                                                div()
                                                    .w(px(240.0))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .overflow_hidden()
                                                    .child(icon_el)
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_color(fg)
                                                            .child(item.name.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_size(px(12.0))
                                                    .text_color(fg_muted)
                                                    .child(orig_parent),
                                            )
                                            .child(
                                                div()
                                                    .w(px(146.0))
                                                    .flex_shrink_0()
                                                    .text_size(px(12.0))
                                                    .text_color(fg_muted)
                                                    .child(dt_text),
                                            )
                                            .child(
                                                div()
                                                    .w(px(82.0))
                                                    .flex_shrink_0()
                                                    .text_size(px(12.0))
                                                    .text_color(fg_muted)
                                                    .child(size_text),
                                            )
                                            .child(
                                                div()
                                                    .w(px(110.0))
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .id((
                                                                "tr-res",
                                                                (pane_id.0 << 20) | idx as u64,
                                                            ))
                                                            .px(px(8.0))
                                                            .py(px(3.0))
                                                            .rounded(r(999.0, round))
                                                            .bg(scheme.secondary_container)
                                                            .hover(move |s| s.bg(btn_hov))
                                                            .text_size(px(11.5))
                                                            .text_color(
                                                                scheme.on_secondary_container,
                                                            )
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.restore_trash_items(
                                                                        vec![item_restore.clone()],
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("还原"),
                                                    )
                                                    .child(
                                                        div()
                                                            .id((
                                                                "tr-del",
                                                                (pane_id.0 << 20) | idx as u64,
                                                            ))
                                                            .px(px(8.0))
                                                            .py(px(3.0))
                                                            .rounded(r(999.0, round))
                                                            .bg(scheme.surface_container_high)
                                                            .hover(move |s| s.bg(btn_hov))
                                                            .text_size(px(11.5))
                                                            .text_color(scheme.error)
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.delete_trash_items(
                                                                        vec![item_delete.clone()],
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("删除"),
                                                    ),
                                            )
                                            .into_any_element(),
                                    );
                                }
                            });
                            out
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(header)
            .child(list_el)
            .into_any_element()
    }

    fn render_details_or_tree(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let Some(tab) = pane.active() else {
            return div().into_any_element();
        };
        let scheme = self.scheme;
        let round = self.config.round_corners;
        let sort = tab.sort;
        tab.item_bounds.borrow_mut().clear();
        let (eff_type, eff_mod, eff_created, eff_size, col_scale) = pane.effective_details_cols();
        let col_px = if col_scale < 0.75 { 4.0 } else { 8.0 };

        // Clean non-intrusive column header: no heavy filled box on sorted column.
        let col_hdr = |id: &'static str, label: &'static str, col: SortColumn, width: Option<f32>| {
            let active = sort.column == col;
            let arrow = if active {
                if sort.ascending { " ↑" } else { " ↓" }
            } else {
                ""
            };
            let tip = HoverTip {
                title: format!("按「{label}」排序"),
                lines: Vec::new(),
                shortcuts: vec![("切换排序".to_owned(), "左键单击".to_owned())],
                anchor: None,
            };
            let hov_bg = hover_outline_bg(&scheme);

            let mut el = div()
                .id((id, pane_id.0))
                .h(px(30.0))
                .px(px(col_px))
                .rounded(r(8.0, round))
                .border_1()
                .border_color(with_alpha(scheme.surface, 0.0))
                .hover(move |s| s.bg(hov_bg).border_color(scheme.primary))
                .cursor(CursorStyle::PointingHand)
                .overflow_hidden()
                .whitespace_nowrap()
                .flex()
                .items_center()
                .text_size(px(12.0))
                .text_color(if active {
                    scheme.primary
                } else {
                    scheme.on_surface_variant
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_sort(pane_id, col, cx);
                }))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.hover_tip = Some(tip.clone());
                    } else if this
                        .hover_tip
                        .as_ref()
                        .is_some_and(|t| t.title.contains(label))
                    {
                        this.hover_tip = None;
                    }
                    cx.notify();
                }))
                .child(format!("{label}{arrow}"));

            if let Some(w) = width {
                el = el.w(px(w)).flex_shrink_0();
            } else {
                el = el.flex_1().min_w_0();
            }
            el
        };

        let col_div = |id: &'static str, kind: ColKind, start_left_w: f32, start_right_w: f32| {
            div()
                .id((id, pane_id.0))
                .w(px(8.0))
                .h(px(24.0))
                .flex_shrink_0()
                .cursor_col_resize()
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.col_resize = Some(ColResizeDrag {
                            pane_id,
                            kind,
                            start_x: f32::from(ev.position.x),
                            start_left_w,
                            start_right_w,
                            scale: col_scale,
                        });
                        cx.stop_propagation();
                    }),
                )
                .child(div().w(px(1.0)).h(px(16.0)).bg(scheme.outline_variant))
        };

        let cw_type = pane.col_type_w;
        let cw_mod = pane.col_mod_w;
        let cw_created = pane.col_created_w;
        let cw_size = pane.col_size_w;
        let dw = std::rc::Rc::clone(&pane.details_width);

        let header = div()
            .w_full()
            .h(px(34.0))
            .px(px(6.0))
            .bg(scheme.surface_container_low)
            .flex()
            .items_center()
            .child(
                div()
                    .relative()
                    .w_full()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .child(
                        gpui::canvas(
                            move |bounds, window, _| {
                                let w = f32::from(bounds.size.width);
                                if (w - dw.get()).abs() > 0.5 {
                                    dw.set(w);
                                    window.refresh();
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .child(col_hdr("hdr-name", "名称", SortColumn::Name, None))
                    .child(col_div("cdiv-type", ColKind::Type, 0.0, cw_type))
                    .child(col_hdr("hdr-type", "类型", SortColumn::Type, Some(eff_type)))
                    .child(col_div("cdiv-mod", ColKind::Modified, cw_type, cw_mod))
                    .child(col_hdr("hdr-mod", "修改日期", SortColumn::Modified, Some(eff_mod)))
                    .child(col_div("cdiv-created", ColKind::Created, cw_mod, cw_created))
                    .child(col_hdr("hdr-created", "创建日期", SortColumn::Created, Some(eff_created)))
                    .child(col_div("cdiv-size", ColKind::Size, cw_created, cw_size))
                    .child(col_hdr("hdr-size", "大小", SortColumn::Size, Some(eff_size))),
            );

        let len = if tab.view_mode == ViewMode::Tree {
            tab.tree.flat_cached(tab.base_entries()).entries.len()
        } else {
            tab.base_entries().len()
        };
        let scroll_handle = tab.list_scroll.clone();
        let empty_dir = match &tab.location {
            TabLocation::Folder(p) => Some(p.clone()),
            TabLocation::ThisPc | TabLocation::Trash => None,
        };
        let empty_dir_ctx = empty_dir;

        let list = uniform_list(
            ("file-list", pane_id.0),
            len,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                this.render_rows_range(pane_id, range, cx)
            }),
        )
        .track_scroll(&scroll_handle)
        .pt(px(18.0))
        .pb(px(56.0))
        .flex_1()
        .w_full();

        let top_grad_dark = if scheme.dark {
            gpui::hsla(0.0, 0.0, 0.0, 0.85)
        } else {
            with_alpha(scheme.surface_container_lowest, 0.88)
        };
        let top_grad_clear = with_alpha(scheme.surface, 0.0);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .id(("list-body-wrap", pane_id.0))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(6.0))
                    .flex()
                    .flex_col()
                    // Click empty area clears selection, blurs inputs, and starts marquee box selection
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            this.active_pane = pane_id;
                            this.dismiss_popups_and_blur(window, cx);
                            let additive = ev.modifiers.control || ev.modifiers.shift;
                            this.start_marquee(pane_id, ev.position, additive, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            if let Some(dir) = &empty_dir_ctx {
                                this.open_context_menu(
                                    ev.position,
                                    ContextMenuTarget::EmptyArea {
                                        pane_id,
                                        dir: dir.clone(),
                                    },
                                    cx,
                                );
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(list)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(24.0))
                            .bg(gpui::linear_gradient(
                                180.0,
                                gpui::linear_color_stop(top_grad_dark, 0.0),
                                gpui::linear_color_stop(top_grad_clear, 1.0),
                            )),
                    )
                    .child(crate::widgets::capture_scroll_overlay(cx.listener(
                        move |this, ev: &gpui::ScrollEvent, _, cx| {
                            this.stop_all_video_hover();
                            let dy = match ev.delta {
                                gpui::ScrollDelta::Lines(p) => p.y * 44.0,
                                gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
                            };
                            if ev.modifiers.control {
                                if let Some(cur) = this
                                    .panes
                                    .get(&pane_id)
                                    .and_then(|p| p.active())
                                    .map(|t| t.zoom_pct)
                                {
                                    let step: i16 = if dy > 0.0 { 4 } else { -4 };
                                    let next = (i16::from(cur) + step).clamp(5, 100) as u8;
                                    this.set_zoom_pct(pane_id, next, cx);
                                }
                                return;
                            }
                            if let Some(p) = this.panes.get_mut(&pane_id)
                                && let Some(t) = p.active_mut()
                            {
                                let base = t.list_scroll.0.borrow().base_handle.clone();
                                let max_y = f32::from(base.max_offset().y).max(0.0);
                                let cur_y = f32::from(base.offset().y);
                                let start = if t.scroll_anim.is_running() {
                                    t.scroll_target_y
                                } else {
                                    cur_y
                                };
                                let next = (start + dy).clamp(-max_y, 0.0);
                                t.scroll_target_y = next;
                                t.scroll_anim = AnimTrack::from_to(
                                    cur_y,
                                    next,
                                    240,
                                    CurveKind::EmphasizedDecelerate,
                                );
                                cx.notify();
                            }
                        },
                    ))),
            )
            .into_any_element()
    }

    fn render_rows_range(
        &self,
        pane_id: PaneId,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(pane) = self.panes.get(&pane_id) else {
            return Vec::new();
        };
        let Some(tab) = pane.active() else {
            return Vec::new();
        };
        let TabLocation::Folder(root_path) = &tab.location else {
            return Vec::new();
        };
        let root_path = root_path.clone();
        let flat_opt = if tab.view_mode == ViewMode::Tree {
            Some(tab.tree.flat_cached(tab.base_entries()))
        } else {
            None
        };
        let entries: &[Entry] = match &flat_opt {
            Some(flat) => &flat.entries,
            None => tab.base_entries(),
        };
        let tree_rows = flat_opt.as_deref().map(|f| f.rows.as_slice());
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let alt = self.config.alternating_rows;
        let show_ext = self.config.show_extensions;
        let zoom_scale = ViewMode::row_scale_for_zoom(tab.visual_zoom.value());
        let row_h = ((28.0 * self.ui_scale()) + self.config.row_spacing) * zoom_scale;
        let icon_px = 18.0 * self.ui_scale() * zoom_scale.min(1.25);
        let chev_box = 26.0 * self.ui_scale().min(1.25);
        let tree_p = tab.tree_anim.value().clamp(0.0, 1.0);
        let expanded_prefix = tab.last_expanded_prefix.as_deref();
        let rec_mode = tab.filter_subfolders && !tab.filter_text.trim().is_empty();
        let (eff_type, eff_mod, eff_created, eff_size, col_scale) = pane.effective_details_cols();
        let col_px = if col_scale < 0.75 { 4.0 } else { 8.0 };
        let item_bounds_map = std::rc::Rc::clone(&tab.item_bounds);

        let mut out = Vec::with_capacity(range.len());
        for idx in range {
            let Some(entry) = entries.get(idx) else {
                continue;
            };
            let tree_info = tree_rows.and_then(|r| r.get(idx).copied());
            let is_selected = tab.selected.contains(&entry.name);
            let is_cursor = tab.cursor == Some(idx);

            let bg = if is_selected {
                scheme.primary_container
            } else if alt && idx % 2 == 1 {
                scheme.row_alt
            } else {
                scheme.surface
            };
            let fg = if is_selected {
                scheme.on_primary_container
            } else {
                scheme.on_surface
            };
            let fg_muted = if is_selected {
                scheme.on_primary_container
            } else {
                scheme.on_surface_variant
            };
            let hov_bg = hover_outline_bg(&scheme);
            let sel_hov_bg = state_hover(scheme.primary_container, scheme.on_primary_container);

            let display_name = if rec_mode {
                entry.name.to_string()
            } else if let Some(shown) = &entry.shown {
                shown.to_string()
            } else {
                let leaf = arke_core::tree::leaf(&entry.name);
                if show_ext || entry.is_dir_like() {
                    leaf.to_owned()
                } else {
                    arke_core::path::split_hidden_extension(leaf).0.to_owned()
                }
            };

            let rel_name = Arc::clone(&entry.name);
            let rel_for_bounds = Arc::clone(&entry.name);
            let rel_for_right = Arc::clone(&entry.name);
            let item_bounds_row = std::rc::Rc::clone(&item_bounds_map);
            let target_path = root_path.join(entry.name.as_ref());
            let path_for_ctx = target_path.clone();
            let thumb_row_path = target_path.clone();
            let name_for_ctx = display_name.clone();
            let is_dir = entry.is_dir_like();
            let drag_kind = file_kind(entry);
            let is_video_row = !is_dir && matches!(drag_kind, FileKind::Video);
            let is_renaming = self
                .renaming
                .as_ref()
                .is_some_and(|r| r.pane_id == pane_id && r.rel_name == entry.name);
            let drag_entries: Vec<(std::path::PathBuf, bool)> =
                if is_selected && tab.selected.len() > 1 {
                    let dir_map: std::collections::HashMap<&str, bool> = entries
                        .iter()
                        .map(|e| (e.name.as_ref(), e.is_dir_like()))
                        .collect();
                    tab.selected
                        .iter()
                        .map(|rel| {
                            let is_d = dir_map.get(rel.as_ref()).copied().unwrap_or(false);
                            (root_path.join(rel.as_ref()), is_d)
                        })
                        .collect()
                } else {
                    vec![(target_path.clone(), is_dir)]
                };
            let drag_label: gpui::SharedString = display_name.clone().into();
            let drop_dir_check = is_dir.then(|| target_path.clone());
            let drop_dir_int = is_dir.then(|| target_path.clone());
            let drop_dir_ext = is_dir.then(|| target_path.clone());

            let indent_px = tree_info.map_or(0.0, |tr| f32::from(tr.depth) * 20.0);
            let is_anim_child = expanded_prefix
                .is_some_and(|prefix| arke_core::tree::is_within(&entry.name, prefix));

            let mut row = div()
                .id(("file-row", (pane_id.0 << 20) | idx as u64))
                .relative()
                .w_full()
                .h(px(row_h))
                .px(px(8.0))
                .rounded(r(8.0, round))
                .bg(bg);

            if is_selected {
                row = row
                    .border_1()
                    .border_color(with_alpha(scheme.surface, 0.0))
                    .hover(move |s| s.bg(sel_hov_bg));
            } else {
                row = row
                    .border_1()
                    .border_color(if is_cursor {
                        scheme.primary
                    } else {
                        with_alpha(scheme.surface, 0.0)
                    })
                    .hover(move |s| s.bg(hov_bg).border_color(scheme.primary));
            }

            let shell_weak_row = cx.entity().downgrade();
            row = row
                .cursor(CursorStyle::PointingHand)
                .when(is_video_row, |d| {
                    let hover_path = thumb_row_path.clone();
                    let leave_path = thumb_row_path.clone();
                    d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.start_video_hover_preview(
                                hover_path.clone(),
                                true,
                                pane_id,
                                idx,
                                cx,
                            );
                        } else {
                            this.stop_video_hover_preview(&leave_path, cx);
                        }
                    }))
                })
                .when(is_anim_child, |d| d.top(px(-6.0 * (1.0 - tree_p))))
                .when(!is_renaming, |d| {
                    d.on_drag(
                        DragFilesPayload {
                            entries: drag_entries,
                            label: drag_label,
                            kind: drag_kind,
                            is_dir,
                        },
                        move |payload, grab, _, cx| {
                            cx.set_global(PendingFileDragOut {
                                paths: payload.paths(),
                            });
                            let _ = shell_weak_row.update(cx, |shell, cx| {
                                shell.stop_all_video_hover();
                                shell.hover_tip = None;
                                cx.notify();
                            });
                            cx.new(|_| DragFilesGhost {
                                label: payload.label.clone(),
                                count: payload.entries.len(),
                                is_dir: payload.is_dir,
                                kind: payload.kind,
                                grab,
                                scheme,
                                round_corners: round,
                            })
                        },
                    )
                    .external_drag_payload::<DragFilesPayload>(|payload, _, _| {
                        if payload.entries.is_empty() {
                            None
                        } else {
                            Some(gpui::ExternalDragPayload::Files(
                                gpui::FileDragPaths::new(payload.entries.clone()),
                            ))
                        }
                    })
                })
                .when_some(drop_dir_check, |d, dest_check| {
                    d.can_drop(move |any, _, _| {
                        if let Some(p) = any.downcast_ref::<DragFilesPayload>() {
                            super::can_drop_paths_into_dir(&p.paths(), &dest_check)
                        } else if let Some(p) = any.downcast_ref::<gpui::ExternalPaths>() {
                            super::can_drop_paths_into_dir(p.paths(), &dest_check)
                        } else {
                            false
                        }
                    })
                })
                .when_some(drop_dir_int, |d, dest| {
                    d.drag_over::<DragFilesPayload>(move |s, _, _, _| {
                        s.border_color(scheme.primary).bg(sel_hov_bg)
                    })
                    .on_drop(cx.listener(move |this, payload: &DragFilesPayload, window, cx| {
                        this.drop_files_into_dir(
                            payload.paths(),
                            dest.clone(),
                            !window.modifiers().control,
                            cx,
                        );
                    }))
                })
                .when_some(drop_dir_ext, |d, dest| {
                    d.drag_over::<gpui::ExternalPaths>(move |s, _, _, _| {
                        s.border_color(scheme.primary).bg(sel_hov_bg)
                    })
                    .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, window, cx| {
                        this.drop_files_into_dir(
                            paths.paths().to_vec(),
                            dest.clone(),
                            window.modifiers().shift,
                            cx,
                        );
                    }))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                    this.active_pane = pane_id;
                    this.dismiss_popups_and_blur(window, cx);
                    if ev.click_count() >= 2 {
                        if is_dir {
                            this.navigate_pane(
                                pane_id,
                                TabLocation::Folder(target_path.clone()),
                                NavKind::New,
                                cx,
                            );
                        } else {
                            this.activate_file_entry(target_path.clone(), cx);
                        }
                        return;
                    }
                    this.select_entry_at(
                        pane_id,
                        idx,
                        ev.modifiers().shift,
                        ev.modifiers().control,
                        cx,
                    );
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.active_pane = pane_id;
                        if let Some(p) = this.panes.get_mut(&pane_id)
                            && let Some(t) = p.active_mut()
                        {
                            if !t.selected.contains(&rel_for_right) {
                                t.selected.clear();
                                t.selected.insert(Arc::clone(&rel_for_right));
                                t.selection_anchor = Some(idx);
                            }
                            t.cursor = Some(idx);
                        }
                        this.open_context_menu(
                            ev.position,
                            ContextMenuTarget::Entry {
                                pane_id,
                                path: path_for_ctx.clone(),
                                name: name_for_ctx.clone(),
                                is_dir,
                            },
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
                .child(
                    gpui::canvas(
                        move |bounds, _, _| {
                            item_bounds_row
                                .borrow_mut()
                                .insert(idx, (Arc::clone(&rel_for_bounds), bounds));
                        },
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pl(px(indent_px))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(tree_info, |d, tr| {
                            if is_dir {
                                let name_toggle = Arc::clone(&rel_name);
                                let chev_p = tab
                                    .chevron_anims
                                    .get(&entry.name)
                                    .map_or(if tr.expanded { 1.0 } else { 0.0 }, AnimTrack::value);
                                let chev_hov = blend(bg, scheme.primary, 0.22);
                                d.child(
                                    div()
                                        .id(("tree-chev", (pane_id.0 << 20) | idx as u64))
                                        .w(px(chev_box))
                                        .h(px(chev_box))
                                        .flex_shrink_0()
                                        .cursor(CursorStyle::PointingHand)
                                        .rounded(r(8.0, round))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(move |s| s.bg(chev_hov))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_tree_node(
                                                pane_id,
                                                Arc::clone(&name_toggle),
                                                cx,
                                            );
                                            cx.stop_propagation();
                                        }))
                                        .child(
                                            svg()
                                                .path(Icon::ChevronRight.path())
                                                .size(px(14.0))
                                                .text_color(if tr.expanded {
                                                    scheme.primary
                                                } else {
                                                    fg_muted
                                                })
                                                .with_transformation(
                                                    gpui::Transformation::rotate(gpui::radians(
                                                        chev_p * std::f32::consts::FRAC_PI_2,
                                                    )),
                                                ),
                                        ),
                                )
                            } else {
                                d.child(div().w(px(chev_box)).flex_shrink_0())
                            }
                        })
                        .child({
                            let has_thumb = !is_dir
                                && (matches!(file_kind(entry), FileKind::Image | FileKind::Video)
                                    || (cfg!(target_os = "linux")
                                        && entry.extension().eq_ignore_ascii_case("desktop")));
                            if has_thumb {
                                match self.thumb_cache.get(&thumb_row_path) {
                                    Some(Some(ri)) => img(ri.clone())
                                        .w(px(icon_px))
                                        .h(px(icon_px))
                                        .object_fit(ObjectFit::Contain)
                                        .rounded(r(4.0, round))
                                        .flex_shrink_0()
                                        .into_any_element(),
                                    Some(None) => m3_file_icon(entry, icon_px, &scheme),
                                    None => {
                                        self.thumb_queue.borrow_mut().push(thumb_row_path);
                                        m3_file_icon(entry, icon_px, &scheme)
                                    }
                                }
                            } else {
                                m3_file_icon(entry, icon_px, &scheme)
                            }
                        })
                        .child(if is_renaming {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(r(6.0, round))
                                .bg(scheme.surface_container_highest)
                                .border_1()
                                .border_color(scheme.primary)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .child(self.rename_input.clone())
                                .into_any_element()
                        } else {
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(fg)
                                .child(display_name)
                                .into_any_element()
                        }),
                )
                .child(div().w(px(8.0)).flex_shrink_0())
                .child(
                    div()
                        .w(px(eff_type))
                        .px(px(col_px))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(fg_muted)
                        .child(sys::entry_type_label(entry)),
                )
                .child(div().w(px(8.0)).flex_shrink_0())
                .child(
                    div()
                        .w(px(eff_mod))
                        .px(px(col_px))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(fg_muted)
                        .child(sys::format_modified(entry.modified)),
                )
                .child(div().w(px(8.0)).flex_shrink_0())
                .child(
                    div()
                        .w(px(eff_created))
                        .px(px(col_px))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(fg_muted)
                        .child(sys::format_modified(entry.created)),
                )
                .child(div().w(px(8.0)).flex_shrink_0())
                .child(
                    div()
                        .w(px(eff_size))
                        .px(px(col_px))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(fg_muted)
                        .child(if is_dir {
                            "--".to_owned()
                        } else {
                            format_size(entry.size)
                        }),
                );

            if tree_info.is_some_and(|tr| tr.loading) {
                row = row.child(crate::widgets::m3_petal_loader(14.0, scheme.primary));
            }

            out.push(
                div()
                    .w_full()
                    .h(px(row_h + 3.0))
                    .py(px(1.5))
                    .child(row)
                    .into_any_element(),
            );
        }
        out
    }

    fn render_icon_grid(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let Some(tab) = pane.active() else {
            return div().into_any_element();
        };
        let TabLocation::Folder(root_path) = &tab.location else {
            return div().into_any_element();
        };
        let root_path = root_path.clone();
        let root_for_empty = root_path.clone();
        // Continuous smooth icon sizing driven by `visual_zoom` track!
        let icon_px = ViewMode::icon_px_for_zoom(tab.visual_zoom.value());
        let tile_w = icon_px + 42.0;
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let show_ext = self.config.show_extensions;
        let hov_bg = hover_outline_bg(&scheme);
        let sel_hov_bg = state_hover(scheme.primary_container, scheme.on_primary_container);
        let rec_mode = tab.filter_subfolders && !tab.filter_text.trim().is_empty();
        let grid_scroll = tab.grid_scroll.clone();
        tab.item_bounds.borrow_mut().clear();
        let item_bounds_map = std::rc::Rc::clone(&tab.item_bounds);

        let base_entries = tab.base_entries();
        let grid_dir_map: Option<std::collections::HashMap<&str, bool>> =
            (tab.selected.len() > 1).then(|| {
                base_entries
                    .iter()
                    .map(|e| (e.name.as_ref(), e.is_dir_like()))
                    .collect()
            });
        let tiles = base_entries
            .iter()
            .take(500)
            .enumerate()
            .map(|(idx, entry)| {
                let is_sel = tab.selected.contains(&entry.name);
                let is_cursor = tab.cursor == Some(idx);
                let bg = if is_sel {
                    scheme.primary_container
                } else {
                    scheme.surface
                };
                let fg = if is_sel {
                    scheme.on_primary_container
                } else {
                    scheme.on_surface
                };
                let is_dir = entry.is_dir_like();
                let drag_kind = file_kind(entry);
                let target_path = root_path.join(entry.name.as_ref());
                let thumb_path = target_path.clone();
                let is_video_tile = !is_dir && matches!(drag_kind, FileKind::Video);
                let path_ctx = target_path.clone();
                let rel_for_bounds = Arc::clone(&entry.name);
                let rel_for_right = Arc::clone(&entry.name);
                let item_bounds_tile = std::rc::Rc::clone(&item_bounds_map);
                let is_renaming = self
                    .renaming
                    .as_ref()
                    .is_some_and(|r| r.pane_id == pane_id && r.rel_name == entry.name);

                let name = if rec_mode {
                    entry.name.to_string()
                } else if let Some(shown) = &entry.shown {
                    shown.to_string()
                } else if show_ext || is_dir {
                    entry.name.to_string()
                } else {
                    arke_core::path::split_hidden_extension(&entry.name)
                        .0
                        .to_owned()
                };
                let name_ctx = name.clone();
                let drag_entries: Vec<(std::path::PathBuf, bool)> =
                    if is_sel && let Some(dir_map) = &grid_dir_map {
                        tab.selected
                            .iter()
                            .map(|rel| {
                                let is_d = dir_map.get(rel.as_ref()).copied().unwrap_or(false);
                                (root_path.join(rel.as_ref()), is_d)
                            })
                            .collect()
                    } else {
                        vec![(target_path.clone(), is_dir)]
                    };
                let drag_label: gpui::SharedString = name.clone().into();
                let drop_dir_check = is_dir.then(|| target_path.clone());
                let drop_dir_int = is_dir.then(|| target_path.clone());
                let drop_dir_ext = is_dir.then(|| target_path.clone());
                let shell_weak_tile = cx.entity().downgrade();

                let mut tile = div()
                    .id(("grid-tile", (pane_id.0 << 20) | idx as u64))
                    .relative()
                    .w(px(tile_w))
                    .p(px(8.0))
                    .rounded(r(14.0, round))
                    .bg(bg);
                if is_sel {
                    tile = tile
                        .border_1()
                        .border_color(with_alpha(scheme.surface, 0.0))
                        .hover(move |s| s.bg(sel_hov_bg));
                } else {
                    tile = tile
                        .border_1()
                        .border_color(if is_cursor {
                            scheme.primary
                        } else {
                            with_alpha(scheme.surface, 0.0)
                        })
                        .hover(move |s| s.bg(hov_bg).border_color(scheme.primary));
                }
                tile.cursor(CursorStyle::PointingHand)
                    .when(is_video_tile, |d| {
                        let hover_path = thumb_path.clone();
                        let leave_path = thumb_path.clone();
                        d.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.start_video_hover_preview(
                                    hover_path.clone(),
                                    false,
                                    pane_id,
                                    idx,
                                    cx,
                                );
                            } else {
                                this.stop_video_hover_preview(&leave_path, cx);
                            }
                        }))
                    })
                    .when(!is_renaming, |d| {
                        d.on_drag(
                            DragFilesPayload {
                                entries: drag_entries,
                                label: drag_label,
                                kind: drag_kind,
                                is_dir,
                            },
                            move |payload, grab, _, cx| {
                                cx.set_global(PendingFileDragOut {
                                    paths: payload.paths(),
                                });
                                let _ = shell_weak_tile.update(cx, |shell, cx| {
                                    shell.stop_all_video_hover();
                                    shell.hover_tip = None;
                                    cx.notify();
                                });
                                cx.new(|_| DragFilesGhost {
                                    label: payload.label.clone(),
                                    count: payload.entries.len(),
                                    is_dir: payload.is_dir,
                                    kind: payload.kind,
                                    grab,
                                    scheme,
                                    round_corners: round,
                                })
                            },
                        )
                        .external_drag_payload::<DragFilesPayload>(|payload, _, _| {
                            if payload.entries.is_empty() {
                                None
                            } else {
                                Some(gpui::ExternalDragPayload::Files(
                                    gpui::FileDragPaths::new(payload.entries.clone()),
                                ))
                            }
                        })
                    })
                    .when_some(drop_dir_check, |d, dest_check| {
                        d.can_drop(move |any, _, _| {
                            if let Some(p) = any.downcast_ref::<DragFilesPayload>() {
                                super::can_drop_paths_into_dir(&p.paths(), &dest_check)
                            } else if let Some(p) = any.downcast_ref::<gpui::ExternalPaths>() {
                                super::can_drop_paths_into_dir(p.paths(), &dest_check)
                            } else {
                                false
                            }
                        })
                    })
                    .when_some(drop_dir_int, |d, dest| {
                        d.drag_over::<DragFilesPayload>(move |s, _, _, _| {
                            s.border_color(scheme.primary).bg(sel_hov_bg)
                        })
                        .on_drop(cx.listener(
                            move |this, payload: &DragFilesPayload, window, cx| {
                                this.drop_files_into_dir(
                                    payload.paths(),
                                    dest.clone(),
                                    !window.modifiers().control,
                                    cx,
                                );
                            },
                        ))
                    })
                    .when_some(drop_dir_ext, |d, dest| {
                        d.drag_over::<gpui::ExternalPaths>(move |s, _, _, _| {
                            s.border_color(scheme.primary).bg(sel_hov_bg)
                        })
                        .on_drop(cx.listener(
                            move |this, paths: &gpui::ExternalPaths, window, cx| {
                                this.drop_files_into_dir(
                                    paths.paths().to_vec(),
                                    dest.clone(),
                                    window.modifiers().shift,
                                    cx,
                                );
                            },
                        ))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        this.active_pane = pane_id;
                        this.dismiss_popups_and_blur(window, cx);
                        if ev.click_count() >= 2 {
                            if is_dir {
                                this.navigate_pane(
                                    pane_id,
                                    TabLocation::Folder(target_path.clone()),
                                    NavKind::New,
                                    cx,
                                );
                            } else {
                                this.activate_file_entry(target_path.clone(), cx);
                            }
                            return;
                        }
                        this.select_entry_at(
                            pane_id,
                            idx,
                            ev.modifiers().shift,
                            ev.modifiers().control,
                            cx,
                        );
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.active_pane = pane_id;
                            if let Some(p) = this.panes.get_mut(&pane_id)
                                && let Some(t) = p.active_mut()
                            {
                                if !t.selected.contains(&rel_for_right) {
                                    t.selected.clear();
                                    t.selected.insert(Arc::clone(&rel_for_right));
                                    t.selection_anchor = Some(idx);
                                }
                                t.cursor = Some(idx);
                            }
                            this.open_context_menu(
                                ev.position,
                                ContextMenuTarget::Entry {
                                    pane_id,
                                    path: path_ctx.clone(),
                                    name: name_ctx.clone(),
                                    is_dir,
                                },
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        gpui::canvas(
                            move |bounds, _, _| {
                                item_bounds_tile
                                    .borrow_mut()
                                    .insert(idx, (Arc::clone(&rel_for_bounds), bounds));
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .child({
                        let is_img = !is_dir
                            && (matches!(file_kind(entry), FileKind::Image | FileKind::Video)
                                || (cfg!(target_os = "linux")
                                    && entry.extension().eq_ignore_ascii_case("desktop")));
                        if is_img {
                            let active_video_frame = if is_video_tile {
                                self.video_hover
                                    .as_ref()
                                    .filter(|hv| hv.path == thumb_path && !hv.floating)
                                    .and_then(|hv| hv.frame.clone())
                            } else {
                                None
                            };
                            if let Some(ri) = active_video_frame {
                                div()
                                    .relative()
                                    .w(px(icon_px))
                                    .h(px(icon_px))
                                    .child(
                                        img(ri)
                                            .size_full()
                                            .object_fit(ObjectFit::Contain)
                                            .rounded(r(8.0, round)),
                                    )
                                    .into_any_element()
                            } else {
                                match self.thumb_cache.get(&thumb_path) {
                                    Some(Some(ri)) if is_video_tile => div()
                                        .relative()
                                        .w(px(icon_px))
                                        .h(px(icon_px))
                                        .child(
                                            img(ri.clone())
                                                .size_full()
                                                .object_fit(ObjectFit::Contain)
                                                .rounded(r(8.0, round)),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .right(px(4.0))
                                                .bottom(px(4.0))
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded_full()
                                                .bg(gpui::hsla(0.0, 0.0, 0.0, 0.62))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    gpui::svg()
                                                        .path(Icon::PlayBadge.path())
                                                        .size(px(10.0))
                                                        .text_color(gpui::hsla(0.0, 0.0, 1.0, 0.95)),
                                                ),
                                        )
                                        .into_any_element(),
                                    Some(Some(ri)) => img(ri.clone())
                                        .w(px(icon_px))
                                        .h(px(icon_px))
                                        .object_fit(ObjectFit::Contain)
                                        .rounded(r(8.0, round))
                                        .into_any_element(),
                                    Some(None) => m3_file_icon(entry, icon_px, &scheme),
                                    None => {
                                        self.thumb_queue.borrow_mut().push(thumb_path);
                                        m3_file_icon(entry, icon_px, &scheme)
                                    }
                                }
                            }
                        } else {
                            m3_file_icon(entry, icon_px, &scheme)
                        }
                    })
                    .child(if is_renaming {
                        div()
                            .w_full()
                            .px(px(4.0))
                            .py(px(1.0))
                            .rounded(r(6.0, round))
                            .bg(scheme.surface_container_highest)
                            .border_1()
                            .border_color(scheme.primary)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(self.rename_input.clone())
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .text_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .text_color(fg)
                            .child(name)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(scheme.on_surface_variant)
                            .child(if is_dir {
                                "文件夹".to_owned()
                            } else {
                                format_size(entry.size)
                            }),
                    )
            });

        div()
            .id(("grid-scroll", pane_id.0))
            .track_scroll(&grid_scroll)
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .p(px(12.0))
            .pb(px(48.0))
            .flex()
            .flex_wrap()
            .content_start()
            .gap(px(8.0))
            .on_scroll(cx.listener(move |this, ev: &gpui::ScrollEvent, _, cx| {
                this.stop_all_video_hover();
                if ev.modifiers.control {
                    let dy = match ev.delta {
                        gpui::ScrollDelta::Lines(p) => p.y,
                        gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
                    };
                    if let Some(cur) = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.active())
                        .map(|t| t.zoom_pct)
                    {
                        let step: i16 = if dy > 0.0 { 5 } else { -5 };
                        let next = (i16::from(cur) + step).clamp(5, 100) as u8;
                        this.set_zoom_pct(pane_id, next, cx);
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    this.active_pane = pane_id;
                    this.dismiss_popups_and_blur(window, cx);
                    let additive = ev.modifiers.control || ev.modifiers.shift;
                    this.start_marquee(pane_id, ev.position, additive, cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.open_context_menu(
                        ev.position,
                        ContextMenuTarget::EmptyArea {
                            pane_id,
                            dir: root_for_empty.clone(),
                        },
                        cx,
                    );
                    cx.stop_propagation();
                }),
            )
            .children(tiles)
            .into_any_element()
    }

    fn render_loading_state(&self, loc: &TabLocation) -> AnyElement {
        let subtitle = match loc {
            TabLocation::ThisPc => "此电脑".to_owned(),
            TabLocation::Trash => "回收站".to_owned(),
            TabLocation::Folder(p) => p.to_string_lossy().into_owned(),
        };
        div()
            .flex_1()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(crate::widgets::m3_petal_loader(34.0, self.scheme.primary))
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(self.scheme.on_surface)
                    .child("正在加载目录..."),
            )
            .child(
                div()
                    .max_w(px(420.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(11.5))
                    .text_color(self.scheme.on_surface_variant)
                    .child(subtitle),
            )
            .into_any_element()
    }

    fn render_error_state(&self, msg: String) -> AnyElement {
        div()
            .flex_1()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .px(px(20.0))
                    .py(px(14.0))
                    .rounded(r(16.0, self.config.round_corners))
                    .bg(self.scheme.error_container)
                    .text_color(self.scheme.on_error_container)
                    .child(msg),
            )
            .into_any_element()
    }

    fn render_status_bar(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let Some(tab) = pane.active() else {
            return div().into_any_element();
        };
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let is_trash = matches!(tab.location, TabLocation::Trash);
        let (sel_d, tot_d, sel_f, tot_f) = tab.counts();
        let trash_total = self.trash_items.len();
        let trash_sel = self.trash_selected.len();

        let is_open = pane.view_popup_anim.is_open();
        let view_btn_bg = if is_open {
            scheme.primary_container
        } else {
            scheme.surface_container
        };
        let view_hov = hover_outline_bg(&scheme);
        let sub_on = tab.filter_subfolders;
        let sub_bg = if sub_on {
            scheme.primary
        } else {
            scheme.surface_container_high
        };
        let sub_fg = if sub_on {
            scheme.on_primary
        } else {
            scheme.on_surface_variant
        };
        let sub_hov = state_hover(sub_bg, sub_fg);

        let f_morph = pane.filter_morph.value().clamp(0.0, 1.0);
        let filter_r = r(13.0 - 6.0 * f_morph, round);
        let grad_bottom = if scheme.dark {
            gpui::hsla(0.0, 0.0, 0.0, 0.92)
        } else {
            with_alpha(scheme.surface_container_lowest, 0.94)
        };
        let grad_top = with_alpha(scheme.surface, 0.0);

        div()
            .absolute()
            .bottom_0()
            .left_0()
            .right_0()
            .h(px(58.0))
            .pt(px(20.0))
            .px(px(10.0))
            .bg(gpui::linear_gradient(
                0.0,
                gpui::linear_color_stop(grad_bottom, 0.0),
                gpui::linear_color_stop(grad_top, 1.0),
            ))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .w(px(268.0))
                    .h(px(26.0))
                    .pl(px(8.0))
                    .pr(px(3.0))
                    .rounded(filter_r)
                    .bg(scheme.surface_container_highest)
                    .when(f_morph > 0.05, |d| {
                        d.border_1().border_color(scheme.primary)
                    })
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        svg()
                            .path(Icon::Search.path())
                            .size(px(12.0))
                            .text_color(scheme.on_surface_variant),
                    )
                    .child(div().flex_1().min_w_0().child(pane.filter_input.clone()))
                    .child(
                        div()
                            .id(("filter-sub", pane_id.0))
                            .w(px(28.0))
                            .h(px(20.0))
                            .rounded(r(999.0, round))
                            .bg(sub_bg)
                            .hover(move |s| s.bg(sub_hov))
                            .cursor(CursorStyle::PointingHand)
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(p) = this.panes.get_mut(&pane_id)
                                    && let Some(t) = p.active_mut()
                                {
                                    t.filter_subfolders = !t.filter_subfolders;
                                }
                                this.trigger_recursive_filter(pane_id, cx);
                            }))
                            .child(
                                svg()
                                    .path(Icon::Subfolders.path())
                                    .size(px(13.0))
                                    .text_color(sub_fg),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .text_size(px(12.0))
                    .text_color(scheme.on_surface_variant)
                    .when(tab.loading || tab.recursive_loading, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(crate::widgets::m3_petal_loader(16.0, scheme.primary))
                                .when(tab.recursive_loading, |r| {
                                    r.child(div().text_color(scheme.primary).child("递归过滤中"))
                                }),
                        )
                    })
                    .when(!is_trash, |d| {
                        d.child(format!("文件夹 {sel_d}/{tot_d}"))
                            .child(format!("文件 {sel_f}/{tot_f}"))
                    })
                    .when(is_trash, |d| {
                        d.child(if trash_sel > 0 {
                            format!("已选 {trash_sel}/{trash_total} 项")
                        } else {
                            format!("回收站 {trash_total} 项")
                        })
                    })
                    .child(
                        div()
                            .id(("view-btn", pane_id.0))
                            .relative()
                            .h(px(24.0))
                            .px(px(10.0))
                            .rounded(r(999.0, round))
                            .bg(view_btn_bg)
                            .border_1()
                            .border_color(if is_open {
                                scheme.primary
                            } else {
                                with_alpha(scheme.surface, 0.0)
                            })
                            .hover(move |s| s.bg(view_hov).border_color(scheme.primary))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(p) = this.panes.get_mut(&pane_id) {
                                    if p.view_popup_anim.is_open() {
                                        p.view_popup_anim.close();
                                    } else {
                                        p.view_popup_anim.open();
                                    }
                                    cx.notify();
                                }
                            }))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(record_bounds_cell(pane.view_btn_bounds.clone()))
                            .child(
                                svg()
                                    .path(Icon::ViewList.path())
                                    .size(px(13.0))
                                    .text_color(scheme.on_surface),
                            )
                            .child(div().text_color(scheme.on_surface).child(tab.view_mode.label()))
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(r(6.0, round))
                                    .bg(scheme.primary)
                                    .text_size(px(11.0))
                                    .text_color(scheme.on_primary)
                                    .child(format!("{}%", tab.zoom_pct)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_view_popup(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let Some(tab) = pane.active() else {
            return div().into_any_element();
        };
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let p = pane.view_popup_anim.value();
        let modes = [
            (ViewMode::ExtraLargeIcons, Icon::ViewGrid),
            (ViewMode::LargeIcons, Icon::ViewGrid),
            (ViewMode::MediumIcons, Icon::ViewGrid),
            (ViewMode::List, Icon::ViewList),
            (ViewMode::Tree, Icon::Subfolders),
            (ViewMode::Details, Icon::ViewColumns),
        ];
        let hov_bg = state_hover(scheme.surface_container_high, scheme.on_surface);
        let prs_bg = state_pressed(scheme.surface_container_high, scheme.on_surface);

        let card = div()
            .id(("view-popup", pane_id.0))
            .w(px(216.0))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(modes.into_iter().map(|(mode, icon)| {
                let active = tab.view_mode == mode;
                let bg = if active {
                    scheme.primary
                } else {
                    scheme.surface_container_high
                };
                let fg = if active {
                    scheme.on_primary
                } else {
                    scheme.on_surface
                };
                div()
                    .id(("vm-opt", (pane_id.0 << 4) | mode as u64))
                    .h(px(30.0))
                    .px(px(10.0))
                    .rounded(r(10.0, round))
                    .bg(bg)
                    .when(!active, |d| {
                        d.hover(move |s| s.bg(hov_bg)).active(move |s| s.bg(prs_bg))
                    })
                    .cursor(CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_view_mode(pane_id, mode, cx);
                        if let Some(p) = this.panes.get_mut(&pane_id) {
                            p.view_popup_anim.close();
                        }
                    }))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(svg().path(icon.path()).size(px(14.0)).text_color(fg))
                    .child(div().text_size(px(12.5)).text_color(fg).child(mode.label()))
            }))
            .child(div().pt(px(6.0)).child(m3_slider(
                ("zoom-slider", pane_id.0),
                f32::from(tab.zoom_pct) / 100.0,
                round,
                &scheme,
                cx.listener(move |this, val: &f32, _, cx| {
                    let pct = (val * 100.0).round().clamp(5.0, 100.0) as u8;
                    this.set_zoom_pct(pane_id, pct, cx);
                }),
            )))
            .into_any_element();

        let measure_key = format!("view-popup-{}", pane_id.0);
        let measured_h = self
            .popover_heights
            .borrow()
            .get(&measure_key)
            .copied()
            .unwrap_or(250.0);
        let target_w = 216.0_f32;
        let pane_b = pane.pane_bounds.get();
        let btn_b = pane.view_btn_bounds.get();
        let (pane_w, pane_h) = pane_b.map_or((800.0, 600.0), |b| {
            (f32::from(b.size.width), f32::from(b.size.height))
        });
        let origin = match (btn_b, pane_b) {
            (Some(btn), Some(pb)) => Some(bounds_to_local_rect(btn, pb)),
            _ => None,
        };
        let target_x = (pane_w - target_w - 10.0).max(8.0);
        let (target_y, _) = if let Some((_, oy, _, oh)) = origin {
            place_popover_y(oy, oy + oh, pane_h, measured_h)
        } else {
            ((pane_h - 38.0 - measured_h).max(8.0), measured_h)
        };

        popover_transform_shell(
            PopoverTransformSpec {
                measure_key,
                measured_heights: self.popover_heights.clone(),
                origin,
                origin_bg: scheme.primary_container,
                target_x,
                target_y,
                target_w,
                target_h: measured_h,
                target_bg: scheme.surface_container_high,
                progress: p,
                round_corners: round,
                border_color: Some(with_alpha(scheme.outline_variant, 0.45)),
                fixed_h: false,
            },
            card,
        )
    }

    /// Renders the `⋮` folder bar settings menu (matching screenshot #9, with phone-style pop-in/retract).
    fn render_folder_menu(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = self.panes.get(&pane_id) else {
            return div().into_any_element();
        };
        let Some(tab) = pane.active() else {
            return div().into_any_element();
        };
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let p = pane.folder_menu_anim.value();
        let is_tree = tab.view_mode == ViewMode::Tree;
        let cur_dir = match &tab.location {
            TabLocation::Folder(d) => Some(d.clone()),
            TabLocation::ThisPc | TabLocation::Trash => None,
        };
        let hov_bg = state_hover(scheme.surface_container_high, scheme.on_surface);
        let prs_bg = state_pressed(scheme.surface_container_high, scheme.on_surface);

        let menu_row = |id: &'static str,
                        icon: Icon,
                        label: &'static str,
                        shortcut: Option<&'static str>,
                        checked: Option<bool>,
                        on_click: Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static>| {
            div()
                .id((id, pane_id.0))
                .w_full()
                .h(px(32.0))
                .px(px(10.0))
                .rounded(r(10.0, round))
                .hover(move |s| s.bg(hov_bg))
                .active(move |s| s.bg(prs_bg))
                .cursor(CursorStyle::PointingHand)
                .on_click(move |ev, window, cx| {
                    on_click(ev, window, cx);
                    cx.stop_propagation();
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            svg()
                                .path(icon.path())
                                .size(px(14.0))
                                .text_color(scheme.on_surface_variant),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(scheme.on_surface)
                                .child(label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when_some(shortcut, |d, sc| d.child(m3_keycap(sc, round, &scheme)))
                        .when_some(checked, |d, on| {
                            d.child(
                                div()
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded(r(5.0, round))
                                    .bg(if on {
                                        scheme.primary
                                    } else {
                                        scheme.surface_container_highest
                                    })
                                    .border_1()
                                    .border_color(if on { scheme.primary } else { scheme.outline })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(on, |c| {
                                        c.child(
                                            svg()
                                                .path(Icon::Check.path())
                                                .size(px(10.0))
                                                .text_color(scheme.on_primary),
                                        )
                                    }),
                            )
                        }),
                )
                .into_any_element()
        };

        let dir_exp = cur_dir.clone();
        let dir_term = cur_dir;

        let card = div()
            .id(("folder-menu-card", pane_id.0))
            .w(px(270.0))
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(menu_row(
                "fm-tree",
                Icon::Subfolders,
                "文件树展开子文件夹",
                Some("Ctrl+3"),
                Some(is_tree),
                Box::new(cx.listener(move |this, _, _, cx| {
                    let next = if is_tree {
                        ViewMode::Details
                    } else {
                        ViewMode::Tree
                    };
                    this.set_view_mode(pane_id, next, cx);
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.folder_menu_anim.close();
                    }
                })),
            ))
            .child(menu_row(
                "fm-split-r",
                Icon::Split,
                "向右分屏",
                Some("Ctrl+\\"),
                None,
                Box::new(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.folder_menu_anim.close();
                    }
                    this.split_pane(pane_id, SplitAxis::Horizontal, cx);
                })),
            ))
            .child(menu_row(
                "fm-split-d",
                Icon::Split,
                "向下分屏",
                Some("Ctrl+Shift+\\"),
                None,
                Box::new(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.folder_menu_anim.close();
                    }
                    this.split_pane(pane_id, SplitAxis::Vertical, cx);
                })),
            ))
            .child(menu_row(
                "fm-newtab",
                Icon::TabNew,
                "新建标签页",
                Some("Ctrl+T"),
                None,
                Box::new(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.folder_menu_anim.close();
                    }
                    this.open_in_new_tab(pane_id, TabLocation::ThisPc, cx);
                })),
            ))
            .child(menu_row(
                "fm-opts",
                Icon::Settings,
                "设置选项",
                Some("Ctrl+,"),
                None,
                Box::new(cx.listener(move |this, _, window, cx| {
                    let origin = this
                        .panes
                        .get(&pane_id)
                        .and_then(|p| p.more_btn_bounds.get())
                        .map(bounds_to_rect);
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.folder_menu_anim.close();
                    }
                    this.open_settings_modal_from(SettingsTab::General, origin, window, cx);
                })),
            ))
            .when_some(dir_exp, |d, dir| {
                #[cfg(windows)]
                let exp_label = "在资源管理器中打开";
                #[cfg(not(windows))]
                let exp_label = "在系统文件管理器中打开";
                d.child(menu_row(
                    "fm-explorer",
                    Icon::Explorer,
                    exp_label,
                    None,
                    None,
                    Box::new(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.panes.get_mut(&pane_id) {
                            p.folder_menu_anim.close();
                        }
                        sys::open_in_explorer(dir.clone(), false);
                        cx.notify();
                    })),
                ))
            })
            .when_some(dir_term, |d, dir| {
                d.child(menu_row(
                    "fm-term",
                    Icon::Terminal,
                    "在终端中打开",
                    None,
                    None,
                    Box::new(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.panes.get_mut(&pane_id) {
                            p.folder_menu_anim.close();
                        }
                        sys::open_terminal(dir.clone());
                        cx.notify();
                    })),
                ))
            })
            .child(menu_row(
                "fm-ext",
                Icon::FileExt,
                "显示文件扩展名",
                None,
                Some(self.config.show_extensions),
                Box::new(cx.listener(|this, _, _, cx| {
                    this.config.show_extensions = !this.config.show_extensions;
                    this.config.save();
                    cx.notify();
                })),
            ))
            .child(menu_row(
                "fm-hidden",
                Icon::EyeOff,
                "显示隐藏文件",
                Some("Ctrl+H"),
                Some(self.config.show_hidden),
                Box::new(cx.listener(|this, _, _, cx| {
                    this.config.show_hidden = !this.config.show_hidden;
                    this.config.save();
                    let show_hidden = this.config.show_hidden;
                    for pane in this.panes.values_mut() {
                        for t in &mut pane.tabs {
                            let loc = t.location.clone();
                            t.navigate(loc, NavKind::Refresh, show_hidden);
                        }
                    }
                    cx.notify();
                })),
            ))
            .child(menu_row(
                "fm-crumbs",
                Icon::Link,
                "显示路径面包屑",
                None,
                Some(self.config.show_breadcrumbs),
                Box::new(cx.listener(|this, _, _, cx| {
                    this.config.show_breadcrumbs = !this.config.show_breadcrumbs;
                    this.config.save();
                    cx.notify();
                })),
            ))
            .child(menu_row(
                "fm-alt",
                Icon::ViewList,
                "交替行底色",
                None,
                Some(self.config.alternating_rows),
                Box::new(cx.listener(|this, _, _, cx| {
                    this.config.alternating_rows = !this.config.alternating_rows;
                    this.config.save();
                    cx.notify();
                })),
            ))
            .into_any_element();

        let measure_key = format!("folder-menu-{}", pane_id.0);
        let measured_h = self
            .popover_heights
            .borrow()
            .get(&measure_key)
            .copied()
            .unwrap_or(380.0);
        let target_w = 270.0_f32;
        let pane_b = pane.pane_bounds.get();
        let btn_b = pane.more_btn_bounds.get();
        let (pane_w, pane_h) = pane_b.map_or((800.0, 600.0), |b| {
            (f32::from(b.size.width), f32::from(b.size.height))
        });
        let origin = match (btn_b, pane_b) {
            (Some(btn), Some(pb)) => Some(bounds_to_local_rect(btn, pb)),
            _ => None,
        };
        let target_x = (pane_w - target_w - 10.0).max(8.0);
        let (target_y, _) = if let Some((_, oy, _, oh)) = origin {
            place_popover_y(oy, oy + oh, pane_h, measured_h)
        } else {
            (82.0, measured_h)
        };

        popover_transform_shell(
            PopoverTransformSpec {
                measure_key,
                measured_heights: self.popover_heights.clone(),
                origin,
                origin_bg: scheme.primary_container,
                target_x,
                target_y,
                target_w,
                target_h: measured_h,
                target_bg: scheme.surface_container_high,
                progress: p,
                round_corners: round,
                border_color: Some(with_alpha(scheme.outline_variant, 0.45)),
                fixed_h: false,
            },
            card,
        )
    }

    /// Text-free, larger, pure-graphic 5-zone dock targets with Emphasized curve pop-in.
    fn render_dock_overlay(&self, pane_id: PaneId, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let p = self.dock_anim.value().clamp(0.0, 1.0);

        let target_btn = |zone: DockZone| {
            let is_hov = self.hovered_dock == Some((pane_id, zone));
            let bg = if is_hov {
                scheme.primary_container
            } else {
                scheme.surface_container_high
            };
            let active_block = scheme.primary;
            let dim_block = scheme.surface_container_highest;

            let (card_w, card_h, mini) = match zone {
                DockZone::Top => (
                    96.0,
                    64.0,
                    div()
                        .w(px(72.0))
                        .h(px(44.0))
                        .p(px(4.0))
                        .rounded(r(10.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(div().w_full().flex_1().rounded(r(5.0, round)).bg(active_block))
                        .child(div().w_full().flex_1().rounded(r(5.0, round)).bg(dim_block)),
                ),
                DockZone::Bottom => (
                    96.0,
                    64.0,
                    div()
                        .w(px(72.0))
                        .h(px(44.0))
                        .p(px(4.0))
                        .rounded(r(10.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(div().w_full().flex_1().rounded(r(5.0, round)).bg(dim_block))
                        .child(div().w_full().flex_1().rounded(r(5.0, round)).bg(active_block)),
                ),
                DockZone::Left => (
                    64.0,
                    96.0,
                    div()
                        .w(px(44.0))
                        .h(px(72.0))
                        .p(px(4.0))
                        .rounded(r(10.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(div().h_full().flex_1().rounded(r(5.0, round)).bg(active_block))
                        .child(div().h_full().flex_1().rounded(r(5.0, round)).bg(dim_block)),
                ),
                DockZone::Right => (
                    64.0,
                    96.0,
                    div()
                        .w(px(44.0))
                        .h(px(72.0))
                        .p(px(4.0))
                        .rounded(r(10.0, round))
                        .bg(scheme.surface_container)
                        .flex()
                        .flex_row()
                        .gap(px(3.0))
                        .child(div().h_full().flex_1().rounded(r(5.0, round)).bg(dim_block))
                        .child(div().h_full().flex_1().rounded(r(5.0, round)).bg(active_block)),
                ),
                DockZone::Center => (
                    80.0,
                    80.0,
                    div()
                        .w(px(58.0))
                        .h(px(58.0))
                        .p(px(5.0))
                        .rounded(r(12.0, round))
                        .bg(scheme.surface_container)
                        .child(div().size_full().rounded(r(7.0, round)).bg(active_block)),
                ),
            };

            div()
                .id(("dock-zone", (pane_id.0 << 4) | zone as u64))
                .w(px(card_w))
                .h(px(card_h))
                .rounded(r(16.0, round))
                .bg(bg)
                .border_2()
                .border_color(if is_hov {
                    scheme.primary
                } else {
                    with_alpha(scheme.outline, 0.25)
                })
                .shadow_lg()
                .flex()
                .items_center()
                .justify_center()
                .child(mini)
                .drag_over::<DragTabPayload>(move |s, _, _, _| {
                    s.bg(scheme.primary_container).border_color(scheme.primary)
                })
                .on_drop(cx.listener(move |this, dragged: &DragTabPayload, window, cx| {
                    let copy = window.modifiers().control;
                    this.dock_tab(dragged, pane_id, zone, copy, cx);
                }))
        };

        div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .p(px(28.0))
            .child(
                div()
                    .relative()
                    .top(px(-14.0 * (1.0 - p)))
                    .child(target_btn(DockZone::Top)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(22.0))
                    .child(
                        div()
                            .relative()
                            .left(px(-14.0 * (1.0 - p)))
                            .child(target_btn(DockZone::Left)),
                    )
                    .child(target_btn(DockZone::Center))
                    .child(
                        div()
                            .relative()
                            .left(px(14.0 * (1.0 - p)))
                            .child(target_btn(DockZone::Right)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .top(px(14.0 * (1.0 - p)))
                    .child(target_btn(DockZone::Bottom)),
            )
            .into_any_element()
    }
}
