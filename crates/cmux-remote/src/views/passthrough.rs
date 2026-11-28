//! The physical keyboard in LIVE mode: which key presses become `surface.send_key` keys.
//!
//! This is a desktop addition. iOS sends what the software keyboard types; a desktop keyboard
//! also has Escape, arrows, and Ctrl and Alt combinations, which a terminal needs. Text keys
//! arrive as `Event::Text` and go through [`crate::composer::LiveInputTranslator`]; this module
//! maps the rest.

use cmux_proto::{Key, KeyModifier};
use eframe::egui;

/// What a key press does in LIVE mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LivePress {
    /// Sent to the terminal as this key.
    Send(Key),
    /// Leaves the LIVE field (Shift+Escape) instead of sending.
    Leave,
    /// Types text, which the text event that follows sends.
    Text,
    /// Not sent, because the relay has no name for it. The combination, written as
    /// `KeyEncoder` writes keys, is for the status line.
    Refused(String),
}

/// What a press does in LIVE mode.
///
/// Named keys (Enter, Tab, Escape, Backspace, Delete, Home, End, Page Up and Down, and the
/// arrows) are sent with any of Ctrl, Alt, and Shift, except plain Shift+Escape, which
/// leaves the field, and Page Up and Down with a modifier, which cmux 0.65.2 answers with
/// "Unknown key" (measured live 2026-11-28). A letter or a digit is sent with Ctrl or Alt and types text without
/// them; other text keys type text unless Ctrl is held. Everything else is refused: the
/// relay's `KeyEncoder` (`Sources/SharedKit/KeyEncoder.swift`) has no function keys or
/// Insert, and it joins modifiers with `+`, so Ctrl with `+` has no name it could split back.
pub fn live_press(key: egui::Key, modifiers: egui::Modifiers) -> LivePress {
    if leaves_live_field(key, modifiers) {
        return LivePress::Leave;
    }
    let held = held(modifiers);
    if let Some(named) = named_key(key) {
        if held.is_empty() {
            return LivePress::Send(named);
        }
        let modified = Key::named(named.encode(), held);
        if matches!(named, Key::PageUp | Key::PageDown) {
            return LivePress::Refused(modified.encode());
        }
        return LivePress::Send(modified);
    }
    if let Some(character) = letter_or_digit(key) {
        return if modifiers.ctrl || modifiers.alt {
            LivePress::Send(Key::named(character.to_string(), held))
        } else {
            LivePress::Text
        };
    }
    if types_text(key) && !modifiers.ctrl {
        return LivePress::Text;
    }
    LivePress::Refused(combination(key, &held))
}

/// Whether a press leaves the LIVE field: Shift+Escape.
fn leaves_live_field(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    key == egui::Key::Escape && modifiers.shift && !modifiers.ctrl && !modifiers.alt
}

/// Whether the text a press also types must be dropped: Alt with a letter or a digit sends
/// the key, and the desktop still types the character.
pub fn drops_text(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    modifiers.alt && !modifiers.ctrl && letter_or_digit(key).is_some()
}

fn held(modifiers: egui::Modifiers) -> Vec<KeyModifier> {
    let mut held = Vec::new();
    if modifiers.ctrl {
        held.push(KeyModifier::Ctrl);
    }
    if modifiers.alt {
        held.push(KeyModifier::Alt);
    }
    if modifiers.shift {
        held.push(KeyModifier::Shift);
    }
    held
}

/// A refused press, written as `KeyEncoder` writes keys: `ctrl+shift+f12`.
fn combination(key: egui::Key, held: &[KeyModifier]) -> String {
    let name = match key {
        egui::Key::Minus => "-".to_owned(),
        key if key.symbol_or_name().chars().count() == 1 => key.symbol_or_name().to_owned(),
        key => key.name().to_lowercase(),
    };
    Key::named(name, held.to_vec()).encode()
}

/// Keys that type a character when no Ctrl is held: punctuation and Space. Letters and
/// digits are handled on their own.
fn types_text(key: egui::Key) -> bool {
    use egui::Key as K;
    matches!(
        key,
        K::Space
            | K::Colon
            | K::Comma
            | K::Backslash
            | K::Slash
            | K::Pipe
            | K::Questionmark
            | K::Exclamationmark
            | K::OpenBracket
            | K::CloseBracket
            | K::OpenCurlyBracket
            | K::CloseCurlyBracket
            | K::Backtick
            | K::Minus
            | K::Period
            | K::Plus
            | K::Equals
            | K::Semicolon
            | K::Quote
    )
}

fn named_key(key: egui::Key) -> Option<Key> {
    use egui::Key as K;
    Some(match key {
        K::Enter => Key::Enter,
        K::Tab => Key::Tab,
        K::Escape => Key::Esc,
        K::Backspace => Key::Backspace,
        K::Delete => Key::Delete,
        K::Home => Key::Home,
        K::End => Key::End,
        K::PageUp => Key::PageUp,
        K::PageDown => Key::PageDown,
        K::ArrowUp => Key::Up,
        K::ArrowDown => Key::Down,
        K::ArrowLeft => Key::Left,
        K::ArrowRight => Key::Right,
        _ => return None,
    })
}

fn letter_or_digit(key: egui::Key) -> Option<char> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key as K, Modifiers as M};

    fn encoded(key: K, modifiers: M) -> Option<String> {
        match live_press(key, modifiers) {
            LivePress::Send(key) => Some(key.encode()),
            _ => None,
        }
    }

    fn refused(key: K, modifiers: M) -> Option<String> {
        match live_press(key, modifiers) {
            LivePress::Refused(combo) => Some(combo),
            _ => None,
        }
    }

    #[test]
    fn named_keys_pass_through_plain_and_with_modifiers() {
        assert_eq!(live_press(K::Enter, M::NONE), LivePress::Send(Key::Enter));
        assert_eq!(live_press(K::Escape, M::NONE), LivePress::Send(Key::Esc));
        assert_eq!(live_press(K::ArrowUp, M::NONE), LivePress::Send(Key::Up));
        assert_eq!(
            live_press(K::PageDown, M::NONE),
            LivePress::Send(Key::PageDown)
        );
        assert_eq!(encoded(K::ArrowUp, M::ALT).as_deref(), Some("alt+up"));
        assert_eq!(encoded(K::Tab, M::SHIFT).as_deref(), Some("shift+tab"));
        assert_eq!(
            encoded(K::Backspace, M::ALT).as_deref(),
            Some("alt+backspace")
        );
    }

    #[test]
    fn letters_and_digits_pass_through_only_with_ctrl_or_alt() {
        assert_eq!(encoded(K::C, M::CTRL).as_deref(), Some("ctrl+c"));
        assert_eq!(encoded(K::D, M::ALT).as_deref(), Some("alt+d"));
        assert_eq!(
            encoded(K::R, M::CTRL | M::SHIFT).as_deref(),
            Some("ctrl+shift+r")
        );
        assert_eq!(encoded(K::Num1, M::CTRL).as_deref(), Some("ctrl+1"));
        assert_eq!(encoded(K::Num0, M::ALT).as_deref(), Some("alt+0"));
        assert_eq!(live_press(K::A, M::NONE), LivePress::Text);
        assert_eq!(live_press(K::A, M::SHIFT), LivePress::Text);
        assert_eq!(live_press(K::Num7, M::NONE), LivePress::Text);
    }

    #[test]
    fn alt_with_a_letter_or_digit_drops_the_text_it_also_types() {
        assert!(drops_text(K::D, M::ALT));
        assert!(drops_text(K::Num3, M::ALT));
        assert!(!drops_text(K::D, M::CTRL | M::ALT), "ctrl types nothing");
        assert!(!drops_text(K::D, M::NONE));
        assert!(!drops_text(K::Period, M::ALT));
    }

    #[test]
    fn keys_the_relay_cannot_name_are_refused_with_their_combination() {
        assert_eq!(refused(K::Plus, M::CTRL).as_deref(), Some("ctrl++"));
        assert_eq!(refused(K::Minus, M::CTRL).as_deref(), Some("ctrl+-"));
        assert_eq!(refused(K::Space, M::CTRL).as_deref(), Some("ctrl+space"));
        assert_eq!(refused(K::F5, M::NONE).as_deref(), Some("f5"));
        assert_eq!(
            refused(K::F12, M::CTRL | M::SHIFT).as_deref(),
            Some("ctrl+shift+f12")
        );
        assert_eq!(refused(K::Insert, M::NONE).as_deref(), Some("insert"));
    }

    #[test]
    fn page_keys_with_a_modifier_are_refused() {
        // cmux 0.65.2 answers "Unknown key" for `shift+pageup` and `ctrl+shift+pageup`
        // (measured live 2026-11-28), so they are not sent.
        assert_eq!(
            refused(K::PageUp, M::CTRL | M::SHIFT).as_deref(),
            Some("ctrl+shift+pageup")
        );
        assert_eq!(
            refused(K::PageDown, M::SHIFT).as_deref(),
            Some("shift+pagedown")
        );
        assert_eq!(refused(K::PageUp, M::ALT).as_deref(), Some("alt+pageup"));
        assert_eq!(live_press(K::PageUp, M::NONE), LivePress::Send(Key::PageUp));
    }

    #[test]
    fn text_keys_without_ctrl_type_text() {
        assert_eq!(live_press(K::Space, M::NONE), LivePress::Text);
        assert_eq!(live_press(K::Period, M::SHIFT), LivePress::Text);
        assert_eq!(live_press(K::Comma, M::ALT), LivePress::Text);
    }

    #[test]
    fn only_shift_escape_leaves_the_field() {
        assert_eq!(live_press(K::Escape, M::SHIFT), LivePress::Leave);
        assert_eq!(encoded(K::Escape, M::CTRL).as_deref(), Some("ctrl+esc"));
        assert_eq!(
            encoded(K::Escape, M::CTRL | M::SHIFT).as_deref(),
            Some("ctrl+shift+esc")
        );
        assert_eq!(
            encoded(K::Escape, M::ALT | M::SHIFT).as_deref(),
            Some("alt+shift+esc")
        );
    }
}
