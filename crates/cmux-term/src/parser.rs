//! The ANSI row parser.
//!
//! Ported from `ANSIParser.swift`. A row is walked one Unicode scalar at a time. CSI
//! sequences (`ESC [` … final byte) are consumed: `m` updates the attributes and the relay's
//! private `ESC[?2026;column;width;count z` marker records the producer's column geometry
//! for the next `count` scalars. Every other scalar becomes one cell.

use std::fmt;

use crate::color::{AnsiColor, NamedColor, Rgb};
use crate::redact::REDACTED;

/// Text attributes for one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct AnsiAttr {
    /// Foreground color.
    pub fg: AnsiColor,
    /// Background color.
    pub bg: AnsiColor,
    /// Bold (SGR 1, cleared by 22).
    pub bold: bool,
    /// Underline (SGR 4, cleared by 24).
    pub underline: bool,
}

impl AnsiAttr {
    /// Default colors, no bold, no underline.
    pub const DEFAULT: AnsiAttr = AnsiAttr {
        fg: AnsiColor::Default,
        bg: AnsiColor::Default,
        bold: false,
        underline: false,
    };
}

/// The producer's geometry for a span of scalars, from the `?2026` width marker.
///
/// It is recorded on the first cell of the span once the whole span has arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceGeometry {
    /// The terminal column the span starts at.
    pub column: usize,
    /// How many columns the producer gave the span.
    pub cell_width: usize,
    /// How many scalars the span covers.
    pub scalar_count: usize,
}

/// One parsed scalar and its attributes. `Debug` output leaves the scalar out.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct AnsiCell {
    /// The scalar.
    pub character: char,
    /// Its attributes.
    pub attr: AnsiAttr,
    /// Producer geometry, set only on the first cell of a completed width-marker span.
    pub source: Option<SourceGeometry>,
}

impl AnsiCell {
    /// A cell with no producer geometry.
    pub const fn new(character: char, attr: AnsiAttr) -> Self {
        Self {
            character,
            attr,
            source: None,
        }
    }
}

impl fmt::Debug for AnsiCell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnsiCell")
            .field("character", &REDACTED)
            .field("attr", &self.attr)
            .field("source", &self.source)
            .finish()
    }
}

const ESC: char = '\u{1B}';

/// Parses a raw row into cells, starting from `base` attributes.
pub fn parse(row: &str, base: AnsiAttr) -> Vec<AnsiCell> {
    parse_limited(row, base, usize::MAX)
}

/// Parses at most `max_cells` cells from a raw row. Parsing stops at the limit; the rest of
/// the row is ignored.
pub fn parse_limited(row: &str, base: AnsiAttr, max_cells: usize) -> Vec<AnsiCell> {
    struct Pending {
        start: usize,
        column: usize,
        width: usize,
        remaining: usize,
    }

    let mut output: Vec<AnsiCell> = Vec::new();
    let mut attr = base;
    let mut pending: Option<Pending> = None;
    let mut scalars = row.chars();
    let mut args = String::new();

    while let Some(scalar) = scalars.next() {
        if output.len() >= max_cells {
            break;
        }
        if scalar == ESC
            && let Some(next) = scalars.next()
        {
            if next != '[' {
                continue;
            }
            args.clear();
            for c in scalars.by_ref() {
                if ('\u{40}'..='\u{7E}').contains(&c) {
                    let geometry = if c == 'z' { span_geometry(&args) } else { None };
                    match geometry {
                        Some(geometry) => {
                            pending = Some(Pending {
                                start: output.len(),
                                column: geometry.column,
                                width: geometry.cell_width,
                                remaining: geometry.scalar_count,
                            });
                        }
                        None => {
                            pending = None;
                            if c == 'm' {
                                apply_sgr(&mut attr, &args);
                            }
                        }
                    }
                    break;
                }
                args.push(c);
            }
            continue;
        }

        output.push(AnsiCell::new(scalar, attr));
        if let Some(span) = pending.as_mut() {
            span.remaining -= 1;
            if span.remaining == 0 {
                let scalar_count = output.len() - span.start;
                if let Some(first) = output.get_mut(span.start) {
                    first.source = Some(SourceGeometry {
                        column: span.column,
                        cell_width: span.width,
                        scalar_count,
                    });
                }
                pending = None;
            }
        }
    }
    output
}

/// Parses `?2026;column;width;count`, the arguments of the private width marker.
fn span_geometry(args: &str) -> Option<SourceGeometry> {
    let mut fields = args.split(';');
    let (Some(tag), Some(column), Some(width), Some(count), None) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return None;
    };
    if tag != "?2026" {
        return None;
    }
    let column: i64 = column.parse().ok()?;
    let width: i64 = width.parse().ok()?;
    let count: i64 = count.parse().ok()?;
    if column < 0 || width <= 0 || count <= 0 || column > i64::MAX - width {
        return None;
    }
    Some(SourceGeometry {
        column: usize::try_from(column).ok()?,
        cell_width: usize::try_from(width).ok()?,
        scalar_count: usize::try_from(count).ok()?,
    })
}

fn apply_sgr(attr: &mut AnsiAttr, args: &str) {
    let codes: Vec<i64> = if args.is_empty() {
        vec![0]
    } else {
        args.split(';')
            .filter(|field| !field.is_empty())
            .filter_map(|field| field.parse().ok())
            .collect()
    };
    let mut index = 0;
    while index < codes.len() {
        let code = codes[index];
        match code {
            0 => *attr = AnsiAttr::DEFAULT,
            1 => attr.bold = true,
            4 => attr.underline = true,
            22 => attr.bold = false,
            24 => attr.underline = false,
            30..=37 => attr.fg = named(code - 30),
            39 => attr.fg = AnsiColor::Default,
            40..=47 => attr.bg = named(code - 40),
            49 => attr.bg = AnsiColor::Default,
            90..=97 => attr.fg = bright(code - 90),
            100..=107 => attr.bg = bright(code - 100),
            38 | 48 => {
                if let Some((color, next)) = extended_color(&codes, index + 1) {
                    if code == 38 {
                        attr.fg = color;
                    } else {
                        attr.bg = color;
                    }
                    index = next;
                }
            }
            _ => {}
        }
        index += 1;
    }
}

fn named(offset: i64) -> AnsiColor {
    NamedColor::from_offset(offset).map_or(AnsiColor::Default, AnsiColor::Named)
}

fn bright(offset: i64) -> AnsiColor {
    NamedColor::from_offset(offset).map_or(AnsiColor::Default, AnsiColor::Bright)
}

/// Reads `5;n` or `2;r;g;b` starting at `start`; returns the color and the index of its last
/// code.
fn extended_color(codes: &[i64], start: usize) -> Option<(AnsiColor, usize)> {
    match codes.get(start)? {
        5 => {
            let index = clamp_u8(*codes.get(start + 1)?);
            Some((AnsiColor::Indexed(index), start + 1))
        }
        2 => {
            let r = clamp_u8(*codes.get(start + 1)?);
            let g = clamp_u8(*codes.get(start + 2)?);
            let b = clamp_u8(*codes.get(start + 3)?);
            Some((AnsiColor::Rgb(Rgb::new(r, g, b)), start + 3))
        }
        _ => None,
    }
}

fn clamp_u8(value: i64) -> u8 {
    u8::try_from(value.clamp(0, 255)).unwrap_or(u8::MAX)
}
