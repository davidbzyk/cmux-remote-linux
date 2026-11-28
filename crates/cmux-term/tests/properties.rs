//! Property tests. Rows come from the relay and are untrusted, so parsing, layout, and the
//! grid must never panic and must stay within the caps whatever arrives.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_proto::diff::MAX_ROWS;
use cmux_proto::{CursorPos, DiffOp, Screen, hasher};
use cmux_term::{
    AnsiAttr, CellGrid, GridGeometry, MAX_COLUMNS, MAX_ROW_SCALARS, Point, RenderRow, Selection,
    SelectionController, parse,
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

fn arb_op() -> impl Strategy<Value = DiffOp> {
    prop_oneof![
        Just(DiffOp::Clear),
        (-3i64..40, arb_row()).prop_map(|(y, text)| DiffOp::Row { y, text }),
        (any::<i64>(), any::<i64>()).prop_map(|(x, y)| DiffOp::Cursor { x, y }),
        Just(DiffOp::Row {
            y: i64::MAX,
            text: "x".into()
        }),
    ]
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
        rows_count in -5i64..50,
        rows in prop::collection::vec(arb_row(), 0..12),
        ops in prop::collection::vec(arb_op(), 0..24),
        cursor in (any::<i64>(), any::<i64>()),
    ) {
        let mut grid = CellGrid::new(cols, rows_count);
        grid.apply_full(cols, rows_count, &rows, CursorPos::new(cursor.0, cursor.1));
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

        // Selection over whatever arrived never panics and never invents escapes.
        let snapshot = grid.selection_snapshot();
        prop_assert!(snapshot.is_well_formed());
        let mut controller = SelectionController::default();
        controller.select_all(&snapshot);
        if let Some(text) = controller.selection().map(Selection::text) {
            let escapes_in_rows = grid.raw_rows().iter().any(|r| r.contains(ESC));
            let escapes_in_text = text.contains(ESC);
            prop_assert!(!escapes_in_text || escapes_in_rows);
        }
        let geometry = GridGeometry::new(7.0, 13.0);
        let _ = geometry.clamped_position(Point::new(f32::MAX, f32::MIN), &snapshot);
        let _ = geometry.strict_position(Point::new(17.0, 9.0), &snapshot);
    }

    #[test]
    fn grid_matches_the_proto_diff_model(
        rows in prop::collection::vec(arb_row(), 0..8),
        ops in prop::collection::vec(arb_op(), 0..16),
    ) {
        let mut screen = Screen { rev: 0, rows, cols: 80, cursor: CursorPos::new(0, 0) };
        let mut grid = CellGrid::from_screen(&screen);
        let proto = cmux_proto::diff::apply(&ops, &mut screen);
        let ours = grid.apply_diff(&ops);
        prop_assert_eq!(proto.clone(), ours);
        if proto.is_ok() {
            prop_assert_eq!(grid.raw_rows(), screen.rows.as_slice());
            prop_assert_eq!(grid.cursor, screen.cursor);
        }
    }
}
