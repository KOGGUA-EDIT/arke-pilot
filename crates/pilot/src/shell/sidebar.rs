//! Collapsible Material 3 Quick Access sidebar with font-scaled sizing, outline hover,
//! animated section expand/collapse, and distinct semantic place icons.

use arke_core::NavKind;
use arke_core::format::format_size;
use arke_ui::assets::Icon;
use gpui::{
    AnyElement, Context, CursorStyle, Hsla, MouseButton, StatefulInteractiveElement, canvas, div,
    hsla, point, prelude::*, px, svg,
};

use super::{GroupPillState, HoverTip, PilotShell};
use crate::layout::PaneId;
use crate::pane::TabLocation;
use crate::theme::state_hover;
use crate::widgets::{m3_drive_bar, r};

impl PilotShell {
    /// Renders the left Quick Access sidebar with animated width and font-scaled dimensions.
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let round = self.config.round_corners;
        let scale = self.ui_scale();
        let full_w = (268.0 * scale).round();
        let width_px = (full_w * self.sidebar_anim.value().clamp(0.0, 1.0)).round();
        let query = self.sidebar_filter.trim().to_ascii_lowercase();
        let active_pane = self.active_pane;

        let matches_query = |text: &str| -> bool {
            query.is_empty() || text.to_ascii_lowercase().contains(&query)
        };

        let mut content = div()
            .id("sidebar-scroll")
            .track_scroll(&self.sidebar_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(8.0))
            .pb(px(12.0))
            .flex()
            .flex_col()
            .gap(px(10.0 * scale));

        // 1. Recents
        let recents_items: Vec<_> = self
            .config
            .recents
            .iter()
            .filter(|p| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned());
                matches_query(&name)
            })
            .take(6)
            .cloned()
            .collect();

        let nav_item_h = 34.0 * scale;
        let drive_item_h = 46.0 * scale;

        content = content.child(self.sidebar_section(
            "sec-recents",
            "最近访问",
            Icon::History,
            self.sidebar_sections.recents,
            &self.sec_recents_anim,
            &self.sb_recents_pill,
            nav_item_h,
            cx.listener(|this, _, _, cx| {
                this.sidebar_sections.recents = !this.sidebar_sections.recents;
                if this.sidebar_sections.recents {
                    this.sec_recents_anim.open();
                } else {
                    this.sec_recents_anim.close();
                }
                cx.notify();
            }),
            recents_items
                .into_iter()
                .enumerate()
                .map(|(i, path)| {
                    let label = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| path.to_string_lossy().into_owned());
                    self.sidebar_nav_row(
                        ("sb-recent", i as u64),
                        Icon::Folder,
                        hsla(0.12, 0.85, 0.58, 1.0),
                        label,
                        TabLocation::Folder(path),
                        true,
                        active_pane,
                        cx,
                    )
                })
                .collect(),
        ));

        // 2. Bookmarks
        let bookmark_items: Vec<_> = self
            .config
            .bookmarks
            .iter()
            .filter(|p| {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned());
                matches_query(&name)
            })
            .cloned()
            .collect();

        content = content.child(self.sidebar_section(
            "sec-bookmarks",
            "书签",
            Icon::Pin,
            self.sidebar_sections.bookmarks,
            &self.sec_bookmarks_anim,
            &self.sb_bookmarks_pill,
            nav_item_h,
            cx.listener(|this, _, _, cx| {
                this.sidebar_sections.bookmarks = !this.sidebar_sections.bookmarks;
                if this.sidebar_sections.bookmarks {
                    this.sec_bookmarks_anim.open();
                } else {
                    this.sec_bookmarks_anim.close();
                }
                cx.notify();
            }),
            bookmark_items
                .into_iter()
                .enumerate()
                .map(|(i, path)| {
                    let label = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| path.to_string_lossy().into_owned());
                    let is_dir = self.bookmark_is_dir.get(&path).copied().unwrap_or(true);
                    let (bm_icon, bm_col) = if is_dir {
                        (Icon::Folder, hsla(0.12, 0.85, 0.58, 1.0))
                    } else {
                        (Icon::PageLine, self.scheme.on_surface_variant)
                    };
                    self.sidebar_nav_row(
                        ("sb-bm", i as u64),
                        bm_icon,
                        bm_col,
                        label,
                        TabLocation::Folder(path),
                        is_dir,
                        active_pane,
                        cx,
                    )
                })
                .collect(),
        ));

        // 3. Storage drives
        let drive_rows: Vec<AnyElement> = self
            .drives
            .iter()
            .filter(|d| matches_query(&d.display_title()))
            .enumerate()
            .map(|(i, drive)| {
                let drive_c = drive.clone();
                let drive_root = drive.root.clone();
                let drive_root_r = drive.root.clone();
                let loc = TabLocation::Folder(drive.root.clone());
                let title = drive.display_title();
                let title_r = title.clone();
                let used = drive.used_pct();
                let scheme = self.scheme;
                let is_current = self
                    .panes
                    .get(&active_pane)
                    .and_then(|p| p.active())
                    .is_some_and(|t| t.location == loc);
                let hov_bg = state_hover(scheme.surface_container_low, scheme.on_surface);

                let tip = HoverTip {
                    title: format!("{}  {}", title, drive.root.display()),
                    lines: vec![
                        ("文件系统".to_owned(), drive.fs_name.clone()),
                        ("可用空间".to_owned(), format_size(drive.free_bytes)),
                        ("总容量".to_owned(), format_size(drive.total_bytes)),
                    ],
                    shortcuts: vec![("在新标签页打开".to_owned(), "Ctrl+左键 / 中键".to_owned())],
                    anchor: None,
                };
                let bounds_map_w = std::rc::Rc::clone(&self.drive_row_bounds);
                let bounds_map_r = std::rc::Rc::clone(&self.drive_row_bounds);

                div()
                    .id(("sb-drive", i as u64))
                    .relative()
                    .w_full()
                    .h(px(drive_item_h))
                    .px(px(10.0))
                    .rounded(r(12.0, round))
                    .when(!is_current, |d| d.hover(move |s| s.bg(hov_bg)))
                    .cursor(CursorStyle::PointingHand)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_map_w.borrow_mut().insert(i, bounds);
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            let mut anchored = tip.clone();
                            if let Some(b) = bounds_map_r.borrow().get(&i).copied() {
                                anchored.anchor = Some(point(b.right() + px(8.0), b.top()));
                            }
                            this.hover_tip = Some(anchored);
                        } else if this
                            .hover_tip
                            .as_ref()
                            .is_some_and(|t| t.title.starts_with(&drive_c.display_title()))
                        {
                            this.hover_tip = None;
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        if ev.modifiers().control {
                            this.open_in_new_tab(active_pane, loc.clone(), cx);
                        } else {
                            this.navigate_pane(active_pane, loc.clone(), NavKind::New, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| {
                            let loc_m = TabLocation::Folder(drive_root.clone());
                            this.open_in_new_tab(active_pane, loc_m, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            this.open_context_menu(
                                ev.position,
                                super::ContextMenuTarget::Entry {
                                    pane_id: active_pane,
                                    path: drive_root_r.clone(),
                                    name: title_r.clone(),
                                    is_dir: true,
                                },
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    )
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .path(Icon::Drive.path())
                                    .size(px(16.0 * scale))
                                    .text_color(scheme.on_surface_variant),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(self.config.font_size))
                                    .text_color(scheme.on_surface)
                                    .child(title),
                            ),
                    )
                    .child(m3_drive_bar(used, 4.0 * scale, round, &scheme, false))
                    .into_any_element()
            })
            .collect();

        content = content.child(self.sidebar_section(
            "sec-storage",
            "存储设备",
            Icon::Drive,
            self.sidebar_sections.storage,
            &self.sec_storage_anim,
            &self.sb_storage_pill,
            drive_item_h,
            cx.listener(|this, _, _, cx| {
                this.sidebar_sections.storage = !this.sidebar_sections.storage;
                if this.sidebar_sections.storage {
                    this.sec_storage_anim.open();
                } else {
                    this.sec_storage_anim.close();
                }
                cx.notify();
            }),
            drive_rows,
        ));

        // 4. Places (header uses Folder icon; "此电脑" uses distinct blue Window/monitor icon)
        let place_rows: Vec<AnyElement> = self
            .places
            .iter()
            .filter(|p| matches_query(&p.name))
            .enumerate()
            .map(|(i, place)| {
                let loc = match &place.path {
                    Some(p) => TabLocation::Folder(p.clone()),
                    None => TabLocation::ThisPc,
                };
                let (icon, icon_color) = if place.path.is_none() {
                    (Icon::Window, hsla(0.55, 0.85, 0.58, 1.0))
                } else {
                    let c = match place.icon {
                        Icon::KfUser => hsla(0.12, 0.85, 0.60, 1.0),
                        Icon::KfDesktop => hsla(0.54, 0.80, 0.58, 1.0),
                        Icon::KfDownload => hsla(0.42, 0.72, 0.50, 1.0),
                        Icon::KfDocuments => hsla(0.62, 0.72, 0.64, 1.0),
                        Icon::KfMusic => hsla(0.95, 0.78, 0.64, 1.0),
                        Icon::KfPictures => hsla(0.56, 0.82, 0.62, 1.0),
                        Icon::KfVideos => hsla(0.76, 0.75, 0.66, 1.0),
                        _ => self.scheme.on_surface_variant,
                    };
                    (place.icon, c)
                };
                let is_dir_hint = place.path.is_some();
                self.sidebar_nav_row(
                    ("sb-place", i as u64),
                    icon,
                    icon_color,
                    place.name.clone(),
                    loc,
                    is_dir_hint,
                    active_pane,
                    cx,
                )
            })
            .collect();

        content = content.child(self.sidebar_section(
            "sec-places",
            "常用位置",
            Icon::Folder,
            self.sidebar_sections.places,
            &self.sec_places_anim,
            &self.sb_places_pill,
            nav_item_h,
            cx.listener(|this, _, _, cx| {
                this.sidebar_sections.places = !this.sidebar_sections.places;
                if this.sidebar_sections.places {
                    this.sec_places_anim.open();
                } else {
                    this.sec_places_anim.close();
                }
                cx.notify();
            }),
            place_rows,
        ));

        let sb_morph = self.sidebar_search_morph.value().clamp(0.0, 1.0);
        let search_r = r(17.0 - 9.0 * sb_morph, round);

        div()
            .id("pilot-sidebar")
            .w(px(width_px))
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(self.scheme.surface_container_low)
            .child(
                div()
                    .relative()
                    .left(px(width_px - full_w))
                    .w(px(full_w))
                    .h_full()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .p(px(10.0))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .h(px(34.0 * scale))
                                    .px(px(10.0))
                                    .rounded(search_r)
                                    .bg(self.scheme.surface_container_highest)
                                    .when(sb_morph > 0.05, |d| {
                                        d.border_1().border_color(self.scheme.primary)
                                    })
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        svg()
                                            .path(Icon::Search.path())
                                            .size(px(14.0 * scale))
                                            .text_color(self.scheme.on_surface_variant),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(self.sidebar_filter_input.clone()),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .flex()
                            .flex_col()
                            .child(content)
                            .child(crate::widgets::capture_scroll_overlay(cx.listener(
                                |this, ev: &gpui::ScrollEvent, _, cx| {
                                    let dy = match ev.delta {
                                        gpui::ScrollDelta::Lines(p) => p.y * 44.0,
                                        gpui::ScrollDelta::Pixels(p) => f32::from(p.y),
                                    };
                                    let max_y = f32::from(this.sidebar_scroll.max_offset().y).max(0.0);
                                    let cur_y = f32::from(this.sidebar_scroll.offset().y);
                                    let base = if this.sidebar_scroll_anim.is_running() {
                                        this.sidebar_scroll_target
                                    } else {
                                        cur_y
                                    };
                                    let next = (base + dy).clamp(-max_y, 0.0);
                                    this.sidebar_scroll_target = next;
                                    this.sidebar_scroll_anim = crate::motion::AnimTrack::from_to(
                                        cur_y,
                                        next,
                                        240,
                                        crate::motion::CurveKind::EmphasizedDecelerate,
                                    );
                                    cx.notify();
                                },
                            ))),
                    ),
            )
            .into_any_element()
    }

    #[expect(clippy::too_many_arguments, reason = "renders collapsible animated section with sliding pill")]
    fn sidebar_section(
        &self,
        id: &'static str,
        title: &'static str,
        icon: Icon,
        expanded: bool,
        anim: &crate::motion::AnimTrack,
        pill_state: &GroupPillState,
        item_h: f32,
        on_toggle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        children: Vec<AnyElement>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let scale = self.ui_scale();
        let hov_bg = state_hover(scheme.surface_container_low, scheme.on_surface);
        let p = anim.value().clamp(0.0, 1.0);
        let est_h = (children.len() as f32) * (item_h + 2.0);
        let pill_active = pill_state.active_idx.is_some();
        let pill_y = pill_state.y.value();
        let pill_h = if pill_state.h > 1.0 { pill_state.h } else { item_h };
        let c_top_cell = std::rc::Rc::clone(&pill_state.container_top);
        let items_bounds_map = std::rc::Rc::clone(&pill_state.item_bounds);
        let measured_children: Vec<AnyElement> = children
            .into_iter()
            .enumerate()
            .map(|(idx, ch)| {
                let map_w = std::rc::Rc::clone(&items_bounds_map);
                div()
                    .relative()
                    .w_full()
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                map_w.borrow_mut().insert(idx, bounds);
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .child(ch)
                    .into_any_element()
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id(id)
                    .h(px(32.0 * scale))
                    .px(px(10.0))
                    .rounded(r(10.0, round))
                    .hover(move |s| s.bg(hov_bg))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(on_toggle)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg()
                            .path(icon.path())
                            .size(px(15.0 * scale))
                            .text_color(scheme.on_surface_variant),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.5 * scale))
                            .text_color(scheme.on_surface_variant)
                            .child(title),
                    )
                    .child(
                        svg()
                            .path(Icon::ChevronRight.path())
                            .size(px(13.0 * scale))
                            .text_color(if expanded {
                                scheme.primary
                            } else {
                                scheme.on_surface_variant
                            })
                            .with_transformation(gpui::Transformation::rotate(gpui::radians(
                                p * std::f32::consts::FRAC_PI_2,
                            ))),
                    ),
            )
            .when(anim.is_visible(), |d| {
                let clip_h = (est_h * p).round().max(0.0);
                d.child(
                    div()
                        .overflow_hidden()
                        .h(px(clip_h))
                        .pl(px(14.0))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    canvas(
                                        move |bounds, _, _| {
                                            c_top_cell.set(f32::from(bounds.top()));
                                        },
                                        |_, (), _, _| {},
                                    )
                                    .absolute()
                                    .inset_0()
                                    .size_full(),
                                )
                                .when(pill_active, |inner| {
                                    let dot_stretch = (pill_state.vel.abs() * 0.022).clamp(0.0, 14.0);
                                    inner.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .top(px(pill_y))
                                            .h(px(pill_h))
                                            .rounded(r(999.0, round))
                                            .bg(scheme.secondary_container)
                                            .flex()
                                            .items_center()
                                            .child(
                                                div()
                                                    .ml(px(4.0))
                                                    .w(px(6.0))
                                                    .h(px(6.0 + dot_stretch))
                                                    .rounded(px(999.0))
                                                    .bg(scheme.primary),
                                            ),
                                    )
                                })
                                .children(measured_children),
                        ),
                )
            })
            .into_any_element()
    }

    #[expect(clippy::too_many_arguments, reason = "renders one sidebar item")]
    fn sidebar_nav_row(
        &self,
        id: (&'static str, u64),
        icon: Icon,
        icon_color: Hsla,
        label: String,
        loc: TabLocation,
        is_dir_hint: bool,
        active_pane: PaneId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let scale = self.ui_scale();
        let is_current = self
            .panes
            .get(&active_pane)
            .and_then(|p| p.active())
            .is_some_and(|t| t.location == loc);
        let fg = if is_current {
            scheme.on_secondary_container
        } else {
            scheme.on_surface
        };
        let hov_bg = state_hover(scheme.surface_container_low, scheme.on_surface);
        let loc_mid = loc.clone();
        let right_label = label.clone();
        let right_path = match &loc {
            TabLocation::Folder(p) => Some(p.clone()),
            TabLocation::ThisPc => None,
        };

        div()
            .id(id)
            .h(px(34.0 * scale))
            .px(px(12.0))
            .rounded(r(999.0, round))
            .when(!is_current, |d| d.hover(move |s| s.bg(hov_bg)))
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                if ev.modifiers().control {
                    this.open_in_new_tab(active_pane, loc.clone(), cx);
                } else {
                    this.navigate_pane(active_pane, loc.clone(), NavKind::New, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, _, _, cx| {
                    this.open_in_new_tab(active_pane, loc_mid.clone(), cx);
                    cx.stop_propagation();
                }),
            )
            .when_some(right_path, |d, rp| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        this.open_context_menu(
                            ev.position,
                            super::ContextMenuTarget::Entry {
                                pane_id: active_pane,
                                path: rp.clone(),
                                name: right_label.clone(),
                                is_dir: is_dir_hint,
                            },
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                )
            })
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(svg().path(icon.path()).size(px(16.0 * scale)).text_color(icon_color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(self.config.font_size))
                    .text_color(fg)
                    .child(label),
            )
            .into_any_element()
    }
}
