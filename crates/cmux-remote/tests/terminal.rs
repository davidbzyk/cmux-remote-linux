//! Headless tests of the terminal canvas on its own: what it paints for a given surface, and
//! that hostile frames cannot make it panic. They inspect the shapes egui produced, so they
//! need no GPU.

use cmux_client::stores::{EpochReason, InputStatus, SurfaceState, TerminalScreen};
use cmux_proto::CursorPos;
use cmux_remote::active_state::TerminalSurface;
use cmux_remote::theme::{self, Weight};
use cmux_remote::views::terminal::{self, Insets, TerminalUi};
use cmux_term::SelectionPhase;
use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Rect, Shape, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

const SIZE: [f32; 2] = [430.0, 400.0];

/// What the harness draws: a surface and the terminal's view state.
struct Canvas {
    surface: TerminalSurface,
    terminal: TerminalUi,
    scroll_request: u64,
    /// Whether any frame reported a click to type.
    clicked: bool,
}

/// A surface showing the store's screen for `rows`, as the wiring copies it.
fn surface(cols: i64, rows: &[&str], cursor: CursorPos) -> TerminalSurface {
    TerminalSurface::from_store(&SurfaceState {
        screen: TerminalScreen {
            rows: rows.iter().map(|row| (*row).to_owned()).collect(),
            cols,
            cursor,
            epoch: 1,
            epoch_reason: EpochReason::FullSnapshot,
        },
        rev: 1,
        subscribed: Some("SF".to_owned()),
        subscribed_workspace_id: Some("WS".to_owned()),
        input_status: InputStatus::Idle,
        subscription_error: None,
    })
}

fn harness(surface: TerminalSurface) -> Harness<'static, Canvas> {
    harness_stepping(surface, 0.25)
}

fn harness_stepping(surface: TerminalSurface, step_dt: f32) -> Harness<'static, Canvas> {
    harness_sized(surface, SIZE, step_dt)
}

fn harness_sized(
    surface: TerminalSurface,
    size: [f32; 2],
    step_dt: f32,
) -> Harness<'static, Canvas> {
    let terminal = TerminalUi::new(&surface, false, 0);
    Harness::builder()
        .with_size(size)
        .with_step_dt(step_dt)
        .with_max_steps(12)
        // The glyphs under test are missing from the bundled fonts on purpose.
        .allow_missing_glyphs()
        .with_context_setup(theme::install)
        .build_ui_state(
            |ui, canvas: &mut Canvas| {
                let area = ui.max_rect();
                let insets = Insets {
                    top: 0.0,
                    bottom: 0.0,
                    safe_bottom: 0.0,
                };
                canvas.clicked |= terminal::show(
                    ui,
                    area,
                    &canvas.surface,
                    insets,
                    canvas.scroll_request,
                    &mut canvas.terminal,
                    true,
                )
                .clicked;
            },
            Canvas {
                surface,
                terminal,
                scroll_request: 0,
                clicked: false,
            },
        )
}

/// The width of one column at the harness's 8 pt font.
fn cell_width(harness: &Harness<'_, Canvas>) -> f32 {
    harness
        .ctx
        .fonts_mut(|f| f.glyph_width(&theme::mono_font(8.0, Weight::Regular), '0'))
}

fn canvas_rect(harness: &Harness<'_, Canvas>) -> Rect {
    harness
        .get_by(|node| node.author_id() == Some("TerminalCanvasBackground"))
        .rect()
}

/// Every painted glyph `chr`: its left edge, its advance, and the clip it was painted under.
fn painted(harness: &Harness<'_, Canvas>, chr: char) -> Vec<(f32, f32, Rect)> {
    let mut found = Vec::new();
    for clipped in &harness.output().shapes {
        let Shape::Text(text) = &clipped.shape else {
            continue;
        };
        for row in &text.galley.rows {
            for glyph in row.row.glyphs.iter().filter(|g| g.chr == chr) {
                let left = text.pos.x + row.pos.x + glyph.pos.x;
                found.push((left, glyph.advance_width, clipped.clip_rect));
            }
        }
    }
    found
}

/// The bundled fonts lack `⎿` and `✓`, so their fallback glyphs are wider or narrower than a
/// column. Claude Code prints `⎿` in front of most tool lines: the rest of the run must keep
/// its columns, and its last glyph must not be clipped ("Read 218 line").
///
/// The row's runs: `⎿ Read 218 lines ⏺ ` (19 columns; `⏺` is drawn as `●`), then `✓`
/// (2 columns).
#[test]
fn glyphs_the_fonts_lack_keep_their_columns() {
    let mut harness = harness(surface(
        21,
        &["⎿ Read 218 lines ⏺ ✓"],
        CursorPos::new(-1, -1),
    ));
    harness.run();
    let cell = cell_width(&harness);
    let canvas = canvas_rect(&harness);
    let column = |n: f32| canvas.left() + 16.0 + n * cell;

    for (chr, at) in [('⎿', 0.0), ('s', 15.0), ('●', 17.0), ('✓', 19.0)] {
        let glyphs = painted(&harness, chr);
        assert_eq!(glyphs.len(), 1, "{chr}: {glyphs:?}");
        let (left, advance, clip) = glyphs[0];
        assert!(
            (left - column(at)).abs() < 0.1,
            "{chr} at {left}, column {at} is {}",
            column(at)
        );
        let visible = advance.min(cell);
        assert!(
            clip.contains(pos2(left + visible - 0.01, clip.center().y)),
            "{chr}: {left} + {visible} clipped by {clip:?}"
        );
    }
}

/// A grapheme of several scalars takes the columns of its scalars, not one column: the flag
/// `🇺🇸` is two regional indicators, one column each, so the `a` after it starts at column 2.
/// The zero-width space after the `a` makes the run's grapheme count equal its columns, which
/// must not put the `a` on the flag.
#[test]
fn a_grapheme_of_several_columns_keeps_the_next_glyph_off_it() {
    let mut harness = harness(surface(4, &["🇺🇸a\u{200B}"], CursorPos::new(-1, -1)));
    harness.run();
    let cell = cell_width(&harness);
    let canvas = canvas_rect(&harness);
    let glyphs = painted(&harness, 'a');
    assert_eq!(glyphs.len(), 1, "{glyphs:?}");
    let column_2 = canvas.left() + 16.0 + 2.0 * cell;
    assert!(
        (glyphs[0].0 - column_2).abs() < 0.1,
        "a at {}, column 2 is {column_2}",
        glyphs[0].0
    );
}

/// Text the fonts hold is painted as one galley per run.
#[test]
fn ordinary_runs_stay_one_galley() {
    let mut harness = harness(surface(11, &["hello world"], CursorPos::new(-1, -1)));
    harness.run();
    let galleys: Vec<String> = harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(galleys, ["hello world"]);
}

/// The cursor blocks painted, by their left edges.
fn cursors(harness: &Harness<'_, Canvas>) -> Vec<f32> {
    harness
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            Shape::Rect(rect) if rect.fill == theme::TERMINAL_CURSOR => Some(rect.rect.left()),
            _ => None,
        })
        .collect()
}

/// The canvas spans at most `MAX_COLUMNS` columns, whatever the frame claims (porting-map
/// row 6), so a cursor past them is not drawn and the canvas stops at the cap.
#[test]
fn the_canvas_is_capped_at_max_columns() {
    let mut inside = harness(surface(80, &["hello"], CursorPos::new(5, 0)));
    inside.run();
    assert_eq!(cursors(&inside).len(), 1, "a cursor inside is drawn");

    let past = i64::try_from(cmux_term::MAX_COLUMNS).unwrap_or(i64::MAX) + 10;
    let mut harness = harness(surface(80, &["hello"], CursorPos::new(past, 0)));
    harness.run();
    assert_eq!(cursors(&harness), Vec::<f32>::new());
    let cell = cell_width(&harness);
    #[allow(clippy::cast_precision_loss)]
    let widest = cmux_term::MAX_COLUMNS as f32 * cell + 40.0;
    assert!(canvas_rect(&harness).width() <= widest + 0.5);
}

/// How far the canvas is scrolled down.
fn scrolled(harness: &Harness<'_, Canvas>) -> f32 {
    let viewport = harness
        .get_by(|node| node.author_id() == Some("TerminalViewport"))
        .rect();
    viewport.top() - canvas_rect(harness).top()
}

/// The scroll-to-bottom request animates the scroll (`withAnimation(.spring(response: 0.25,
/// dampingFraction: 0.9))`, `TerminalView.swift:145-147`) and ends at the bottom.
#[test]
fn scrolling_to_the_bottom_is_animated() {
    let rows: Vec<String> = (0..200).map(|n| format!("line {n}")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let mut harness = harness_stepping(surface(20, &rows, CursorPos::new(0, 199)), 1.0 / 60.0);
    harness.run();
    assert!(scrolled(&harness).abs() < 0.5, "starts at the top");

    harness.state_mut().scroll_request = 1;
    for _ in 0..4 {
        harness.step();
    }
    let partway = scrolled(&harness);
    harness.run();
    let bottom = scrolled(&harness);
    assert!(bottom > 1_000.0, "{bottom}");
    assert!(
        partway > 0.0 && partway < bottom - 1.0,
        "partway {partway} of {bottom}"
    );
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// A long press at `from`, held a second, dragged to `to`, and released.
fn long_press_drag(harness: &mut Harness<'_, Canvas>, from: Pos2, to: Pos2) {
    harness.event(Event::PointerMoved(from));
    harness.event(button(from, true));
    for _ in 0..4 {
        harness.step();
    }
    harness.event(Event::PointerMoved(to));
    harness.step();
    harness.event(button(to, false));
    harness.run();
}

/// A safety guard: frames with extreme or negative widths and cursors render, select, and
/// describe themselves without a panic.
#[test]
fn hostile_frames_never_panic() {
    let extremes = [i64::MIN, -1, 0, 1, i64::MAX];
    for cols in extremes {
        for (x, y) in [
            (i64::MIN, i64::MIN),
            (-1, -1),
            (i64::MAX, 0),
            (0, i64::MAX),
            (i64::MAX, i64::MAX),
        ] {
            let surface = surface(cols, &["héllo 界 ⎿ world", ""], CursorPos::new(x, y));
            let mut harness = harness(surface);
            harness.run();
            let canvas = canvas_rect(&harness);
            long_press_drag(
                &mut harness,
                canvas.min + vec2(20.0, 12.0),
                canvas.min + vec2(300.0, 40.0),
            );
            let state = harness.state();
            let _ = state.surface.grid.selection_snapshot();
            let _ = terminal::accessibility_value(&state.surface.grid, state.terminal.controller());
        }
    }
}

/// A safety guard: a long press held still is also an egui click, since it ends under egui's
/// 0.8 s and 6-point limits. The press is marked swallowed when the long press is recognized,
/// so its release does not dismiss the selection it just made. On a canvas shorter than a
/// handle's 44-point hit frame no handle is ever under the pointer, so nothing else stops
/// that release from cancelling the selection.
#[test]
fn a_long_press_held_still_keeps_its_selection_on_a_short_canvas() {
    let mut harness = harness_sized(
        surface(20, &["hello world"], CursorPos::new(-1, -1)),
        [430.0, 40.0],
        0.25,
    );
    harness.run();
    let row_height = harness
        .ctx
        .fonts_mut(|f| f.row_height(&theme::mono_font(8.0, Weight::Regular)));
    let cell = cell_width(&harness);
    #[allow(clippy::cast_possible_truncation)]
    let at = canvas_rect(&harness).min
        + vec2(
            cmux_term::LEFT_INSET as f32 + 2.5 * cell,
            cmux_term::TOP_INSET as f32 + 0.5 * row_height,
        );

    // Pressed, then held for two more quarter-second frames: the long press is recognized at
    // 0.5 s, and the release in the next frame ends the press at 0.75 s.
    harness.event(Event::PointerMoved(at));
    harness.event(button(at, true));
    for _ in 0..3 {
        harness.step();
    }
    assert_eq!(
        harness.state().terminal.controller().phase(),
        SelectionPhase::Selecting
    );
    harness.event(button(at, false));
    harness.run();

    let state = harness.state();
    assert_eq!(
        state.terminal.controller().phase(),
        SelectionPhase::Selected
    );
    assert!(state.terminal.controller().shows_action_controls());
    assert!(!state.clicked, "a long press is no click to type");
}
