//! Material Design 3 widgets adhering to the borderless tonal hierarchy and segmented capsule specs.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::f32::consts::{FRAC_PI_2, TAU};
use std::hash::{Hash as _, Hasher as _};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use arke_core::Entry;
use arke_core::filetype::{FileKind, file_kind};
use arke_ui::assets::Icon;
use gpui::{
    AnyElement, Bounds, BoxShadow, CursorStyle, DispatchPhase, ElementId, HitboxBehavior, Hsla,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels,
    ScrollEvent, ScrollHandle, SharedString, StatefulInteractiveElement, Window, canvas, div,
    point, prelude::*, px, svg,
};

use crate::motion::{SpringSpec, SpringState, emphasized_decelerate};
use crate::theme::{M3Scheme, blend, state_hover, state_pressed, with_alpha};

/// Window-space anchor bounds recorded by trigger buttons for Container Transform popovers.
pub type AnchorBoundsMap = Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>;
/// Measured natural content heights for Container Transform popovers (prevents final-frame jump).
pub type MeasuredHeightsMap = Rc<RefCell<HashMap<String, f32>>>;

struct SwitchSpringEntry {
    pos: SpringState,
    size: SpringState,
    checked: bool,
}

thread_local! {
    static ACTIVE_SLIDER: Cell<Option<u64>> = const { Cell::new(None) };
    static ACTIVE_SLIDER_GEOM: Cell<(f32, f32)> = const { Cell::new((0.0, 1.0)) };
    static ACTIVE_SCROLLBAR: Cell<Option<u64>> = const { Cell::new(None) };
    static ACTIVE_SCROLLBAR_GEOM: Cell<(f32, f32)> = const { Cell::new((0.0, 1.0)) };
    static PRESSED_SWITCH: Cell<Option<u64>> = const { Cell::new(None) };
    static SWITCH_SPRINGS: RefCell<HashMap<u64, SwitchSpringEntry>> = RefCell::new(HashMap::new());
}

/// Steps all active M3 Switch position/size springs. Returns `true` if any switch is still animating.
pub fn tick_switch_springs(dt: f32) -> bool {
    let pressed = PRESSED_SWITCH.with(Cell::get);
    SWITCH_SPRINGS.with(|map| {
        let mut map = map.borrow_mut();
        let mut active = false;
        for (&key, entry) in map.iter_mut() {
            let base_size = if entry.checked { 24.0 } else { 16.0 };
            let target_size = if pressed == Some(key) { 28.0 } else { base_size };
            entry.size.set_target(target_size);
            active |= entry.pos.step(dt);
            active |= entry.size.step(dt);
        }
        active
    })
}

fn switch_spring_state(key: u64, checked: bool) -> (f32, f32, bool) {
    let pressed = PRESSED_SWITCH.with(Cell::get) == Some(key);
    let target_pos = if checked { 1.0 } else { 0.0 };
    let base_size = if checked { 24.0 } else { 16.0 };
    let target_size = if pressed { 28.0 } else { base_size };

    SWITCH_SPRINGS.with(|map| {
        let mut map = map.borrow_mut();
        let entry = map.entry(key).or_insert_with(|| SwitchSpringEntry {
            pos: SpringState::settled(target_pos, SpringSpec::SWITCH_POS),
            size: SpringState::settled(target_size, SpringSpec::SWITCH_SIZE),
            checked,
        });
        let changed = entry.checked != checked;
        entry.checked = checked;
        entry.pos.set_target(target_pos);
        entry.size.set_target(target_size);
        let moving = changed || entry.pos.is_running() || entry.size.is_running();
        (entry.pos.value(), entry.size.value(), moving)
    })
}

fn hash_id(id: &ElementId) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// Corner radius helper respecting the user's `round_corners` preference.
pub fn r(px_val: f32, round_corners: bool) -> Pixels {
    if round_corners {
        px(px_val)
    } else {
        px(2.0)
    }
}

/// Renders an M3 Switch (`56×32px` capsule track, `16px` off / `24px` on / `28px` pressed thumb)
/// driven by interruptible springs (`0.58/520` position bounce, `0.72/560` diameter).
pub fn m3_switch(
    id: impl Into<ElementId>,
    anim_t: f32,
    round_corners: bool,
    scheme: &M3Scheme,
    on_toggle: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let el_id: ElementId = id.into();
    let key = hash_id(&el_id);
    let checked = anim_t > 0.5;
    let (pos_raw, size_raw, moving) = switch_spring_state(key, checked);
    let t_color = pos_raw.clamp(0.0, 1.0);
    let pressed = PRESSED_SWITCH.with(Cell::get) == Some(key);

    // Track colors: off = surface_container_highest + 2px outline inner border; on = primary + soft glow
    let track_bg = blend(scheme.surface_container_highest, scheme.primary, t_color);
    let border_col = blend(scheme.outline, scheme.primary, t_color);
    let thumb_bg = blend(scheme.outline, scheme.on_primary, t_color);
    let thumb_size = size_raw.clamp(14.0, 30.0);
    // Off thumb center x=16px (left:8px for 16px), On thumb center x=40px (left:28px for 24px).
    // Leave pos_raw unclamped on position so the underdamped spring visibly bounces.
    let thumb_cx = 16.0 + 24.0 * pos_raw;
    let thumb_left = (thumb_cx - thumb_size * 0.5).clamp(2.0, 56.0 - 2.0 - thumb_size);
    let thumb_top = (32.0 - thumb_size) * 0.5;
    let track_r = r(999.0, round_corners);
    let hov_bg = state_hover(track_bg, if checked { scheme.on_primary } else { scheme.on_surface });
    let glow_alpha = (0.38 * t_color).clamp(0.0, 0.42);
    let primary_glow = scheme.primary;

    let mut track = div()
        .id(el_id)
        .relative()
        .flex_shrink_0()
        .w(px(56.0))
        .h(px(32.0))
        .rounded(track_r)
        .bg(track_bg)
        .border_2()
        .border_color(border_col)
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hov_bg))
        .on_click(move |ev, window, cx| {
            on_toggle(ev, window, cx);
            window.refresh();
        });

    if glow_alpha > 0.01 {
        track = track.shadow(vec![BoxShadow {
            color: with_alpha(primary_glow, glow_alpha),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(10.0),
            spread_radius: px(0.0),
            inset: false,
        }]);
    }

    let thumb_shadow_alpha = if pressed { 0.24 } else { 0.16 };

    track
        .child(
            canvas(
                move |_, window, _| {
                    if moving {
                        window.request_animation_frame();
                    }
                },
                move |bounds, (), window, _| {
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, _| {
                        if phase == DispatchPhase::Capture
                            && ev.button == MouseButton::Left
                            && bounds.contains(&ev.position)
                        {
                            PRESSED_SWITCH.with(|p| p.set(Some(key)));
                            window.refresh();
                        }
                    });
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, _| {
                        if phase == DispatchPhase::Capture
                            && ev.button == MouseButton::Left
                            && PRESSED_SWITCH.with(Cell::get) == Some(key)
                        {
                            PRESSED_SWITCH.with(|p| p.set(None));
                            window.refresh();
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .child(
            div()
                .absolute()
                // Compensate for the outer 2px border on the track (inner content box is 52×28).
                .left(px(thumb_left - 2.0))
                .top(px(thumb_top - 2.0))
                .w(px(thumb_size))
                .h(px(thumb_size))
                .rounded(track_r)
                .bg(thumb_bg)
                .shadow(vec![BoxShadow {
                    color: gpui::hsla(0.0, 0.0, 0.0, thumb_shadow_alpha * t_color),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(3.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .flex()
                .items_center()
                .justify_center()
                .when(t_color > 0.55, |d| {
                    let check_sz = (14.0 * ((t_color - 0.55) / 0.45).clamp(0.0, 1.0)).max(0.0);
                    d.child(
                        svg()
                            .path(Icon::Check.path())
                            .size(px(check_sz))
                            .text_color(scheme.primary),
                    )
                }),
        )
        .into_any_element()
}

/// Renders an interactive M3 Expressive horizontal slider (`value` in `0.0..=1.0`)
/// with thick segmented track, thumb gap, tall vertical handle, and persistent drag capture.
pub fn m3_slider(
    id: impl Into<ElementId>,
    value: f32,
    round_corners: bool,
    scheme: &M3Scheme,
    on_change: impl Fn(&f32, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let el_id: ElementId = id.into();
    let key = hash_id(&el_id);
    let v = value.clamp(0.0, 1.0);
    let track_r = r(999.0, round_corners);
    let inner_r = r(3.0, round_corners);
    let primary = scheme.primary;
    let track_bg = scheme.surface_container_highest;
    let on_change = Rc::new(on_change);

    div()
        .id(el_id)
        .relative()
        .h(px(28.0))
        .w_full()
        .flex()
        .items_center()
        .cursor(CursorStyle::PointingHand)
        .child(
            div()
                .w_full()
                .h(px(14.0))
                .flex()
                .items_center()
                .child(
                    div()
                        .h_full()
                        .w(gpui::relative(v))
                        .pr(px(4.5))
                        .child(
                            div()
                                .size_full()
                                .rounded_l(track_r)
                                .rounded_r(inner_r)
                                .bg(primary),
                        ),
                )
                .child(
                    div()
                        .h_full()
                        .flex_1()
                        .pl(px(4.5))
                        .child(
                            div()
                                .size_full()
                                .rounded_l(inner_r)
                                .rounded_r(track_r)
                                .bg(track_bg),
                        ),
                ),
        )
        .child(
            div()
                .absolute()
                .left(gpui::relative(v))
                .ml(px(-2.25))
                .w(px(4.5))
                .h(px(26.0))
                .rounded(track_r)
                .bg(primary)
                .shadow_sm(),
        )
        .child(
            canvas(
                move |bounds, _, _| bounds,
                move |bounds: Bounds<Pixels>, _, window, _| {
                    let left = f32::from(bounds.left());
                    let width = f32::from(bounds.size.width).max(1.0);
                    ACTIVE_SLIDER.with(|s| {
                        if s.get() == Some(key) {
                            ACTIVE_SLIDER_GEOM.with(|g| g.set((left, width)));
                        }
                    });

                    let cb_down = Rc::clone(&on_change);
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Bubble
                            && ev.button == MouseButton::Left
                            && bounds.contains(&ev.position)
                        {
                            ACTIVE_SLIDER.with(|s| s.set(Some(key)));
                            ACTIVE_SLIDER_GEOM.with(|g| g.set((left, width)));
                            let rel = ((f32::from(ev.position.x) - left) / width).clamp(0.0, 1.0);
                            cb_down(&rel, window, cx);
                            cx.stop_propagation();
                        }
                    });

                    let cb_move = Rc::clone(&on_change);
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == gpui::DispatchPhase::Bubble
                            && ev.pressed_button == Some(MouseButton::Left)
                            && ACTIVE_SLIDER.with(|s| s.get()) == Some(key)
                        {
                            let (l, w) = ACTIVE_SLIDER_GEOM.with(Cell::get);
                            let rel = ((f32::from(ev.position.x) - l) / w).clamp(0.0, 1.0);
                            cb_move(&rel, window, cx);
                        }
                    });

                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, _| {
                        if phase == gpui::DispatchPhase::Bubble
                            && ev.button == MouseButton::Left
                            && ACTIVE_SLIDER.with(|s| s.get()) == Some(key)
                        {
                            ACTIVE_SLIDER.with(|s| s.set(None));
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .into_any_element()
}

/// Solid opaque hover background tint paired with primary outline highlight.
pub fn hover_outline_bg(scheme: &M3Scheme) -> Hsla {
    blend(scheme.surface, scheme.primary, 0.14)
}

/// Clear three-bar hamburger icon for the top-left menu button.
pub fn hamburger_icon(size_px: f32, color: Hsla) -> AnyElement {
    let bar_w = size_px;
    let bar_h = (size_px * 0.14).max(1.8);
    let gap = (size_px * 0.22).max(2.5);
    div()
        .w(px(bar_w))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(gap))
        .child(div().w(px(bar_w)).h(px(bar_h)).rounded(px(2.0)).bg(color))
        .child(div().w(px(bar_w)).h(px(bar_h)).rounded(px(2.0)).bg(color))
        .child(div().w(px(bar_w)).h(px(bar_h)).rounded(px(2.0)).bg(color))
        .into_any_element()
}

/// Crisp Material-style window/workspace icon for the top-left workspace switcher.
pub fn workspace_window_icon(size_px: f32, color: Hsla) -> AnyElement {
    let w = size_px;
    let h = (size_px * 0.84).max(11.0);
    let top_h = (h * 0.28).max(3.0);
    div()
        .w(px(w))
        .h(px(h))
        .rounded(px(3.0))
        .border(px(1.5))
        .border_color(color)
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .h(px(top_h))
                .border_b(px(1.2))
                .border_color(color),
        )
        .child(
            div()
                .flex_1()
                .w_full()
                .flex()
                .child(
                    div()
                        .w(px((w * 0.36).max(4.0)))
                        .h_full()
                        .border_r(px(1.2))
                        .border_color(color),
                ),
        )
        .into_any_element()
}

/// Zero-layout anchor recorder attached inside a trigger button (`relative().child(...)`).
pub fn record_anchor_bounds(key: &'static str, store: AnchorBoundsMap) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(
            canvas(
                move |bounds, _, _| {
                    store.borrow_mut().insert(key, bounds);
                },
                |_, (), _, _| {},
            )
            .size_full(),
        )
        .into_any_element()
}

/// Zero-layout bounds recorder writing into a single `Cell<Option<Bounds<Pixels>>>`.
pub fn record_bounds_cell(cell: Rc<Cell<Option<Bounds<Pixels>>>>) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .child(
            canvas(
                move |bounds, _, _| {
                    cell.set(Some(bounds));
                },
                |_, (), _, _| {},
            )
            .size_full(),
        )
        .into_any_element()
}

/// Converts a GPUI `Bounds<Pixels>` to `(x, y, w, h)` in `f32`.
pub fn bounds_to_rect(b: Bounds<Pixels>) -> (f32, f32, f32, f32) {
    (
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

/// Converts a window-space `Bounds<Pixels>` into coordinates relative to `parent`.
pub fn bounds_to_local_rect(b: Bounds<Pixels>, parent: Bounds<Pixels>) -> (f32, f32, f32, f32) {
    (
        f32::from(b.origin.x - parent.origin.x),
        f32::from(b.origin.y - parent.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

/// Chooses whether to place a popover above or below its trigger to avoid viewport clipping.
pub fn place_popover_y(
    origin_top: f32,
    origin_bottom: f32,
    win_h: f32,
    target_h: f32,
) -> (f32, f32) {
    let gap = 8.0;
    let pad = 12.0;
    let space_above = (origin_top - gap - pad).max(0.0);
    let space_below = (win_h - origin_bottom - gap - pad).max(0.0);
    let place_below = space_below >= target_h.min(200.0) || space_below >= space_above;
    let max_h = if place_below {
        space_below
    } else {
        space_above
    }
    .max(120.0);
    let final_h = target_h.min(max_h);
    let top = if place_below {
        (origin_bottom + gap).min((win_h - pad - final_h).max(pad))
    } else {
        (origin_top - gap - final_h).max(pad)
    };
    (top, final_h)
}

/// Parameters for [`popover_transform_shell`].
pub struct PopoverTransformSpec {
    /// Key under which the natural content height is cached in `measured_heights`.
    pub measure_key: String,
    /// Measured natural heights cache shared across frames.
    pub measured_heights: MeasuredHeightsMap,
    /// Trigger rectangle `(ox, oy, ow, oh)` in the same coordinate space as `target_*`.
    pub origin: Option<(f32, f32, f32, f32)>,
    /// Starting surface color (blends into `target_bg` during the transform).
    pub origin_bg: Hsla,
    /// Final floating card X coordinate.
    pub target_x: f32,
    /// Final floating card Y coordinate.
    pub target_y: f32,
    /// Final floating card width.
    pub target_w: f32,
    /// Final floating card height (fallback or fixed height).
    pub target_h: f32,
    /// Final floating card background color.
    pub target_bg: Hsla,
    /// Spring progress from `SpringSpec::MODAL_TRANSFORM` (`1.0 / 680`).
    pub progress: f32,
    /// Respects user rounded corners preference (`12px -> 16px` when enabled).
    pub round_corners: bool,
    /// Optional subtle outline faded in with `progress`.
    pub border_color: Option<Hsla>,
    /// When `true`, keeps `.h(px(target_h))` locked even after settling (for fixed-height modals/menus).
    pub fixed_h: bool,
}

/// Popover Container Transform (`1.0/680` critically damped spring, `12px → 16px` corner morph,
/// surface color morph from trigger button, and delayed content fade `(p - 0.14) / 0.62`).
pub fn popover_transform_shell(spec: PopoverTransformSpec, content: AnyElement) -> AnyElement {
    let p = spec.progress.clamp(0.0, 1.0);
    let (ox, oy, ow, oh) = spec.origin.unwrap_or_else(|| {
        let fw = (spec.target_w * 0.24).clamp(48.0, 140.0);
        let fh = (spec.target_h * 0.18).clamp(32.0, 80.0);
        (
            spec.target_x + (spec.target_w - fw) * 0.5,
            spec.target_y + (spec.target_h - fh) * 0.5,
            fw,
            fh,
        )
    });
    let lerp = |a: f32, b: f32| a + (b - a) * p;
    let cur_x = lerp(ox, spec.target_x);
    let cur_y = lerp(oy, spec.target_y);
    let cur_w = lerp(ow, spec.target_w).max(24.0);
    let cur_h = lerp(oh, spec.target_h).max(24.0);
    let cur_r = r(12.0 + 4.0 * p, spec.round_corners);
    let shell_alpha = (p * 4.5).clamp(0.0, 1.0);
    let inner_alpha = ((p - 0.14) / 0.62).clamp(0.0, 1.0);
    let bg = blend(spec.origin_bg, spec.target_bg, (p * 2.2).clamp(0.0, 1.0));

    let mut shell = div()
        .absolute()
        .left(px(cur_x))
        .top(px(cur_y))
        .w(px(cur_w))
        .rounded(cur_r)
        .bg(bg)
        .shadow_lg()
        .opacity(shell_alpha)
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    if let Some(bc) = spec.border_color {
        shell = shell
            .border_1()
            .border_color(with_alpha(bc, (bc.a * p).clamp(0.0, 1.0)));
    }

    if p < 0.999 || spec.fixed_h {
        shell = shell.h(px(cur_h));
    }

    let measured_store = spec.measured_heights;
    let measure_key = spec.measure_key;

    shell
        .child(
            div()
                .relative()
                .w(px(spec.target_w))
                .when(spec.fixed_h, |d| d.h(px(spec.target_h)))
                .opacity(inner_alpha)
                .child(content)
                .child(
                    div().absolute().inset_0().child(
                        canvas(
                            move |bounds, _, _| {
                                let h = f32::from(bounds.size.height);
                                if h > 16.0 {
                                    measured_store
                                        .borrow_mut()
                                        .insert(measure_key.clone(), h);
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .size_full(),
                    ),
                ),
        )
        .into_any_element()
}

/// Direction a clipped drawer slides out from its trigger.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerDirection {
    /// Slides downward from below a top trigger.
    Down,
    /// Slides upward from above a bottom trigger.
    Up,
}

/// Legacy clipped drawer retained for reference (popovers now use `popover_transform_shell`).
#[allow(dead_code)]
pub fn drawer_shell(
    progress: f32,
    max_height: f32,
    dir: DrawerDirection,
    round_corners: bool,
    scheme: &M3Scheme,
    child: AnyElement,
) -> AnyElement {
    let p = progress.clamp(0.0, 1.0);
    let near = r(8.0, round_corners);
    let far = r(18.0, round_corners);

    let (tl, tr, bl, br, offset_y) = match dir {
        DrawerDirection::Down => (near, near, far, far, -max_height * (1.0 - p)),
        DrawerDirection::Up => (far, far, near, near, max_height * (1.0 - p)),
    };

    div()
        .overflow_hidden()
        .h(px((max_height * p).max(0.0)))
        .rounded_tl(tl)
        .rounded_tr(tr)
        .rounded_bl(bl)
        .rounded_br(br)
        .child(
            div()
                .relative()
                .top(px(offset_y))
                .rounded_tl(tl)
                .rounded_tr(tr)
                .rounded_bl(bl)
                .rounded_br(br)
                .bg(scheme.surface_container_high)
                .shadow_lg()
                .child(child),
        )
        .into_any_element()
}

/// Legacy clipped modal drawer retained for reference (modals now use `popover_transform_shell`).
#[allow(dead_code)]
pub fn modal_drawer_shell(
    progress: f32,
    max_height: f32,
    round_corners: bool,
    scheme: &M3Scheme,
    child: AnyElement,
) -> AnyElement {
    let p = progress.clamp(0.0, 1.0);
    let rad = r(24.0, round_corners);

    div()
        .overflow_hidden()
        .h(px((max_height * p).max(0.0)))
        .rounded(rad)
        .border_1()
        .border_color(scheme.outline_variant)
        .shadow_lg()
        .child(
            div()
                .relative()
                .top(px(-max_height * (1.0 - p)))
                .rounded(rad)
                .bg(scheme.surface_container_low)
                .child(child),
        )
        .into_any_element()
}

/// Interactive Material 3 vertical scrollbar bound to a GPUI `ScrollHandle`.
pub fn m3_scrollbar(
    id: impl Into<ElementId>,
    scroll_handle: ScrollHandle,
    round_corners: bool,
    scheme: &M3Scheme,
) -> AnyElement {
    let el_id: ElementId = id.into();
    let key = hash_id(&el_id);
    let max_y = f32::from(scroll_handle.max_offset().y);
    if max_y <= 1.0 {
        return div().into_any_element();
    }
    let cur_y = (-f32::from(scroll_handle.offset().y)).clamp(0.0, max_y);
    let frac = (cur_y / max_y).clamp(0.0, 1.0);
    let track_r = r(999.0, round_corners);
    let thumb_bg = scheme.outline;
    let thumb_hov = scheme.primary;
    let handle_drag = scroll_handle.clone();

    div()
        .id(el_id)
        .relative()
        .w(px(12.0))
        .h_full()
        .py(px(6.0))
        .px(px(3.0))
        .cursor(CursorStyle::PointingHand)
        .child(
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(gpui::relative(frac * 0.78))
                        .h(gpui::relative(0.22))
                        .min_h(px(28.0))
                        .rounded(track_r)
                        .bg(thumb_bg)
                        .hover(move |s| s.bg(thumb_hov)),
                ),
        )
        .child(
            canvas(
                move |bounds, _, _| bounds,
                move |bounds: Bounds<Pixels>, _, window, _| {
                    let top = f32::from(bounds.top());
                    let height = f32::from(bounds.size.height).max(1.0);
                    ACTIVE_SCROLLBAR.with(|s| {
                        if s.get() == Some(key) {
                            ACTIVE_SCROLLBAR_GEOM.with(|g| g.set((top, height)));
                        }
                    });

                    let sh_down = handle_drag.clone();
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                        if phase == gpui::DispatchPhase::Bubble
                            && ev.button == MouseButton::Left
                            && bounds.contains(&ev.position)
                        {
                            ACTIVE_SCROLLBAR.with(|s| s.set(Some(key)));
                            ACTIVE_SCROLLBAR_GEOM.with(|g| g.set((top, height)));
                            let rel = ((f32::from(ev.position.y) - top) / height).clamp(0.0, 1.0);
                            let max = f32::from(sh_down.max_offset().y).max(0.0);
                            let x = sh_down.offset().x;
                            sh_down.set_offset(point(x, px(-rel * max)));
                            cx.stop_propagation();
                        }
                    });

                    let sh_move = handle_drag.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, _| {
                        if phase == gpui::DispatchPhase::Bubble
                            && ev.pressed_button == Some(MouseButton::Left)
                            && ACTIVE_SCROLLBAR.with(|s| s.get()) == Some(key)
                        {
                            let (t, h) = ACTIVE_SCROLLBAR_GEOM.with(Cell::get);
                            let rel = ((f32::from(ev.position.y) - t) / h).clamp(0.0, 1.0);
                            let max = f32::from(sh_move.max_offset().y).max(0.0);
                            let x = sh_move.offset().x;
                            sh_move.set_offset(point(x, px(-rel * max)));
                        }
                    });

                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, _| {
                        if phase == gpui::DispatchPhase::Bubble
                            && ev.button == MouseButton::Left
                            && ACTIVE_SCROLLBAR.with(|s| s.get()) == Some(key)
                        {
                            ACTIVE_SCROLLBAR.with(|s| s.set(None));
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .into_any_element()
}

/// Renders an M3 icon button with tonal state layers (no outline).
pub fn m3_icon_button(
    id: impl Into<ElementId>,
    icon: Icon,
    active: bool,
    disabled: bool,
    round_corners: bool,
    scheme: &M3Scheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let base_bg = if active {
        scheme.secondary_container
    } else {
        with_alpha(scheme.surface, 0.0)
    };
    let fg = if disabled {
        with_alpha(scheme.on_surface_variant, 0.38)
    } else if active {
        scheme.on_secondary_container
    } else {
        scheme.on_surface_variant
    };

    let mut el = div()
        .id(id)
        .w(px(30.0))
        .h(px(30.0))
        .rounded(r(10.0, round_corners))
        .bg(base_bg)
        .flex()
        .items_center()
        .justify_center()
        .child(svg().path(icon.path()).size(px(15.0)).text_color(fg));

    if !disabled {
        let hov = state_hover(
            if active {
                scheme.secondary_container
            } else {
                scheme.surface_container_high
            },
            scheme.on_surface,
        );
        let prs = state_pressed(hov, scheme.on_surface);
        el = el
            .cursor(CursorStyle::PointingHand)
            .hover(move |s| s.bg(hov))
            .active(move |s| s.bg(prs))
            .on_click(move |ev, window, cx| on_click(ev, window, cx));
    }

    el.into_any_element()
}

/// Renders an M3 Filled or Tonal pill button.
pub fn m3_pill_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<Icon>,
    filled: bool,
    round_corners: bool,
    scheme: &M3Scheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let bg = if filled {
        scheme.primary
    } else {
        scheme.secondary_container
    };
    let fg = if filled {
        scheme.on_primary
    } else {
        scheme.on_secondary_container
    };
    let hov = state_hover(bg, fg);
    let prs = state_pressed(bg, fg);

    div()
        .id(id)
        .h(px(30.0))
        .px(px(12.0))
        .rounded(r(999.0, round_corners))
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.5))
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor(CursorStyle::PointingHand)
        .hover(move |s| s.bg(hov))
        .active(move |s| s.bg(prs).rounded(r(10.0, round_corners)))
        .on_click(move |ev, window, cx| on_click(ev, window, cx))
        .when_some(icon, |d, ic| {
            d.child(svg().path(ic.path()).size(px(14.0)).text_color(fg))
        })
        .child(label.into())
        .into_any_element()
}

/// Renders a segmented rounded-capsule list group (18px outer corners, 8px inner corners, 3px gap).
pub fn m3_segmented_group(
    title: impl Into<SharedString>,
    rows: Vec<AnyElement>,
    round_corners: bool,
    scheme: &M3Scheme,
) -> AnyElement {
    let len = rows.len();
    let outer = r(18.0, round_corners);
    let inner = r(8.0, round_corners);
    let card_bg = scheme.surface_container;

    let mut list = div().flex().flex_col().gap(px(3.0));
    for (idx, row) in rows.into_iter().enumerate() {
        let mut item = div().w_full().bg(card_bg).px(px(16.0)).py(px(12.0));
        if len <= 1 {
            item = item.rounded(outer);
        } else if idx == 0 {
            item = item
                .rounded_tl(outer)
                .rounded_tr(outer)
                .rounded_bl(inner)
                .rounded_br(inner);
        } else if idx + 1 >= len {
            item = item
                .rounded_tl(inner)
                .rounded_tr(inner)
                .rounded_bl(outer)
                .rounded_br(outer);
        } else {
            item = item.rounded(inner);
        }
        list = list.child(item.child(row));
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(13.0))
                .text_color(scheme.primary)
                .px(px(4.0))
                .child(title.into()),
        )
        .child(list)
        .into_any_element()
}

/// Renders a shortcut keycap badge (e.g. `Ctrl+T`).
pub fn m3_keycap(
    label: impl Into<SharedString>,
    round_corners: bool,
    scheme: &M3Scheme,
) -> AnyElement {
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(r(6.0, round_corners))
        .bg(scheme.surface_container_highest)
        .text_color(scheme.on_surface_variant)
        .text_size(px(11.0))
        .child(label.into())
        .into_any_element()
}

/// Renders a colored drive usage progress bar.
pub fn m3_drive_bar(
    used_pct: f32,
    height_px: f32,
    round_corners: bool,
    scheme: &M3Scheme,
    show_pct_text: bool,
) -> AnyElement {
    let pct = used_pct.clamp(0.0, 100.0);
    let fill_col = if pct >= 88.0 {
        scheme.error
    } else {
        scheme.primary
    };
    let bar_r = r(height_px * 0.5, round_corners);

    div()
        .relative()
        .w_full()
        .h(px(height_px))
        .rounded(bar_r)
        .bg(scheme.surface_container_highest)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(pct / 100.0))
                .rounded(bar_r)
                .bg(fill_col),
        )
        .when(show_pct_text, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .text_color(scheme.on_primary)
                    .child(format!("{pct:.1}%")),
            )
        })
        .into_any_element()
}

/// Renders a layered M3 folder or file-type icon using `arke-ui`'s SVG assets.
pub fn m3_file_icon(entry: &Entry, size_px: f32, scheme: &M3Scheme) -> AnyElement {
    if entry.is_dir_like() {
        let folder_back = if scheme.dark {
            gpui::hsla(0.115, 0.78, 0.50, 1.0)
        } else {
            gpui::hsla(0.115, 0.85, 0.45, 1.0)
        };
        let folder_front = if scheme.dark {
            gpui::hsla(0.125, 0.90, 0.62, 1.0)
        } else {
            gpui::hsla(0.125, 0.92, 0.56, 1.0)
        };
        return div()
            .relative()
            .w(px(size_px))
            .h(px(size_px))
            .flex_shrink_0()
            .child(
                svg()
                    .path(Icon::FolderBack.path())
                    .size(px(size_px))
                    .text_color(folder_back)
                    .absolute()
                    .inset_0(),
            )
            .child(
                svg()
                    .path(Icon::FolderFront.path())
                    .size(px(size_px))
                    .text_color(folder_front)
                    .absolute()
                    .inset_0(),
            )
            .into_any_element();
    }

    let (glyph, tint): (Option<Icon>, Hsla) = match file_kind(entry) {
        FileKind::Image => (Some(Icon::FtImage), gpui::hsla(0.75, 0.70, 0.65, 1.0)),
        FileKind::Video => (Some(Icon::FtVideo), gpui::hsla(0.92, 0.75, 0.62, 1.0)),
        FileKind::Audio => (Some(Icon::FtAudio), gpui::hsla(0.08, 0.80, 0.60, 1.0)),
        FileKind::Archive => (Some(Icon::FtArchive), gpui::hsla(0.12, 0.75, 0.56, 1.0)),
        FileKind::Code => (Some(Icon::FtCode), scheme.primary),
        FileKind::Text => (Some(Icon::FtText), scheme.on_surface_variant),
        FileKind::Pdf => (Some(Icon::FtPdf), scheme.error),
        FileKind::Document => (Some(Icon::FtDoc), gpui::hsla(0.58, 0.78, 0.60, 1.0)),
        FileKind::Spreadsheet => (Some(Icon::FtSheet), gpui::hsla(0.38, 0.72, 0.52, 1.0)),
        FileKind::Presentation => (Some(Icon::FtSlides), gpui::hsla(0.06, 0.80, 0.58, 1.0)),
        FileKind::Executable => (Some(Icon::FtApp), scheme.tertiary),
        FileKind::Shortcut => (Some(Icon::FtShortcut), scheme.secondary),
        FileKind::Font => (Some(Icon::FtFont), scheme.on_surface_variant),
        FileKind::DiskImage => (Some(Icon::FtDisk), scheme.secondary),
        FileKind::Other | FileKind::Folder => (None, scheme.on_surface_variant),
    };

    div()
        .relative()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .child(
            svg()
                .path(Icon::PageFill.path())
                .size(px(size_px))
                .text_color(scheme.surface_container_highest)
                .absolute()
                .inset_0(),
        )
        .child(
            svg()
                .path(Icon::PageLine.path())
                .size(px(size_px))
                .text_color(scheme.on_surface_variant)
                .absolute()
                .inset_0(),
        )
        .when_some(glyph, |d, g| {
            d.child(
                svg()
                    .path(g.path())
                    .size(px(size_px))
                    .text_color(tint)
                    .absolute()
                    .inset_0(),
            )
        })
        .into_any_element()
}

fn petal_preset_radius(idx: usize, theta: f32) -> f32 {
    match idx {
        0 => 0.94 + 0.20 * (theta * 4.0).cos(), // 4-petal clover
        1 => 0.96 + 0.09 * (theta * 5.0).cos(), // rounded pentagon
        2 => {
            // Pill
            let (c, s) = (theta.cos(), theta.sin());
            1.0 / (c * c / 1.39 + s * s / 0.52).sqrt().max(0.2)
        }
        3 => 0.95 + 0.14 * (theta * 6.0).cos(), // 6-petal soft flower
        _ => {
            // Soft tilted oval
            let a = theta - 0.45;
            1.0 / (a.cos().powi(2) / 1.25 + a.sin().powi(2) / 0.67).sqrt().max(0.2)
        }
    }
}

/// Material 3 Expressive 5-shape low-petal loading indicator (`personal-rust-spec.md` §7).
pub fn m3_petal_loader(size_px: f32, color: Hsla) -> AnyElement {
    static START: OnceLock<Instant> = OnceLock::new();
    let t0 = *START.get_or_init(Instant::now);

    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, (), window, _| {
                    let rel = t0.elapsed().as_secs_f32();
                    let cycle = rel / 0.65;
                    let base_idx = cycle.floor();
                    let frac = (cycle - base_idx).clamp(0.0, 1.0);
                    let local_t = emphasized_decelerate(frac);
                    let idx0 = (base_idx as usize) % 5;
                    let idx1 = (idx0 + 1) % 5;
                    let rot = rel * 0.45 + (base_idx + local_t) * FRAC_PI_2;
                    let center = bounds.center();
                    let base_r = size_px * 0.42;

                    let steps = 64usize;
                    let mut builder = PathBuilder::fill();
                    for i in 0..steps {
                        let theta = (i as f32 / steps as f32) * TAU;
                        let r0 = petal_preset_radius(idx0, theta);
                        let r1 = petal_preset_radius(idx1, theta);
                        let rad = base_r * (r0 + (r1 - r0) * local_t);
                        let a = theta + rot;
                        let pt = point(center.x + px(a.cos() * rad), center.y + px(a.sin() * rad));
                        if i == 0 {
                            builder.move_to(pt);
                        } else {
                            builder.line_to(pt);
                        }
                    }
                    builder.close();
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color);
                    }
                    window.request_animation_frame();
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Capture-phase scroll interceptor that overrides GPUI's instant bubble-phase scroll jump
/// while respecting `.occlude()` hitboxes on modal/popup overlays.
pub fn capture_scroll_overlay(
    on_scroll: impl Fn(&ScrollEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let handler = Rc::new(on_scroll);
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let cb = Rc::clone(&handler);
            window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && hitbox.should_handle_scroll(window) {
                    cb(ev, window, cx);
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}
