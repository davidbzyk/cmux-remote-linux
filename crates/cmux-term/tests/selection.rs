//! Ported from `ios/CmuxRemoteTests/TerminalSelectionTests.swift`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_term::{
    AnsiAttr, CellGrid, ColumnSpan, GridPosition, RenderRow, Selection, SelectionRow,
    SelectionSnapshot, TextRange, parse,
};

fn render_row(raw: &str) -> RenderRow {
    RenderRow::new(&parse(raw, AnsiAttr::DEFAULT), None)
}

fn snapshot_with_cols(raw_rows: &[&str], cols: i64) -> SelectionSnapshot {
    let mut grid = CellGrid::new(cols, i64::try_from(raw_rows.len()).unwrap());
    for (index, raw) in raw_rows.iter().enumerate() {
        set_row(&mut grid, i64::try_from(index).unwrap(), raw);
    }
    grid.selection_snapshot()
}

fn snapshot(raw_rows: &[&str]) -> SelectionSnapshot {
    snapshot_with_cols(raw_rows, 80)
}

fn pos(row: i64, column: i64) -> GridPosition {
    GridPosition::new(row, column)
}

fn span_columns(row: &SelectionRow) -> Vec<std::ops::Range<i64>> {
    row.spans().iter().map(|s| s.columns.clone()).collect()
}

fn span_texts(row: &SelectionRow) -> Vec<&str> {
    row.spans().iter().map(|s| s.text.as_str()).collect()
}

#[test]
fn mixed_width_row_caches_exact_selectable_spans() {
    let row = render_row("A한B");
    assert_eq!(span_columns(row.selection_row()), [0..1, 1..3, 3..4]);
    assert_eq!(span_texts(row.selection_row()), ["A", "한", "B"]);
}

#[test]
fn touching_the_first_wide_glyph_column_copies_it_once() {
    let selection = Selection::new(snapshot(&["A한B"]), pos(0, 1), pos(0, 1)).unwrap();
    assert_eq!(selection.text(), "한");
}

#[test]
fn touching_the_second_wide_glyph_column_copies_it_once() {
    let selection = Selection::new(snapshot(&["A한B"]), pos(0, 2), pos(0, 2)).unwrap();
    assert_eq!(selection.text(), "한");
}

#[test]
fn wide_glyph_edges_select_whole_glyphs_in_either_direction() {
    let snapshot = snapshot(&["가나다"]);
    let forward = Selection::new(snapshot.clone(), pos(0, 1), pos(0, 3)).unwrap();
    assert_eq!(forward.text(), "가나");
    let reverse = Selection::new(snapshot.clone(), pos(0, 3), pos(0, 1)).unwrap();
    assert_eq!(reverse.text(), "가나");
    let middle = Selection::new(snapshot, pos(0, 3), pos(0, 4)).unwrap();
    assert_eq!(middle.text(), "나다");
}

#[test]
fn copy_across_a_glyph_substitution_keeps_the_source_scalars() {
    let snapshot = snapshot(&["\u{23FA}ok"]);
    let all = Selection::new(snapshot, pos(0, 0), pos(0, 2)).unwrap();
    assert_eq!(all.text(), "\u{23FA}ok");
}

#[test]
fn copying_a_text_presentation_glyph_leaves_out_the_selector() {
    let snapshot = snapshot(&["\u{2600}"]);
    let selection = Selection::new(snapshot, pos(0, 0), pos(0, 0)).unwrap();
    assert_eq!(selection.text(), "\u{2600}");
    assert!(!selection.text().contains('\u{FE0E}'));
}

// Swift bug fixed in the port: `CellGrid.swift:131` drops a zero-width scalar that comes
// before the row's first span, so it is lost from the copy.
#[test]
fn a_leading_zero_width_scalar_is_kept_in_the_copy() {
    let row = render_row("\u{200B}A");
    assert_eq!(span_texts(row.selection_row()), ["\u{200B}A"]);
    assert_eq!(span_columns(row.selection_row()), vec![0..1]);
    let selection = Selection::new(snapshot(&["\u{200B}A"]), pos(0, 0), pos(0, 0)).unwrap();
    assert_eq!(selection.text(), "\u{200B}A");
}

#[test]
fn a_row_of_only_zero_width_scalars_has_nothing_to_select() {
    let row = render_row("\u{301}\u{200B}");
    assert!(row.selection_row().spans().is_empty());
    assert_eq!(row.plain_text, "\u{301}\u{200B}");
}

#[test]
fn forward_and_reverse_selections_produce_equal_text_without_changing_direction() {
    let snapshot = snapshot(&["A한B"]);
    let start = pos(0, 0);
    let end = pos(0, 3);
    let forward = Selection::new(snapshot.clone(), start, end).unwrap();
    let reverse = Selection::new(snapshot, end, start).unwrap();

    assert_eq!(forward.text(), "A한B");
    assert_eq!(reverse.text(), forward.text());
    assert_eq!(reverse.anchor(), end);
    assert_eq!(reverse.focus(), start);
    assert_eq!(reverse.range(), TextRange::new(start, end));
}

#[test]
fn updating_focus_returns_a_new_selection_and_keeps_anchor_fixed() {
    let anchor = pos(0, 1);
    let initial = Selection::new(snapshot(&["A한B"]), anchor, anchor).unwrap();
    let updated = initial.updating_focus(pos(0, 3)).unwrap();

    assert_eq!(initial.focus(), anchor);
    assert_eq!(updated.anchor(), anchor);
    assert_eq!(updated.focus(), pos(0, 3));
    assert_eq!(updated.text(), "한B");
}

#[test]
fn combining_mark_attaches_to_its_base_glyph() {
    let row = render_row("e\u{301}x");
    assert_eq!(span_columns(row.selection_row()), [0..1, 1..2]);
    assert_eq!(span_texts(row.selection_row()), ["e\u{301}", "x"]);

    let selection = Selection::new(
        SelectionSnapshot::new(vec![row.selection_row().clone()]),
        pos(0, 0),
        pos(0, 0),
    )
    .unwrap();
    assert_eq!(selection.text(), "e\u{301}");
}

#[test]
fn multiple_combining_marks_stay_attached_in_source_order_across_style_boundaries() {
    let row = render_row("\u{1B}[31me\u{1B}[32m\u{301}\u{1B}[34m\u{327}\u{1B}[0mx");

    assert_eq!(span_columns(row.selection_row()), [0..1, 1..2]);
    assert_eq!(row.selection_row().spans()[0].text, "e\u{301}\u{327}");
    let selection = Selection::new(
        SelectionSnapshot::new(vec![row.selection_row().clone()]),
        pos(0, 0),
        pos(0, 0),
    )
    .unwrap();
    assert_eq!(selection.text(), "e\u{301}\u{327}");
}

#[test]
fn explicit_spaces_and_trailing_spaces_are_never_trimmed_or_padded() {
    let selection = Selection::new(snapshot_with_cols(&["A  "], 80), pos(0, 0), pos(0, 2)).unwrap();
    assert_eq!(selection.text(), "A  ");
}

#[test]
fn multiline_selection_preserves_blank_rows_and_deterministic_line_feeds() {
    let selection = Selection::new(snapshot(&["A  ", "", " B "]), pos(0, 0), pos(2, 2)).unwrap();
    assert_eq!(selection.text(), "A  \n\n B ");
}

#[test]
fn ansi_style_boundaries_never_enter_copied_text() {
    let raw = "\u{1B}[31mA\u{1B}[0m\u{1B}[48;2;40;50;40m한\u{1B}[0m\u{1B}[4mB\u{1B}[0m";
    let selection = Selection::new(snapshot(&[raw]), pos(0, 0), pos(0, 3)).unwrap();
    assert_eq!(selection.text(), "A한B");
    assert!(!selection.text().contains('\u{1B}'));
}

#[test]
fn invalid_and_out_of_grid_targets_return_none_without_synthesizing_text() {
    let snapshot = snapshot(&["A", ""]);
    let valid = pos(0, 0);
    for target in [
        pos(-1, 0),
        pos(0, -1),
        pos(0, 1),
        pos(1, 0),
        pos(2, 0),
        pos(i64::MAX, i64::MAX),
    ] {
        assert!(Selection::new(snapshot.clone(), valid, target).is_none());
        assert!(Selection::new(snapshot.clone(), target, valid).is_none());
    }
}

#[test]
fn direct_range_ending_beyond_snapshot_returns_none() {
    let extraction = snapshot(&["A"]).text(TextRange::new(pos(0, 0), pos(1, 0)));
    assert_eq!(extraction, None);
}

#[test]
fn direct_range_starting_beyond_snapshot_returns_none() {
    let extraction = snapshot(&["A"]).text(TextRange::new(pos(1, 0), pos(1, 0)));
    assert_eq!(extraction, None);
}

#[test]
fn direct_ranges_with_negative_positions_return_none() {
    let snapshot = snapshot(&["A"]);
    for range in [
        TextRange::new(pos(-1, 0), pos(0, 0)),
        TextRange::new(pos(0, -1), pos(0, 0)),
    ] {
        assert_eq!(snapshot.text(range), None);
    }
}

#[test]
fn direct_range_against_empty_snapshot_returns_none() {
    let extraction = snapshot(&[]).text(TextRange::new(pos(0, 0), pos(0, 0)));
    assert_eq!(extraction, None);
}

#[test]
fn direct_range_with_column_beyond_row_width_returns_none() {
    let extraction = snapshot(&["A"]).text(TextRange::new(pos(0, 1), pos(0, 1)));
    assert_eq!(extraction, None);
}

#[test]
fn reversed_malformed_direct_range_returns_none_after_normalization() {
    let range = TextRange::new(pos(2, 0), pos(0, 0));
    assert_eq!(range.start(), pos(0, 0));
    assert_eq!(range.end(), pos(2, 0));
    assert_eq!(snapshot(&["A"]).text(range), None);
}

#[test]
fn snapshot_remains_stable_after_the_grid_changes() {
    let mut grid = CellGrid::new(4, 1);
    set_row(&mut grid, 0, "A한B");
    let immutable = grid.selection_snapshot();
    set_row(&mut grid, 0, "changed");

    let selection = Selection::new(immutable, pos(0, 3), pos(0, 1)).unwrap();
    assert_eq!(selection.text(), "한B");
    assert_eq!(grid.render_rows()[0].plain_text, "changed");
}

#[test]
fn reverse_cjk_selection() {
    let selection = Selection::new(snapshot(&["A한B"]), pos(0, 2), pos(0, 1)).unwrap();
    assert_eq!(selection.text(), "한");
}

// `TerminalSelectionRow` rules the Swift tests reach only through geometry.

#[test]
fn clamped_canonical_column_picks_the_nearer_span_across_gaps() {
    let row = SelectionRow::new(vec![ColumnSpan::new(0..1, "A"), ColumnSpan::new(4..5, "B")]);
    assert!(row.is_well_formed());
    assert_eq!(row.clamped_canonical_column(-3), Some(0));
    assert_eq!(row.clamped_canonical_column(1), Some(0));
    assert_eq!(row.clamped_canonical_column(2), Some(0));
    assert_eq!(row.clamped_canonical_column(3), Some(4));
    assert_eq!(row.clamped_canonical_column(9), Some(4));
    assert_eq!(SelectionRow::EMPTY.clamped_canonical_column(0), None);
}

#[test]
fn malformed_rows_are_detected() {
    let unordered = SelectionRow::new(vec![ColumnSpan::new(2..3, "B"), ColumnSpan::new(0..1, "A")]);
    let empty_text = SelectionRow::new(vec![ColumnSpan::new(0..1, "")]);
    let empty_range = SelectionRow::new(vec![ColumnSpan::new(1..1, "A")]);
    let negative = SelectionRow::new(vec![ColumnSpan::new(-1..1, "A")]);
    for row in [unordered, empty_text, empty_range, negative] {
        assert!(!row.is_well_formed(), "{row:?}");
    }
}

#[test]
fn extreme_hand_built_spans_never_overflow() {
    let row = SelectionRow::new(vec![
        ColumnSpan::new(i64::MIN..i64::MIN + 1, "a"),
        ColumnSpan::new(i64::MAX - 1..i64::MAX, "b"),
    ]);
    assert!(!row.is_well_formed());
    // The saturated distance to the first span is larger, so the second span wins.
    assert_eq!(row.clamped_canonical_column(0), Some(i64::MAX - 1));
    assert_eq!(row.clamped_canonical_column(i64::MAX), Some(i64::MAX - 1));

    let wide = SelectionSnapshot::new(vec![SelectionRow::new(vec![ColumnSpan::new(
        i64::MIN..i64::MAX,
        "x",
    )])]);
    let selection = Selection::new(
        wide,
        GridPosition::new(0, i64::MIN),
        GridPosition::new(0, i64::MAX - 1),
    )
    .unwrap();
    let frames =
        cmux_term::OverlayGeometry::frames(&selection, cmux_term::GridLayout::new(8.0, 16.0));
    assert_eq!(frames.len(), 1);
}

/// Replaces one row the way the relay does, with a one-op `screen.diff`.
fn set_row(grid: &mut CellGrid, y: i64, raw: &str) {
    grid.apply_diff(&[cmux_proto::DiffOp::Row {
        y,
        text: raw.to_owned(),
    }])
    .unwrap();
}
