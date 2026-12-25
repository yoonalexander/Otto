#![forbid(unsafe_code)]
//! Pure, hook-free pixel color condition model.
//!
//! Used to optionally gate automation dispatch on the RGB color sampled at a
//! virtual-desktop coordinate without installing any global hooks.

use std::sync::Mutex;

/// 24-bit sRGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Formats as uppercase `#RRGGBB`.
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Parses `#RRGGBB` or `RRGGBB` (case-insensitive).
    pub fn from_hex(s: &str) -> Result<Self, String> {
        let trimmed = s.trim();
        let digits = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Color must be a 6-digit hex value like #FF8000.".to_string());
        }
        let r = u8::from_str_radix(&digits[0..2], 16)
            .map_err(|_| "Invalid red channel hex.".to_string())?;
        let g = u8::from_str_radix(&digits[2..4], 16)
            .map_err(|_| "Invalid green channel hex.".to_string())?;
        let b = u8::from_str_radix(&digits[4..6], 16)
            .map_err(|_| "Invalid blue channel hex.".to_string())?;
        Ok(Self { r, g, b })
    }

    /// Returns `true` when every channel differs by at most `tolerance`.
    pub const fn within_tolerance(self, other: Self, tolerance: u8) -> bool {
        self.r.abs_diff(other.r) <= tolerance
            && self.g.abs_diff(other.g) <= tolerance
            && self.b.abs_diff(other.b) <= tolerance
    }
}

/// Comparison mode for a [`PixelCondition`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ColorMatchMode {
    #[default]
    Equals,
    NotEquals,
}

impl ColorMatchMode {
    pub const ALL: [Self; 2] = [Self::Equals, Self::NotEquals];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Equals => "Equals",
            Self::NotEquals => "Not Equals",
        }
    }

    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Equals => "==",
            Self::NotEquals => "!=",
        }
    }
}

/// Optional screen-pixel color condition gating automation dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PixelCondition {
    pub x: i32,
    pub y: i32,
    pub color: RgbColor,
    pub tolerance: u8,
    pub mode: ColorMatchMode,
}

impl PixelCondition {
    /// Returns `true` when `sampled` satisfies this condition.
    pub const fn matches(&self, sampled: RgbColor) -> bool {
        let eq = sampled.within_tolerance(self.color, self.tolerance);
        match self.mode {
            ColorMatchMode::Equals => eq,
            ColorMatchMode::NotEquals => !eq,
        }
    }

    /// Human-readable summary (e.g. `"Pixel (100, 200) == #FF8000 ±10"`).
    pub fn summary(&self) -> String {
        format!(
            "Pixel ({}, {}) {} {} \u{00B1}{}",
            self.x,
            self.y,
            self.mode.symbol(),
            self.color.to_hex(),
            self.tolerance
        )
    }
}

/// Hook-free provider that samples a single virtual-desktop pixel color on demand.
pub trait ScreenColorProvider: Send + Sync {
    fn pixel_at(&self, x: i32, y: i32) -> Option<RgbColor>;
}

/// Deterministic in-memory [`ScreenColorProvider`] for headless tests.
#[derive(Debug, Default)]
pub struct MockScreenColorProvider {
    color: Mutex<Option<RgbColor>>,
}

impl MockScreenColorProvider {
    pub fn new(initial: Option<RgbColor>) -> Self {
        Self {
            color: Mutex::new(initial),
        }
    }

    pub fn set(&self, color: Option<RgbColor>) {
        if let Ok(mut guard) = self.color.lock() {
            *guard = color;
        }
    }
}

impl ScreenColorProvider for MockScreenColorProvider {
    fn pixel_at(&self, _x: i32, _y: i32) -> Option<RgbColor> {
        self.color.lock().ok().and_then(|g| *g)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_hex_round_trip_and_invalid_rejected() {
        let c = RgbColor::new(0xFF, 0x80, 0x05);
        assert_eq!(c.to_hex(), "#FF8005");
        assert_eq!(RgbColor::from_hex("#ff8005").unwrap(), c);
        assert_eq!(RgbColor::from_hex("FF8005").unwrap(), c);

        assert!(RgbColor::from_hex("").is_err());
        assert!(RgbColor::from_hex("#12345").is_err());
        assert!(RgbColor::from_hex("#GGGGGG").is_err());
        assert!(RgbColor::from_hex("#1234567").is_err());
    }

    #[test]
    fn within_tolerance_and_condition_modes() {
        let target = RgbColor::new(100, 150, 200);
        assert!(target.within_tolerance(RgbColor::new(110, 140, 210), 10));
        assert!(!target.within_tolerance(RgbColor::new(111, 150, 200), 10));

        let eq = PixelCondition {
            x: 10,
            y: 20,
            color: target,
            tolerance: 10,
            mode: ColorMatchMode::Equals,
        };
        assert!(eq.matches(RgbColor::new(105, 145, 195)));
        assert!(!eq.matches(RgbColor::new(120, 150, 200)));
        assert!(eq.summary().contains("Pixel (10, 20) == #6496C8"));

        let neq = PixelCondition {
            mode: ColorMatchMode::NotEquals,
            ..eq
        };
        assert!(!neq.matches(RgbColor::new(105, 145, 195)));
        assert!(neq.matches(RgbColor::new(120, 150, 200)));
        assert!(neq.summary().contains("!="));
    }
}
