//! What the user chose for the dock: its colour, size and so on.

use std::path::PathBuf;

/// Any clearer than this and the dock can't be read on a busy wallpaper.
pub const CLEAREST: u32 = 35;
/// The smallest and largest the dock can be, in percent.
pub const SIZES: (u32, u32) = (55, 160);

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
}

impl Default for Look {
    fn default() -> Self {
        Self {
            color: 0x22_1E_2E,
            opacity: 70,
            size: 75,
            signin: true,
            animate: true,
        }
    }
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
                _ => {}
            }
        }
        look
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
        std::fs::write(
            file,
            format!(
                "color={:06x}\nopacity={}\nsize={}\nsignin={}\nanimate={}\n",
                self.color,
                self.opacity,
                self.size,
                u8::from(self.signin),
                u8::from(self.animate)
            ),
        )
    }

    /// The surface colour, with `more` added to how solid it is.
    pub fn surface(self, more: u32) -> u32 {
        let alpha = (self.opacity + more).min(100) * 255 / 100;
        alpha << 24 | self.color
    }

    /// White on a dark surface, near black on a light one.
    pub fn ink(self, alpha: u32) -> u32 {
        let [_, r, g, b] = self.color.to_be_bytes();
        let light = (u32::from(r) * 3 + u32::from(g) * 6 + u32::from(b)) / 10;
        let base = if light > 140 { 0x10_1014 } else { 0xFF_FFFF };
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
        // On unless switched off.
        assert!(Look::parse("").signin && !Look::parse("signin=0").signin);
    }
}
