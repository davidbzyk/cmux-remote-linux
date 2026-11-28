//! The physical keyboard in LIVE mode: which key presses become `surface.send_key` keys.
//!
//! This is a desktop addition. iOS sends what the software keyboard types; a desktop keyboard
//! also has Escape, arrows, and Ctrl and Alt combinations, which a terminal needs. Text keys
//! arrive as `Event::Text` and go through [`crate::composer::LiveInputTranslator`]; this module
//! maps the rest.

use cmux_proto::{Key, KeyModifier};
use eframe::egui;

/// The key a press sends in LIVE mode, or `None` when the press types text (handled by the
/// text event), is reserved, or has no unambiguous `KeyEncoder` name.
///
/// Named keys (Enter, Tab, Escape, Backspace, Delete, Home, End, Page Up and Down, and the
/// arrows) are sent with any of Ctrl, Alt, and Shift. A letter is sent only with Ctrl or Alt,
/// since without them it types text. Shift+Escape is reserved for leaving the field. Other
/// keys are not sent: `KeyEncoder` joins modifiers with `+`, so a combo such as Ctrl with `+`
/// has no name the relay could split back.
pub fn live_key(key: egui::Key, modifiers: egui::Modifiers) -> Option<Key> {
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
    if let Some(named) = named_key(key) {
        if key == egui::Key::Escape && modifiers.shift {
            return None;
        }
        if held.is_empty() {
            return Some(named);
        }
        return Some(Key::named(named.encode(), held));
    }
    let letter = letter(key)?;
    (modifiers.ctrl || modifiers.alt).then(|| Key::named(letter.to_string(), held))
}

/// Whether a press leaves the LIVE field: Shift+Escape.
pub fn leaves_live_field(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    key == egui::Key::Escape && modifiers.shift && !modifiers.ctrl && !modifiers.alt
}

/// The letter a press types, for an Alt+letter press whose text event must be dropped.
pub fn alt_letter(key: egui::Key, modifiers: egui::Modifiers) -> Option<char> {
    (modifiers.alt && !modifiers.ctrl)
        .then(|| letter(key))
        .flatten()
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

fn letter(key: egui::Key) -> Option<char> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Key as K, Modifiers as M};

    fn encoded(key: K, modifiers: M) -> Option<String> {
        live_key(key, modifiers).map(|k| k.encode())
    }

    #[test]
    fn named_keys_pass_through_plain_and_with_modifiers() {
        assert_eq!(live_key(K::Enter, M::NONE), Some(Key::Enter));
        assert_eq!(live_key(K::Escape, M::NONE), Some(Key::Esc));
        assert_eq!(live_key(K::ArrowUp, M::NONE), Some(Key::Up));
        assert_eq!(live_key(K::PageDown, M::NONE), Some(Key::PageDown));
        assert_eq!(encoded(K::ArrowUp, M::ALT).as_deref(), Some("alt+up"));
        assert_eq!(encoded(K::Tab, M::SHIFT).as_deref(), Some("shift+tab"));
        assert_eq!(
            encoded(K::PageUp, M::CTRL | M::SHIFT).as_deref(),
            Some("ctrl+shift+pgup")
        );
        assert_eq!(
            encoded(K::Backspace, M::ALT).as_deref(),
            Some("alt+backspace")
        );
    }

    #[test]
    fn letters_pass_through_only_with_ctrl_or_alt() {
        assert_eq!(encoded(K::C, M::CTRL).as_deref(), Some("ctrl+c"));
        assert_eq!(encoded(K::D, M::ALT).as_deref(), Some("alt+d"));
        assert_eq!(
            encoded(K::R, M::CTRL | M::SHIFT).as_deref(),
            Some("ctrl+shift+r")
        );
        assert_eq!(live_key(K::A, M::NONE), None, "typed as text");
        assert_eq!(live_key(K::A, M::SHIFT), None, "typed as text");
        assert_eq!(alt_letter(K::D, M::ALT), Some('d'));
        assert_eq!(alt_letter(K::D, M::CTRL | M::ALT), None);
    }

    #[test]
    fn ambiguous_and_text_keys_are_not_sent() {
        assert_eq!(live_key(K::Plus, M::CTRL), None);
        assert_eq!(live_key(K::Num1, M::CTRL), None);
        assert_eq!(live_key(K::Space, M::NONE), None);
        assert_eq!(live_key(K::F5, M::NONE), None);
    }

    #[test]
    fn shift_escape_leaves_the_field_instead_of_sending() {
        assert!(leaves_live_field(K::Escape, M::SHIFT));
        assert!(!leaves_live_field(K::Escape, M::NONE));
        assert_eq!(live_key(K::Escape, M::SHIFT), None);
        assert_eq!(encoded(K::Escape, M::CTRL).as_deref(), Some("ctrl+esc"));
    }
}
