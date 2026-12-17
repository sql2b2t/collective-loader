use crate::config::Properties;
use egui::{style::ScrollStyle, Color32, Stroke, Style, Visuals};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemePalette {
    pub background: [u8; 3],
    pub surface: [u8; 3],
    pub accent: [u8; 3],
    pub text: [u8; 3],
}

pub const PINK: &str = "Розовая MD3";
pub const CUSTOM: &str = "Своя тема";
pub const SCENE: &str = "По пейзажу";

pub const BUILT_IN_THEMES: &[(&str, &str, &str, &str, &str)] = &[
    (PINK, "#1b1921", "#28242e", "#ebb6e3", "#fcf5fa"),
    ("Тёмная", "#111318", "#1c1f26", "#a9c7ff", "#e2e7f0"),
    ("Сакура", "#21161c", "#302129", "#ffb1c8", "#ffecf1"),
    ("Лаванда", "#15121c", "#221e2c", "#cfbcff", "#ece6f4"),
    ("Ирис", "#12131e", "#1f2030", "#bdc2ff", "#e5e5f5"),
    ("Океан", "#0f141c", "#1b2633", "#9ecaff", "#e0e8f5"),
    ("Лёд", "#0d161b", "#192830", "#8fd3ee", "#dcecf3"),
    ("Бирюза", "#0e1716", "#1b2b29", "#83d5c6", "#dceee9"),
    ("Мята", "#101713", "#1d2b22", "#9bd5aa", "#e0eddf"),
    ("Лес", "#13170e", "#252c1d", "#b2ce8e", "#e5ecd9"),
    ("Лайм", "#16170d", "#2a2c1c", "#c9cf83", "#eaeed5"),
    ("Мёд", "#1b160c", "#302819", "#e9c46b", "#f3e8cf"),
    ("Персик", "#1d140f", "#33251e", "#ffb68c", "#f9e3d6"),
    ("Коралл", "#1e1212", "#342222", "#ffb4a8", "#f8e2df"),
    ("Роза", "#1c1218", "#30212a", "#eeb4d2", "#f4e2ec"),
];

pub fn theme_names() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = BUILT_IN_THEMES.iter().map(|t| t.0).collect();
    v.push(SCENE);
    v.push(CUSTOM);
    v
}

pub fn selected_theme(props: &Properties) -> String {
    let raw = props.get("theme", PINK);
    if theme_names().contains(&raw.as_str()) {
        raw
    } else {
        PINK.to_string()
    }
}

pub fn palette_from_props(props: &Properties) -> ThemePalette {
    let sel = selected_theme(props);
    if sel == SCENE {
        let (bg, sf, ac, tx) = match props.get("sceneWorld", "sakura").as_str() {
            "bg1" => ("#101a18", "#1c2a26", "#dbb8d5", "#f2e7f0"),
            "bg2" => ("#211713", "#30231d", "#ffc49a", "#fff0e5"),
            "bg3" => ("#171622", "#262434", "#d2c1ff", "#f1ecff"),
            "bg4" => ("#121b20", "#202c31", "#a4d5dc", "#e5f1f2"),
            _ => ("#21161c", "#302129", "#ffb1c8", "#ffecf1"),
        };
        return ThemePalette {
            background: parse_hex(bg).unwrap(),
            surface: parse_hex(sf).unwrap(),
            accent: parse_hex(ac).unwrap(),
            text: parse_hex(tx).unwrap(),
        };
    }
    if let Some((_, bg, sf, ac, tx)) = BUILT_IN_THEMES.iter().find(|t| t.0 == sel) {
        return ThemePalette {
            background: parse_hex(bg).unwrap(),
            surface: parse_hex(sf).unwrap(),
            accent: parse_hex(ac).unwrap(),
            text: parse_hex(tx).unwrap(),
        };
    }
    ThemePalette {
        background: props
            .get_opt("theme.background")
            .and_then(parse_hex)
            .unwrap_or_else(|| parse_hex("#171319").unwrap()),
        surface: props
            .get_opt("theme.surface")
            .and_then(parse_hex)
            .unwrap_or_else(|| parse_hex("#241e25").unwrap()),
        accent: props
            .get_opt("theme.accent")
            .and_then(parse_hex)
            .unwrap_or_else(|| parse_hex("#f4b3ce").unwrap()),
        text: props
            .get_opt("theme.text")
            .and_then(parse_hex)
            .unwrap_or_else(|| parse_hex("#f6eaf0").unwrap()),
    }
}

/// Sample a small grid so the cost is independent of the source resolution.
/// A circular hue histogram avoids picking a near-grey average of opposing colours.
pub fn from_image(image: &egui::ColorImage) -> ThemePalette {
    let mut hues = [0.0_f32; 24];
    let [width, height] = image.size;
    for y in (0..height).step_by((height / 40).max(1)) {
        for x in (0..width).step_by((width / 64).max(1)) {
            let pixel = image[(x, y)];
            if pixel.a() < 96 {
                continue;
            }
            let hsv = egui::ecolor::Hsva::from(pixel);
            if hsv.v < 0.02 || hsv.s < 0.08 {
                continue;
            }
            let bin = hsv.h.rem_euclid(1.) * 24.;
            let index = bin as usize % 24;
            let weight = hsv.s * hsv.v.sqrt();
            hues[index] += (1. - bin.fract()) * weight;
            hues[(index + 1) % 24] += bin.fract() * weight;
        }
    }
    let score = |i: usize| hues[i] + 0.65 * (hues[(i + 23) % 24] + hues[(i + 1) % 24]);
    let index = (0..24)
        .max_by(|a, b| score(*a).total_cmp(&score(*b)))
        .unwrap_or(0);
    let rgb = if hues[index] > 0. {
        let c = Color32::from(egui::ecolor::Hsva::new(index as f32 / 24., 0.87, 1., 1.));
        [c.r(), c.g(), c.b()]
    } else {
        [193, 201, 218]
    };
    ThemePalette {
        background: mix_rgb([9, 10, 14], rgb, 0.065),
        surface: mix_rgb([21, 22, 26], rgb, 0.105),
        accent: mix_rgb(rgb, [255, 255, 255], 0.46),
        text: mix_rgb([250, 249, 252], rgb, 0.09),
    }
}

pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let hex = s.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some([r, g, b])
}

pub fn to_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

pub fn rgb_color(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

pub fn color_to_vec3(c: Color32) -> [f32; 3] {
    [
        c.r() as f32 / 255.0,
        c.g() as f32 / 255.0,
        c.b() as f32 / 255.0,
    ]
}

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t).round() as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t).round() as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t).round() as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t).round() as u8,
    )
}

pub fn mix_rgb(a: [u8; 3], b: [u8; 3], amount: f32) -> [u8; 3] {
    let t = amount.clamp(0.0, 1.0);
    [
        (a[0] as f32 * (1.0 - t) + b[0] as f32 * t).round() as u8,
        (a[1] as f32 * (1.0 - t) + b[1] as f32 * t).round() as u8,
        (a[2] as f32 * (1.0 - t) + b[2] as f32 * t).round() as u8,
    ]
}

pub fn mix(a: [u8; 3], b: [u8; 3], amount: f32) -> Color32 {
    rgb_color(mix_rgb(a, b, amount))
}

const ON_ACCENT_DARK: [u8; 3] = [0x32, 0x15, 0x23];
const ON_ACCENT_LIGHT: [u8; 3] = [0xff, 0xff, 0xff];

/// WCAG 2.x relative luminance of an sRGB colour (0.0 = black, 1.0 = white).
pub fn relative_luminance(rgb: [u8; 3]) -> f32 {
    let lin = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

/// WCAG contrast ratio between two colours (1.0 ..= 21.0).
pub fn contrast_ratio(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Text colour for content drawn on the accent: whichever of the dark/white pair gives the
/// higher WCAG contrast ratio against the accent.
pub fn on_accent_color(accent: [u8; 3]) -> Color32 {
    let rgb = if contrast_ratio(accent, ON_ACCENT_DARK) >= contrast_ratio(accent, ON_ACCENT_LIGHT) {
        ON_ACCENT_DARK
    } else {
        ON_ACCENT_LIGHT
    };
    rgb_color(rgb)
}

#[derive(Clone, Debug)]
pub struct ResolvedTheme {
    pub background: Color32,
    pub surface: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_disabled: Color32,
    pub on_accent: Color32,
    pub on_accent_disabled: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub raised: Color32,
    pub raised_hover: Color32,
    pub raised_disabled: Color32,
    pub selected: Color32,
    pub selected_disabled: Color32,
    pub mod_list_bg: Color32,
    pub mod_icon_bg: Color32,
    pub scroll_thumb: Color32,
    pub track_idle: Color32,
}

impl ResolvedTheme {
    pub fn from_palette(p: &ThemePalette) -> Self {
        let selected_rgb = mix_rgb(p.background, p.accent, 0.14);
        let raised_rgb = mix_rgb(p.surface, p.text, 0.025);
        let on_acc = on_accent_color(p.accent);
        Self {
            background: rgb_color(p.background),
            surface: rgb_color(p.surface),
            accent: rgb_color(p.accent),
            accent_hover: mix(p.accent, [255, 255, 255], 0.18),
            accent_disabled: mix(p.surface, p.accent, 0.40),
            on_accent: on_acc,
            on_accent_disabled: mix(p.surface, [on_acc.r(), on_acc.g(), on_acc.b()], 0.70),
            text: rgb_color(p.text),
            muted: mix(p.text, p.surface, 0.28),
            raised: rgb_color(raised_rgb),
            raised_hover: mix(raised_rgb, p.text, 0.08),
            raised_disabled: mix(p.surface, raised_rgb, 0.55),
            selected: rgb_color(selected_rgb),
            selected_disabled: mix(p.surface, selected_rgb, 0.40),
            mod_list_bg: mix(p.surface, raised_rgb, 0.55),
            mod_icon_bg: mix(p.surface, selected_rgb, 0.55),
            scroll_thumb: mix(selected_rgb, p.accent, 0.35),
            track_idle: mix(p.background, raised_rgb, 0.25),
        }
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let mut style = Style::default();
        let mut visuals = Visuals::dark();

        visuals.override_text_color = Some(self.text);
        visuals.window_fill = self.background;
        visuals.widgets.open.weak_bg_fill = self.background;
        visuals.widgets.open.bg_fill = self.selected;
        visuals.widgets.open.fg_stroke = Stroke::new(1_f32, self.accent);
        visuals.widgets.open.bg_stroke = Stroke::NONE;
        visuals.widgets.open.rounding = egui::Rounding::same(10.);
        visuals.window_rounding = egui::Rounding::same(18.);
        visuals.window_stroke = Stroke::new(1_f32, lerp_color(self.background, self.text, 0.17));
        style.spacing.window_margin = egui::Margin::same(18.);
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.extreme_bg_color = self.raised;
        visuals.faint_bg_color = self.raised;
        visuals.selection.bg_fill = self.selected;
        visuals.selection.stroke = Stroke::new(1.5_f32, self.accent);

        visuals.widgets.noninteractive.bg_fill = self.surface;
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.noninteractive.rounding = egui::Rounding::same(10.0);

        visuals.widgets.inactive.bg_fill = self.raised;
        visuals.widgets.inactive.weak_bg_fill = self.raised;
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, self.text);
        visuals.widgets.inactive.rounding = egui::Rounding::same(10.0);

        visuals.widgets.hovered.bg_fill = self.selected;
        visuals.widgets.hovered.weak_bg_fill = self.selected;
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, self.accent);
        visuals.widgets.hovered.rounding = egui::Rounding::same(10.0);

        visuals.widgets.active.bg_fill = self.selected;
        visuals.widgets.active.weak_bg_fill = self.selected;
        visuals.widgets.active.fg_stroke = Stroke::new(1.5_f32, self.accent);
        visuals.widgets.active.rounding = egui::Rounding::same(10.0);

        visuals.popup_shadow = egui::Shadow {
            offset: egui::vec2(0.0, 4.0),
            blur: 12.0,
            spread: 0.0,
            color: Color32::from_black_alpha(90),
        };

        style.visuals = visuals;
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.scroll = ScrollStyle {
            floating: true,
            bar_width: 7.0,
            handle_min_length: 24.0,
            bar_inner_margin: 3.0,
            bar_outer_margin: 2.0,
            floating_width: 7.0,
            floating_allocated_width: 11.0,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: 0.0,
            dormant_handle_opacity: 0.85,
            active_handle_opacity: 1.0,
            interact_handle_opacity: 1.0,
            ..ScrollStyle::floating()
        };
        ctx.set_style(style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallpaper_palette_tracks_hue_and_keeps_text_readable() {
        let palette = |color| from_image(&egui::ColorImage::new([32, 19], color));
        let red = palette(Color32::RED);
        let blue = palette(Color32::BLUE);
        assert!(red.accent[0] > red.accent[2] && blue.accent[2] > blue.accent[0]);
        for color in [
            Color32::TRANSPARENT,
            Color32::WHITE,
            Color32::BLACK,
            Color32::GREEN,
            Color32::BLUE,
            Color32::RED,
        ] {
            let p = palette(color);
            assert!(contrast_ratio(p.text, p.surface) > 7.);
            assert!(contrast_ratio(p.accent, p.surface) > 4.5);
        }
    }

    #[test]
    fn landscape_palette_tracks_world_without_overwriting_custom_colors() {
        let mut props = Properties::default();
        props.set("theme.background", "#123456");
        props.set("theme", SCENE);
        let sakura = palette_from_props(&props);
        for world in ["bg1", "bg2", "bg3", "bg4"] {
            props.set("sceneWorld", world);
            let palette = palette_from_props(&props);
            assert_ne!(palette, sakura);
            assert!(
                contrast_ratio(palette.text, palette.surface) >= 4.5,
                "{world}"
            );
            assert!(
                contrast_ratio(palette.accent, palette.surface) >= 4.5,
                "{world}"
            );
        }
        props.set("theme", CUSTOM);
        assert_eq!(palette_from_props(&props).background, [0x12, 0x34, 0x56]);
    }

    #[test]
    fn luminance_extremes() {
        assert!(relative_luminance([0, 0, 0]).abs() < 1e-6);
        assert!((relative_luminance([255, 255, 255]) - 1.0).abs() < 1e-4);
        assert!((contrast_ratio([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 0.01);
    }

    #[test]
    fn on_accent_picks_higher_contrast() {
        let dark = Color32::from_rgb(0x32, 0x15, 0x23);
        // Pure blue has a high max channel but is dark: white text reads better.
        assert_eq!(on_accent_color([0, 0, 255]), Color32::WHITE);
        // Pure green is bright: dark text.
        assert_eq!(on_accent_color([0, 255, 0]), dark);
        assert_eq!(on_accent_color([0x20, 0x20, 0x60]), Color32::WHITE);
        // All built-in pastel accents get dark text.
        for (name, _, _, accent, _) in BUILT_IN_THEMES {
            assert_eq!(on_accent_color(parse_hex(accent).unwrap()), dark, "{name}");
        }
        for accent in [
            [0u8, 0, 255],
            [0, 255, 0],
            [255, 0, 0],
            [128, 128, 128],
            [0xf4, 0xb3, 0xce],
        ] {
            let chosen = on_accent_color(accent);
            let chosen = [chosen.r(), chosen.g(), chosen.b()];
            let other = if chosen == ON_ACCENT_DARK {
                ON_ACCENT_LIGHT
            } else {
                ON_ACCENT_DARK
            };
            assert!(contrast_ratio(accent, chosen) >= contrast_ratio(accent, other));
        }
    }
}
