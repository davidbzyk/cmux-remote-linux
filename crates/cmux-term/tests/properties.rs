//! Property tests. Rows come from the relay and are untrusted, so parsing, layout, and the
//! grid must never panic and must stay within the caps whatever arrives.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_proto::diff::MAX_ROWS;
use cmux_proto::{CursorPos, DiffOp, Screen, hasher};
use cmux_term::{
    AnsiAttr, CellGrid, FullFrameError, GridGeometry, MAX_COLUMNS, MAX_ROW_SCALARS, Point,
    RenderRow, Selection, SelectionController, parse,
};
use proptest::prelude::*;

const ESC: char = '\u{1B}';

/// Strings biased toward escape sequences, width markers, wide and zero-width scalars.
fn arb_row() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        "[ -~]{0,8}",
        Just("\u{1B}[".to_owned()),
        Just("\u{1B}".to_owned()),
        Just("m".to_owned()),
        Just("z".to_owned()),
        Just(";".to_owned()),
        "[0-9]{1,4}",
        Just("?2026".to_owned()),
        Just("38;5;".to_owned()),
        Just("48;2;".to_owned()),
        "\\PC{0,4}",
        Just("한".to_owned()),
        Just("\u{301}".to_owned()),
        Just("☀".to_owned()),
        Just("\u{200D}".to_owned()),
        (0usize..40, 0usize..4, 0usize..4)
            .prop_map(|(c, w, n)| format!("\u{1B}[?2026;{c};{w};{n}z")),
    ];
    prop::collection::vec(piece, 0..24).prop_map(|parts| parts.concat())
}

fn max_rows() -> i64 {
    i64::try_from(MAX_ROWS).unwrap()
}

/// Row counts around zero and around the row cap, plus any value at all.
fn arb_rows_count() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => -5i64..50,
        1 => Just(max_rows()),
        1 => Just(max_rows() + 1),
        1 => any::<i64>(),
    ]
}

fn arb_op() -> impl Strategy<Value = DiffOp> {
    prop_oneof![
        Just(DiffOp::Clear),
        (-3i64..40, arb_row()).prop_map(|(y, text)| DiffOp::Row { y, text }),
        (any::<i64>(), any::<i64>()).prop_map(|(x, y)| DiffOp::Cursor { x, y }),
        Just(DiffOp::Row {
            y: max_rows() - 1,
            text: "x".into()
        }),
        Just(DiffOp::Row {
            y: max_rows(),
            text: "x".into()
        }),
        Just(DiffOp::Row {
            y: i64::MAX,
            text: "x".into()
        }),
    ]
}

/// One cell of a row built for the producer-width oracle.
#[derive(Debug, Clone, Copy)]
enum Marked {
    /// No marker: the viewer width applies.
    Plain(char),
    /// A marker at the running column: the producer width applies.
    Accepted(char, usize),
    /// A marker one column off: ignored, so the viewer width applies.
    WrongColumn(char, usize),
}

fn arb_marked() -> impl Strategy<Value = Marked> {
    let glyph = prop_oneof![Just('X'), Just('한'), Just('☀')];
    prop_oneof![
        glyph.clone().prop_map(Marked::Plain),
        (glyph.clone(), 1usize..=2).prop_map(|(c, w)| Marked::Accepted(c, w)),
        (glyph, 1usize..=2).prop_map(|(c, w)| Marked::WrongColumn(c, w)),
    ]
}

fn viewer_width(glyph: char) -> usize {
    if glyph == 'X' { 1 } else { 2 }
}

proptest! {
    #[test]
    fn parsing_and_layout_never_panic(row in arb_row(), cols in proptest::option::of(0usize..200)) {
        let cells = parse(&row, AnsiAttr::DEFAULT);
        prop_assert!(cells.len() <= row.chars().count());
        let render = RenderRow::new(&cells, cols);
        prop_assert!(render.selection_row().is_well_formed());
        // Runs never overlap and stay in order.
        let mut end = 0usize;
        for run in &render.runs {
            prop_assert!(run.start_column + run.columns >= end || run.columns == 0);
            end = end.max(run.start_column + run.columns);
        }
        prop_assert!(end <= render.columns);
    }

    #[test]
    fn grids_survive_arbitrary_frames(
        cols in any::<i64>(),
        rows_count in arb_rows_count(),
        rows in prop::collection::vec(arb_row(), 0..12),
        ops in prop::collection::vec(arb_op(), 0..24),
        cursor in (any::<i64>(), any::<i64>()),
    ) {
        let mut grid = CellGrid::new(cols, rows_count);
        let before = grid.clone();
        let full = grid.apply_full(cols, rows_count, &rows, CursorPos::new(cursor.0, cursor.1));
        if (0..=max_rows()).contains(&rows_count) {
            prop_assert_eq!(full, Ok(()));
        } else {
            prop_assert_eq!(full, Err(FullFrameError::RowCount(rows_count)));
            prop_assert_eq!(&grid, &before);
        }
        let _ = grid.apply_diff(&ops);
        prop_assert!(grid.cols() <= MAX_COLUMNS);
        prop_assert!(grid.row_count() <= MAX_ROWS);
        prop_assert_eq!(grid.raw_rows().len(), grid.render_rows().len());
        let longest = grid.render_rows().iter().map(|r| r.columns).max().unwrap_or(0);
        prop_assert_eq!(grid.max_rendered_columns(), longest);
        for row in grid.render_rows() {
            prop_assert!(row.plain_text.chars().count() <= MAX_ROW_SCALARS);
        }

        // The grid hashes exactly like the proto screen model.
        let screen = Screen {
            rev: 0,
            rows: grid.raw_rows().to_vec(),
            cols: 0,
            cursor: grid.cursor,
        };
        prop_assert_eq!(grid.checksum(), hasher::hash(&screen));

        // Selection over whatever arrived never panics.
        let snapshot = grid.selection_snapshot();
        prop_assert!(snapshot.is_well_formed());
        let mut controller = SelectionController::default();
        controller.select_all(&snapshot);
        let _ = controller.selection().map(Selection::text);
        let geometry = GridGeometry::new(7.0, 13.0);
        let _ = geometry.clamped_position(Point::new(f64::MAX, f64::MIN), &snapshot);
        let _ = geometry.strict_position(Point::new(17.0, 9.0), &snapshot);
    }

    #[test]
    fn a_row_without_escapes_copies_verbatim(row in "[^\u{1B}]{0,40}") {
        let mut grid = CellGrid::new(80, 1);
        grid.apply_diff(&[DiffOp::Row { y: 0, text: row.clone() }]).unwrap();
        let mut controller = SelectionController::default();
        controller.select_all(&grid.selection_snapshot());
        match controller.copy_selection() {
            Some(copy) => prop_assert_eq!(copy.text(), row.as_str()),
            // Nothing to select only when every scalar is zero-width.
            None => prop_assert_eq!(grid.render_rows()[0].columns, 0),
        }
    }

    #[test]
    fn accepted_producer_spans_set_the_columns(cells in prop::collection::vec(arb_marked(), 0..30)) {
        let mut raw = String::new();
        let mut expected_starts = Vec::new();
        let mut column = 0usize;
        for cell in &cells {
            let (glyph, width) = match *cell {
                Marked::Plain(glyph) => (glyph, viewer_width(glyph)),
                Marked::Accepted(glyph, width) => {
                    raw.push_str(&format!("{ESC}[?2026;{column};{width};1z"));
                    (glyph, width)
                }
                Marked::WrongColumn(glyph, width) => {
                    raw.push_str(&format!("{ESC}[?2026;{};{width};1z", column + 1));
                    (glyph, viewer_width(glyph))
                }
            };
            raw.push(glyph);
            expected_starts.push(i64::try_from(column).unwrap());
            column += width;
        }
        let render = RenderRow::new(&parse(&raw, AnsiAttr::DEFAULT), Some(80));
        let starts: Vec<i64> = render
            .selection_row()
            .spans()
            .iter()
            .map(|span| span.columns.start)
            .collect();
        prop_assert_eq!(starts, expected_starts);
        prop_assert_eq!(render.columns, column);
        let run_columns: usize = render.runs.iter().map(|run| run.columns).sum();
        prop_assert_eq!(run_columns, render.columns);
    }

    #[test]
    fn grid_matches_the_proto_diff_model(
        rows in prop::collection::vec(arb_row(), 0..8),
        ops in prop::collection::vec(arb_op(), 0..16),
    ) {
        let mut screen = Screen { rev: 0, rows, cols: 80, cursor: CursorPos::new(0, 0) };
        let mut grid = CellGrid::from_screen(&screen).unwrap();
        let before = grid.clone();
        let proto = cmux_proto::diff::apply(&ops, &mut screen);
        let ours = grid.apply_diff(&ops);
        prop_assert_eq!(proto.clone(), ours);
        if proto.is_ok() {
            prop_assert_eq!(grid.raw_rows(), screen.rows.as_slice());
            prop_assert_eq!(grid.cursor, screen.cursor);
            prop_assert_eq!(grid.checksum(), hasher::hash(&screen));
        } else {
            // A rejected batch leaves the grid exactly as it was.
            prop_assert_eq!(&grid, &before);
        }
    }
}
