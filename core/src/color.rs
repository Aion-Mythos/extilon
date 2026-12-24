// SPDX-License-Identifier: GPL-3.0-or-later
//! Colours, and the palette that turns a cell's colour into a real one.

use serde::{Deserialize, Serialize};

/// A 24-bit colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// Creates a colour from its three channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Creates a colour from a number written as `0xRRGGBB`.
    pub const fn hex(value: u32) -> Self {
        Self::new((value >> 16) as u8, (value >> 8) as u8, value as u8)
    }

    /// Parses `#rrggbb`, or the forms X11 programs send: `rgb:rr/gg/bb` with
    /// one to four hex digits per channel.
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(hex) = text.strip_prefix('#') {
            let valid = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
            return valid.then(|| u32::from_str_radix(hex, 16).ok().map(Self::hex))?;
        }
        let mut channels = text.strip_prefix("rgb:")?.split('/').map(|digits| {
            if !(1..=4).contains(&digits.len()) {
                return None;
            }
            let value = u32::from_str_radix(digits, 16).ok()?;
            let max = (1 << (4 * digits.len())) - 1;
            u8::try_from(value * 255 / max).ok()
        });
        let color = Self::new(channels.next()??, channels.next()??, channels.next()??);
        channels.next().is_none().then_some(color)
    }

    /// Mixes towards `other`. An `amount` of 0 keeps `self`, 1 gives `other`.
    pub fn mix(self, other: Self, amount: f32) -> Self {
        let channel = |a: u8, b: u8| {
            (f32::from(a) + (f32::from(b) - f32::from(a)) * amount.clamp(0.0, 1.0)).round() as u8
        };
        Self::new(channel(self.r, other.r), channel(self.g, other.g), channel(self.b, other.b))
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// A colour as a program asked for it.
///
/// Cells keep this form instead of the final colour, so that a theme change
/// also recolours text that is already on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Color {
    /// The theme's own foreground or background.
    #[default]
    Default,
    /// An entry of the 256-colour palette.
    Indexed(u8),
    /// An exact colour.
    Rgb(Rgb),
}

/// The colours that the renderer and colour queries use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Palette {
    /// The 256 indexed colours.
    #[serde(with = "table")]
    pub colors: [Rgb; 256],
    /// Default text colour.
    pub foreground: Rgb,
    /// Default background colour.
    pub background: Rgb,
    /// Colour of the cursor block.
    pub cursor: Rgb,
    /// Background of selected text.
    pub selection: Rgb,
}

impl Palette {
    /// Builds a palette from the 16 named colours of a theme. The other 240
    /// are the same in every terminal: a 6x6x6 colour cube and a grey ramp.
    pub fn new(ansi: [Rgb; 16], foreground: Rgb, background: Rgb) -> Self {
        let mut colors = [Rgb::default(); 256];
        colors[..16].copy_from_slice(&ansi);
        let level = |step: usize| if step == 0 { 0 } else { (55 + step * 40) as u8 };
        for i in 0..216 {
            colors[16 + i] = Rgb::new(level(i / 36), level(i / 6 % 6), level(i % 6));
        }
        for i in 0..24 {
            let grey = (8 + i * 10) as u8;
            colors[232 + i] = Rgb::new(grey, grey, grey);
        }
        let selection = background.mix(foreground, 0.25);
        Self { colors, foreground, background, cursor: foreground, selection }
    }

    /// Resolves a text colour.
    pub fn text(&self, color: Color) -> Rgb {
        self.resolve(color, self.foreground)
    }

    /// Resolves a background colour.
    pub fn fill(&self, color: Color) -> Rgb {
        self.resolve(color, self.background)
    }

    fn resolve(&self, color: Color, default: Rgb) -> Rgb {
        match color {
            Color::Default => default,
            Color::Indexed(index) => self.colors[usize::from(index)],
            Color::Rgb(rgb) => rgb,
        }
    }
}

impl Default for Palette {
    /// xterm's colours, used until a theme is loaded.
    fn default() -> Self {
        let ansi = [
            0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5,
            0x7f7f7f, 0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
        ];
        Self::new(ansi.map(Rgb::hex), Rgb::hex(0xe5e5e5), Rgb::hex(0x000000))
    }
}

/// Serde only knows arrays of up to 32 items, so the table travels as a list.
mod table {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Rgb;

    pub(super) fn serialize<S: Serializer>(colors: &[Rgb; 256], to: S) -> Result<S::Ok, S::Error> {
        colors.as_slice().serialize(to)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<[Rgb; 256], D::Error> {
        let colors = Vec::<Rgb>::deserialize(from)?;
        colors.try_into().map_err(|_| D::Error::custom("a palette has 256 colours"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_forms_programs_send() {
        assert_eq!(Rgb::parse("#1e1e2e"), Some(Rgb::hex(0x1e1e2e)));
        assert_eq!(Rgb::parse("rgb:1e/1e/2e"), Some(Rgb::hex(0x1e1e2e)));
        assert_eq!(Rgb::parse("rgb:ffff/0000/8080"), Some(Rgb::hex(0xff0080)));
        for bad in ["", "#12345", "#12345é", "#+12345", "rgb:1/2", "rgb:1/2/3/4", "rgb:/1/2", "red"]
        {
            assert_eq!(Rgb::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn cube_and_greys_match_xterm() {
        let palette = Palette::default();
        assert_eq!(palette.colors[16], Rgb::hex(0x000000));
        assert_eq!(palette.colors[208], Rgb::hex(0xff8700));
        assert_eq!(palette.colors[231], Rgb::hex(0xffffff));
        assert_eq!(palette.colors[232], Rgb::hex(0x080808));
        assert_eq!(palette.colors[255], Rgb::hex(0xeeeeee));
    }
}
