//! Collapsible Material 3 Quick Access sidebar with font-scaled sizing, outline hover,
//! animated section expand/collapse, and distinct semantic place icons.

use arke_core::NavKind;
use arke_core::format::format_size;
use arke_ui::assets::Icon;
use gpui::{
    AnyElement, Context, CursorStyle, Hsla, MouseButton, StatefulInteractiveElement, canvas, div,
    hsla, point, prelude::*, px, svg,
};

use super::{DragFilesPayload, HoverTip, PilotShell, SidebarRipple, can_drop_paths_into_dir};
use crate::layout::PaneId;
use crate::pane::TabLocation;
use crate::theme::{state_hover, with_alpha};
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

        let recents_toggle = cx.listener(|this, _, _, cx| {
            this.sidebar_sections.recents = !this.sidebar_sections.recents;
            if this.sidebar_sections.recents {
                this.sec_recents_anim.open();
            } else {
                this.sec_recents_anim.close();
            }
            cx.notify();
        });
        let recents_rows: Vec<AnyElement> = recents_items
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
            .collect();
        content = content.child(self.sidebar_section(
            "sec-recents",
            "最近访问",
            Icon::History,
            self.sidebar_sections.recents,
            &self.sec_recents_anim,
            nav_item_h,
            recents_toggle,
            recents_rows,
            cx,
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

        let bookmarks_toggle = cx.listener(|this, _, _, cx| {
            this.sidebar_sections.bookmarks = !this.sidebar_sections.bookmarks;
            if this.sidebar_sections.bookmarks {
                this.sec_bookmarks_anim.open();
            } else {
                this.sec_bookmarks_anim.close();
            }
            cx.notify();
        });
        let bookmark_rows: Vec<AnyElement> = bookmark_items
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
            .collect();
        content = content.child(self.sidebar_section(
            "sec-bookmarks",
            "书签",
            Icon::Pin,
            self.sidebar_sections.bookmarks,
            &self.sec_bookmarks_anim,
            nav_item_h,
            bookmarks_toggle,
            bookmark_rows,
            cx,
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
                let sb_bounds_w = std::rc::Rc::clone(&self.sidebar_row_bounds);
                let ripple_key = ("sb-drive", i as u64);

                let drive_root_drop_check = drive.root.clone();
                let drive_root_drop_int = drive.root.clone();
                let drive_root_drop_ext = drive.root.clone();

                div()
                    .id(ripple_key)
                    .relative()
                    .overflow_hidden()
                    .w_full()
                    .h(px(drive_item_h))
                    .px(px(10.0))
                    .rounded(r(12.0, round))
                    .border_1()
                    .border_color(with_alpha(scheme.surface_container_low, 0.0))
                    .hover(move |s| s.bg(hov_bg))
                    .cursor(CursorStyle::PointingHand)
                    .can_drop(move |any, _, _| {
                        if let Some(p) = any.downcast_ref::<DragFilesPayload>() {
                            can_drop_paths_into_dir(&p.paths(), &drive_root_drop_check)
                        } else if let Some(p) = any.downcast_ref::<gpui::ExternalPaths>() {
                            can_drop_paths_into_dir(p.paths(), &drive_root_drop_check)
                        } else {
                            false
                        }
                    })
                    .drag_over::<DragFilesPayload>(move |s, _, _, _| {
                        s.border_color(scheme.primary).bg(scheme.primary_container)
                    })
                    .on_drop(cx.listener(move |this, payload: &DragFilesPayload, window, cx| {
                        this.drop_files_into_dir(
                            payload.paths(),
                            drive_root_drop_int.clone(),
                            !window.modifiers().control,
                            cx,
                        );
                    }))
                    .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| {
                        s.border_color(scheme.primary).bg(scheme.primary_container)
                    })
                    .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, window, cx| {
                        this.drop_files_into_dir(
                            paths.paths().to_vec(),
                            drive_root_drop_ext.clone(),
                            window.modifiers().shift,
                            cx,
                        );
                    }))
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                bounds_map_w.borrow_mut().insert(i, bounds);
                                sb_bounds_w.borrow_mut().insert(ripple_key, bounds);
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .children(self.render_sidebar_ripples(ripple_key))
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
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            this.spawn_sidebar_ripple(ripple_key, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        this.dismiss_popups_and_blur(window, cx);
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

        let storage_toggle = cx.listener(|this, _, _, cx| {
            this.sidebar_sections.storage = !this.sidebar_sections.storage;
            if this.sidebar_sections.storage {
                this.sec_storage_anim.open();
            } else {
                this.sec_storage_anim.close();
            }
            cx.notify();
        });
        content = content.child(self.sidebar_section(
            "sec-storage",
            "存储设备",
            Icon::Drive,
            self.sidebar_sections.storage,
            &self.sec_storage_anim,
            drive_item_h,
            storage_toggle,
            drive_rows,
            cx,
        ));

        // 4. Places (header uses Folder icon; "此电脑" uses distinct blue Window/monitor icon)
        let place_rows: Vec<AnyElement> = self
            .places
            .iter()
            .filter(|p| matches_query(&p.name))
            .enumerate()
            .map(|(i, place)| {
                let loc = match &place.path {
                    Some(p) if p.to_str().is_some_and(crate::pane::is_trash_path_str) => {
                        TabLocation::Trash
                    }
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
                let is_dir_hint = place.path.as_ref().is_some_and(|p| {
                    !p.to_str().is_some_and(crate::pane::is_trash_path_str)
                });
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

        let places_toggle = cx.listener(|this, _, _, cx| {
            this.sidebar_sections.places = !this.sidebar_sections.places;
            if this.sidebar_sections.places {
                this.sec_places_anim.open();
            } else {
                this.sec_places_anim.close();
            }
            cx.notify();
        });
        content = content.child(self.sidebar_section(
            "sec-places",
            "常用位置",
            Icon::Folder,
            self.sidebar_sections.places,
            &self.sec_places_anim,
            nav_item_h,
            places_toggle,
            place_rows,
            cx,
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

    fn spawn_sidebar_ripple(
        &mut self,
        key: (&'static str, u64),
        pos: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if !crate::motion::animations_enabled() {
            return;
        }
        let (origin_x, origin_y, max_radius) =
            if let Some(b) = self.sidebar_row_bounds.borrow().get(&key).copied() {
                let w = f32::from(b.size.width).max(1.0);
                let h = f32::from(b.size.height).max(1.0);
                let ox = (f32::from(pos.x) - f32::from(b.left())).clamp(0.0, w);
                let oy = (f32::from(pos.y) - f32::from(b.top())).clamp(0.0, h);
                let dx = ox.max(w - ox);
                let dy = oy.max(h - oy);
                (ox, oy, (dx * dx + dy * dy).sqrt() + 8.0)
            } else {
                (110.0, 17.0, 140.0)
            };
        self.sidebar_ripples.push(SidebarRipple {
            key,
            origin_x,
            origin_y,
            max_radius,
            started_at: std::time::Instant::now(),
            duration_ms: 420,
        });
        if self.sidebar_ripples.len() > 8 {
            self.sidebar_ripples.remove(0);
        }
        cx.notify();
    }

    fn render_sidebar_ripples(&self, key: (&'static str, u64)) -> Vec<AnyElement> {
        let now = std::time::Instant::now();
        let base_alpha = if self.scheme.dark { 0.28 } else { 0.20 };
        self.sidebar_ripples
            .iter()
            .filter(|rip| rip.key == key)
            .map(|rip| {
                let elapsed = now.saturating_duration_since(rip.started_at).as_secs_f32();
                let t = (elapsed / (rip.duration_ms as f32 / 1000.0)).clamp(0.0, 1.0);
                let radius = 6.0 + (rip.max_radius - 6.0) * crate::motion::emphasized_decelerate(t);
                let alpha_env = if t < 0.12 {
                    t / 0.12
                } else {
                    (1.0 - (t - 0.12) / 0.88).powf(1.5)
                };
                let mut col = self.scheme.primary;
                col.a = (base_alpha * alpha_env).clamp(0.0, 0.35);
                div()
                    .absolute()
                    .left(px(rip.origin_x - radius))
                    .top(px(rip.origin_y - radius))
                    .w(px(radius * 2.0))
                    .h(px(radius * 2.0))
                    .rounded(px(9999.0))
                    .bg(col)
                    .into_any_element()
            })
            .collect()
    }

    #[expect(clippy::too_many_arguments, reason = "renders collapsible animated section")]
    fn sidebar_section(
        &self,
        id: &'static str,
        title: &'static str,
        icon: Icon,
        expanded: bool,
        anim: &crate::motion::AnimTrack,
        item_h: f32,
        on_toggle: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
        children: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let round = self.config.round_corners;
        let scheme = self.scheme;
        let scale = self.ui_scale();
        let hov_bg = state_hover(scheme.surface_container_low, scheme.on_surface);
        let p = anim.value().clamp(0.0, 1.0);
        let est_h = (children.len() as f32) * (item_h + 2.0);
        let header_key = (id, 0_u64);
        let header_bounds_w = std::rc::Rc::clone(&self.sidebar_row_bounds);

        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .id(id)
                    .relative()
                    .overflow_hidden()
                    .h(px(32.0 * scale))
                    .px(px(10.0))
                    .rounded(r(10.0, round))
                    .hover(move |s| s.bg(hov_bg))
                    .cursor(CursorStyle::PointingHand)
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                header_bounds_w.borrow_mut().insert(header_key, bounds);
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .children(self.render_sidebar_ripples(header_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            this.spawn_sidebar_ripple(header_key, ev.position, cx);
                            cx.stop_propagation();
                        }),
                    )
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
                                .children(children),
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
        let fg = scheme.on_surface;
        let hov_bg = state_hover(scheme.surface_container_low, scheme.on_surface);
        let loc_mid = loc.clone();
        let right_label = label.clone();
        let right_path = match &loc {
            TabLocation::Folder(p) => Some(p.clone()),
            TabLocation::ThisPc | TabLocation::Trash => None,
        };
        let drop_folder = match &loc {
            TabLocation::Folder(p) if is_dir_hint => Some(p.clone()),
            _ => None,
        };
        let is_trash_drop = matches!(&loc, TabLocation::Trash);
        let row_bounds_w = std::rc::Rc::clone(&self.sidebar_row_bounds);

        div()
            .id(id)
            .relative()
            .overflow_hidden()
            .h(px(34.0 * scale))
            .px(px(12.0))
            .rounded(r(999.0, round))
            .border_1()
            .border_color(with_alpha(scheme.surface_container_low, 0.0))
            .hover(move |s| s.bg(hov_bg))
            .cursor(CursorStyle::PointingHand)
            .when_some(drop_folder, |d, dest| {
                let dest_check = dest.clone();
                let dest_int = dest.clone();
                let dest_ext = dest;
                d.can_drop(move |any, _, _| {
                    if let Some(p) = any.downcast_ref::<DragFilesPayload>() {
                        can_drop_paths_into_dir(&p.paths(), &dest_check)
                    } else if let Some(p) = any.downcast_ref::<gpui::ExternalPaths>() {
                        can_drop_paths_into_dir(p.paths(), &dest_check)
                    } else {
                        false
                    }
                })
                .drag_over::<DragFilesPayload>(move |s, _, _, _| {
                    s.border_color(scheme.primary).bg(scheme.primary_container)
                })
                .on_drop(cx.listener(move |this, payload: &DragFilesPayload, window, cx| {
                    this.drop_files_into_dir(
                        payload.paths(),
                        dest_int.clone(),
                        !window.modifiers().control,
                        cx,
                    );
                }))
                .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| {
                    s.border_color(scheme.primary).bg(scheme.primary_container)
                })
                .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, window, cx| {
                    this.drop_files_into_dir(
                        paths.paths().to_vec(),
                        dest_ext.clone(),
                        window.modifiers().shift,
                        cx,
                    );
                }))
            })
            .when(is_trash_drop, |d| {
                d.drag_over::<DragFilesPayload>(move |s, _, _, _| {
                    s.border_color(scheme.error).bg(scheme.error_container)
                })
                .on_drop(cx.listener(|this, payload: &DragFilesPayload, _, cx| {
                    this.trash_paths(payload.paths(), cx);
                }))
            })
            .child(
                canvas(
                    move |bounds, _, _| {
                        row_bounds_w.borrow_mut().insert(id, bounds);
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .children(self.render_sidebar_ripples(id))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.spawn_sidebar_ripple(id, ev.position, cx);
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                this.dismiss_popups_and_blur(window, cx);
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
