//! ANSI colors and the terminal palette.
//!
//! Ported from `ANSIColor` in `ANSIParser.swift` and the color mapping at the end of
//! `TerminalView.swift`. The eight named colors, their bright forms, and indexed colors 0-14
//! resolve to theme tokens (Tokyo Night Storm), so the crate names the token and the app's
//! theme supplies the actual color. Indexed color 15 and everything else resolve to an exact
//! RGB value, as in Swift.

/// An exact 8-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// Pure white, indexed color 15.
    pub const WHITE: Rgb = Rgb::new(255, 255, 255);

    /// Creates a color from its components.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

/// One of the eight standard ANSI colors (SGR 30-37 and 40-47).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedColor {
    /// Color 0.
    Black,
    /// Color 1.
    Red,
    /// Color 2.
    Green,
    /// Color 3.
    Yellow,
    /// Color 4.
    Blue,
    /// Color 5.
    Magenta,
    /// Color 6.
    Cyan,
    /// Color 7.
    White,
}

impl NamedColor {
    /// The color for an SGR offset 0-7, or `None` outside that range.
    pub(crate) fn from_offset(offset: i64) -> Option<Self> {
        Some(match offset {
            0 => Self::Black,
            1 => Self::Red,
            2 => Self::Green,
            3 => Self::Yellow,
            4 => Self::Blue,
            5 => Self::Magenta,
            6 => Self::Cyan,
            7 => Self::White,
            _ => return None,
        })
    }

    fn theme(self) -> ThemeColor {
        match self {
            Self::Black => ThemeColor::MutedDim,
            Self::Red => ThemeColor::AccentRed,
            Self::Green => ThemeColor::AccentGreen,
            Self::Yellow => ThemeColor::AccentYellow,
            Self::Blue => ThemeColor::AccentBlue,
            Self::Magenta => ThemeColor::AccentMagenta,
            Self::Cyan => ThemeColor::AccentCyan,
            Self::White => ThemeColor::TerminalText,
        }
    }
}

/// A cell's foreground or background color as the row declared it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AnsiColor {
    /// The terminal default. As a foreground it resolves to the terminal text color. As a
    /// background, iOS paints nothing; the M4 view will do the same (planned).
    #[default]
    Default,
    /// A standard color (SGR 30-37, 40-47).
    Named(NamedColor),
    /// A bright color (SGR 90-97, 100-107). It resolves to the same token as its base color,
    /// as on iOS.
    Bright(NamedColor),
    /// A 256-color palette index (SGR 38;5;n and 48;5;n).
    Indexed(u8),
    /// A truecolor value (SGR 38;2;r;g;b and 48;2;r;g;b).
    Rgb(Rgb),
}

impl AnsiColor {
    /// Resolves the color to a theme token or an exact RGB value. `Default` resolves to the
    /// terminal text color; callers skip painting a `Default` background, as iOS does.
    pub fn resolve(self) -> PaletteColor {
        match self {
            Self::Default => PaletteColor::Theme(ThemeColor::TerminalText),
            Self::Named(named) | Self::Bright(named) => PaletteColor::Theme(named.theme()),
            Self::Indexed(index) => indexed_color(index),
            Self::Rgb(rgb) => PaletteColor::Rgb(rgb),
        }
    }

    /// Whether this is the terminal default color.
    pub fn is_default(self) -> bool {
        self == Self::Default
    }
}

/// A theme token the terminal palette refers to. The app's theme module maps each token to
/// the color defined in `CmuxTheme.swift`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeColor {
    /// `CmuxTheme.terminalText`: the default foreground, white, and color 7.
    TerminalText,
    /// `CmuxTheme.mutedDim`: black and color 0.
    MutedDim,
    /// `CmuxTheme.muted`: color 8.
    Muted,
    /// `CmuxTheme.accentRed`.
    AccentRed,
    /// `CmuxTheme.accentGreen`.
    AccentGreen,
    /// `CmuxTheme.accentYellow`.
    AccentYellow,
    /// `CmuxTheme.accentBlue`.
    AccentBlue,
    /// `CmuxTheme.accentMagenta`.
    AccentMagenta,
    /// `CmuxTheme.accentCyan`.
    AccentCyan,
}

/// A resolved color: a theme token or an exact RGB value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaletteColor {
    /// A theme token.
    Theme(ThemeColor),
    /// An exact color.
    Rgb(Rgb),
}

/// The xterm color-cube channel levels.
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// Resolves a 256-color palette index the way `ANSIColor.indexedColor` does.
///
/// Indices 0-14 are theme tokens (8 is muted and 9-14 repeat the accents), 15 is exact white
/// (`255, 255, 255`), 16-231 are the 6×6×6 color cube, and 232-255 are a gray ramp from 8 to
/// 238.
pub fn indexed_color(index: u8) -> PaletteColor {
    use ThemeColor::{
        AccentBlue, AccentCyan, AccentGreen, AccentMagenta, AccentRed, AccentYellow, Muted,
        MutedDim, TerminalText,
    };
    const SYSTEM: [ThemeColor; 15] = [
        MutedDim,
        AccentRed,
        AccentGreen,
        AccentYellow,
        AccentBlue,
        AccentMagenta,
        AccentCyan,
        TerminalText,
        Muted,
        AccentRed,
        AccentGreen,
        AccentYellow,
        AccentBlue,
        AccentMagenta,
        AccentCyan,
    ];
    match index {
        0..=14 => PaletteColor::Theme(SYSTEM[usize::from(index)]),
        15 => PaletteColor::Rgb(Rgb::WHITE),
        232..=255 => {
            let shade = 8 + (index - 232) * 10;
            PaletteColor::Rgb(Rgb::new(shade, shade, shade))
        }
        _ => {
            let cube = usize::from(index - 16);
            PaletteColor::Rgb(Rgb::new(
                CUBE_LEVELS[(cube / 36) % 6],
                CUBE_LEVELS[(cube / 6) % 6],
                CUBE_LEVELS[cube % 6],
            ))
        }
    }
}
