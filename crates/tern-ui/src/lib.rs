//! Look shared by every Tern window: fonts, icons, colours and spacing.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Theme,
};

/// Glyphs from the icon font that ships with Windows 11 (and 10).
pub mod icon {
    pub const BACK: &str = "\u{E72B}";
    pub const FORWARD: &str = "\u{E72A}";
    pub const UP: &str = "\u{E74A}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const SEARCH: &str = "\u{E721}";
    pub const EYE: &str = "\u{E890}";
    pub const EYE_OFF: &str = "\u{ED1A}";
    pub const CHEVRON_RIGHT: &str = "\u{E76C}";
    pub const CHEVRON_DOWN: &str = "\u{E70D}";
    pub const CHEVRON_UP: &str = "\u{E70E}";
    pub const HOME: &str = "\u{E80F}";
    pub const DESKTOP: &str = "\u{E7F4}";
    pub const DOWNLOADS: &str = "\u{E896}";
    pub const DRIVE: &str = "\u{EDA2}";
    pub const FOLDER: &str = "\u{E8D5}";
    pub const FILE: &str = "\u{E7C3}";
    pub const DOCUMENT: &str = "\u{E8A5}";
    pub const PICTURE: &str = "\u{EB9F}";
    pub const VIDEO: &str = "\u{E714}";
    pub const MUSIC: &str = "\u{E8D6}";
    pub const ARCHIVE: &str = "\u{F012}";
    pub const CODE: &str = "\u{E943}";
    pub const APP: &str = "\u{ECAA}";
    pub const GALLERY: &str = "\u{E8B9}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const REDO: &str = "\u{E7A6}";
    pub const PANE: &str = "\u{E8A0}";
    pub const PIN: &str = "\u{E718}";
    pub const OPEN: &str = "\u{E8E5}";
    pub const TERMINAL: &str = "\u{E756}";
    pub const INFO: &str = "\u{E946}";
    pub const OPEN_WITH: &str = "\u{E7AC}";
    pub const LINK: &str = "\u{E71B}";
    pub const MORE: &str = "\u{E712}";
    pub const SELECT_ALL: &str = "\u{E8B3}";
    pub const PC: &str = "\u{E7F8}";
    pub const BIN: &str = "\u{E74D}";
    pub const CLOUD: &str = "\u{E753}";
    pub const KEPT: &str = "\u{E73E}";
    pub const VIEW: &str = "\u{E80A}";
    pub const RESTORE: &str = "\u{E845}";
    pub const NETWORK: &str = "\u{E968}";
    pub const PHONE: &str = "\u{E8EA}";
    pub const LOCK: &str = "\u{E72E}";
    pub const NEW_FOLDER: &str = "\u{E8F4}";
    pub const CUT: &str = "\u{E8C6}";
    pub const COPY: &str = "\u{E8C8}";
    pub const PASTE: &str = "\u{E77F}";
    pub const RENAME: &str = "\u{E8AC}";
    pub const DELETE: &str = "\u{E74D}";
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub window: Color32,
    pub surface: Color32,
    pub field: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub accent: Color32,
    pub folder: Color32,
    pub good: Color32,
    pub bad: Color32,
}

const DARK: Palette = Palette {
    window: Color32::from_rgb(0x16, 0x18, 0x1D),
    surface: Color32::from_rgb(0x1D, 0x20, 0x27),
    field: Color32::from_rgb(0x26, 0x2A, 0x33),
    line: Color32::from_rgb(0x2C, 0x30, 0x3A),
    text: Color32::from_rgb(0xE8, 0xEA, 0xF0),
    muted: Color32::from_rgb(0x98, 0x9F, 0xAE),
    hover: Color32::from_rgb(0x25, 0x29, 0x32),
    selected: Color32::from_rgb(0x20, 0x3B, 0x3C),
    accent: Color32::from_rgb(0x4F, 0xC9, 0xB8),
    folder: Color32::from_rgb(0xE9, 0xB8, 0x5C),
    good: Color32::from_rgb(0x6F, 0xD0, 0x8C),
    bad: Color32::from_rgb(0xF0, 0x7A, 0x7A),
};

const LIGHT: Palette = Palette {
    window: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    surface: Color32::from_rgb(0xF3, 0xF4, 0xF6),
    field: Color32::from_rgb(0xE7, 0xE9, 0xEE),
    line: Color32::from_rgb(0xE1, 0xE4, 0xE9),
    text: Color32::from_rgb(0x1B, 0x1E, 0x26),
    muted: Color32::from_rgb(0x5C, 0x64, 0x74),
    hover: Color32::from_rgb(0xE9, 0xEB, 0xF0),
    selected: Color32::from_rgb(0xD5, 0xEF, 0xEB),
    accent: Color32::from_rgb(0x0B, 0x7A, 0x6E),
    folder: Color32::from_rgb(0xC2, 0x87, 0x1C),
    good: Color32::from_rgb(0x1E, 0x7F, 0x3E),
    bad: Color32::from_rgb(0xB8, 0x32, 0x32),
};

/// Accent colours offered in Settings, as seen on a dark background.
pub const ACCENTS: [(&str, [u8; 3]); 6] = [
    ("Teal", [0x4F, 0xC9, 0xB8]),
    ("Blue", [0x5B, 0xA8, 0xFF]),
    ("Violet", [0xB0, 0x8C, 0xFF]),
    ("Rose", [0xFF, 0x7A, 0xA8]),
    ("Amber", [0xFF, 0xB4, 0x4D]),
    ("Green", [0x7C, 0xD9, 0x6B]),
];

/// The user's choices on top of light and dark.
#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    pub accent: [u8; 3],
    /// Pure black instead of dark grey, for OLED screens.
    pub black: bool,
    /// The dock's theme, when this window follows it.
    pub theme: Option<Colours>,
}

/// The colours of a theme. Everything else is shaded from them.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Colours {
    pub background: [u8; 3],
    pub accent: [u8; 3],
    /// `None` picks black or white to suit the background.
    pub text: Option<[u8; 3]>,
}

impl Colours {
    pub fn is_light(self) -> bool {
        let [r, g, b] = self.background.map(u32::from);
        (r * 3 + g * 6 + b) / 10 > 140
    }

    /// Reads the dock's saved look, `dock.txt`.
    pub fn from_dock(text: &str) -> Option<Self> {
        let of = |key: &str| {
            let value = text
                .lines()
                .filter_map(|l| l.split_once('='))
                .find(|l| l.0 == key)?
                .1;
            if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let [_, r, g, b] = u32::from_str_radix(value, 16).ok()?.to_be_bytes();
            Some([r, g, b])
        };
        Some(Self {
            background: of("color")?,
            accent: of("accent").or_else(|| of("accent_shown"))?,
            text: of("text"),
        })
    }
}

/// A palette shaded from a theme's colours.
fn themed(colours: Colours) -> Palette {
    let rgb = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
    let light = colours.is_light();
    let base = if light { LIGHT } else { DARK };
    let window = rgb(colours.background);
    let ink = if light {
        Color32::from_rgb(0x10, 0x10, 0x14)
    } else {
        Color32::WHITE
    };
    // Words too close to the background would not show.
    let text = colours
        .text
        .map(rgb)
        .filter(|&t| apart(t, window) > 90)
        .unwrap_or(base.text);
    let accent = rgb(colours.accent);
    Palette {
        window,
        surface: mix(window, ink, 0.04),
        field: mix(window, ink, 0.09),
        line: mix(window, ink, 0.14),
        text,
        muted: mix(text, window, 0.38),
        hover: mix(window, ink, 0.08),
        selected: mix(window, accent, 0.28),
        accent,
        ..base
    }
}

/// Roughly how far apart two colours look.
fn apart(a: Color32, b: Color32) -> u32 {
    let part = |x: u8, y: u8, weight: u32| u32::from(x.abs_diff(y)) * weight;
    (part(a.r(), b.r(), 3) + part(a.g(), b.g(), 6) + part(a.b(), b.b(), 1)) / 10
}

impl Default for Look {
    fn default() -> Self {
        Self {
            accent: ACCENTS[0].1,
            black: false,
            theme: None,
        }
    }
}

fn mix(a: Color32, b: Color32, amount: f32) -> Color32 {
    let part = |x: u8, y: u8| (f32::from(x) * (1.0 - amount) + f32::from(y) * amount) as u8;
    Color32::from_rgb(part(a.r(), b.r()), part(a.g(), b.g()), part(a.b(), b.b()))
}

fn tinted(theme: Theme, look: Look) -> Palette {
    if let Some(colours) = look.theme {
        return themed(colours);
    }
    let mut p = match theme {
        Theme::Dark => DARK,
        Theme::Light => LIGHT,
    };
    let [r, g, b] = look.accent;
    let accent = Color32::from_rgb(r, g, b);
    if theme == Theme::Dark && look.black {
        p.window = Color32::BLACK;
        p.surface = Color32::from_rgb(0x0C, 0x0D, 0x10);
        p.field = Color32::from_rgb(0x1A, 0x1C, 0x22);
    }
    // Light backgrounds need a deeper shade to stay readable.
    p.accent = if theme == Theme::Light {
        mix(accent, Color32::BLACK, 0.38)
    } else {
        accent
    };
    p.selected = mix(p.window, p.accent, 0.22);
    p
}

fn look_id() -> egui::Id {
    egui::Id::unique("tern-look")
}

pub fn palette(ctx: &egui::Context) -> Palette {
    let look = ctx.data(|d| d.get_temp(look_id())).unwrap_or_default();
    tinted(ctx.theme(), look)
}

pub fn set_look(ctx: &egui::Context, look: Look) {
    ctx.data_mut(|d| d.insert_temp(look_id(), look));
    for theme in [Theme::Dark, Theme::Light] {
        ctx.style_mut_of(theme, |style| apply(style, tinted(theme, look)));
    }
}

/// Call once at startup.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    set_look(ctx, Look::default());
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
    let dir = std::path::Path::new(&dir).join("Fonts");
    // Read from the user's own Windows install, so nothing is redistributed.
    let wanted = [
        ["SegUIVar.ttf", "segoeui.ttf"],
        ["SegoeIcons.ttf", "segmdl2.ttf"],
    ];
    let mut at = 0;
    for names in wanted {
        let Some((name, bytes)) = names
            .iter()
            .find_map(|n| std::fs::read(dir.join(n)).ok().map(|b| (*n, b)))
        else {
            continue;
        };
        fonts
            .font_data
            .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
        let family = fonts.families.entry(FontFamily::Proportional).or_default();
        family.insert(at, name.into());
        at += 1;
    }
    fonts
}

fn apply(style: &mut egui::Style, p: Palette) {
    let font = |size| FontId::new(size, FontFamily::Proportional);
    style.text_styles = [
        (TextStyle::Heading, font(20.0)),
        (TextStyle::Body, font(14.0)),
        (TextStyle::Button, font(14.0)),
        (TextStyle::Small, font(12.0)),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(6.0, 6.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 30.0;

    let v = &mut style.visuals;
    v.panel_fill = p.window;
    v.window_fill = p.surface;
    v.extreme_bg_color = p.field;
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.muted);
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    for (state, fill) in [
        (&mut w.inactive, p.field),
        (&mut w.hovered, p.hover),
        (&mut w.active, p.selected),
        (&mut w.open, p.hover),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::NONE;
        state.corner_radius = CornerRadius::same(6);
        state.expansion = 0.0;
    }
}

/// The window and taskbar icon, drawn here so there is no image file to ship.
pub fn app_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let tab = (6..30).contains(&x) && (10..20).contains(&y);
            let body = (6..58).contains(&x) && (18..54).contains(&y);
            let stripe = body && (25..29).contains(&y);
            let pixel: [u8; 4] = if stripe {
                [0x16, 0x18, 0x1D, 0xFF]
            } else if tab || body {
                [0x4F, 0xC9, 0xB8, 0xFF]
            } else {
                [0, 0, 0, 0]
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    egui::IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_docks_theme() {
        let text = "color=f4f1ec\naccent=auto\ntext=auto\naccent_shown=2f6fb0\n";
        let colours = Colours::from_dock(text).unwrap();
        assert!(colours.is_light());
        assert_eq!(colours.accent, [0x2F, 0x6F, 0xB0]);
        assert_eq!(colours.text, None);
        assert_eq!(themed(colours).window, Color32::from_rgb(0xF4, 0xF1, 0xEC));
        // A dock that has not saved since this was added.
        assert_eq!(Colours::from_dock("color=221e2e\n"), None);
    }
}
