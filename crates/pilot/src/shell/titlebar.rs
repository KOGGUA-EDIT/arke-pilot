//! Custom frameless Material 3 titlebar (left hamburger menu + sidebar toggle, right caption controls)
//! and per-pane draggable folder tab strip.

use std::rc::Rc;

use arke_ui::assets::Icon;
use gpui::{
    AnyElement, Context, CursorStyle, MouseButton, MouseDownEvent, SharedString,
    StatefulInteractiveElement, Window, WindowControlArea, canvas, div, hsla, prelude::*, px,
    svg,
};

use super::{ContextMenuTarget, DragTabGhost, DragTabPayload, PilotShell, SettingsTab};
use crate::layout::PaneId;
use crate::pane::TabLocation;
use crate::theme::state_hover;
use crate::widgets::{hamburger_icon, m3_icon_button, r};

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
                        this.open_settings_modal(SettingsTab::General, window, cx);
                    }))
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
            // Draggable empty spacer
            .child(
                div()
                    .id("tb-drag-space")
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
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

        div()
            .id(id)
            .w(px(46.0))
            .h(px(34.0))
            .rounded(r(10.0, round))
            .flex()
            .items_center()
            .justify_center()
            .window_control_area(area)
            .hover(move |s| s.bg(hover_bg))
            .child(svg().path(icon.path()).size(px(15.0)).text_color(fg))
            .into_any_element()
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

        let mut strip = div()
            .id(("tab-strip", pane_id.0))
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(tab_h))
            .flex()
            .items_center()
            .gap(px(4.0))
            .overflow_hidden()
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
                .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                    if ev.modifiers().shift {
                        return;
                    }
                    this.active_pane = pane_id;
                    if let Some(p) = this.panes.get_mut(&pane_id) {
                        p.active_tab = idx;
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
                .on_drag(payload.clone(), move |p, _, _, cx| {
                    let _ = shell_handle.update(cx, |this, cx| {
                        this.dragging_tab = Some(p.clone());
                        this.dock_anim.open();
                        cx.notify();
                    });
                    cx.new(|_| DragTabGhost {
                        title: p.title.clone(),
                        scheme: ghost_scheme,
                        round_corners: round,
                    })
                })
                .drag_over::<DragTabPayload>(move |s, _, _, _| {
                    s.bg(scheme.secondary_container)
                })
                .on_drop(cx.listener(move |this, dragged: &DragTabPayload, _, cx| {
                    this.drop_tab_on_bar(dragged, pane_id, Some(idx), false, cx);
                }))
                .child(
                    svg()
                        .path(if is_this_pc {
                            Icon::Window.path()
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
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close_tab_at(pane_id, idx, cx);
                            cx.stop_propagation();
                        }))
                        .child(svg().path(Icon::Close.path()).size(px(10.0)).text_color(fg)),
                );

            strip = strip.child(pill);
        }

        strip = strip.child(m3_icon_button(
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
        ));

        strip.into_any_element()
    }
}
