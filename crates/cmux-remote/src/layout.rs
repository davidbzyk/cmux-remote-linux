//! Layout by window width, as the iOS app lays out by size class.

/// Width, in points, at which the window switches from the compact (phone) layout to the
/// regular (iPad) layout. `DESIGN.md` sets it at 700.
pub const REGULAR_MIN_WIDTH: f32 = 700.0;

/// The horizontal size class of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeClass {
    /// Narrower than [`REGULAR_MIN_WIDTH`]: the phone stack.
    Compact,
    /// At least [`REGULAR_MIN_WIDTH`]: the iPad layout, and the command deck on ACTIVE.
    Regular,
}

impl SizeClass {
    /// The size class for a window `width` points wide.
    pub fn from_width(width: f32) -> Self {
        if width >= REGULAR_MIN_WIDTH {
            Self::Regular
        } else {
            Self::Compact
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_is_inclusive_at_700() {
        assert_eq!(SizeClass::from_width(699.9), SizeClass::Compact);
        assert_eq!(SizeClass::from_width(700.0), SizeClass::Regular);
        assert_eq!(SizeClass::from_width(2400.0), SizeClass::Regular);
        assert_eq!(SizeClass::from_width(0.0), SizeClass::Compact);
    }
}
