//! Key names for `surface.send_key`.
//!
//! Ported from `SharedKit/KeyEncoder.swift`. A key is encoded as its modifiers in canonical
//! order (`ctrl`, `alt`, `shift`, `cmd`) followed by the key name, joined with `+`, for
//! example `ctrl+shift+c`. Page keys are `pageup` and `pagedown`: Swift writes `pgup` and
//! `pgdn`, which cmux 0.65.2 answers with "Unknown key" (measured live 2026-11-28). Both
//! spellings decode.

use std::collections::BTreeSet;
use std::fmt;

/// A modifier key. The derived ordering is the canonical encoding order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyModifier {
    /// Control.
    Ctrl,
    /// Alt / Option.
    Alt,
    /// Shift.
    Shift,
    /// Command (Super on Linux keyboards).
    Cmd,
}

impl KeyModifier {
    /// The wire name of this modifier.
    pub fn as_str(self) -> &'static str {
        match self {
            KeyModifier::Ctrl => "ctrl",
            KeyModifier::Alt => "alt",
            KeyModifier::Shift => "shift",
            KeyModifier::Cmd => "cmd",
        }
    }

    fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "ctrl" => Some(KeyModifier::Ctrl),
            "alt" => Some(KeyModifier::Alt),
            "shift" => Some(KeyModifier::Shift),
            "cmd" => Some(KeyModifier::Cmd),
            _ => None,
        }
    }
}

/// A key the relay can send to a terminal surface.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// Return.
    Enter,
    /// Tab.
    Tab,
    /// Escape.
    Esc,
    /// Arrow up.
    Up,
    /// Arrow down.
    Down,
    /// Arrow left.
    Left,
    /// Arrow right.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Page up (`pageup`).
    PageUp,
    /// Page down (`pagedown`).
    PageDown,
    /// Backspace.
    Backspace,
    /// Forward delete.
    Delete,
    /// Any other key name, optionally with modifiers (for example `ctrl+c`).
    Named {
        /// Key name, such as `c` or `[`.
        name: String,
        /// Held modifiers.
        modifiers: BTreeSet<KeyModifier>,
    },
}

impl Key {
    /// A named key with the given modifiers.
    pub fn named(
        name: impl Into<String>,
        modifiers: impl IntoIterator<Item = KeyModifier>,
    ) -> Self {
        Key::Named {
            name: name.into(),
            modifiers: modifiers.into_iter().collect(),
        }
    }

    fn raw_name(&self) -> &str {
        match self {
            Key::Enter => "enter",
            Key::Tab => "tab",
            Key::Esc => "esc",
            Key::Up => "up",
            Key::Down => "down",
            Key::Left => "left",
            Key::Right => "right",
            Key::Home => "home",
            Key::End => "end",
            Key::PageUp => "pageup",
            Key::PageDown => "pagedown",
            Key::Backspace => "backspace",
            Key::Delete => "delete",
            Key::Named { name, .. } => name,
        }
    }

    /// Encodes the key for the wire.
    pub fn encode(&self) -> String {
        let mut out = String::new();
        if let Key::Named { modifiers, .. } = self {
            for modifier in modifiers {
                out.push_str(modifier.as_str());
                out.push('+');
            }
        }
        out.push_str(self.raw_name());
        out
    }

    /// Decodes a wire key string.
    ///
    /// Returns `None` for an empty string or an unknown modifier. Empty segments are skipped,
    /// as Swift's `split(separator:)` does, so `ctrl+` decodes as the named key `ctrl`.
    /// A modified key always decodes as [`Key::Named`].
    pub fn decode(raw: &str) -> Option<Self> {
        let mut parts: Vec<&str> = raw.split('+').filter(|p| !p.is_empty()).collect();
        let name = parts.pop()?;
        let mut modifiers = BTreeSet::new();
        for part in parts {
            modifiers.insert(KeyModifier::from_wire(part)?);
        }
        if !modifiers.is_empty() {
            return Some(Key::Named {
                name: name.to_owned(),
                modifiers,
            });
        }
        Some(match name {
            "enter" => Key::Enter,
            "tab" => Key::Tab,
            "esc" => Key::Esc,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" | "pgup" => Key::PageUp,
            "pagedown" | "pgdn" => Key::PageDown,
            "backspace" => Key::Backspace,
            "delete" => Key::Delete,
            other => Key::named(other, []),
        })
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.encode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyModifier::{Alt, Ctrl, Shift};

    #[test]
    fn plain_keys_encode() {
        assert_eq!(Key::Enter.encode(), "enter");
        assert_eq!(Key::Tab.encode(), "tab");
        assert_eq!(Key::Up.encode(), "up");
        assert_eq!(Key::Esc.encode(), "esc");
        assert_eq!(Key::PageUp.encode(), "pageup");
        assert_eq!(Key::PageDown.encode(), "pagedown");
    }

    #[test]
    fn page_keys_decode_from_both_spellings() {
        // cmux 0.65.2 answers `pgup` and `pgdn` with "Unknown key" (measured live 2026-11-28);
        // Swift's `KeyEncoder` still writes them, so they keep decoding.
        assert_eq!(Key::decode("pageup"), Some(Key::PageUp));
        assert_eq!(Key::decode("pagedown"), Some(Key::PageDown));
        assert_eq!(Key::decode("pgup"), Some(Key::PageUp));
        assert_eq!(Key::decode("pgdn"), Some(Key::PageDown));
    }

    #[test]
    fn modifiers_encode_in_canonical_order() {
        assert_eq!(Key::named("c", [Ctrl]).encode(), "ctrl+c");
        assert_eq!(Key::named("c", [Shift, Ctrl]).encode(), "ctrl+shift+c");
        assert_eq!(Key::named("[", [Alt]).encode(), "alt+[");
        assert_eq!(Key::named("up", [Shift]).encode(), "shift+up");
    }

    #[test]
    fn decode_round_trips() {
        for key in [
            Key::Enter,
            Key::Backspace,
            Key::PageDown,
            Key::named("c", [Ctrl]),
            Key::named("c", [Ctrl, Shift]),
            Key::named("x", []),
        ] {
            assert_eq!(Key::decode(&key.encode()), Some(key));
        }
    }

    #[test]
    fn decode_rejects_empty_and_unknown_modifiers() {
        assert_eq!(Key::decode(""), None);
        assert_eq!(Key::decode("+"), None);
        assert_eq!(Key::decode("hyper+c"), None);
    }

    #[test]
    fn decode_skips_empty_segments_like_swift_split() {
        assert_eq!(Key::decode("ctrl+"), Some(Key::named("ctrl", [])));
        assert_eq!(Key::decode("ctrl++c"), Some(Key::named("c", [Ctrl])));
    }

    #[test]
    fn modified_known_name_decodes_as_named() {
        assert_eq!(Key::decode("shift+up"), Some(Key::named("up", [Shift])));
    }

    #[test]
    fn every_modifier_combination_encodes_in_swift_canonical_order() {
        // `KeyEncoder.canonicalOrder` is [ctrl, alt, shift, cmd]. The set is unordered, so each
        // subset must come out in that order whatever order the modifiers were given in.
        let canonical = [
            (Ctrl, "ctrl"),
            (Alt, "alt"),
            (Shift, "shift"),
            (KeyModifier::Cmd, "cmd"),
        ];
        for mask in 1_u8..16 {
            let present: Vec<_> = canonical
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, pair)| *pair)
                .collect();
            let expected = present
                .iter()
                .map(|(_, name)| *name)
                .chain(["x"])
                .collect::<Vec<_>>()
                .join("+");
            let forward = Key::named("x", present.iter().map(|(m, _)| *m));
            let backward = Key::named("x", present.iter().rev().map(|(m, _)| *m));
            assert_eq!(forward.encode(), expected, "mask {mask}");
            assert_eq!(backward.encode(), expected, "mask {mask}");
            // Decoding accepts any order and lands on the same key.
            assert_eq!(Key::decode(&expected), Some(forward.clone()), "mask {mask}");
            let reversed = present
                .iter()
                .rev()
                .map(|(_, name)| *name)
                .chain(["x"])
                .collect::<Vec<_>>()
                .join("+");
            assert_eq!(Key::decode(&reversed), Some(forward), "mask {mask}");
        }
        assert_eq!(
            Key::named("c", [KeyModifier::Cmd, Shift, Alt, Ctrl]).encode(),
            "ctrl+alt+shift+cmd+c"
        );
        assert!(Ctrl < Alt);
        assert!(Alt < Shift);
        assert!(Shift < KeyModifier::Cmd);
    }
}
