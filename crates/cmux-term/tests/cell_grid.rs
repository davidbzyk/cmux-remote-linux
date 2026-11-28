//! Ported from `ios/CmuxRemoteTests/CellGridTests.swift`, plus the grid rules
//! `Stores/SurfaceStore.swift` applies to `screen.full` and `screen.diff`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_proto::diff::{DiffApplyError, MAX_ROWS};
use cmux_proto::{CursorPos, DiffOp, Screen, hasher};
use cmux_term::{AnsiColor, CellGrid, EpochChangeReason, MAX_COLUMNS, MAX_ROW_SCALARS, NamedColor};

fn texts(grid: &CellGrid, row: usize) -> Vec<String> {
    grid.render_rows()[row]
        .runs
        .iter()
        .map(|r| r.text.clone())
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
    grid.replace_row(1, "\u{1B}[31mok\u{1B}[0m");
    let cells = grid.cells(1);
    assert_eq!(cells[0].character, 'o');
    assert_eq!(cells[0].attr.fg, AnsiColor::Named(NamedColor::Red));
    assert_eq!(grid.raw_rows()[1], "\u{1B}[31mok\u{1B}[0m");
}

#[test]
fn replace_row_precomputes_render_runs() {
    let mut grid = CellGrid::new(80, 1);
    grid.replace_row(0, "\u{1B}[32mhello\u{1B}[0m \u{1B}[38;5;202mworld");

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
    grid.replace_row(0, "A한B");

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
    grid.replace_row(0, "\u{1B}[?2026;0;1;1z☀\u{1B}[?2026;1;1;1zX");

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

    grid.replace_row(0, "\u{1B}[?2026;0;1;2z☀X");
    assert_eq!(starts(&grid, 0), [0, 2]);
    assert_eq!(grid.render_rows()[0].columns, 3);

    grid.replace_row(0, "☀X");
    assert_eq!(starts(&grid, 0), [0, 2]);
    assert_eq!(grid.render_rows()[0].columns, 3);
}

#[test]
fn max_rendered_columns_shrinks_when_longest_row_is_replaced() {
    let mut grid = CellGrid::new(80, 2);
    grid.replace_row(0, "long");
    grid.replace_row(1, "xx");
    assert_eq!(grid.max_rendered_columns(), 4);

    grid.replace_row(0, "y");

    assert_eq!(grid.max_rendered_columns(), 2);
}

#[test]
fn clear_empties() {
    let mut grid = CellGrid::new(10, 2);
    grid.replace_row(0, "hi");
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

    grid.replace_row(0, "ordinary revision");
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

// Rules from `CellGrid.replaceRow` that the Swift tests do not pin.

#[test]
fn replace_row_grows_and_ignores_negative_rows() {
    let mut grid = CellGrid::new(80, 1);
    grid.replace_row(3, "x");
    assert_eq!(grid.row_count(), 4);
    assert_eq!(grid.raw_rows(), ["", "", "", "x"]);
    grid.replace_row(-1, "y");
    assert_eq!(grid.row_count(), 4);
}

// `SurfaceStore.ingest(.screenFull)`.

#[test]
fn screen_full_with_the_same_geometry_keeps_the_grid_epoch() {
    let mut grid = CellGrid::new(4, 2);
    let epoch = grid.selection_epoch_id();
    grid.apply_full(4, 2, &["ab".into(), "cd".into()], CursorPos::new(1, 1));
    assert_eq!(grid.selection_epoch_id(), epoch);
    assert_eq!(grid.raw_rows(), ["ab", "cd"]);
    assert_eq!(grid.cursor, CursorPos::new(1, 1));
}

#[test]
fn screen_full_with_new_geometry_rebuilds_the_grid() {
    let mut grid = CellGrid::new(4, 2);
    grid.replace_row(1, "old");
    let epoch = grid.selection_epoch_id();

    grid.apply_full(6, 3, &["a".into()], CursorPos::new(0, 0));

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
    grid.replace_row(1, "stale");
    let epoch = grid.selection_epoch_id();

    grid.apply_full(4, 2, &["a".into()], CursorPos::new(0, 0));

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
    let grid = CellGrid::from_screen(&screen);
    assert_eq!(grid.cols(), 10);
    assert_eq!(grid.raw_rows(), ["x", "y"]);
    assert_eq!(grid.cursor, CursorPos::new(1, 0));
    assert_eq!(grid.checksum(), hasher::hash(&screen));
}

// `SurfaceStore.ingest(.screenDiff)`, validated like `cmux_proto::diff::apply`.

#[test]
fn diff_ops_update_rows_cursor_and_clear() {
    let mut grid = CellGrid::new(4, 2);
    grid.replace_row(0, "a");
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
    let mut grid = CellGrid::from_screen(&screen);
    cmux_proto::diff::apply(&ops, &mut screen).unwrap();
    grid.apply_diff(&ops).unwrap();
    assert_eq!(grid.raw_rows(), screen.rows.as_slice());
    assert_eq!(grid.checksum(), hasher::hash(&screen));
}

#[test]
fn bad_diff_batches_leave_the_grid_untouched() {
    let mut grid = CellGrid::new(4, 1);
    grid.replace_row(0, "keep");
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
fn replace_row_past_the_row_cap_is_ignored() {
    let mut grid = CellGrid::new(80, 1);
    grid.replace_row(i64::try_from(MAX_ROWS).unwrap(), "x");
    grid.replace_row(i64::MAX, "x");
    assert_eq!(grid.row_count(), 1);
}

#[test]
fn overlong_rows_render_at_most_the_scalar_cap_but_keep_the_raw_row() {
    let raw = "x".repeat(MAX_ROW_SCALARS + 100);
    let mut grid = CellGrid::new(80, 1);
    grid.replace_row(0, &raw);
    assert_eq!(grid.render_rows()[0].columns, MAX_ROW_SCALARS);
    assert_eq!(grid.render_rows()[0].plain_text.len(), MAX_ROW_SCALARS);
    assert_eq!(grid.raw_rows()[0], raw);
}

#[test]
fn debug_output_never_contains_row_text() {
    let secret = "\u{1B}[31mhunter2 한\u{1B}[0m";
    let mut grid = CellGrid::new(80, 1);
    grid.replace_row(0, secret);
    let row = &grid.render_rows()[0];
    let snapshot = grid.selection_snapshot();
    let selection = cmux_term::Selection::new(
        snapshot.clone(),
        cmux_term::GridPosition::new(0, 0),
        cmux_term::GridPosition::new(0, 8),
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
        format!(
            "{:?}",
            cmux_term::AccessibilityOutcome::Copied(selection.text())
        ),
    ] {
        assert!(!output.contains("hunter"), "{output}");
        assert!(!output.contains('한'), "{output}");
    }
}
