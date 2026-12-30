//! What the user chose for the dock: its colour, size and so on.

use std::path::PathBuf;

/// Any clearer than this and the dock can't be read on a busy wallpaper.
pub const CLEAREST: u32 = 35;
/// The smallest and largest the dock can be, in percent.
pub const SIZES: (u32, u32) = (55, 160);

/// The side of the screen the dock sits on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Edge {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl Edge {
    pub const ALL: [Self; 4] = [Self::Bottom, Self::Top, Self::Left, Self::Right];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bottom => "Bottom",
            Self::Top => "Top",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    /// Whether the dock runs down the screen.
    pub fn upright(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// `0xRRGGBB`.
    pub color: u32,
    /// Percent solid.
    pub opacity: u32,
    /// Percent of the full size.
    pub size: u32,
    /// Whether the dock starts when the user signs in.
    pub signin: bool,
    /// Growing and hopping icons, and the tray panel sliding open.
    pub animate: bool,
    pub edge: Edge,
    /// A chosen colour for what is switched on; `None` picks one to suit.
    pub accent: Option<u32>,
    /// A chosen colour for words and icons; `None` picks black or white.
    pub text: Option<u32>,
    /// How rounded corners are, in percent of the usual.
    pub round: u32,
}

/// The roundest corners can be, in percent. Zero is square.
pub const ROUNDEST: u32 = 160;
/// Words closer to their background than this can't be read.
const FAINTEST: f32 = 1.8;

/// How light a colour looks, 0 to 1.
pub fn lightness(color: u32) -> f32 {
    let [_, r, g, b] = color.to_be_bytes();
    let part = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
}

/// How far apart two colours are to read, from 1 (the same) to 21.
pub fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (lightness(a), lightness(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

impl Default for Look {
    fn default() -> Self {
        Self {
            color: 0x22_1E_2E,
            opacity: 70,
            size: 75,
            signin: true,
            animate: true,
            edge: Edge::Bottom,
            accent: None,
            text: None,
            round: 100,
        }
    }
}

/// Six hex digits, with or without `#`.
pub fn colour(value: &str) -> Option<u32> {
    let value = value.trim().trim_start_matches('#');
    (value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(value, 16).ok())
        .flatten()
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Tern\\dock.txt"))
}

impl Look {
    fn parse(text: &str) -> Self {
        let mut look = Self::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            match key {
                "color" => {
                    if let Ok(color) = u32::from_str_radix(value, 16) {
                        look.color = color & 0xFF_FFFF;
                    }
                }
                "opacity" => {
                    if let Ok(percent) = value.parse::<u32>() {
                        look.opacity = percent.clamp(CLEAREST, 100);
                    }
                }
                "size" => {
                    if let Ok(percent) = value.parse::<u32>() {
                        look.size = percent.clamp(SIZES.0, SIZES.1);
                    }
                }
                "signin" => look.signin = value != "0",
                "animate" => look.animate = value != "0",
                "edge" => {
                    if let Some(edge) = Edge::ALL.into_iter().find(|e| e.name() == value) {
                        look.edge = edge;
                    }
                }
                "accent" => look.accent = colour(value),
                "text" => look.text = colour(value),
                "round" => {
                    if let Ok(percent) = value.parse::<u32>() {
                        look.round = percent.min(ROUNDEST);
                    }
                }
                _ => {}
            }
        }
        look
    }

    /// Whether a look was ever saved, which is how an existing user is told apart.
    pub fn is_saved() -> bool {
        file().is_some_and(|f| f.exists())
    }

    pub fn load() -> Self {
        file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map_or_else(Self::default, |t| Self::parse(&t))
    }

    pub fn save(self) -> std::io::Result<()> {
        let Some(file) = file() else {
            return Ok(());
        };
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(file, self.render())
    }

    fn render(self) -> String {
        let chosen = |c: Option<u32>| c.map_or_else(|| "auto".to_owned(), |c| format!("{c:06x}"));
        format!(
            "color={:06x}\nopacity={}\nsize={}\nsignin={}\nanimate={}\nedge={}\n\
             accent={}\ntext={}\nround={}\naccent_shown={:06x}\n",
            self.color,
            self.opacity,
            self.size,
            u8::from(self.signin),
            u8::from(self.animate),
            self.edge.name(),
            chosen(self.accent),
            chosen(self.text),
            self.round,
            // For the file window, which follows this look.
            self.accent() & 0xFF_FFFF,
        )
    }

    /// A corner radius, made as round as the user likes.
    pub fn corner(self, radius: i32) -> i32 {
        radius * self.round as i32 / 100
    }

    /// The surface colour, with `more` added to how solid it is.
    pub fn surface(self, more: u32) -> u32 {
        let alpha = (self.opacity + more).min(100) * 255 / 100;
        alpha << 24 | self.color
    }

    /// The colour of what is switched on, chosen to sit with the surface.
    pub fn accent(self) -> u32 {
        if let Some(color) = self.accent {
            return 0xFF00_0000 | color;
        }
        match self.color {
            // Ember, Midnight, Graphite, Forest, Plum and Paper.
            0x3A_1E2E => 0xFFD9_5F49,
            0x0E_1016 => 0xFF4C_6FE0,
            0x1D_1E21 => 0xFF5C_7C99,
            0x14_241D => 0xFF2F_9468,
            0x29_1A36 => 0xFF93_59C4,
            0xF4_F1EC => 0xFF2F_6FB0,
            _ => 0xFF3D_8FD6,
        }
    }

    /// Words to sit on top of the accent: white unless that would be lost.
    pub fn on_accent(self) -> u32 {
        if contrast(self.accent(), 0xFF_FFFF) < 2.2 {
            0xFF10_1014
        } else {
            0xFFFF_FFFF
        }
    }

    /// Whether the surface is a light one.
    pub fn is_light(self) -> bool {
        let [_, r, g, b] = self.color.to_be_bytes();
        (u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b)) / 10 > 140
    }

    /// Whether the chosen text colour can be read on this surface.
    pub fn text_reads(self) -> bool {
        self.text
            .is_none_or(|t| contrast(t, self.color) >= FAINTEST)
    }

    /// The text colour: the chosen one if it can be read, else white on a dark
    /// surface and near black on a light one.
    pub fn ink(self, alpha: u32) -> u32 {
        let auto = if self.is_light() {
            0x10_1014
        } else {
            0xFF_FFFF
        };
        let base = self.text.filter(|_| self.text_reads()).unwrap_or(auto);
        alpha << 24 | base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_choices_and_keeps_them_readable() {
        let look = Look::parse("color=f0f0f0\nopacity=5\nother=1\n");
        assert_eq!((look.color, look.opacity), (0xF0_F0F0, CLEAREST));
        // Dark ink on a light dock, light ink on the usual one.
        assert_eq!(look.ink(255), 0xFF10_1014);
        assert_eq!(Look::default().ink(255), 0xFFFF_FFFF);
        assert_eq!(Look::parse(""), Look::default());
        assert_eq!(Look::parse("size=900").size, SIZES.1);
        assert_eq!(Look::parse("edge=Left").edge, Edge::Left);
        assert_eq!(Look::parse("edge=sideways").edge, Edge::Bottom);
        // On unless switched off.
        assert!(Look::parse("").signin && !Look::parse("signin=0").signin);
    }

    #[test]
    fn chosen_colours_are_kept_and_unreadable_words_are_not() {
        let look = Look {
            accent: Some(0x12_3456),
            text: Some(0xAB_CDEF),
            round: 40,
            ..Look::default()
        };
        assert_eq!(Look::parse(&look.render()), look);
        assert_eq!(Look::parse(&Look::default().render()), Look::default());
        assert_eq!(look.accent(), 0xFF12_3456);
        assert_eq!(look.ink(255), 0xFFAB_CDEF);
        assert_eq!(look.corner(10), 4);
        // Words the colour of the background fall back to ones that show.
        let lost = Look {
            text: Some(look.color),
            ..look
        };
        assert_eq!(lost.ink(255), 0xFFFF_FFFF);
        let pale = Look {
            accent: Some(0xFF_FF80),
            ..look
        };
        assert_eq!(pale.on_accent(), 0xFF10_1014);
        assert_eq!(Look::parse("round=999").round, ROUNDEST);
        assert_eq!(colour("#00ff7F"), Some(0x00_FF7F));
        assert_eq!(colour("00ff7"), None);
    }
}
