//! Ported from `ios/CmuxRemoteTests/TerminalSelectionGeometryTests.swift`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_term::{
    CellGrid, ColumnSpan, GridGeometry, GridPosition, Point, SelectionRow, SelectionSnapshot,
};

fn pos(row: i64, column: i64) -> GridPosition {
    GridPosition::new(row, column)
}

fn pt(x: f64, y: f64) -> Point {
    Point::new(x, y)
}

fn snapshot(raw_rows: &[&str]) -> SelectionSnapshot {
    let mut grid = CellGrid::new(80, i64::try_from(raw_rows.len()).unwrap());
    for (index, raw) in raw_rows.iter().enumerate() {
        set_row(&mut grid, i64::try_from(index).unwrap(), raw);
    }
    grid.selection_snapshot()
}

#[test]
fn default_canvas_origin_and_exact_cell_edges_use_floor_before_conversion() {
    let geometry = GridGeometry::new(8.0, 12.0);
    let snapshot = snapshot(&["ABC", "DEF"]);

    assert_eq!(
        geometry.strict_position(pt(16.0, 8.0), &snapshot),
        Some(pos(0, 0))
    );
    assert_eq!(
        geometry.strict_position(pt(23.999, 19.999), &snapshot),
        Some(pos(0, 0))
    );
    assert_eq!(
        geometry.strict_position(pt(24.0, 8.0), &snapshot),
        Some(pos(0, 1))
    );
    assert_eq!(
        geometry.strict_position(pt(16.0, 20.0), &snapshot),
        Some(pos(1, 0))
    );
    assert_eq!(geometry.strict_position(pt(15.999, 8.0), &snapshot), None);
    assert_eq!(geometry.strict_position(pt(16.0, 7.999), &snapshot), None);
}

#[test]
fn custom_insets_and_runtime_metrics_are_applied_exactly() {
    let geometry = GridGeometry::with_origin(pt(20.0, 14.0), 7.5, 19.0);
    let snapshot = snapshot(&["AB", "CD"]);

    assert_eq!(
        geometry.strict_position(pt(20.0, 14.0), &snapshot),
        Some(pos(0, 0))
    );
    assert_eq!(
        geometry.strict_position(pt(27.499, 32.999), &snapshot),
        Some(pos(0, 0))
    );
    assert_eq!(
        geometry.strict_position(pt(27.5, 33.0), &snapshot),
        Some(pos(1, 1))
    );
}

#[test]
fn strict_targets_reject_negative_non_finite_and_padding_coordinates() {
    let geometry = GridGeometry::new(8.0, 12.0);
    let snapshot = snapshot(&["AB", "C"]);
    for point in [
        pt(-1.0, 8.0),
        pt(16.0, -1.0),
        pt(32.0, 8.0),
        pt(24.0, 20.0),
        pt(16.0, 32.0),
        pt(f64::NAN, 8.0),
        pt(16.0, f64::NAN),
        pt(f64::INFINITY, 8.0),
        pt(16.0, f64::NEG_INFINITY),
    ] {
        assert_eq!(
            geometry.strict_position(point, &snapshot),
            None,
            "{point:?}"
        );
    }
    assert_eq!(
        GridGeometry::new(0.0, 12.0).strict_position(pt(16.0, 8.0), &snapshot),
        None
    );
    assert_eq!(
        GridGeometry::new(8.0, f64::INFINITY).strict_position(pt(16.0, 8.0), &snapshot),
        None
    );
}

#[test]
fn strict_targets_reject_empty_rows_while_drag_targets_clamp_deterministically() {
    let geometry = GridGeometry::new(8.0, 12.0);
    let rows = snapshot(&["AB", "", "CD"]);

    assert_eq!(geometry.strict_position(pt(16.0, 20.0), &rows), None);
    assert_eq!(
        geometry.clamped_position(pt(16.0, 20.0), &rows),
        Some(pos(0, 0))
    );
    assert_eq!(
        geometry.clamped_position(pt(-100.0, -100.0), &rows),
        Some(pos(0, 0))
    );
    assert_eq!(
        geometry.clamped_position(pt(10_000.0, 10_000.0), &rows),
        Some(pos(2, 1))
    );
    assert_eq!(
        geometry.clamped_position(pt(16.0, 8.0), &snapshot(&["", ""])),
        None
    );
}

#[test]
fn strict_initial_target_differs_from_clamped_drag_target() {
    let geometry = GridGeometry::new(8.0, 12.0);
    let snapshot = snapshot(&["AB"]);
    let right_padding = pt(200.0, 10.0);
    let left_inset = pt(0.0, 10.0);
    let bottom_padding = pt(16.0, 200.0);

    assert_eq!(geometry.strict_position(right_padding, &snapshot), None);
    assert_eq!(geometry.strict_position(left_inset, &snapshot), None);
    assert_eq!(geometry.strict_position(bottom_padding, &snapshot), None);
    assert_eq!(
        geometry.clamped_position(right_padding, &snapshot),
        Some(pos(0, 1))
    );
    assert_eq!(
        geometry.clamped_position(left_inset, &snapshot),
        Some(pos(0, 0))
    );
    assert_eq!(
        geometry.clamped_position(bottom_padding, &snapshot),
        Some(pos(0, 0))
    );
}

#[test]
fn either_display_column_of_cjk_targets_the_same_atomic_glyph_position() {
    let geometry = GridGeometry::new(8.0, 12.0);
    let snapshot = snapshot(&["A한B"]);
    let first = geometry.strict_position(pt(24.0, 8.0), &snapshot).unwrap();
    let second = geometry.strict_position(pt(32.0, 8.0), &snapshot).unwrap();

    assert_eq!(first, pos(0, 1));
    assert_eq!(second, first);
}

#[test]
fn malformed_snapshot_ranges_reject_without_trapping() {
    let malformed = SelectionSnapshot::new(vec![SelectionRow::new(vec![
        ColumnSpan::new(2..3, "B"),
        ColumnSpan::new(0..1, "A"),
    ])]);
    let geometry = GridGeometry::new(8.0, 12.0);

    assert_eq!(geometry.strict_position(pt(16.0, 8.0), &malformed), None);
    assert_eq!(geometry.clamped_position(pt(16.0, 8.0), &malformed), None);
}

#[test]
fn nearest_selectable_row_prefers_the_upper_row_on_a_tie() {
    let geometry = GridGeometry::new(8.0, 12.0);
    let rows = snapshot(&["AB", "", "CD"]);
    // Row 1 is empty and equidistant from rows 0 and 2.
    assert_eq!(
        geometry.clamped_position(pt(24.0, 20.0), &rows),
        Some(pos(0, 1))
    );
}

// Swift bug the port already avoided: `TerminalGridGeometry.swift:93-94` measures row
// distance in `Double`. A point about 1e30 points below the text clamps the target to row
// `Int.max`, more than 2^53 rows away, where rows 0 and 1 round to the same distance and the
// tie picks row 0. Touch input cannot reach such a target. The port picks the nearest row.
#[test]
fn a_target_past_2_pow_53_rows_picks_the_nearest_row_exactly() {
    let snapshot = snapshot(&["A", "B"]);
    let geometry = GridGeometry::new(8.0, 16.0);
    assert_eq!(
        geometry.clamped_position(pt(16.0, 1.0e30), &snapshot),
        Some(GridPosition::new(1, 0))
    );
    assert_eq!(
        geometry.clamped_position(pt(16.0, -1.0e30), &snapshot),
        Some(GridPosition::new(0, 0))
    );
}

/// Replaces one row the way the relay does, with a one-op `screen.diff`.
fn set_row(grid: &mut CellGrid, y: i64, raw: &str) {
    grid.apply_diff(&[cmux_proto::DiffOp::Row {
        y,
        text: raw.to_owned(),
    }])
    .unwrap();
}
