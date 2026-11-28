//! Ported from `ios/CmuxRemoteTests/CellGridTests.swift`, plus the grid rules
//! `Stores/SurfaceStore.swift` applies to `screen.full` and `screen.diff`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_proto::diff::{DiffApplyError, MAX_ROWS};
use cmux_proto::{CursorPos, DiffOp, Screen, hasher};
use cmux_term::{
    AnsiColor, CellGrid, EpochChangeReason, FullFrameError, GridPosition, MAX_COLUMNS,
    MAX_ROW_SCALARS, NamedColor, Rgb, Selection, TerminalLayoutPolicy,
};

fn texts(grid: &CellGrid, row: usize) -> Vec<String> {
    grid.render_rows()[row]
        .runs
        .iter()
        .map(|r| r.text.clone())
        .collect()
}

fn widths(grid: &CellGrid, row: usize) -> Vec<usize> {
    grid.render_rows()[row]
        .runs
        .iter()
        .map(|r| r.columns)
        .collect()
}

fn starts(grid: &CellGrid, row: usize) -> Vec<usize> {
    grid.render_rows()[row]
        .runs
        .iter()
        .map(|r| r.start_column)
        .collect()
}

#[test]
fn replace_row_parses_ansi() {
    let mut grid = CellGrid::new(80, 3);
    set_row(&mut grid, 1, "\u{1B}[31mok\u{1B}[0m");
    let cells = grid.cells(1);
    assert_eq!(cells[0].character, 'o');
    assert_eq!(cells[0].attr.fg, AnsiColor::Named(NamedColor::Red));
    assert_eq!(grid.raw_rows()[1], "\u{1B}[31mok\u{1B}[0m");
}

#[test]
fn replace_row_precomputes_render_runs() {
    let mut grid = CellGrid::new(80, 1);
    set_row(
        &mut grid,
        0,
        "\u{1B}[32mhello\u{1B}[0m \u{1B}[38;5;202mworld",
    );

    let row = &grid.render_rows()[0];
    assert_eq!(row.columns, 11);
    assert_eq!(grid.max_rendered_columns(), 11);
    assert_eq!(row.plain_text, "hello world");
    assert_eq!(texts(&grid, 0), ["hello", " ", "world"]);
    assert_eq!(row.runs[0].attr.fg, AnsiColor::Named(NamedColor::Green));
    assert_eq!(row.runs[2].attr.fg, AnsiColor::Indexed(202));
}

#[test]
fn render_runs_pin_wide_glyphs_to_columns() {
    let mut grid = CellGrid::new(80, 1);
    set_row(&mut grid, 0, "A한B");

    let runs = &grid.render_rows()[0].runs;
    assert_eq!(texts(&grid, 0), ["A", "한", "B"]);
    assert_eq!(starts(&grid, 0), [0, 1, 3]);
    assert_eq!(
        runs.iter().map(|r| r.columns).collect::<Vec<_>>(),
        [1, 2, 1]
    );
    assert_eq!(grid.render_rows()[0].columns, 4);
}

#[test]
fn producer_width_overrides_viewer_width_disagreement() {
    let mut grid = CellGrid::new(2, 1);
    set_row(&mut grid, 0, "\u{1B}[?2026;0;1;1z☀\u{1B}[?2026;1;1;1zX");

    let row = &grid.render_rows()[0];
    assert_eq!(texts(&grid, 0), ["☀\u{FE0E}", "X"]);
    assert_eq!(starts(&grid, 0), [0, 1]);
    assert_eq!(
        row.runs.iter().map(|r| r.columns).collect::<Vec<_>>(),
        [1, 1]
    );
    assert_eq!(row.plain_text, "☀X");
    assert_eq!(row.columns, 2);
}

#[test]
fn malformed_producer_width_falls_back_without_leaking_state() {
    let mut grid = CellGrid::new(3, 1);

    set_row(&mut grid, 0, "\u{1B}[?2026;0;1;2z☀X");
    assert_eq!(starts(&grid, 0), [0, 2]);
    assert_eq!(grid.render_rows()[0].columns, 3);

    set_row(&mut grid, 0, "☀X");
    assert_eq!(starts(&grid, 0), [0, 2]);
    assert_eq!(grid.render_rows()[0].columns, 3);
}

#[test]
fn max_rendered_columns_shrinks_when_longest_row_is_replaced() {
    let mut grid = CellGrid::new(80, 2);
    set_row(&mut grid, 0, "long");
    set_row(&mut grid, 1, "xx");
    assert_eq!(grid.max_rendered_columns(), 4);

    set_row(&mut grid, 0, "y");

    assert_eq!(grid.max_rendered_columns(), 2);
}

#[test]
fn clear_empties() {
    let mut grid = CellGrid::new(10, 2);
    set_row(&mut grid, 0, "hi");
    grid.clear();
    assert!(grid.cells(0).is_empty());
    assert_eq!(grid.raw_rows()[0], "");
    assert!(grid.render_rows()[0].runs.is_empty());
    assert_eq!(grid.max_rendered_columns(), 0);
    assert_eq!(grid.row_count(), 2);
}

// From `TerminalViewTests.gridEpochGateIgnoresRowsAndCursorButChangesForClearAndReplacement`.
#[test]
fn grid_epoch_gate_ignores_rows_and_cursor_but_changes_for_clear_and_replacement() {
    let mut grid = CellGrid::new(80, 2);
    let initial = grid.selection_epoch_id();
    assert_eq!(
        grid.selection_epoch_change_reason(),
        EpochChangeReason::FullSnapshot
    );

    set_row(&mut grid, 0, "ordinary revision");
    grid.cursor.x = 4;
    assert_eq!(grid.selection_epoch_id(), initial);

    grid.clear();
    assert_ne!(grid.selection_epoch_id(), initial);
    assert_eq!(
        grid.selection_epoch_change_reason(),
        EpochChangeReason::Clear
    );

    let replacement = CellGrid::new(80, 2);
    assert_ne!(replacement.selection_epoch_id(), grid.selection_epoch_id());
}

// `SurfaceStore.ingest(.screenDiff)` grows the grid through `CellGrid.replaceRow`.

#[test]
fn diff_rows_past_the_end_grow_the_grid() {
    let mut grid = CellGrid::new(80, 1);
    set_row(&mut grid, 3, "x");
    assert_eq!(grid.row_count(), 4);
    assert_eq!(grid.raw_rows(), ["", "", "", "x"]);
}

// `SurfaceStore.ingest(.screenFull)`.

#[test]
fn screen_full_with_the_same_geometry_keeps_the_grid_epoch() {
    let mut grid = CellGrid::new(4, 2);
    let epoch = grid.selection_epoch_id();
    grid.apply_full(4, 2, &["ab".into(), "cd".into()], CursorPos::new(1, 1))
        .unwrap();
    assert_eq!(grid.selection_epoch_id(), epoch);
    assert_eq!(grid.raw_rows(), ["ab", "cd"]);
    assert_eq!(grid.cursor, CursorPos::new(1, 1));
}

#[test]
fn screen_full_with_new_geometry_rebuilds_the_grid() {
    let mut grid = CellGrid::new(4, 2);
    set_row(&mut grid, 1, "old");
    let epoch = grid.selection_epoch_id();

    grid.apply_full(6, 3, &["a".into()], CursorPos::new(0, 0))
        .unwrap();

    assert_ne!(grid.selection_epoch_id(), epoch);
    assert_eq!(
        grid.selection_epoch_change_reason(),
        EpochChangeReason::FullSnapshot
    );
    assert_eq!(grid.cols(), 6);
    assert_eq!(grid.raw_rows(), ["a", "", ""]);
}

#[test]
fn screen_full_with_fewer_rows_than_rows_count_rebuilds_even_at_the_same_size() {
    let mut grid = CellGrid::new(4, 2);
    set_row(&mut grid, 1, "stale");
    let epoch = grid.selection_epoch_id();

    grid.apply_full(4, 2, &["a".into()], CursorPos::new(0, 0))
        .unwrap();

    assert_ne!(grid.selection_epoch_id(), epoch);
    assert_eq!(grid.raw_rows(), ["a", ""]);
}

#[test]
fn from_screen_matches_the_read_text_path() {
    let screen = Screen {
        rev: 3,
        rows: vec!["x".into(), "y".into()],
        cols: 10,
        cursor: CursorPos::new(1, 0),
    };
    let grid = CellGrid::from_screen(&screen).unwrap();
    assert_eq!(grid.cols(), 10);
    assert_eq!(grid.raw_rows(), ["x", "y"]);
    assert_eq!(grid.cursor, CursorPos::new(1, 0));
    assert_eq!(grid.checksum(), hasher::hash(&screen));
}

// `SurfaceStore.ingest(.screenDiff)`, validated like `cmux_proto::diff::apply`.

#[test]
fn diff_ops_update_rows_cursor_and_clear() {
    let mut grid = CellGrid::new(4, 2);
    set_row(&mut grid, 0, "a");
    let epoch = grid.selection_epoch_id();

    grid.apply_diff(&[
        DiffOp::Row {
            y: 1,
            text: "b".into(),
        },
        DiffOp::Cursor { x: 1, y: 1 },
    ])
    .unwrap();
    assert_eq!(grid.raw_rows(), ["a", "b"]);
    assert_eq!(grid.cursor, CursorPos::new(1, 1));
    assert_eq!(grid.selection_epoch_id(), epoch);

    grid.apply_diff(&[
        DiffOp::Clear,
        DiffOp::Row {
            y: 0,
            text: "c".into(),
        },
    ])
    .unwrap();
    assert_eq!(grid.raw_rows(), ["c", ""]);
    assert_ne!(grid.selection_epoch_id(), epoch);
}

#[test]
fn diff_ops_match_the_proto_screen_model() {
    let ops = [
        DiffOp::Row {
            y: 0,
            text: "x".into(),
        },
        DiffOp::Clear,
        DiffOp::Row {
            y: 3,
            text: "y".into(),
        },
        DiffOp::Clear,
        DiffOp::Row {
            y: 1,
            text: "z".into(),
        },
        DiffOp::Cursor { x: -1, y: -1 },
    ];
    let mut screen = Screen {
        rev: 0,
        rows: vec!["a".into(), "b".into()],
        cols: 4,
        cursor: CursorPos::new(0, 0),
    };
    let mut grid = CellGrid::from_screen(&screen).unwrap();
    cmux_proto::diff::apply(&ops, &mut screen).unwrap();
    grid.apply_diff(&ops).unwrap();
    assert_eq!(grid.raw_rows(), screen.rows.as_slice());
    assert_eq!(grid.checksum(), hasher::hash(&screen));
}

#[test]
fn bad_diff_batches_leave_the_grid_untouched() {
    let mut grid = CellGrid::new(4, 1);
    set_row(&mut grid, 0, "keep");
    let before = grid.clone();

    let negative = [
        DiffOp::Clear,
        DiffOp::Row {
            y: -2,
            text: "x".into(),
        },
    ];
    assert_eq!(
        grid.apply_diff(&negative),
        Err(DiffApplyError::NegativeRow(-2))
    );
    assert_eq!(grid, before);

    let huge = i64::try_from(MAX_ROWS).unwrap();
    let too_far = [DiffOp::Row {
        y: huge,
        text: "x".into(),
    }];
    assert_eq!(
        grid.apply_diff(&too_far),
        Err(DiffApplyError::RowLimit(huge))
    );
    assert_eq!(grid, before);
}

// Caps (divergence from Swift, see the spec).

#[test]
fn columns_and_rows_are_capped_before_allocation() {
    let grid = CellGrid::new(i64::MAX, i64::MAX);
    assert_eq!(grid.cols(), MAX_COLUMNS);
    assert_eq!(grid.row_count(), MAX_ROWS);

    let negative = CellGrid::new(-5, -5);
    assert_eq!(negative.cols(), 0);
    assert_eq!(negative.row_count(), 0);
}

#[test]
fn overlong_rows_render_at_most_the_scalar_cap_but_keep_the_raw_row() {
    let raw = "x".repeat(MAX_ROW_SCALARS + 100);
    let mut grid = CellGrid::new(80, 1);
    set_row(&mut grid, 0, &raw);
    assert_eq!(grid.render_rows()[0].columns, MAX_ROW_SCALARS);
    assert_eq!(grid.render_rows()[0].plain_text.len(), MAX_ROW_SCALARS);
    assert_eq!(grid.raw_rows()[0], raw);
}

#[test]
fn debug_output_never_contains_row_text() {
    let secret = "\u{1B}[31mhunter2 한\u{1B}[0m";
    let mut grid = CellGrid::new(80, 1);
    set_row(&mut grid, 0, secret);
    let mut controller = cmux_term::SelectionController::default();
    controller.select_all(&grid.selection_snapshot());
    let copy = controller.copy_selection().unwrap();
    let copied = cmux_term::AccessibilityOutcome::Copied(copy.clone());
    let row = &grid.render_rows()[0];
    let snapshot = grid.selection_snapshot();
    let selection = Selection::new(
        snapshot.clone(),
        GridPosition::new(0, 0),
        GridPosition::new(0, 8),
    )
    .unwrap();
    for output in [
        format!("{grid:?}"),
        format!("{row:?}"),
        format!("{:?}", grid.cells(0)),
        format!("{snapshot:?}"),
        format!("{selection:?}"),
        format!(
            "{:?}",
            cmux_term::SelectionEffect::CopyText(selection.text())
        ),
        format!("{copy:?}"),
        format!("{copied:?}"),
    ] {
        assert!(!output.contains("hunter"), "{output}");
        assert!(!output.contains('한'), "{output}");
    }
}

#[test]
fn producer_width_wider_than_the_viewer_widens_the_span() {
    let mut grid = CellGrid::new(80, 1);
    set_row(&mut grid, 0, "\u{1B}[?2026;0;2;1zXY");
    assert_eq!(starts(&grid, 0), [0, 2]);
    assert_eq!(widths(&grid, 0), [2, 1]);
    assert_eq!(grid.render_rows()[0].columns, 3);
}

#[test]
fn producer_span_past_the_grid_columns_is_ignored() {
    let mut grid = CellGrid::new(2, 1);
    set_row(&mut grid, 0, "A\u{1B}[?2026;1;2;1zB");
    assert_eq!(grid.render_rows()[0].columns, 2);
    assert_eq!(starts(&grid, 0), [0]);
    assert_eq!(texts(&grid, 0), ["AB"]);
}

#[test]
fn producer_span_at_the_wrong_column_is_ignored() {
    let mut grid = CellGrid::new(80, 1);
    set_row(&mut grid, 0, "\u{1B}[?2026;5;1;1zX");
    assert_eq!(starts(&grid, 0), [0]);
    assert_eq!(grid.render_rows()[0].columns, 1);
}

// The grid half of `TerminalViewTests.terminalCanvasPreservesBlackTruecolorAndSelectionOverlay`.
// The pixel checks belong to the canvas (M4).
#[test]
fn truecolor_backgrounds_land_on_their_columns_and_a_hidden_cursor_is_not_drawn() {
    let mut grid = CellGrid::new(8, 2);
    set_row(
        &mut grid,
        0,
        "\u{1B}[48;2;125;207;255m  \
         \u{1B}[48;2;158;206;106m  \
         \u{1B}[48;2;224;175;104m  \
         \u{1B}[48;2;157;124;216m  \u{1B}[0m",
    );
    grid.cursor = CursorPos::new(-1, -1);

    let runs = &grid.render_rows()[0].runs;
    assert_eq!(starts(&grid, 0), [0, 2, 4, 6]);
    assert_eq!(widths(&grid, 0), [2, 2, 2, 2]);
    let backgrounds: Vec<AnsiColor> = runs.iter().map(|r| r.attr.bg).collect();
    assert_eq!(
        backgrounds,
        [
            AnsiColor::Rgb(Rgb::new(125, 207, 255)),
            AnsiColor::Rgb(Rgb::new(158, 206, 106)),
            AnsiColor::Rgb(Rgb::new(224, 175, 104)),
            AnsiColor::Rgb(Rgb::new(157, 124, 216)),
        ]
    );
    assert!(!TerminalLayoutPolicy::is_cursor_renderable(
        grid.cursor,
        8,
        2
    ));

    let selection = Selection::new(
        grid.selection_snapshot(),
        GridPosition::new(0, 0),
        GridPosition::new(0, 1),
    )
    .unwrap();
    assert_eq!(selection.text(), "  ");
}

// `screen.full` and `surface.read_text` past the row cap (safety guard; Swift has no cap).

fn rows(count: usize) -> Vec<String> {
    vec![String::new(); count]
}

#[test]
fn a_full_frame_at_the_row_cap_is_accepted() {
    let max = i64::try_from(MAX_ROWS).unwrap();
    let mut grid = CellGrid::new(4, 1);
    let mut frame = rows(MAX_ROWS);
    frame[MAX_ROWS - 1] = "last".into();
    grid.apply_full(4, max, &frame, CursorPos::new(0, 0))
        .unwrap();
    assert_eq!(grid.row_count(), MAX_ROWS);
    assert_eq!(grid.raw_rows()[MAX_ROWS - 1], "last");
    let screen = Screen {
        rev: 0,
        rows: frame,
        cols: 4,
        cursor: CursorPos::new(0, 0),
    };
    assert_eq!(grid.checksum(), hasher::hash(&screen));
}

#[test]
fn a_full_frame_past_the_row_cap_is_rejected_without_touching_the_grid() {
    let max = i64::try_from(MAX_ROWS).unwrap();
    let mut grid = CellGrid::new(4, 1);
    set_row(&mut grid, 0, "keep");
    let before = grid.clone();

    assert_eq!(
        grid.apply_full(4, max + 1, &rows(1), CursorPos::new(0, 0)),
        Err(FullFrameError::RowCount(max + 1))
    );
    assert_eq!(grid, before);

    assert_eq!(
        grid.apply_full(4, max, &rows(MAX_ROWS + 1), CursorPos::new(0, 0)),
        Err(FullFrameError::TooManyRows(MAX_ROWS + 1))
    );
    assert_eq!(grid, before);
}

#[test]
fn a_full_frame_with_a_negative_row_count_is_rejected_without_touching_the_grid() {
    let mut grid = CellGrid::new(4, 1);
    set_row(&mut grid, 0, "keep");
    let before = grid.clone();
    assert_eq!(
        grid.apply_full(4, -1, &[], CursorPos::new(0, 0)),
        Err(FullFrameError::RowCount(-1))
    );
    assert_eq!(grid, before);
}

#[test]
fn from_screen_rejects_screens_past_the_row_cap() {
    let mut screen = Screen {
        rev: 0,
        rows: rows(MAX_ROWS + 1),
        cols: 4,
        cursor: CursorPos::new(0, 0),
    };
    assert_eq!(
        CellGrid::from_screen(&screen),
        Err(FullFrameError::TooManyRows(MAX_ROWS + 1))
    );
    screen.rows.pop();
    assert_eq!(
        CellGrid::from_screen(&screen).unwrap().row_count(),
        MAX_ROWS
    );
}

#[test]
fn a_diff_row_just_below_the_row_cap_grows_the_grid_and_one_at_the_cap_is_rejected() {
    let max = i64::try_from(MAX_ROWS).unwrap();
    let mut grid = CellGrid::new(4, 1);
    set_row(&mut grid, max - 1, "x");
    assert_eq!(grid.row_count(), MAX_ROWS);
    assert_eq!(grid.raw_rows()[MAX_ROWS - 1], "x");

    let before = grid.clone();
    assert_eq!(
        grid.apply_diff(&[DiffOp::Row {
            y: max,
            text: "y".into(),
        }]),
        Err(DiffApplyError::RowLimit(max))
    );
    assert_eq!(grid, before);
}

// The width map behind `max_rendered_columns` (an efficiency change; output as in Swift).

#[test]
fn max_rendered_columns_survives_replacing_one_of_two_widest_rows() {
    let mut grid = CellGrid::new(80, 3);
    set_row(&mut grid, 0, "long");
    set_row(&mut grid, 1, "four");
    set_row(&mut grid, 2, "x");
    set_row(&mut grid, 0, "y");
    assert_eq!(grid.max_rendered_columns(), 4);
    set_row(&mut grid, 1, "");
    assert_eq!(grid.max_rendered_columns(), 1);
}

#[test]
fn repeated_clears_in_one_batch_end_like_a_full_clear() {
    let mut grid = CellGrid::new(80, 4);
    set_row(&mut grid, 3, "widest row");
    let row = |y: i64, text: &str| DiffOp::Row {
        y,
        text: text.into(),
    };
    grid.apply_diff(&[
        DiffOp::Clear,
        row(0, "abc"),
        row(1, "abcdef"),
        DiffOp::Clear,
        row(2, "ab"),
        DiffOp::Clear,
        row(1, "a"),
    ])
    .unwrap();
    assert_eq!(grid.raw_rows(), ["", "a", "", ""]);
    assert_eq!(grid.max_rendered_columns(), 1);
    assert_eq!(
        grid.selection_epoch_change_reason(),
        EpochChangeReason::Clear
    );
}

#[test]
fn many_rows_between_two_clears_finish_with_the_right_rows() {
    let max = i64::try_from(MAX_ROWS).unwrap();
    let mut grid = CellGrid::new(80, max);
    let mut ops = vec![DiffOp::Clear];
    ops.extend((0..max).map(|y| DiffOp::Row {
        y,
        text: "row".into(),
    }));
    ops.push(DiffOp::Clear);
    ops.push(DiffOp::Row {
        y: 7,
        text: "kept".into(),
    });
    grid.apply_diff(&ops).unwrap();
    assert_eq!(grid.raw_rows()[7], "kept");
    assert_eq!(grid.raw_rows().iter().filter(|r| !r.is_empty()).count(), 1);
    assert_eq!(grid.max_rendered_columns(), 4);
}

/// Replaces one row the way the relay does, with a one-op `screen.diff`.
fn set_row(grid: &mut CellGrid, y: i64, raw: &str) {
    grid.apply_diff(&[DiffOp::Row {
        y,
        text: raw.to_owned(),
    }])
    .unwrap();
}
