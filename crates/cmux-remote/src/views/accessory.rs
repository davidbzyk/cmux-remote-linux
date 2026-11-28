//! The command deck under the terminal, ported from `terminalAccessory` and its parts in
//! `Workspace/WorkspaceView.swift`: the CMD and LIVE composer, the utility keys, the
//! attachment slots (M6), scroll to bottom, submit, the input feedback, and the shortcut keys.
//!
//! Every height is computed before anything is painted, so the panel never lags a frame
//! behind its content as a measured height would.

use std::sync::Arc;

use cmux_proto::{Key, KeyModifier};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Event, EventFilter, Frame, Galley, Id, Margin,
    Pos2, Rect, Response, Role, Sense, Shadow, Spinner, TextEdit, Ui, UiBuilder, Vec2, pos2,
    text::LayoutJob, vec2,
};

use crate::active_state::{ActiveState, WorkspaceAccessoryLayout};
use crate::composer::{LiveInputTranslator, TerminalInputMode};
use crate::icons::{self, Icon};
use crate::theme::{self, Weight};
use crate::view_model::UiAction;
use crate::views::passthrough::{self, LivePress};
use crate::widgets;

/// The side of an `IconKey`, the submit button, and an attachment slot.
const CONTROL: f32 = 44.0;

/// Width of the stacked deck's control row (`HStack(spacing: 4)`): three utility keys
/// 4 pt apart, two attachment slots 8 pt apart, scroll, and submit.
const STACKED_CONTROL_ROW_WIDTH: f32 = 7.0 * CONTROL + 3.0 * 4.0 + 2.0 * 4.0 + 8.0;

/// `KeyButton`'s minimum height in the stacked rows, and in the landscape row.
const KEY_HEIGHT: f32 = 34.0;
const PAD_KEY_HEIGHT: f32 = 44.0;
/// Spacing between keys and between the two stacked key rows.
const KEY_SPACING: f32 = 4.0;
/// `inputFeedback(lineLimit: 1, maxWidth: 180)` in the landscape deck.
const PAD_FEEDBACK_MAX_WIDTH: f32 = 180.0;
/// How long a clipboard read requested by the paste key stays open. eframe reads the clipboard
/// synchronously after the frame and answers on the next frame, or never when the clipboard
/// holds no text, so this is only a bound.
const PASTE_WAIT_SECS: f64 = 1.0;

/// The status line when the clipboard sent nothing within [`PASTE_WAIT_SECS`].
const CLIPBOARD_SENT_NOTHING: &str = "Clipboard did not return text";

/// The status line before a LIVE key the relay has no name for, such as `f5`.
const KEY_NOT_SENT: &str = "Not sent: ";

/// The two text fields of the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Command,
    Live,
}

/// The deck's own view state: focus requests, a clipboard read in flight, and a click on the
/// terminal waiting to be applied.
#[derive(Debug, Default)]
pub struct AccessoryUi {
    focus: Option<Field>,
    /// The field that had focus when this frame began. A click on a deck control takes focus
    /// from the field in egui; iOS buttons never take first responder, so the deck hands it
    /// back.
    last_focus: Option<Field>,
    awaiting_paste: Option<PasteRequest>,
    /// The terminal was clicked to type this frame (see [`terminal_clicked`]).
    terminal_click: bool,
}

/// Whether the CMD field has keyboard focus.
pub fn command_field_focused(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.has_focus(field_id(Field::Command)))
}

/// Records a click on the terminal canvas, a desktop addition
/// (`docs/specs/0007-click-to-type.md`). The next [`show`] applies it after the requested
/// paste is taken and before the deck is drawn: CMD mode with an empty draft switches to LIVE
/// through the chip's own switch, CMD mode with a draft focuses the CMD field and keeps the
/// draft, and LIVE mode gives the LIVE field focus. It is dropped when the deck may not take
/// keys or is not interactive then.
pub fn terminal_clicked(state: &mut AccessoryUi) {
    state.terminal_click = true;
}

/// `toggleInputMode` (`WorkspaceView.swift:627-641`): the CMD/LIVE chip's switch. The model
/// clears the echo, and the draft on the way to LIVE; focus moves to the new mode's field.
fn toggle_input_mode(active: &mut ActiveState, state: &mut AccessoryUi) {
    state.focus = Some(match active.toggle_input_mode() {
        TerminalInputMode::Command => Field::Command,
        TerminalInputMode::Live => Field::Live,
    });
}

/// A click on the terminal: LIVE, with the LIVE field focused. A click never throws away
/// typed text, so with a draft in the CMD field it stays in CMD and focuses that field
/// instead of running the chip's switch, which clears the draft.
fn type_into_terminal(active: &mut ActiveState, state: &mut AccessoryUi) {
    state.focus = Some(match active.view.input_mode {
        TerminalInputMode::Command if !active.view.composer.draft.is_empty() => Field::Command,
        TerminalInputMode::Command => {
            toggle_input_mode(active, state);
            return;
        }
        TerminalInputMode::Live => Field::Live,
    });
}

/// A clipboard read the paste key asked for, and the mode and surface it was asked under.
#[derive(Debug)]
struct PasteRequest {
    asked: f64,
    mode: TerminalInputMode,
    surface_id: Option<String>,
}

/// What the shortcut keys do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shortcut {
    Esc,
    CtrlC,
    Tab,
    Left,
    Up,
    Down,
    Right,
    Ok,
    Slash,
    Dollar,
    SlashNew,
    Space,
    OptionUp,
    OptionDown,
}

/// A `KeyButton`: its label, its accessibility label, and its identifier
/// (`accessibilityLabel ?? label`, or the option keys' own identifiers).
struct KeySpec {
    label: &'static str,
    accessibility: &'static str,
    identifier: &'static str,
    shortcut: Shortcut,
}

const fn key(label: &'static str, accessibility: &'static str, shortcut: Shortcut) -> KeySpec {
    KeySpec {
        label,
        accessibility,
        identifier: accessibility,
        shortcut,
    }
}

/// `primaryShortcutRow`.
const PRIMARY: [KeySpec; 7] = [
    key("esc", "esc", Shortcut::Esc),
    key("^C", "send ctrl c", Shortcut::CtrlC),
    key("tab", "tab", Shortcut::Tab),
    key("←", "send left arrow", Shortcut::Left),
    key("↑", "send up arrow", Shortcut::Up),
    key("↓", "send down arrow", Shortcut::Down),
    key("→", "send right arrow", Shortcut::Right),
];

/// `secondaryShortcutRow`, with `optionUpShortcut()` and `optionDownShortcut()`.
const SECONDARY: [KeySpec; 7] = [
    key("OK", "send OK and enter", Shortcut::Ok),
    key("/", "/", Shortcut::Slash),
    key("$", "$", Shortcut::Dollar),
    key("/new", "send slash new shortcut", Shortcut::SlashNew),
    key("␣", "send space for omx selection", Shortcut::Space),
    KeySpec {
        label: "⌥ ↑",
        accessibility: "Send Option Up arrow",
        identifier: "OptionUpShortcutButton",
        shortcut: Shortcut::OptionUp,
    },
    KeySpec {
        label: "⌥ ↓",
        accessibility: "Send Option Down arrow",
        identifier: "OptionDownShortcutButton",
        shortcut: Shortcut::OptionDown,
    },
];

fn run_shortcut(shortcut: Shortcut, active: &mut ActiveState) -> Vec<UiAction> {
    match shortcut {
        Shortcut::Esc => active.send_key(Key::Esc),
        Shortcut::CtrlC => active.send_key(Key::named("c", vec![KeyModifier::Ctrl])),
        Shortcut::Tab => active.send_key(Key::Tab),
        Shortcut::Left => active.send_key(Key::Left),
        Shortcut::Up => active.send_key(Key::Up),
        Shortcut::Down => active.send_key(Key::Down),
        Shortcut::Right => active.send_key(Key::Right),
        Shortcut::Ok => active.send_ok(),
        Shortcut::Slash => active.send_symbol("/"),
        Shortcut::Dollar => active.send_symbol("$"),
        Shortcut::SlashNew => active.send_text("/new"),
        Shortcut::Space => active.send_text(" "),
        Shortcut::OptionUp => active.send_key(Key::named("up", vec![KeyModifier::Alt])),
        Shortcut::OptionDown => active.send_key(Key::named("down", vec![KeyModifier::Alt])),
    }
}

/// The ids of the two fields, stable across frames so focus survives.
fn field_id(field: Field) -> Id {
    match field {
        Field::Command => Id::unique("CommandComposerField"),
        Field::Live => Id::unique("LiveInputField"),
    }
}

/// Inner padding of the panel: `(horizontal, vertical)`.
fn panel_padding(layout: WorkspaceAccessoryLayout) -> (f32, f32) {
    match layout {
        WorkspaceAccessoryLayout::PadLandscape => (8.0, 0.0),
        WorkspaceAccessoryLayout::Stacked => (12.0, 12.0),
    }
}

/// The composer's vertical padding.
fn composer_padding(layout: WorkspaceAccessoryLayout) -> f32 {
    match layout {
        WorkspaceAccessoryLayout::PadLandscape => 0.0,
        WorkspaceAccessoryLayout::Stacked => 10.0,
    }
}

fn toggle_size(layout: WorkspaceAccessoryLayout) -> Vec2 {
    match layout {
        WorkspaceAccessoryLayout::PadLandscape => vec2(44.0, 44.0),
        WorkspaceAccessoryLayout::Stacked => vec2(42.0, 26.0),
    }
}

fn mono14() -> egui::FontId {
    theme::mono_font(14.0, Weight::Regular)
}

fn wrapped(ui: &Ui, text: &str, font: egui::FontId, color: Color32, width: f32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout(text.to_owned(), font, color, width.max(1.0)))
}

fn limited(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    ui.fonts_mut(|f| f.layout_job(job))
}

fn single(ui: &Ui, text: &str, font: egui::FontId, color: Color32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, color))
}

/// Where the composer's text field starts, from the composer's left edge.
fn field_offset(ui: &Ui, layout: WorkspaceAccessoryLayout) -> f32 {
    let dollar = single(ui, "$", theme::display_font(14.0), theme::ACCENT_GREEN);
    12.0 + toggle_size(layout).x + 8.0 + dollar.size().x + 8.0
}

/// The text field's height for `width`.
fn field_height(
    ui: &Ui,
    active: &ActiveState,
    layout: WorkspaceAccessoryLayout,
    width: f32,
) -> f32 {
    let row = ui.fonts_mut(|f| f.row_height(&mono14()));
    match active.view.input_mode {
        TerminalInputMode::Command => match layout {
            // `CommandTextFieldView` is one line, 44 pt tall.
            WorkspaceAccessoryLayout::PadLandscape => 44.0,
            // `TextField(axis: .vertical).lineLimit(1...3)`.
            WorkspaceAccessoryLayout::Stacked => {
                let galley = wrapped(ui, &active.view.composer.draft, mono14(), theme::INK, width);
                // At most three rows; the count is small.
                #[allow(clippy::cast_precision_loss)]
                let rows = galley.rows.len().clamp(1, 3) as f32;
                rows * row
            }
        },
        // A `UITextView` with a 4 pt top inset in `.frame(minHeight: 26, maxHeight: 34)`.
        TerminalInputMode::Live => {
            let galley = wrapped(
                ui,
                &active.view.live_input_echo,
                mono14(),
                theme::INK,
                width,
            );
            #[allow(clippy::cast_precision_loss)]
            let rows = galley.rows.len().max(1) as f32;
            (4.0 + rows * row).clamp(26.0, 34.0)
        }
    }
}

fn composer_height(
    ui: &Ui,
    active: &ActiveState,
    layout: WorkspaceAccessoryLayout,
    width: f32,
) -> f32 {
    let field_width = width - field_offset(ui, layout) - 12.0;
    let content = toggle_size(layout)
        .y
        .max(field_height(ui, active, layout, field_width));
    (content + 2.0 * composer_padding(layout)).max(44.0)
}

/// The input feedback line, when there is one: its marker, its message, and whether it is an
/// error.
struct Feedback {
    marker: Arc<Galley>,
    message: Arc<Galley>,
    is_error: bool,
    text: String,
}

impl Feedback {
    fn size(&self) -> Vec2 {
        vec2(
            self.marker.size().x + 6.0 + self.message.size().x,
            self.marker.size().y.max(self.message.size().y),
        )
    }
}

fn feedback(ui: &Ui, active: &ActiveState, width: f32, rows: usize) -> Option<Feedback> {
    let (message, is_error) = active.input_feedback()?;
    let color = if is_error {
        theme::ACCENT_RED
    } else {
        theme::ACCENT_GREEN
    };
    let marker = single(
        ui,
        if is_error { "!" } else { "›" },
        theme::display_font(11.0),
        color,
    );
    let message_width = width - marker.size().x - 6.0;
    let galley = limited(
        ui,
        message,
        theme::mono_font(11.0, Weight::Regular),
        color,
        message_width,
        rows,
    );
    Some(Feedback {
        marker,
        message: galley,
        is_error,
        text: message.to_owned(),
    })
}

/// The panel's height for a deck `width` points wide.
pub fn panel_height(
    ui: &Ui,
    active: &ActiveState,
    layout: WorkspaceAccessoryLayout,
    width: f32,
) -> f32 {
    let (px, py) = panel_padding(layout);
    let inner = width - 2.0 * px;
    match layout {
        WorkspaceAccessoryLayout::PadLandscape => {
            // The composer row and the key row, both 44 pt: the composer has no vertical
            // padding and its fields are at most 44 pt.
            2.0 * py + composer_height(ui, active, layout, inner).max(CONTROL) + PAD_KEY_HEIGHT
        }
        WorkspaceAccessoryLayout::Stacked => {
            let scale = control_scale(inner);
            let mut height = py
                + composer_height(ui, active, layout, inner)
                + 10.0
                + CONTROL * scale
                + 10.0
                + 2.0 * KEY_HEIGHT
                + KEY_SPACING
                + py;
            if let Some(line) = feedback(ui, active, inner, 2) {
                height += line.size().y + 10.0;
            }
            height
        }
    }
}

/// How much the stacked control row shrinks to fit `inner` points. A safety guard: a window
/// narrower than an iPhone would otherwise push the submit button out of the panel.
fn control_scale(inner: f32) -> f32 {
    (inner / STACKED_CONTROL_ROW_WIDTH).clamp(0.0, 1.0)
}

/// Draws the deck in `panel` and returns the actions it emitted through `actions`.
/// `keyboard` is false while a sheet or a dialog covers the screen: the LIVE field then
/// does not take key presses.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    panel: Rect,
    layout: WorkspaceAccessoryLayout,
    active: &mut ActiveState,
    state: &mut AccessoryUi,
    keyboard: bool,
    interactive: bool,
    actions: &mut Vec<UiAction>,
) {
    let painter = ui.painter();
    let corner = theme::radius(theme::SECTION_RADIUS);
    painter.add(
        Shadow {
            offset: [0, 10],
            blur: 40,
            spread: 0,
            color: theme::HARD_SHADOW,
        }
        .as_shape(panel, corner),
    );
    widgets::paint_bordered(painter, panel, corner, theme::SURFACE, theme::DIVIDER);
    // The panel takes the clicks and the wheel that would otherwise reach the terminal
    // under it.
    let container = ui.interact(panel, Id::unique("TerminalAccessoryPanel"), Sense::click());
    widgets::accessibility_identifier(&container, "TerminalAccessoryPanel");
    widgets::describe(&container, Role::Pane, "Terminal accessory", true);

    state.last_focus = ui.memory(|m| {
        [Field::Command, Field::Live]
            .into_iter()
            .find(|field| m.has_focus(field_id(*field)))
    });
    if interactive {
        take_requested_paste(ui, active, state);
    }
    if std::mem::take(&mut state.terminal_click) && keyboard && interactive {
        type_into_terminal(active, state);
    }

    let (px, py) = panel_padding(layout);
    let inner = panel.shrink2(vec2(px, py));
    let mut deck = Deck {
        layout,
        active,
        state,
        keyboard: keyboard && interactive,
        actions,
    };
    match layout {
        WorkspaceAccessoryLayout::Stacked => deck.stacked(ui, inner),
        WorkspaceAccessoryLayout::PadLandscape => deck.pad_landscape(ui, inner),
    }
}

/// A clipboard read the paste key asked for: the text goes into the draft
/// (`composer.paste(UIPasteboard.general.string)`), not into whichever field has focus.
///
/// A safety guard: while the request is open, every paste event goes into the draft and none
/// reaches the LIVE field, where its line breaks would run in the remote shell. That holds in
/// the frame the input mode or the surface changes too, so the paste is taken before the
/// change ends the request. After [`PASTE_WAIT_SECS`] without one the request ends and the
/// status line says the clipboard sent nothing; a paste after that is the user's own and is
/// routed like any other.
fn take_requested_paste(ui: &Ui, active: &mut ActiveState, state: &mut AccessoryUi) {
    let Some(request) = &state.awaiting_paste else {
        return;
    };
    let (now, pasted) = ui.input_mut(|i| {
        let mut pasted = Vec::new();
        i.events.retain(|event| match event {
            Event::Paste(text) => {
                pasted.push(text.clone());
                false
            }
            _ => true,
        });
        (i.time, pasted)
    });
    if !pasted.is_empty() {
        for text in &pasted {
            active.view.composer.paste(Some(text));
        }
        state.awaiting_paste = None;
    } else if request.mode != active.view.input_mode
        || request.surface_id != active.view.active_surface_id
    {
        state.awaiting_paste = None;
    } else if now - request.asked > PASTE_WAIT_SECS {
        // An empty clipboard sends no event; Swift's `paste(nil)` does nothing.
        state.awaiting_paste = None;
        active.local_input_error(CLIPBOARD_SENT_NOTHING);
    } else {
        ui.ctx().request_repaint();
    }
}

struct Deck<'a> {
    layout: WorkspaceAccessoryLayout,
    active: &'a mut ActiveState,
    state: &'a mut AccessoryUi,
    keyboard: bool,
    actions: &'a mut Vec<UiAction>,
}

impl Deck<'_> {
    /// "Sending a shortcut must preserve keyboard focus": gives focus back to the field that
    /// had it before a control was clicked.
    fn keep_focus(&mut self, ui: &Ui) {
        if self.state.focus.is_none() && self.state.last_focus.is_some() {
            self.state.focus = self.state.last_focus;
            ui.ctx().request_repaint();
        }
    }

    fn stacked(&mut self, ui: &mut Ui, inner: Rect) {
        let mut y = inner.top();
        let composer_h = composer_height(ui, self.active, self.layout, inner.width());
        self.composer(
            ui,
            Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), composer_h)),
        );
        y += composer_h + 10.0;

        // The control row is centered, as an `HStack` in a `VStack` is.
        let scale = control_scale(inner.width());
        let row_width = STACKED_CONTROL_ROW_WIDTH * scale;
        let mut x = inner.center().x - row_width / 2.0;
        let side = CONTROL * scale;
        let gap = 4.0 * scale;
        self.controls(ui, &mut x, y, side, gap, 8.0 * scale);
        y += side + 10.0;

        if let Some(line) = feedback(ui, self.active, inner.width(), 2) {
            let size = line.size();
            paint_feedback(
                ui,
                Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), size.y)),
                line,
            );
            y += size.y + 10.0;
        }

        for row in [&PRIMARY, &SECONDARY] {
            let rect = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), KEY_HEIGHT));
            self.key_row(ui, rect, &row.iter().collect::<Vec<_>>());
            y += KEY_HEIGHT + KEY_SPACING;
        }
    }

    fn pad_landscape(&mut self, ui: &mut Ui, inner: Rect) {
        let gap = 8.0;
        // Utilities (three keys 8 pt apart), attachments (two slots 8 pt apart), scroll and
        // submit, each 8 pt after the composer.
        let controls = 7.0 * CONTROL + 2.0 * gap + gap + 3.0 * gap;
        let composer_w = (inner.width() - gap - controls).max(0.0);
        let top = Rect::from_min_size(inner.min, vec2(composer_w, CONTROL));
        self.composer(ui, top);
        let mut x = top.right() + gap;
        self.controls(ui, &mut x, inner.top(), CONTROL, gap, gap);

        let y = inner.top() + CONTROL;
        let line = feedback(ui, self.active, PAD_FEEDBACK_MAX_WIDTH, 1);
        let feedback_w = line
            .as_ref()
            .map_or(0.0, |l| l.size().x.min(PAD_FEEDBACK_MAX_WIDTH));
        let keys_w = if line.is_some() {
            inner.width() - gap - feedback_w
        } else {
            inner.width()
        };
        let keys =
            Rect::from_min_size(pos2(inner.left(), y), vec2(keys_w.max(0.0), PAD_KEY_HEIGHT));
        self.key_row(
            ui,
            keys,
            &PRIMARY.iter().chain(SECONDARY.iter()).collect::<Vec<_>>(),
        );
        if let Some(line) = line {
            let size = line.size();
            paint_feedback(
                ui,
                Rect::from_min_size(
                    pos2(keys.right() + gap, y + (PAD_KEY_HEIGHT - size.y) / 2.0),
                    vec2(feedback_w, size.y),
                ),
                line,
            );
        }
    }

    /// The utility keys, the attachment slots, scroll, and submit, left to right from `x`.
    fn controls(&mut self, ui: &mut Ui, x: &mut f32, y: f32, side: f32, gap: f32, inner_gap: f32) {
        let utility_gap = match self.layout {
            WorkspaceAccessoryLayout::PadLandscape => 8.0,
            WorkspaceAccessoryLayout::Stacked => gap,
        };
        let mut next = |width: f32, after: f32| {
            let rect = Rect::from_min_size(pos2(*x, y), vec2(width, side));
            *x += width + after;
            rect
        };
        let dismiss = next(side, utility_gap);
        let backspace = next(side, utility_gap);
        let paste = next(side, gap);
        let photo = next(side, inner_gap);
        let files = next(side, gap);
        let scroll = next(side, gap);
        let submit = next(side, 0.0);

        if icon_key(
            ui,
            dismiss,
            Icon::KeyboardChevronCompactDown,
            "Dismiss keyboard",
            "CommandKeyboardDismissButton",
        )
        .clicked()
        {
            ui.memory_mut(|m| {
                m.surrender_focus(field_id(Field::Command));
                m.surrender_focus(field_id(Field::Live));
            });
        }
        if icon_key(
            ui,
            backspace,
            Icon::DeleteLeft,
            "Send terminal backspace",
            "CommandBackspaceButton",
        )
        .clicked()
        {
            self.actions.extend(self.active.send_key(Key::Backspace));
            self.keep_focus(ui);
        }
        if icon_key(
            ui,
            paste,
            Icon::DocOnClipboard,
            "Paste clipboard into command field",
            "CommandPasteButton",
        )
        .clicked()
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            self.state.awaiting_paste = Some(PasteRequest {
                asked: ui.input(|i| i.time),
                mode: self.active.view.input_mode,
                surface_id: self.active.view.active_surface_id.clone(),
            });
            if self.active.view.input_mode == TerminalInputMode::Command {
                self.state.focus = Some(Field::Command);
            }
            self.keep_focus(ui);
        }

        // M6 (attachments): `PhotoAttachButton` and `AttachmentControlSlot` (whose picker is
        // `AttachmentFileButton`) sit here. Both are drawn disabled until M6 gives them an
        // action: Swift dims the file picker this way for a relay without uploads, and the
        // photo button, which works on iOS, is dimmed the same way here for now.
        attachment_placeholder(
            ui,
            photo,
            Icon::PhotoBadgePlus,
            "CommandPhotoAttachButton",
            "Attach photo from device",
        );
        attachment_placeholder(
            ui,
            files,
            Icon::Paperclip,
            "AttachmentFileButton",
            "Attach files",
        );

        if icon_key(
            ui,
            scroll,
            Icon::ArrowDownToLine,
            "Scroll terminal to bottom",
            "TerminalScrollToBottomButton",
        )
        .clicked()
        {
            self.active.request_scroll_to_bottom();
            self.keep_focus(ui);
        }

        if submit_button(ui, submit, self.active.view.composer.is_sending).clicked() {
            self.actions.extend(self.active.submit_command());
            self.keep_focus(ui);
        }
    }

    fn key_row(&mut self, ui: &mut Ui, rect: Rect, keys: &[&KeySpec]) {
        let count = keys.len();
        if count == 0 {
            return;
        }
        // At most fourteen keys; the conversion is exact.
        #[allow(clippy::cast_precision_loss)]
        let n = count as f32;
        let width = ((rect.width() - KEY_SPACING * (n - 1.0)) / n).max(0.0);
        for (i, spec) in keys.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let x = rect.left() + i as f32 * (width + KEY_SPACING);
            let key_rect = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
            if key_button(ui, key_rect, spec).clicked() {
                self.actions
                    .extend(run_shortcut(spec.shortcut, self.active));
                self.keep_focus(ui);
            }
        }
    }

    /// `composerInput`: the mode toggle, `$`, and the CMD or LIVE field.
    fn composer(&mut self, ui: &mut Ui, rect: Rect) {
        let command_focused = ui.memory(|m| m.has_focus(field_id(Field::Command)));
        let corner = theme::radius(theme::KEYCAP_RADIUS);
        let border = if command_focused {
            theme::ACCENT_GREEN
        } else {
            theme::DIVIDER
        };
        widgets::paint_bordered(ui.painter(), rect, corner, theme::SURFACE_SUNKEN, border);

        let mode = self.active.view.input_mode;
        let toggle_rect = Rect::from_min_size(
            pos2(
                rect.left() + 12.0,
                rect.center().y - toggle_size(self.layout).y / 2.0,
            ),
            toggle_size(self.layout),
        );
        if mode_toggle(ui, toggle_rect, mode).clicked() {
            toggle_input_mode(self.active, self.state);
        }

        let dollar = single(ui, "$", theme::display_font(14.0), theme::ACCENT_GREEN);
        let dollar_pos = pos2(
            toggle_rect.right() + 8.0,
            rect.center().y - dollar.size().y / 2.0,
        );
        let field_left = dollar_pos.x + dollar.size().x + 8.0;
        ui.painter().galley(dollar_pos, dollar, theme::ACCENT_GREEN);

        let field_width = (rect.right() - 12.0 - field_left).max(0.0);
        let height = field_height(ui, self.active, self.layout, field_width);
        let field = Rect::from_min_size(
            pos2(field_left, rect.center().y - height / 2.0),
            vec2(field_width, height),
        );
        match mode {
            TerminalInputMode::Command => self.command_field(ui, field),
            TerminalInputMode::Live => self.live_field(ui, field),
        }
    }

    /// The CMD field: Enter submits (Shift+Enter starts a new line), and the field keeps focus
    /// after a submit, since a desktop has no software keyboard to put away.
    fn command_field(&mut self, ui: &mut Ui, field: Rect) {
        let id = field_id(Field::Command);
        let sending = self.active.view.composer.is_sending;
        let focused = ui.memory(|m| m.has_focus(id));
        let mut submit = false;
        if focused && self.keyboard && !sending {
            submit = ui.input_mut(|i| {
                let enter = i.events.iter().position(|e| {
                    matches!(
                        e,
                        Event::Key {
                            key: egui::Key::Enter,
                            pressed: true,
                            modifiers,
                            ..
                        } if !modifiers.shift && !modifiers.ctrl && !modifiers.alt && !modifiers.command
                    )
                });
                enter.map(|p| i.events.remove(p)).is_some()
            });
        }

        let row = ui.fonts_mut(|f| f.row_height(&mono14()));
        if self.active.view.composer.draft.is_empty() {
            let hint = limited(
                ui,
                "type a command…",
                mono14(),
                theme::INK_PLACEHOLDER,
                field.width(),
                1,
            );
            let pos = match self.layout {
                WorkspaceAccessoryLayout::PadLandscape => {
                    pos2(field.left(), field.center().y - hint.size().y / 2.0)
                }
                WorkspaceAccessoryLayout::Stacked => pos2(
                    field.left(),
                    field.top() + (row.min(field.height()) - hint.size().y) / 2.0,
                ),
            };
            ui.painter().galley(pos, hint, theme::INK_PLACEHOLDER);
        }

        // The one-line iPad field centers its text in the whole 44 pt row, which stays the
        // click target.
        let align = match self.layout {
            WorkspaceAccessoryLayout::PadLandscape => Align2::LEFT_CENTER,
            WorkspaceAccessoryLayout::Stacked => Align2::LEFT_TOP,
        };
        let min_height = match self.layout {
            WorkspaceAccessoryLayout::PadLandscape => field.height(),
            WorkspaceAccessoryLayout::Stacked => row,
        };
        let mut child = ui.new_child(UiBuilder::new().max_rect(field).id_salt("command-field"));
        child.set_clip_rect(field.intersect(ui.clip_rect()));
        let draft = &mut self.active.view.composer.draft;
        let response = egui::ScrollArea::vertical()
            .id_salt("command-scroll")
            .max_height(field.height())
            .auto_shrink([false, true])
            .stick_to_bottom(true)
            .show(&mut child, |ui| {
                let edit = TextEdit::multiline(draft)
                    .id(id)
                    .font(mono14())
                    .text_color(theme::INK)
                    .frame(Frame::NONE)
                    .margin(Margin::ZERO)
                    .desired_width(field.width())
                    .desired_rows(1)
                    .min_size(vec2(0.0, min_height))
                    .align(align)
                    .lock_focus(false);
                ui.add_enabled(!sending, edit)
            })
            .inner;
        widgets::accessibility_identifier(&response, "CommandComposerField");
        widgets::describe(&response, Role::TextInput, "Command input", !sending);
        // The field is disabled while a submit is out, as Swift's is, and egui drops focus
        // from a disabled widget, so a focus request waits until the submit returns.
        if self.state.focus == Some(Field::Command) && !sending {
            response.request_focus();
            self.state.focus = None;
        }
        if submit {
            self.actions.extend(self.active.submit_command());
            self.state.focus = Some(Field::Command);
        }
    }

    /// The LIVE field: what is typed goes to the terminal at once, and the field shows the
    /// echo of the last keys. With focus it takes the physical keyboard, Tab, arrows, and
    /// Escape included; Shift+Escape leaves it.
    fn live_field(&mut self, ui: &mut Ui, field: Rect) {
        let id = field_id(Field::Live);
        let echo = self.active.view.live_input_echo.as_str();
        if echo.is_empty() {
            let placeholder = limited(
                ui,
                "Your input is sent immediately…",
                mono14(),
                theme::MUTED,
                field.width(),
                1,
            );
            let rect = Rect::from_min_size(
                pos2(field.left(), field.center().y - placeholder.size().y / 2.0),
                placeholder.size(),
            );
            let label = ui.interact(rect, Id::unique("LiveInputPlaceholder"), Sense::hover());
            widgets::accessibility_identifier(&label, "LiveInputPlaceholder");
            widgets::describe(&label, Role::Label, "Your input is sent immediately…", true);
            ui.painter().galley(rect.min, placeholder, theme::MUTED);
        }

        let response = ui
            .interact(field, id, Sense::click())
            .on_hover_cursor(CursorIcon::Text);
        widgets::accessibility_identifier(&response, "LiveInputField");
        widgets::describe(&response, Role::TextInput, "Live terminal input", true);
        widgets::accessibility_value(&response, || echo.to_owned());
        if response.clicked() || self.state.focus == Some(Field::Live) {
            response.request_focus();
            self.state.focus = None;
        }

        let galley = wrapped(ui, echo, mono14(), theme::INK, field.width());
        let text_pos = pos2(field.left(), field.top() + 4.0);
        let caret = caret_rect(&galley, text_pos);
        ui.painter()
            .with_clip_rect(field.intersect(ui.clip_rect()))
            .galley(text_pos, galley, theme::INK);

        if !response.has_focus() {
            return;
        }
        ui.painter().rect_filled(caret, 0.0, theme::ACCENT_GREEN);
        ui.ctx().output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Terminal,
                rect: field,
                cursor_rect: caret,
                should_interrupt_composition: false,
            });
        });
        if !self.keyboard {
            return;
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
        let events = ui.input_mut(|i| {
            let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut i.events)
                .into_iter()
                .partition(is_live_event);
            i.events = rest;
            mine
        });
        let mut skip_text = false;
        for event in events {
            let skip = std::mem::take(&mut skip_text);
            match event {
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    // Alt with a letter or a digit also types it; that text is not sent.
                    skip_text = passthrough::drops_text(key, modifiers);
                    match passthrough::live_press(key, modifiers) {
                        LivePress::Send(key) => self.actions.extend(self.active.live_key(key)),
                        LivePress::Leave => response.surrender_focus(),
                        LivePress::Text => {}
                        LivePress::Refused(combo) => self
                            .active
                            .local_input_error(&format!("{KEY_NOT_SENT}{combo}")),
                    }
                }
                Event::Text(text) if !skip => {
                    self.actions.extend(live_text(self.active, &text));
                }
                Event::Paste(text) => self.actions.extend(live_text(self.active, &text)),
                Event::Copy => self.actions.extend(
                    self.active
                        .live_key(Key::named("c", vec![KeyModifier::Ctrl])),
                ),
                Event::Cut => self.actions.extend(
                    self.active
                        .live_key(Key::named("x", vec![KeyModifier::Ctrl])),
                ),
                Event::Ime(egui::ImeEvent::Commit(text)) => {
                    self.actions.extend(self.active.live_text(&text));
                }
                _ => {}
            }
        }
    }
}

fn is_live_event(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { .. }
            | Event::Text(_)
            | Event::Paste(_)
            | Event::Copy
            | Event::Cut
            | Event::Ime(_)
    )
}

/// Typed or pasted LIVE text. Line breaks become Enter keys. Text with Hangul is sent as it
/// is: the desktop input method has already composed it. iOS keeps Hangul in the LIVE field
/// and never sends it (`shouldUseLocalEditing`, `WorkspaceView.swift:1370-1386`); the porting
/// map lists that as a Swift bug fixed.
fn live_text(active: &mut ActiveState, text: &str) -> Vec<UiAction> {
    if LiveInputTranslator::contains_hangul(text) {
        active.live_text(text)
    } else {
        active.live_actions(LiveInputTranslator::interpret(text))
    }
}

/// A 2 pt caret after the last glyph of `galley` at `pos`.
fn caret_rect(galley: &Galley, pos: Pos2) -> Rect {
    let end = galley
        .rows
        .last()
        .map_or(Rect::from_min_size(pos, vec2(0.0, 17.0)), |row| {
            Rect::from_min_max(
                pos + vec2(row.rect().right(), row.rect().top()),
                pos + vec2(row.rect().right(), row.rect().bottom()),
            )
        });
    Rect::from_min_max(end.min, pos2(end.min.x + 2.0, end.max.y))
}

fn paint_feedback(ui: &Ui, rect: Rect, line: Feedback) {
    let color = if line.is_error {
        theme::ACCENT_RED
    } else {
        theme::ACCENT_GREEN
    };
    let painter = ui.painter();
    let marker_w = line.marker.size().x;
    painter.galley(rect.min, line.marker, color);
    painter.galley(rect.min + vec2(marker_w + 6.0, 0.0), line.message, color);
    let response = ui.interact(rect, Id::unique("InputStatusMessage"), Sense::hover());
    widgets::accessibility_identifier(&response, "InputStatusMessage");
    widgets::describe(&response, Role::Label, &line.text, true);
}

fn clickable(ui: &Ui, rect: Rect, id: &'static str, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, Id::unique(id), sense);
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// `IconKey`: a 13 pt bold glyph in ink on the raised surface.
fn icon_key(ui: &Ui, rect: Rect, icon: Icon, label: &str, identifier: &'static str) -> Response {
    let response = clickable(ui, rect, identifier, true);
    let corner = CornerRadius::same(theme::KEYCAP_RADIUS);
    let painter = ui.painter();
    widgets::paint_bordered(painter, rect, corner, theme::SURFACE_RAISED, theme::DIVIDER);
    icons::paint(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(13.0)),
        icon,
        theme::INK,
        theme::SURFACE_RAISED,
    );
    widgets::accessibility_identifier(&response, identifier);
    widgets::describe(&response, Role::Button, label, true);
    response
}

/// An M6 attachment button, drawn disabled as `AttachmentPicker` draws one: its icon in ink
/// on the raised surface with a divider border, the whole button at 0.55 opacity.
fn attachment_placeholder(ui: &Ui, rect: Rect, icon: Icon, identifier: &'static str, label: &str) {
    let response = clickable(ui, rect, identifier, false);
    let dim = |color: Color32| color.gamma_multiply(theme::ATTACHMENT_DISABLED_OPACITY);
    let corner = CornerRadius::same(theme::KEYCAP_RADIUS);
    let painter = ui.painter();
    widgets::paint_bordered(
        painter,
        rect,
        corner,
        dim(theme::SURFACE_RAISED),
        dim(theme::DIVIDER),
    );
    icons::paint(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(13.0)),
        icon,
        dim(theme::INK),
        dim(theme::SURFACE_RAISED),
    );
    widgets::accessibility_identifier(&response, identifier);
    widgets::describe(
        &response,
        Role::Button,
        &format!("{label} (planned)"),
        false,
    );
}

/// `submitButton`: the return glyph on green, or a spinner on muted while a submit runs.
fn submit_button(ui: &mut Ui, rect: Rect, sending: bool) -> Response {
    let response = clickable(ui, rect, "CommandSubmitButton", !sending);
    let corner = CornerRadius::same(theme::KEYCAP_RADIUS);
    let fill = if sending {
        theme::MUTED
    } else {
        theme::ACCENT_GREEN
    };
    ui.painter().rect_filled(rect, corner, fill);
    if sending {
        Spinner::new()
            .color(theme::CANVAS)
            .paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(14.0)));
    } else {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(15.0)),
            Icon::Return,
            theme::CANVAS,
            fill,
        );
    }
    widgets::accessibility_identifier(&response, "CommandSubmitButton");
    widgets::describe(&response, Role::Button, "Send terminal input", !sending);
    response
}

/// The CMD/LIVE toggle.
fn mode_toggle(ui: &Ui, rect: Rect, mode: TerminalInputMode) -> Response {
    let response = clickable(ui, rect, "InputModeToggleButton", true);
    let live = mode == TerminalInputMode::Live;
    let corner = CornerRadius::same(theme::TOGGLE_RADIUS);
    let painter = ui.painter();
    let fill = if live {
        theme::ACCENT_GREEN
    } else {
        theme::SURFACE
    };
    widgets::paint_bordered(painter, rect, corner, fill, theme::DIVIDER);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        mode.label(),
        theme::display_font(10.0),
        if live {
            theme::CANVAS
        } else {
            theme::ACCENT_GREEN
        },
    );
    widgets::accessibility_identifier(&response, "InputModeToggleButton");
    widgets::describe(
        &response,
        Role::Button,
        if live {
            "Switch to command input mode"
        } else {
            "Switch to live input mode"
        },
        true,
    );
    response
}

/// `KeyButton`: a display-font label on the sunken surface.
fn key_button(ui: &Ui, rect: Rect, spec: &KeySpec) -> Response {
    let response = clickable(ui, rect, spec.identifier, true);
    let corner = CornerRadius::same(theme::STEP_RADIUS);
    let painter = ui.painter();
    widgets::paint_bordered(painter, rect, corner, theme::SURFACE_SUNKEN, theme::DIVIDER);
    painter.with_clip_rect(rect.intersect(ui.clip_rect())).text(
        rect.center(),
        Align2::CENTER_CENTER,
        spec.label,
        theme::display_font(12.0),
        theme::INK,
    );
    widgets::accessibility_identifier(&response, spec.identifier);
    widgets::describe(&response, Role::Button, spec.accessibility, true);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stacked_control_row_is_336_points() {
        assert_eq!(STACKED_CONTROL_ROW_WIDTH, 336.0);
        // An iPhone 16 Pro (393 pt) fits it: 393 - 32 - 24 = 337.
        assert_eq!(control_scale(337.0), 1.0);
        // The narrowest window (360 pt) shrinks it to fit.
        assert!((control_scale(304.0) * STACKED_CONTROL_ROW_WIDTH - 304.0).abs() < 1e-3);
    }

    #[test]
    fn shortcut_keys_send_what_swift_sends() {
        let mut active = ActiveState::default();
        active.view.active_workspace_id = Some("WS".to_owned());
        active.view.active_surface_id = Some("SF".to_owned());
        let encoded = |actions: Vec<UiAction>| match actions.as_slice() {
            [UiAction::SendKey { key, .. }] => key.encode(),
            [UiAction::SendText { text, .. }] => format!("text:{}", text.as_str()),
            [UiAction::SendOk { .. }] => "ok".to_owned(),
            other => format!("{other:?}"),
        };
        let all: Vec<String> = PRIMARY
            .iter()
            .chain(SECONDARY.iter())
            .map(|spec| encoded(run_shortcut(spec.shortcut, &mut active)))
            .collect();
        assert_eq!(
            all,
            [
                "esc",
                "ctrl+c",
                "tab",
                "left",
                "up",
                "down",
                "right",
                "ok",
                "text:/",
                "text:$",
                "text:/new",
                "text: ",
                "alt+up",
                "alt+down"
            ]
        );
    }

    /// One frame of the deck with `keyboard` and `interactive` as given, after a click on the
    /// terminal.
    fn deck_after_terminal_click(
        ctx: &egui::Context,
        active: &mut ActiveState,
        state: &mut AccessoryUi,
        keyboard: bool,
        interactive: bool,
    ) {
        terminal_clicked(state);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let panel = Rect::from_min_size(pos2(16.0, 500.0), vec2(398.0, 220.0));
            let mut actions = Vec::new();
            show(
                ui,
                panel,
                WorkspaceAccessoryLayout::Stacked,
                active,
                state,
                keyboard,
                interactive,
                &mut actions,
            );
        });
        // No renderer takes the font atlas here.
        output.textures_delta.clear();
    }

    fn has_focus(ctx: &egui::Context, field: Field) -> bool {
        ctx.memory(|m| m.has_focus(field_id(field)))
    }

    #[test]
    fn a_terminal_click_switches_to_live_only_with_no_draft_and_when_the_deck_takes_keys() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut active = ActiveState::default();
        let mut state = AccessoryUi::default();

        // The drawer or the close dialog is open: the click is dropped, not kept for later.
        deck_after_terminal_click(&ctx, &mut active, &mut state, false, true);
        assert_eq!(active.view.input_mode, TerminalInputMode::Command);
        assert_eq!(state.focus, None);
        assert!(!state.terminal_click);

        // ACTIVE is the old tab fading out under a tab switch: the click is dropped too.
        deck_after_terminal_click(&ctx, &mut active, &mut state, true, false);
        assert_eq!(active.view.input_mode, TerminalInputMode::Command);
        assert_eq!(state.focus, None);
        assert!(!state.terminal_click);
        assert!(!has_focus(&ctx, Field::Command) && !has_focus(&ctx, Field::Live));

        // A draft in the CMD field: the click keeps it and focuses that field.
        active.view.composer.draft = "ls".to_owned();
        assert!(!has_focus(&ctx, Field::Command));
        deck_after_terminal_click(&ctx, &mut active, &mut state, true, true);
        assert_eq!(active.view.input_mode, TerminalInputMode::Command);
        assert_eq!(active.view.composer.draft, "ls");
        assert_eq!(state.focus, None);
        assert!(has_focus(&ctx, Field::Command));

        // An empty draft: the chip's switch, and the LIVE field took the focus request.
        active.view.composer.draft.clear();
        deck_after_terminal_click(&ctx, &mut active, &mut state, true, true);
        assert_eq!(active.view.input_mode, TerminalInputMode::Live);
        assert_eq!(state.focus, None);
        assert!(has_focus(&ctx, Field::Live));

        // Already LIVE: the click only asks for focus, and the mode stays.
        ctx.memory_mut(|m| m.surrender_focus(field_id(Field::Live)));
        assert!(!has_focus(&ctx, Field::Live));
        deck_after_terminal_click(&ctx, &mut active, &mut state, true, true);
        assert_eq!(active.view.input_mode, TerminalInputMode::Live);
        assert!(has_focus(&ctx, Field::Live));
    }

    #[test]
    fn key_identifiers_follow_the_accessibility_labels() {
        let ids: Vec<&str> = SECONDARY.iter().map(|s| s.identifier).collect();
        assert_eq!(
            ids,
            [
                "send OK and enter",
                "/",
                "$",
                "send slash new shortcut",
                "send space for omx selection",
                "OptionUpShortcutButton",
                "OptionDownShortcutButton"
            ]
        );
    }
}
