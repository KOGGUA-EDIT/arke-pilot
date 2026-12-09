//! Material Design 3 dynamic color theme engine with seed color generation and per-role overrides.

use gpui::{Hsla, hsla};
use serde::{Deserialize, Serialize};

/// Optional per-role RGB (`0xRRGGBB`) overrides on top of the generated M3 scheme.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorOverrides {
    /// Override for `primary`.
    pub primary: Option<u32>,
    /// Override for `surface`.
    pub surface: Option<u32>,
    /// Override for `surface_container`.
    pub surface_container: Option<u32>,
    /// Override for `on_surface`.
    pub on_surface: Option<u32>,
    /// Override for `primary_container`.
    pub primary_container: Option<u32>,
}

impl ColorOverrides {
    /// Returns true if no overrides are set.
    pub fn is_empty(&self) -> bool {
        self.primary.is_none()
            && self.surface.is_none()
            && self.surface_container.is_none()
            && self.on_surface.is_none()
            && self.primary_container.is_none()
    }
}

/// A built-in theme preset.
#[derive(Clone, Copy, Debug)]
pub struct ThemePreset {
    /// Stable preset identifier.
    pub id: &'static str,
    /// Human-readable Chinese name.
    pub name: &'static str,
    /// Whether this preset uses dark mode.
    pub dark: bool,
    /// Seed RGB color (`0xRRGGBB`).
    pub seed_rgb: u32,
}

/// Built-in Material 3 presets (defaulting to Voidstar cyan-blue dark).
pub const PRESETS: &[ThemePreset] = &[
    ThemePreset {
        id: "voidstar",
        name: "Voidstar 青蓝",
        dark: true,
        seed_rgb: 0x0095D5,
    },
    ThemePreset {
        id: "material-indigo",
        name: "Material 靛蓝",
        dark: true,
        seed_rgb: 0x6750A4,
    },
    ThemePreset {
        id: "emerald",
        name: "翡翠森林",
        dark: true,
        seed_rgb: 0x2E9E6B,
    },
    ThemePreset {
        id: "terracotta",
        name: "赤陶暖橙",
        dark: true,
        seed_rgb: 0xD96B38,
    },
    ThemePreset {
        id: "violet",
        name: "午夜紫罗兰",
        dark: true,
        seed_rgb: 0x9B6BFF,
    },
    ThemePreset {
        id: "daylight",
        name: "晨光浅色",
        dark: false,
        seed_rgb: 0x006C9A,
    },
];

/// Complete Material Design 3 semantic color scheme.
#[derive(Clone, Copy, Debug)]
pub struct M3Scheme {
    /// Whether dark mode is active.
    pub dark: bool,
    /// Primary accent color.
    pub primary: Hsla,
    /// Text/icon color on `primary`.
    pub on_primary: Hsla,
    /// Tonal container for primary selection / active elements.
    pub primary_container: Hsla,
    /// Text/icon color on `primary_container`.
    pub on_primary_container: Hsla,
    /// Secondary accent color.
    pub secondary: Hsla,
    /// Secondary tonal container (pills, active nav rail).
    pub secondary_container: Hsla,
    /// Text/icon color on `secondary_container`.
    pub on_secondary_container: Hsla,
    /// Tertiary accent color.
    pub tertiary: Hsla,
    /// Base canvas surface.
    pub surface: Hsla,
    /// Lowest container level (titlebar / deep backdrop).
    pub surface_container_lowest: Hsla,
    /// Low container level (sidebar).
    pub surface_container_low: Hsla,
    /// Default container level (cards, grouped rows).
    pub surface_container: Hsla,
    /// High container level (menus, floating panels, popups).
    pub surface_container_high: Hsla,
    /// Highest container level (filled inputs, switch track off, slider track).
    pub surface_container_highest: Hsla,
    /// Primary foreground text color.
    pub on_surface: Hsla,
    /// Secondary / muted foreground text color.
    pub on_surface_variant: Hsla,
    /// Prominent outline (only for focus rings / switch off border).
    pub outline: Hsla,
    /// Subtle outline variant.
    pub outline_variant: Hsla,
    /// Error / high-usage danger color.
    pub error: Hsla,
    /// Foreground on `error`.
    pub on_error: Hsla,
    /// Error container background.
    pub error_container: Hsla,
    /// Foreground on `error_container`.
    pub on_error_container: Hsla,
    /// Subtle alternating row fill.
    pub row_alt: Hsla,
}

impl M3Scheme {
    /// Generates a full M3 color scheme from `dark`, `seed_rgb`, `surface_depth` (`0.0..=1.0`), and optional `overrides`.
    pub fn from_config(
        dark: bool,
        seed_rgb: u32,
        surface_depth: f32,
        overrides: &ColorOverrides,
    ) -> Self {
        let (h, s, _) = rgb_to_hsl(seed_rgb);
        let sat = s.clamp(0.25, 0.90);
        let neutral_sat = (sat * 0.14).clamp(0.03, 0.08);
        let sec_h = (h + 0.04) % 1.0;
        let ter_h = (h + 0.16) % 1.0;
        let d = surface_depth.clamp(0.0, 1.0);
        let lerp_l = |a: f32, b: f32| a + (b - a) * d;

        let mut scheme = if dark {
            let lowest_l = lerp_l(0.06, 0.0);
            let surf_l = lerp_l(0.09, 0.025);
            let low_l = lerp_l(0.11, 0.045);
            let cont_l = lerp_l(0.135, 0.07);
            let high_l = lerp_l(0.17, 0.10);
            let highest_l = lerp_l(0.21, 0.14);
            let alt_l = lerp_l(0.115, 0.045);
            Self {
                dark: true,
                primary: hsla(h, sat.min(0.88), 0.56, 1.0),
                on_primary: hsla(h, 0.30, 0.10, 1.0),
                primary_container: hsla(h, (sat * 0.65).clamp(0.20, 0.72), 0.24, 1.0),
                on_primary_container: hsla(h, 0.85, 0.88, 1.0),
                secondary: hsla(sec_h, (sat * 0.55).clamp(0.18, 0.60), 0.68, 1.0),
                secondary_container: hsla(sec_h, (sat * 0.38).clamp(0.12, 0.42), 0.26, 1.0),
                on_secondary_container: hsla(sec_h, 0.75, 0.88, 1.0),
                tertiary: hsla(ter_h, 0.65, 0.70, 1.0),
                surface: hsla(h, neutral_sat, surf_l, 1.0),
                surface_container_lowest: hsla(h, neutral_sat * (1.0 - d), lowest_l, 1.0),
                surface_container_low: hsla(h, neutral_sat, low_l, 1.0),
                surface_container: hsla(h, neutral_sat, cont_l, 1.0),
                surface_container_high: hsla(h, neutral_sat, high_l, 1.0),
                surface_container_highest: hsla(h, neutral_sat, highest_l, 1.0),
                on_surface: hsla(h, 0.08, 0.91, 1.0),
                on_surface_variant: hsla(h, 0.08, 0.68, 1.0),
                outline: hsla(h, 0.08, 0.45, 1.0),
                outline_variant: hsla(h, 0.06, 0.26, 1.0),
                error: hsla(0.0, 0.84, 0.66, 1.0),
                on_error: hsla(0.0, 0.40, 0.12, 1.0),
                error_container: hsla(0.0, 0.55, 0.24, 1.0),
                on_error_container: hsla(0.0, 0.90, 0.88, 1.0),
                row_alt: hsla(h, neutral_sat, alt_l, 1.0),
            }
        } else {
            let delta = 0.04 * d;
            Self {
                dark: false,
                primary: hsla(h, sat.min(0.88), 0.40, 1.0),
                on_primary: hsla(h, 0.15, 0.98, 1.0),
                primary_container: hsla(h, (sat * 0.78).clamp(0.28, 0.82), 0.88, 1.0),
                on_primary_container: hsla(h, 0.75, 0.18, 1.0),
                secondary: hsla(sec_h, (sat * 0.48).clamp(0.18, 0.55), 0.42, 1.0),
                secondary_container: hsla(sec_h, (sat * 0.40).clamp(0.14, 0.50), 0.88, 1.0),
                on_secondary_container: hsla(sec_h, 0.60, 0.18, 1.0),
                tertiary: hsla(ter_h, 0.58, 0.45, 1.0),
                surface: hsla(h, neutral_sat, 0.96 - delta, 1.0),
                surface_container_lowest: hsla(h, neutral_sat * 0.5, 0.99 - delta, 1.0),
                surface_container_low: hsla(h, neutral_sat, 0.94 - delta, 1.0),
                surface_container: hsla(h, neutral_sat, 0.915 - delta, 1.0),
                surface_container_high: hsla(h, neutral_sat, 0.885 - delta, 1.0),
                surface_container_highest: hsla(h, neutral_sat, 0.85 - delta, 1.0),
                on_surface: hsla(h, 0.10, 0.12, 1.0),
                on_surface_variant: hsla(h, 0.08, 0.36, 1.0),
                outline: hsla(h, 0.08, 0.48, 1.0),
                outline_variant: hsla(h, 0.06, 0.76, 1.0),
                error: hsla(0.0, 0.72, 0.46, 1.0),
                on_error: hsla(0.0, 0.15, 0.98, 1.0),
                error_container: hsla(0.0, 0.82, 0.90, 1.0),
                on_error_container: hsla(0.0, 0.70, 0.20, 1.0),
                row_alt: hsla(h, neutral_sat, 0.935 - delta, 1.0),
            }
        };

        if let Some(p) = overrides.primary {
            scheme.primary = rgb_to_hsla(p);
        }
        if let Some(s) = overrides.surface {
            scheme.surface = rgb_to_hsla(s);
        }
        if let Some(sc) = overrides.surface_container {
            scheme.surface_container = rgb_to_hsla(sc);
        }
        if let Some(os) = overrides.on_surface {
            scheme.on_surface = rgb_to_hsla(os);
        }
        if let Some(pc) = overrides.primary_container {
            scheme.primary_container = rgb_to_hsla(pc);
        }
        scheme
    }
}

/// Synchronizes `arke-ui` internal theme globals so embedded widgets like `TextInput` match.
pub fn sync_arke_ui(dark: bool, seed_rgb: u32) {
    arke_ui::theme::set_dark(dark);
    arke_ui::theme::set_accent(Some(seed_rgb));
}

/// Returns `c` with its alpha replaced by `alpha`.
pub fn with_alpha(mut c: Hsla, alpha: f32) -> Hsla {
    c.a = alpha.clamp(0.0, 1.0);
    c
}

/// Blends `overlay` over `base` at `alpha` (M3 state layer composition).
pub fn blend(base: Hsla, overlay: Hsla, alpha: f32) -> Hsla {
    let a = alpha.clamp(0.0, 1.0);
    let b_rgb = hsla_to_rgb_f(base);
    let o_rgb = hsla_to_rgb_f(overlay);
    let r = b_rgb.0 * (1.0 - a) + o_rgb.0 * a;
    let g = b_rgb.1 * (1.0 - a) + o_rgb.1 * a;
    let b = b_rgb.2 * (1.0 - a) + o_rgb.2 * a;
    rgb_f_to_hsla(r, g, b, base.a)
}

/// M3 hover state layer (8% `on` over `base`).
pub fn state_hover(base: Hsla, on: Hsla) -> Hsla {
    blend(base, on, 0.08)
}

/// M3 focus state layer (10% `on` over `base`).
pub fn state_focus(base: Hsla, on: Hsla) -> Hsla {
    blend(base, on, 0.10)
}

/// M3 pressed state layer (10% `on` over `base`).
pub fn state_pressed(base: Hsla, on: Hsla) -> Hsla {
    blend(base, on, 0.10)
}

/// M3 dragged state layer (16% `on` over `base`).
pub fn state_dragged(base: Hsla, on: Hsla) -> Hsla {
    blend(base, on, 0.16)
}

/// Converts a `0xRRGGBB` integer to `#RRGGBB` uppercase hex string.
pub fn rgb_to_hex(rgb: u32) -> String {
    format!("#{:06X}", rgb & 0x00FF_FFFF)
}

/// Parses `#RRGGBB` or `RRGGBB` into `0xRRGGBB`.
pub fn parse_hex(text: &str) -> Option<u32> {
    let s = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if s.len() != 6 {
        return None;
    }
    u32::from_str_radix(s, 16).ok()
}

/// Converts `0xRRGGBB` to normalized `(h, s, l)` in `[0.0, 1.0]`.
pub fn rgb_to_hsl(rgb: u32) -> (f32, f32, f32) {
    let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
    let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
    let b = (rgb & 0xFF) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = 0.5 * (max + min);
    let d = max - min;
    if d < 1e-5 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - r).abs() < 1e-5 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-5 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h.rem_euclid(1.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

/// Converts normalized `(h, s, l)` in `[0.0, 1.0]` to `0xRRGGBB`.
pub fn hsl_to_rgb(h: f32, s: f32, l: f32) -> u32 {
    let h = h.rem_euclid(1.0);
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let (r, g, b) = if s < 1e-5 {
        (l, l, l)
    } else {
        let q = if l < 0.5 {
            l * (1.0 + s)
        } else {
            l + s - l * s
        };
        let p = 2.0 * l - q;
        (
            hue_to_rgb(p, q, h + 1.0 / 3.0),
            hue_to_rgb(p, q, h),
            hue_to_rgb(p, q, h - 1.0 / 3.0),
        )
    };
    let ri = (r * 255.0).round().clamp(0.0, 255.0) as u32;
    let gi = (g * 255.0).round().clamp(0.0, 255.0) as u32;
    let bi = (b * 255.0).round().clamp(0.0, 255.0) as u32;
    (ri << 16) | (gi << 8) | bi
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

/// Converts `0xRRGGBB` to `Hsla`.
pub fn rgb_to_hsla(rgb: u32) -> Hsla {
    let (h, s, l) = rgb_to_hsl(rgb);
    hsla(h, s, l, 1.0)
}

/// Converts `Hsla` to `0xRRGGBB`.
pub fn hsla_to_rgb(c: Hsla) -> u32 {
    hsl_to_rgb(c.h, c.s, c.l)
}

fn hsla_to_rgb_f(c: Hsla) -> (f32, f32, f32) {
    let rgb = hsla_to_rgb(c);
    (
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
    )
}

fn rgb_f_to_hsla(r: f32, g: f32, b: f32, a: f32) -> Hsla {
    let ri = (r * 255.0).round().clamp(0.0, 255.0) as u32;
    let gi = (g * 255.0).round().clamp(0.0, 255.0) as u32;
    let bi = (b * 255.0).round().clamp(0.0, 255.0) as u32;
    let mut c = rgb_to_hsla((ri << 16) | (gi << 8) | bi);
    c.a = a;
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip() {
        assert_eq!(parse_hex("#0095D5"), Some(0x0095D5));
        assert_eq!(parse_hex("6750a4"), Some(0x6750A4));
        assert_eq!(parse_hex("bad"), None);
        assert_eq!(rgb_to_hex(0x0095D5), "#0095D5");
    }

    #[test]
    fn dark_and_light_contrast_and_overrides() {
        let dark = M3Scheme::from_config(true, 0x0095D5, 0.0, &ColorOverrides::default());
        assert!(dark.on_surface.l - dark.surface.l > 0.7);
        assert!(dark.surface_container_highest.l > dark.surface_container_lowest.l);

        let pure_black = M3Scheme::from_config(true, 0x0095D5, 1.0, &ColorOverrides::default());
        assert!(pure_black.surface_container_lowest.l <= 0.001);

        let light = M3Scheme::from_config(false, 0x006C9A, 0.0, &ColorOverrides::default());
        assert!(light.surface.l - light.on_surface.l > 0.7);

        let ov = ColorOverrides {
            primary: Some(0xFF5500),
            ..Default::default()
        };
        let custom = M3Scheme::from_config(true, 0x0095D5, 0.0, &ov);
        assert_eq!(hsla_to_rgb(custom.primary), 0xFF5500);
    }
}
