//! The colour quiz: a swatch of a random colour, guessed as `#rrggbb`.

use std::{fmt, io::Cursor};

use anyhow::Result;
use rand::RngExt;

/// Total distance over the three channels a guess may be off by.
const TOLERANCE: u32 = 25;
const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

/// A colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(r, g, b) = self;
        write!(f, "`rgb({r}, {g}, {b})` or `#{r:02x}{g:02x}{b:02x}`")
    }
}

impl Rgb {
    /// A random colour.
    pub fn random() -> Self {
        let mut rng = rand::rng();
        Self(rng.random(), rng.random(), rng.random())
    }

    /// A 640x360 PNG filled with this colour.
    pub fn swatch(self) -> Result<Vec<u8>> {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(Cursor::new(&mut png), WIDTH, HEIGHT);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let pixels = [self.0, self.1, self.2].repeat(usize::try_from(WIDTH * HEIGHT)?);
        encoder.write_header()?.write_image_data(&pixels)?;
        Ok(png)
    }

    /// Accepts `#rrggbb` guesses within a total channel distance of [`TOLERANCE`].
    pub fn is_close(self, guess: &str) -> bool {
        let Some(hex) = guess.trim().strip_prefix('#').filter(|hex| hex.len() == 6) else {
            return false;
        };
        let channel = |i: usize| hex.get(i..i + 2).and_then(|byte| u8::from_str_radix(byte, 16).ok());
        let (Some(r), Some(g), Some(b)) = (channel(0), channel(2), channel(4)) else {
            return false;
        };
        u32::from(self.0.abs_diff(r)) + u32::from(self.1.abs_diff(g)) + u32::from(self.2.abs_diff(b)) <= TOLERANCE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_guesses_within_25_are_close() {
        let colour = Rgb(200, 200, 200);
        assert!(colour.is_close("#c8c8c8"));
        assert!(colour.is_close(" #bec8ca "));
        assert!(colour.is_close("#b3c8c8"));
        assert!(!colour.is_close("#aec8c8"));
        assert!(!colour.is_close("c8c8c8"));
        assert!(!colour.is_close("#c8c8é"));
    }

    #[test]
    fn swatch_is_a_png_and_colours_display_both_ways() {
        assert!(Rgb(1, 2, 3).swatch().unwrap().starts_with(b"\x89PNG"));
        assert_eq!(Rgb(255, 0, 16).to_string(), "`rgb(255, 0, 16)` or `#ff0010`");
    }
}
