//! The command composer and the live input translator, ported from
//! `ios/CmuxRemote/Keyboard/CommandComposer.swift`, and the live echo strip of
//! `Workspace/WorkspaceView.swift` (`rememberLiveInputText`, `rememberLiveInputKey`).
//!
//! Drafts, history and the echo hold what the user typed, so `Debug` prints sizes only.

use std::collections::BTreeSet;
use std::fmt;

use cmux_proto::{Key, KeyModifier};
use unicode_segmentation::UnicodeSegmentation;

/// How many commands the history keeps (`maxHistoryCount`).
pub const MAX_HISTORY_COUNT: usize = 80;

/// How many characters the live echo keeps (`suffix(48)`).
pub const LIVE_ECHO_LIMIT: usize = 48;

/// The command field's state (`CommandComposer`).
#[derive(Clone, PartialEq, Eq, Default)]
pub struct CommandComposer {
    /// The text in the command field.
    pub draft: String,
    history: Vec<String>,
    /// Modifiers for the next [`CommandComposer::key`]. Nothing in the ACTIVE view toggles
    /// them, as in Swift, so symbol keys always send text.
    pub active_modifiers: BTreeSet<KeyModifier>,
    /// A submit is in flight.
    pub is_sending: bool,
    /// The last send's failure (`String(describing: error)`).
    pub error_message: Option<String>,
    history_cursor: Option<usize>,
}

impl fmt::Debug for CommandComposer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandComposer")
            .field("draft", &format_args!("<{} bytes>", self.draft.len()))
            .field("history", &format_args!("<{} entries>", self.history.len()))
            .field("active_modifiers", &self.active_modifiers)
            .field("is_sending", &self.is_sending)
            .field("has_error", &self.error_message.is_some())
            .field("history_cursor", &self.history_cursor)
            .finish()
    }
}

/// Swift's `trimmingCharacters(in: .whitespacesAndNewlines)`.
pub fn trimmed(text: &str) -> &str {
    text.trim()
}

impl CommandComposer {
    /// Submitted commands, oldest first.
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// `canSubmit`: the trimmed draft is not empty and nothing is in flight.
    pub fn can_submit(&self) -> bool {
        !trimmed(&self.draft).is_empty() && !self.is_sending
    }

    /// Appends `text` to the draft.
    pub fn insert(&mut self, text: &str) {
        self.draft.push_str(text);
        self.error_message = None;
        self.history_cursor = None;
    }

    /// Appends clipboard text, if there is any.
    pub fn paste(&mut self, text: Option<&str>) {
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            self.insert(text);
        }
    }

    /// Turns a modifier on or off. Nothing calls this in either app at `87bf21f`, so the
    /// one-shot modifier is ported but unreachable, as it is on iOS.
    pub fn toggle(&mut self, modifier: KeyModifier) {
        if !self.active_modifiers.remove(&modifier) {
            self.active_modifiers.insert(modifier);
        }
        self.error_message = None;
    }

    /// The named key with the active modifiers, which are then cleared.
    pub fn key(&mut self, name: &str) -> Key {
        let modifiers = std::mem::take(&mut self.active_modifiers);
        Key::named(name, modifiers)
    }

    /// Steps back through the history into the draft.
    pub fn previous_history(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next = match self.history_cursor {
            Some(cursor) => cursor.saturating_sub(1),
            None => self.history.len() - 1,
        };
        self.history_cursor = Some(next);
        self.draft.clone_from(&self.history[next]);
    }

    /// Steps forward through the history; past the newest entry the draft empties.
    pub fn next_history(&mut self) {
        let Some(cursor) = self.history_cursor else {
            return;
        };
        let next = cursor + 1;
        if next >= self.history.len() {
            self.history_cursor = None;
            self.draft.clear();
        } else {
            self.history_cursor = Some(next);
            self.draft.clone_from(&self.history[next]);
        }
    }

    /// Starts a submit: returns the trimmed command, or `None` when it is empty or a submit is
    /// already in flight.
    pub fn begin_submit(&mut self) -> Option<String> {
        let command = trimmed(&self.draft);
        if command.is_empty() || self.is_sending {
            return None;
        }
        let command = command.to_owned();
        self.is_sending = true;
        self.error_message = None;
        Some(command)
    }

    /// The submit of `command` succeeded.
    pub fn complete_submit(&mut self, command: &str) {
        self.record(command);
        self.draft.clear();
        self.history_cursor = None;
        self.is_sending = false;
    }

    /// The submit failed with `error`.
    pub fn fail_submit(&mut self, error: impl Into<String>) {
        self.error_message = Some(error.into());
        self.is_sending = false;
    }

    /// Clears the error line.
    pub fn clear_error(&mut self) {
        self.error_message = None;
    }

    /// `submit(send:)`: sends the command with a trailing newline through `send`.
    pub fn submit(&mut self, send: impl FnOnce(&str) -> Result<(), String>) {
        let Some(command) = self.begin_submit() else {
            return;
        };
        let line = if command.ends_with('\n') {
            command.clone()
        } else {
            format!("{command}\n")
        };
        match send(&line) {
            Ok(()) => self.complete_submit(&command),
            Err(error) => self.fail_submit(error),
        }
    }

    fn record(&mut self, command: &str) {
        if self.history.last().map(String::as_str) != Some(command) {
            self.history.push(command.to_owned());
        }
        if self.history.len() > MAX_HISTORY_COUNT {
            let excess = self.history.len() - MAX_HISTORY_COUNT;
            self.history.drain(..excess);
        }
    }
}

/// What one edit in the LIVE field sends (`LiveTerminalInputAction`).
#[derive(Clone, PartialEq, Eq)]
pub enum LiveInputAction {
    /// `surface.send_text`.
    Text(String),
    /// `surface.send_key`.
    Key(Key),
}

impl fmt::Debug for LiveInputAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => write!(f, "Text(<{} bytes>)", text.len()),
            Self::Key(key) => f.debug_tuple("Key").field(key).finish(),
        }
    }
}

/// The most Backspace keys one deletion sends: the relay's rate limit for `surface.` calls
/// per second (`Sources/RelayCore/RateLimiter.swift:25`), past which it refuses them anyway.
pub const MAX_DELETIONS: usize = 200;

/// Turns LIVE field edits into sends (`LiveTerminalInputTranslator`).
pub struct LiveInputTranslator;

impl LiveInputTranslator {
    /// Typed or pasted text: line breaks become Enter keys and the rest is sent as text.
    /// Text with Hangul is held back for local composition and sends nothing.
    pub fn interpret(text: &str) -> Vec<LiveInputAction> {
        if text.is_empty() || Self::contains_hangul(text) {
            return Vec::new();
        }
        let mut actions = Vec::new();
        let mut buffer = String::new();
        // Swift iterates Characters (grapheme clusters): "\r\n" is one cluster and stays text.
        for character in text.graphemes(true) {
            if character == "\n" || character == "\r" {
                if !buffer.is_empty() {
                    actions.push(LiveInputAction::Text(std::mem::take(&mut buffer)));
                }
                actions.push(LiveInputAction::Key(Key::Enter));
            } else {
                buffer.push_str(character);
            }
        }
        if !buffer.is_empty() {
            actions.push(LiveInputAction::Text(buffer));
        }
        actions
    }

    /// `count` deletions become as many Backspace keys.
    ///
    /// Safety guard: at most [`MAX_DELETIONS`], where Swift builds `count` of them, so a
    /// huge count cannot exhaust memory.
    pub fn interpret_deletion(count: i64) -> Vec<LiveInputAction> {
        let count = usize::try_from(count).unwrap_or(0).min(MAX_DELETIONS);
        vec![LiveInputAction::Key(Key::Backspace); count]
    }

    /// Whether the field edits locally instead of sending: while composing Hangul.
    pub fn should_use_local_editing(current: &str, replacement: &str) -> bool {
        Self::contains_hangul(current) || Self::contains_hangul(replacement)
    }

    /// Whether `text` has a Hangul jamo or syllable.
    pub fn contains_hangul(text: &str) -> bool {
        text.chars().any(|c| {
            matches!(
                u32::from(c),
                0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xD7B0..=0xD7FF
            )
        })
    }
}

/// How typed input reaches the terminal (`TerminalInputMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalInputMode {
    /// The command field: edit a line, then submit it.
    #[default]
    Command,
    /// Every keystroke is sent at once.
    Live,
}

impl TerminalInputMode {
    /// The mode toggle's label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Command => "CMD",
            Self::Live => "LIVE",
        }
    }
}

/// The last [`LIVE_ECHO_LIMIT`] characters (grapheme clusters) of `text`.
fn suffix(text: &str, limit: usize) -> String {
    let count = text.graphemes(true).count();
    text.graphemes(true)
        .skip(count.saturating_sub(limit))
        .collect()
}

/// `rememberLiveInputText`: appends sent text to the echo, spaces shown as `␠`. The caller
/// checks that LIVE mode is on.
pub fn remember_live_text(echo: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    let visible = text.replace(' ', "␠");
    *echo = suffix(&format!("{echo}{visible}"), LIVE_ECHO_LIMIT);
}

/// `rememberLiveInputKey`: shows a sent key in the echo. The caller checks that LIVE mode is
/// on.
pub fn remember_live_key(echo: &mut String, key: &Key) {
    match key {
        Key::Backspace => {
            if echo.is_empty() {
                "⌫".clone_into(echo);
            } else if let Some((start, _)) = echo.grapheme_indices(true).next_back() {
                echo.truncate(start);
            }
        }
        Key::Enter => "↵".clone_into(echo),
        Key::Tab => *echo = suffix(&format!("{echo}⇥"), LIVE_ECHO_LIMIT),
        Key::Esc => "esc".clone_into(echo),
        other => *echo = other.encode(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmux_proto::{Key, KeyModifier};

    /// `submit(send:)` with a send that succeeds, recording what was sent.
    fn submit_ok(composer: &mut CommandComposer, sent: &mut Vec<String>) {
        composer.submit(|text| {
            sent.push(text.to_owned());
            Ok(())
        });
    }

    #[test]
    fn submit_sends_a_newline_and_records_history() {
        // testSubmitSendsNewlineAndRecordsHistory
        let mut composer = CommandComposer {
            draft: "ls -alh".to_owned(),
            ..CommandComposer::default()
        };
        let mut sent = Vec::new();
        submit_ok(&mut composer, &mut sent);
        assert_eq!(sent, ["ls -alh\n"]);
        assert_eq!(composer.history(), ["ls -alh"]);
        assert_eq!(composer.draft, "");
        assert!(!composer.is_sending);
    }

    #[test]
    fn history_navigation_walks_back_and_forward() {
        // testHistoryNavigation
        let mut composer = CommandComposer::default();
        let mut sent = Vec::new();
        composer.draft = "pwd".to_owned();
        submit_ok(&mut composer, &mut sent);
        composer.draft = "git status".to_owned();
        submit_ok(&mut composer, &mut sent);

        composer.previous_history();
        assert_eq!(composer.draft, "git status");
        composer.previous_history();
        assert_eq!(composer.draft, "pwd");
        composer.previous_history();
        assert_eq!(
            composer.draft, "pwd",
            "the cursor stops at the oldest entry"
        );
        composer.next_history();
        assert_eq!(composer.draft, "git status");
        composer.next_history();
        assert_eq!(composer.draft, "");
        composer.next_history();
        assert_eq!(composer.draft, "", "past the end there is no cursor");
    }

    #[test]
    fn previous_history_with_no_history_keeps_the_draft() {
        let mut composer = CommandComposer {
            draft: "half typed".to_owned(),
            ..CommandComposer::default()
        };
        composer.previous_history();
        assert_eq!(composer.draft, "half typed");
    }

    #[test]
    fn a_modifier_is_one_shot() {
        // testModifierKeyIsOneShot
        let mut composer = CommandComposer::default();
        composer.toggle(KeyModifier::Ctrl);
        let key = composer.key("c");
        assert_eq!(key.encode(), "ctrl+c");
        assert!(composer.active_modifiers.is_empty());
        assert_eq!(composer.key("c"), Key::named("c", []));
    }

    #[test]
    fn toggle_flips_membership_and_clears_the_error() {
        let mut composer = CommandComposer {
            error_message: Some("boom".to_owned()),
            ..CommandComposer::default()
        };
        composer.toggle(KeyModifier::Alt);
        assert!(composer.active_modifiers.contains(&KeyModifier::Alt));
        assert_eq!(composer.error_message, None);
        composer.toggle(KeyModifier::Alt);
        assert!(composer.active_modifiers.is_empty());
    }

    #[test]
    fn paste_appends_to_the_draft() {
        // testPasteAppendsDraft
        let mut composer = CommandComposer {
            draft: "echo ".to_owned(),
            ..CommandComposer::default()
        };
        composer.paste(Some("hello"));
        assert_eq!(composer.draft, "echo hello");
        composer.paste(Some(""));
        composer.paste(None);
        assert_eq!(composer.draft, "echo hello");
    }

    #[test]
    fn insert_resets_the_history_cursor_and_error() {
        let mut composer = CommandComposer::default();
        let mut sent = Vec::new();
        composer.draft = "pwd".to_owned();
        submit_ok(&mut composer, &mut sent);
        composer.previous_history();
        composer.error_message = Some("boom".to_owned());
        composer.insert(" -L");
        assert_eq!(composer.draft, "pwd -L");
        assert_eq!(composer.error_message, None);
        composer.next_history();
        assert_eq!(composer.draft, "pwd -L", "insert dropped the cursor");
    }

    #[test]
    fn a_failed_submit_keeps_the_draft_and_reports_the_error() {
        // testSubmitFailureKeepsDraftAndReportsError
        let mut composer = CommandComposer {
            draft: "date".to_owned(),
            ..CommandComposer::default()
        };
        composer.submit(|_| Err("offline".to_owned()));
        assert_eq!(composer.draft, "date");
        assert!(!composer.is_sending);
        assert_eq!(composer.error_message.as_deref(), Some("offline"));
        assert!(composer.history().is_empty());
    }

    #[test]
    fn begin_submit_trims_and_refuses_empty_or_busy() {
        let mut composer = CommandComposer {
            draft: " \n\t ".to_owned(),
            ..CommandComposer::default()
        };
        assert!(!composer.can_submit());
        assert_eq!(composer.begin_submit(), None);
        composer.draft = "  make test \n".to_owned();
        assert!(composer.can_submit());
        assert_eq!(composer.begin_submit().as_deref(), Some("make test"));
        assert!(composer.is_sending);
        assert!(!composer.can_submit());
        assert_eq!(
            composer.begin_submit(),
            None,
            "a submit is already in flight"
        );
    }

    #[test]
    fn submit_keeps_an_existing_trailing_newline() {
        // `command.hasSuffix("\n") ? command : command + "\n"`; the trim removes it first, so
        // the newline is always added once.
        let mut composer = CommandComposer {
            draft: "uptime\n".to_owned(),
            ..CommandComposer::default()
        };
        let mut sent = Vec::new();
        submit_ok(&mut composer, &mut sent);
        assert_eq!(sent, ["uptime\n"]);
    }

    #[test]
    fn history_skips_a_repeat_of_the_last_entry_and_keeps_the_newest_80() {
        let mut composer = CommandComposer::default();
        composer.complete_submit("ls");
        composer.complete_submit("ls");
        assert_eq!(composer.history(), ["ls"]);
        // Only the last entry is compared, so an older command comes back.
        composer.complete_submit("pwd");
        composer.complete_submit("ls");
        assert_eq!(composer.history(), ["ls", "pwd", "ls"]);
        for i in 0..100 {
            composer.complete_submit(&format!("cmd {i}"));
        }
        assert_eq!(composer.history().len(), MAX_HISTORY_COUNT);
        assert_eq!(composer.history()[0], "cmd 20");
        assert_eq!(composer.history()[79], "cmd 99");
    }

    #[test]
    fn debug_output_leaves_typed_text_out() {
        let mut composer = CommandComposer {
            draft: "secret-token".to_owned(),
            ..CommandComposer::default()
        };
        composer.complete_submit("export KEY=hunter2");
        composer.draft = "secret-token".to_owned();
        let debug = format!("{composer:?}");
        assert!(!debug.contains("secret"), "{debug}");
        assert!(!debug.contains("hunter2"), "{debug}");
    }

    #[test]
    fn the_translator_maps_text_newline_and_delete() {
        // testLiveInputTranslatorMapsTextNewlineAndDelete
        assert_eq!(
            LiveInputTranslator::interpret("hello"),
            [LiveInputAction::Text("hello".to_owned())]
        );
        assert_eq!(
            LiveInputTranslator::interpret("\n"),
            [LiveInputAction::Key(Key::Enter)]
        );
        assert_eq!(
            LiveInputTranslator::interpret_deletion(2),
            [
                LiveInputAction::Key(Key::Backspace),
                LiveInputAction::Key(Key::Backspace)
            ]
        );
        assert!(LiveInputTranslator::interpret_deletion(0).is_empty());
        assert!(LiveInputTranslator::interpret_deletion(-3).is_empty());
        assert_eq!(
            LiveInputTranslator::interpret_deletion(i64::MAX).len(),
            MAX_DELETIONS
        );
        assert!(LiveInputTranslator::interpret("").is_empty());
    }

    #[test]
    fn the_translator_splits_text_around_line_breaks() {
        assert_eq!(
            LiveInputTranslator::interpret("ls\rpwd\n"),
            [
                LiveInputAction::Text("ls".to_owned()),
                LiveInputAction::Key(Key::Enter),
                LiveInputAction::Text("pwd".to_owned()),
                LiveInputAction::Key(Key::Enter),
            ]
        );
        // Swift walks Characters, and "\r\n" is one Character that matches neither case, so
        // it stays in the text.
        assert_eq!(
            LiveInputTranslator::interpret("a\r\nb"),
            [LiveInputAction::Text("a\r\nb".to_owned())]
        );
    }

    #[test]
    fn the_translator_holds_back_hangul() {
        // testLiveInputTranslatorSuppressesHangulImmediateSend
        assert!(LiveInputTranslator::interpret("ㅎ").is_empty());
        assert!(LiveInputTranslator::interpret("한").is_empty());
        assert!(LiveInputTranslator::interpret("hello한").is_empty());
        assert!(LiveInputTranslator::contains_hangul("한글"));
        assert!(LiveInputTranslator::contains_hangul("ㅎㅏㄴ"));
        assert!(!LiveInputTranslator::contains_hangul("hello"));
        assert!(!LiveInputTranslator::should_use_local_editing("$ ", "a"));
        assert!(LiveInputTranslator::should_use_local_editing("$ ", "한"));
        assert!(LiveInputTranslator::should_use_local_editing("$ 한", ""));
    }

    #[test]
    fn hangul_ranges_match_swift() {
        for c in [
            '\u{1100}', '\u{11FF}', '\u{3130}', '\u{318F}', '\u{A960}', '\u{A97F}', '\u{AC00}',
            '\u{D7A3}', '\u{D7B0}', '\u{D7FF}',
        ] {
            assert!(
                LiveInputTranslator::contains_hangul(&c.to_string()),
                "{c:?}"
            );
        }
        for c in [
            '\u{10FF}', '\u{1200}', '\u{312F}', '\u{3190}', '\u{D7A4}', '界',
        ] {
            assert!(
                !LiveInputTranslator::contains_hangul(&c.to_string()),
                "{c:?}"
            );
        }
    }

    #[test]
    fn input_mode_labels() {
        assert_eq!(TerminalInputMode::Command.label(), "CMD");
        assert_eq!(TerminalInputMode::Live.label(), "LIVE");
        assert_eq!(TerminalInputMode::default(), TerminalInputMode::Command);
    }

    #[test]
    fn live_echo_records_text_with_visible_spaces() {
        let mut echo = String::new();
        remember_live_text(&mut echo, "ls -la");
        assert_eq!(echo, "ls␠-la");
        remember_live_text(&mut echo, "");
        assert_eq!(echo, "ls␠-la");
    }

    #[test]
    fn live_echo_keeps_the_last_48_characters() {
        let mut echo = String::new();
        remember_live_text(&mut echo, &"a".repeat(40));
        remember_live_text(&mut echo, &"한".repeat(10));
        assert_eq!(echo.chars().count(), 48);
        assert!(echo.ends_with(&"한".repeat(10)));
        remember_live_key(&mut echo, &Key::Tab);
        assert_eq!(echo.chars().count(), 48);
        assert!(echo.ends_with('⇥'));
    }

    #[test]
    fn live_echo_records_keys_as_swift_does() {
        let mut echo = "ab".to_owned();
        remember_live_key(&mut echo, &Key::Backspace);
        assert_eq!(echo, "a");
        remember_live_key(&mut echo, &Key::Backspace);
        assert_eq!(echo, "");
        remember_live_key(&mut echo, &Key::Backspace);
        assert_eq!(echo, "⌫");
        remember_live_key(&mut echo, &Key::Enter);
        assert_eq!(echo, "↵");
        remember_live_key(&mut echo, &Key::Esc);
        assert_eq!(echo, "esc");
        remember_live_key(&mut echo, &Key::named("up", [KeyModifier::Alt]));
        assert_eq!(echo, "alt+up");
        remember_live_key(&mut echo, &Key::Left);
        assert_eq!(echo, "left");
    }

    #[test]
    fn backspace_removes_one_character_not_one_byte() {
        // `String.removeLast()` removes a Character.
        let mut echo = "e\u{301}".to_owned();
        remember_live_key(&mut echo, &Key::Backspace);
        assert_eq!(echo, "");
    }
}
