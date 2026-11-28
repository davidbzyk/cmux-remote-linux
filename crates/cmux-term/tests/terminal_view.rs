//! The logic parts of `ios/CmuxRemoteTests/TerminalViewTests.swift`: layout policy, gesture
//! policy, handle geometry, drag sessions, controller flows, overlay frames, cursor bounds.
//! The UIKit gesture-arbitration and SwiftUI rendering tests stay with the view (M4).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_proto::CursorPos;
use cmux_term::{
    AccessibilityAction, AccessibilityOutcome, Boundary, BoundaryDragSession, BoundaryDragUpdate,
    CellGrid, EpochChangeReason, GesturePolicy, GridGeometry, GridLayout, GridPosition,
    OverlayGeometry, Point, Rect, Selection, SelectionController, SelectionFeedback,
    SelectionPhase, SelectionSnapshot, TerminalLayoutPolicy,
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

fn layout() -> GridLayout {
    GridLayout::new(8.0, 16.0)
}

fn geometry() -> GridGeometry {
    GridGeometry::new(8.0, 16.0)
}

#[test]
fn layout_policy_preserves_terminal_density_and_bottom_padding() {
    assert_eq!(TerminalLayoutPolicy::default_font_size(true), 11.0);
    assert_eq!(TerminalLayoutPolicy::default_font_size(false), 8.0);
    assert_eq!(TerminalLayoutPolicy::BOTTOM_SCROLL_PADDING_ROWS, 5.0);
    assert_eq!(TerminalLayoutPolicy::bottom_scroll_padding(10.0), 50.0);
    assert_eq!(TerminalLayoutPolicy::clamp_font_size(4.0), 8.0);
    assert_eq!(TerminalLayoutPolicy::clamp_font_size(12.5), 12.5);
    assert_eq!(TerminalLayoutPolicy::clamp_font_size(99.0), 32.0);
}

#[test]
fn gesture_policy_leaves_scrolling_enabled_until_selection_recognition() {
    assert_eq!(GesturePolicy::MINIMUM_PRESS_DURATION_SECS, 0.4);
    assert_eq!(GesturePolicy::MAXIMUM_PRESS_DISTANCE, 12.0);
    assert_eq!(GesturePolicy::MINIMUM_DRAG_DISTANCE, 0.0);
    assert!(GesturePolicy::allows_scrolling(SelectionPhase::Idle));
    assert!(!GesturePolicy::allows_scrolling(SelectionPhase::Selecting));
    assert!(GesturePolicy::allows_scrolling(SelectionPhase::Selected));
}

#[test]
fn handle_geometry_uses_exact_single_line_cjk_and_multiline_boundaries() {
    let single = Selection::new(snapshot(&["ABC"]), pos(0, 1), pos(0, 1)).unwrap();
    assert_eq!(
        OverlayGeometry::handle_center(Boundary::Start, &single, layout()),
        Some(pt(24.0, 16.0))
    );
    assert_eq!(
        OverlayGeometry::handle_center(Boundary::End, &single, layout()),
        Some(pt(32.0, 16.0))
    );

    let cjk = Selection::new(snapshot(&["A한B"]), pos(0, 1), pos(0, 1)).unwrap();
    assert_eq!(
        OverlayGeometry::handle_center(Boundary::Start, &cjk, layout()),
        Some(pt(24.0, 16.0))
    );
    assert_eq!(
        OverlayGeometry::handle_center(Boundary::End, &cjk, layout()),
        Some(pt(40.0, 16.0))
    );

    let multiline = Selection::new(snapshot(&["AB", "CD"]), pos(0, 1), pos(1, 0)).unwrap();
    assert_eq!(
        OverlayGeometry::handle_center(Boundary::Start, &multiline, layout()),
        Some(pt(24.0, 16.0))
    );
    assert_eq!(
        OverlayGeometry::handle_center(Boundary::End, &multiline, layout()),
        Some(pt(24.0, 32.0))
    );
}

#[test]
fn handle_policy_uses_compact_rings_and_clamped_forty_four_point_hit_frames() {
    let visible = Rect::new(100.0, 50.0, 120.0, 80.0);
    let start = pt(100.0, 50.0);
    let end = pt(220.0, 130.0);

    assert_eq!(GesturePolicy::VISIBLE_HANDLE_DIAMETER, 12.0);
    assert_eq!(GesturePolicy::HANDLE_HIT_DIAMETER, 44.0);
    assert_eq!(
        GesturePolicy::bounded_hit_frame(start, visible),
        Some(Rect::new(100.0, 50.0, 44.0, 44.0))
    );
    assert_eq!(
        GesturePolicy::bounded_hit_frame(end, visible),
        Some(Rect::new(176.0, 86.0, 44.0, 44.0))
    );
    assert_eq!(
        GesturePolicy::boundary(pt(100.0, 50.0), start, end, visible),
        Some(Boundary::Start)
    );
    assert_eq!(
        GesturePolicy::boundary(pt(219.99, 129.99), start, end, visible),
        Some(Boundary::End)
    );

    assert_eq!(
        GesturePolicy::boundary(pt(117.0, 90.0), pt(110.0, 90.0), pt(120.0, 90.0), visible),
        Some(Boundary::End)
    );
}

#[test]
fn fully_offscreen_handle_rings_produce_no_hit_frames_or_boundaries() {
    let visible = Rect::new(100.0, 50.0, 120.0, 80.0);
    let other = pt(-1_000.0, -1_000.0);
    for center in [
        pt(93.0, 90.0),
        pt(227.0, 90.0),
        pt(160.0, 43.0),
        pt(160.0, 137.0),
    ] {
        assert_eq!(GesturePolicy::bounded_hit_frame(center, visible), None);
        assert_eq!(
            GesturePolicy::boundary(pt(visible.mid_x(), visible.mid_y()), center, other, visible),
            None
        );
    }
}

#[test]
fn partially_visible_handle_rings_receive_clamped_hit_frames() {
    let visible = Rect::new(100.0, 50.0, 120.0, 80.0);
    let other = pt(-1_000.0, -1_000.0);
    for (center, expected) in [
        (pt(95.0, 90.0), Rect::new(100.0, 68.0, 44.0, 44.0)),
        (pt(225.0, 90.0), Rect::new(176.0, 68.0, 44.0, 44.0)),
        (pt(160.0, 45.0), Rect::new(138.0, 50.0, 44.0, 44.0)),
        (pt(160.0, 135.0), Rect::new(138.0, 86.0, 44.0, 44.0)),
    ] {
        assert_eq!(
            GesturePolicy::bounded_hit_frame(center, visible),
            Some(expected)
        );
        assert_eq!(
            GesturePolicy::boundary(
                pt(expected.mid_x(), expected.mid_y()),
                center,
                other,
                visible
            ),
            Some(Boundary::Start)
        );
    }
}

#[test]
fn offscreen_handle_is_not_hit() {
    let visible = Rect::new(0.0, 0.0, 160.0, 160.0);
    assert_eq!(
        GesturePolicy::boundary(pt(1.0, 80.0), pt(-7.0, 80.0), pt(1_000.0, 1_000.0), visible),
        None
    );
}

#[test]
fn hit_frame_centers_when_the_visible_rect_is_smaller_than_the_hit_target() {
    let visible = Rect::new(0.0, 0.0, 20.0, 20.0);
    assert_eq!(
        GesturePolicy::bounded_hit_frame(pt(10.0, 10.0), visible),
        Some(Rect::new(-12.0, -12.0, 44.0, 44.0))
    );
}

#[test]
fn boundary_drag_session_preserves_grab_offset_and_emits_no_begin_adjustment() {
    let e = cmux_term::GridEpoch::new(3).unwrap();
    let mut session = BoundaryDragSession::new(e, Boundary::End, pt(40.0, 16.0), pt(60.0, 12.0));

    assert_eq!(session.epoch(), e);
    assert_eq!(session.active_boundary(), Boundary::End);
    assert_eq!(session.initial_visual_center(), pt(40.0, 16.0));
    assert_eq!(session.grab_offset(), pt(20.0, -4.0));
    assert_eq!(
        session.adjustment_center(BoundaryDragUpdate::Began, pt(0.0, 0.0)),
        None
    );
    assert_eq!(
        session.adjustment_center(BoundaryDragUpdate::Changed, pt(8.0, 4.0)),
        Some(pt(48.0, 20.0))
    );

    session.retarget(Boundary::Start, pt(52.0, 20.0), pt(8.0, 4.0));
    assert_eq!(session.active_boundary(), Boundary::Start);
    assert_eq!(
        session.adjustment_center(BoundaryDragUpdate::Changed, pt(8.0, 4.0)),
        Some(pt(52.0, 20.0))
    );
    assert_eq!(
        session.adjustment_center(BoundaryDragUpdate::Changed, pt(12.0, 4.0)),
        Some(pt(56.0, 20.0))
    );
    assert_eq!(session.grab_offset(), pt(16.0, -4.0));
}

#[test]
fn recognized_press_drag_and_explicit_copy_return_exact_snapshot_text() {
    let mut controller = SelectionController::default();
    let snapshot = snapshot(&["A한B"]);

    assert_eq!(
        controller.recognize_press(pt(16.0, 8.0), &snapshot, geometry()),
        Some(SelectionFeedback::SelectionStarted)
    );
    assert_eq!(controller.phase(), SelectionPhase::Selecting);
    assert!(!controller.allows_scrolling());

    controller.move_selection(pt(40.0, 8.0), geometry());
    controller.end_selection();

    assert_eq!(controller.phase(), SelectionPhase::Selected);
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("A한B")
    );
    assert!(controller.shows_action_controls());

    let copy = controller.copy_selection().unwrap();
    assert_eq!(copy.text(), "A한B");
    assert_eq!(copy.feedback(), SelectionFeedback::CopyCompleted);
    assert_eq!(controller.phase(), SelectionPhase::Idle);
    assert!(controller.selection().is_none());
}

#[test]
fn controller_adjusts_boundaries_only_after_selection_completes() {
    let mut controller = SelectionController::default();
    controller.recognize_press(pt(24.0, 8.0), &snapshot(&["ABCD"]), geometry());
    controller.move_selection(pt(32.0, 8.0), geometry());
    let selecting = controller.selection().cloned();
    let e = controller.epoch();
    assert_eq!(
        controller.adjust_selection_boundary(Boundary::Start, pt(16.0, 16.0), geometry(), e),
        None
    );
    assert_eq!(controller.selection().cloned(), selecting);

    controller.end_selection();
    assert_eq!(
        controller.adjust_selection_boundary(Boundary::Start, pt(16.0, 16.0), geometry(), e),
        Some(Boundary::Start)
    );
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("ABC")
    );
}

#[test]
fn off_center_handle_grab_and_exact_center_adjustment_do_not_expand_selection() {
    let mut controller = SelectionController::default();
    controller.recognize_press(pt(24.0, 8.0), &snapshot(&["ABCDEF"]), geometry());
    controller.move_selection(pt(40.0, 8.0), geometry());
    controller.end_selection();
    let before = controller.selection().cloned();
    let end_center =
        OverlayGeometry::handle_center(Boundary::End, before.as_ref().unwrap(), layout()).unwrap();
    let session = BoundaryDragSession::new(
        controller.epoch(),
        Boundary::End,
        end_center,
        pt(end_center.x + 20.0, end_center.y),
    );

    assert_eq!(
        session.adjustment_center(BoundaryDragUpdate::Began, pt(0.0, 0.0)),
        None
    );
    let unchanged = session
        .adjustment_center(BoundaryDragUpdate::Changed, pt(0.0, 0.0))
        .unwrap();
    assert_eq!(
        controller.adjust_selection_boundary(
            session.active_boundary(),
            unchanged,
            geometry(),
            session.epoch()
        ),
        Some(Boundary::End)
    );
    assert_eq!(controller.selection().cloned(), before);
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("BCD")
    );
}

#[test]
fn exact_cjk_boundary_centers_map_inside_the_same_atomic_glyph() {
    let mut controller = SelectionController::default();
    controller.recognize_press(pt(24.0, 8.0), &snapshot(&["A한B"]), geometry());
    controller.end_selection();
    let selection = controller.selection().cloned().unwrap();
    let start = OverlayGeometry::handle_center(Boundary::Start, &selection, layout()).unwrap();
    let end = OverlayGeometry::handle_center(Boundary::End, &selection, layout()).unwrap();

    assert_eq!(
        OverlayGeometry::adjustment_position(Boundary::Start, start, &selection, geometry()),
        Some(pos(0, 1))
    );
    assert_eq!(
        OverlayGeometry::adjustment_position(Boundary::End, end, &selection, geometry()),
        Some(pos(0, 1))
    );
    let e = controller.epoch();
    assert_eq!(
        controller.adjust_selection_boundary(Boundary::Start, start, geometry(), e),
        Some(Boundary::Start)
    );
    assert_eq!(
        controller.adjust_selection_boundary(Boundary::End, end, geometry(), e),
        Some(Boundary::End)
    );
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("한")
    );
}

#[test]
fn crossing_drag_retargets_to_the_swapped_visual_handle_without_reverse_jump() {
    let mut controller = SelectionController::default();
    controller.recognize_press(pt(24.0, 8.0), &snapshot(&["ABCDEFGH"]), geometry());
    controller.move_selection(pt(40.0, 8.0), geometry());
    controller.end_selection();
    let initial = controller.selection().cloned().unwrap();
    let start_center = OverlayGeometry::handle_center(Boundary::Start, &initial, layout()).unwrap();
    let mut session = BoundaryDragSession::new(
        controller.epoch(),
        Boundary::Start,
        start_center,
        pt(start_center.x + 10.0, start_center.y),
    );
    let crossing = pt(28.0, 0.0);
    let crossing_center = session
        .adjustment_center(BoundaryDragUpdate::Changed, crossing)
        .unwrap();

    assert_eq!(
        controller.adjust_selection_boundary(
            session.active_boundary(),
            crossing_center,
            geometry(),
            session.epoch()
        ),
        Some(Boundary::End)
    );
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("DEF")
    );
    let crossed = controller.selection().cloned().unwrap();
    let crossed_center = OverlayGeometry::handle_center(Boundary::End, &crossed, layout()).unwrap();
    session.retarget(Boundary::End, crossed_center, crossing);
    assert_eq!(
        session.adjustment_center(BoundaryDragUpdate::Changed, crossing),
        Some(crossed_center)
    );

    let continued_center = session
        .adjustment_center(BoundaryDragUpdate::Changed, pt(36.0, 0.0))
        .unwrap();
    assert_eq!(
        controller.adjust_selection_boundary(
            session.active_boundary(),
            continued_center,
            geometry(),
            session.epoch()
        ),
        Some(Boundary::End)
    );
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("DEFG")
    );
    let continued = controller.selection().cloned().unwrap();
    assert_eq!(
        OverlayGeometry::handle_center(Boundary::End, &continued, layout()),
        Some(continued_center)
    );
}

#[test]
fn epoch_captured_at_pan_start_rejects_callbacks_after_grid_advance() {
    let mut controller = SelectionController::default();
    controller.select_all(&snapshot(&["ABCD"]));
    let captured = controller.epoch();
    controller.advance_grid_epoch(EpochChangeReason::FullSnapshot);
    controller.select_all(&snapshot(&["WXYZ"]));
    let current = controller.selection().cloned();

    assert_eq!(
        controller.adjust_selection_boundary(Boundary::End, pt(32.0, 16.0), geometry(), captured),
        None
    );
    assert_eq!(controller.selection().cloned(), current);
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("WXYZ")
    );
}

#[test]
fn overlay_geometry_keeps_cjk_atomic_and_marks_selected_empty_rows() {
    let selection = Selection::new(snapshot(&["A한B", "", "Z"]), pos(0, 1), pos(2, 0)).unwrap();
    assert_eq!(
        OverlayGeometry::frames(&selection, layout()),
        [
            Rect::new(24.0, 8.0, 24.0, 16.0),
            Rect::new(16.0, 24.0, 8.0, 16.0),
            Rect::new(16.0, 40.0, 8.0, 16.0),
        ]
    );
}

#[test]
fn overlay_geometry_splits_frames_at_gaps() {
    let selection = Selection::new(
        SelectionSnapshot::new(vec![cmux_term::SelectionRow::new(vec![
            cmux_term::ColumnSpan::new(0..1, "A"),
            cmux_term::ColumnSpan::new(3..4, "B"),
        ])]),
        pos(0, 0),
        pos(0, 3),
    )
    .unwrap();
    assert_eq!(
        OverlayGeometry::frames_with_origin(&selection, layout(), pt(0.0, 0.0)),
        [
            Rect::new(0.0, 0.0, 8.0, 16.0),
            Rect::new(24.0, 0.0, 8.0, 16.0)
        ]
    );
}

#[test]
fn reverse_drag_uses_the_same_immutable_snapshot() {
    let mut controller = SelectionController::default();
    controller.recognize_press(pt(40.0, 8.0), &snapshot(&["A한B"]), geometry());
    controller.move_selection(pt(16.0, 8.0), geometry());
    controller.end_selection();

    let selection = controller.selection().unwrap();
    assert_eq!(selection.anchor(), pos(0, 3));
    assert_eq!(selection.focus(), pos(0, 0));
    assert_eq!(selection.text(), "A한B");
}

#[test]
fn outside_inset_press_and_repeated_cancel_copy_are_no_ops() {
    let mut controller = SelectionController::default();
    assert_eq!(
        controller.recognize_press(pt(15.99, 8.0), &snapshot(&["AB"]), geometry()),
        None
    );
    controller.end_selection();
    assert_eq!(controller.copy_selection(), None);
    controller.cancel_selection();
    controller.cancel_selection();

    assert_eq!(controller.phase(), SelectionPhase::Idle);
    assert!(controller.allows_scrolling());
}

#[test]
fn cancel_pinch_and_epoch_boundaries_clear_but_ordinary_revision_preserves() {
    let mut controller = SelectionController::default();
    let snapshot = snapshot(&["AB", "CD"]);

    controller.select_all(&snapshot);
    let immutable = controller.selection().cloned();
    controller.ordinary_revision_changed(7);
    assert_eq!(controller.selection().cloned(), immutable);

    controller.pinch_began();
    assert!(controller.selection().is_none());

    controller.select_all(&snapshot);
    let previous = controller.epoch();
    controller.advance_grid_epoch(EpochChangeReason::FullSnapshot);
    assert!(controller.epoch() > previous);
    assert!(controller.selection().is_none());

    controller.select_all(&snapshot);
    controller.cancel_selection();
    assert!(controller.selection().is_none());
}

#[test]
fn accessibility_select_all_and_copy_preserve_spaces_and_empty_rows() {
    let mut controller = SelectionController::default();
    let snapshot = snapshot(&["A  ", "", " B "]);

    assert_eq!(
        controller.perform_accessibility_action(AccessibilityAction::SelectAll, &snapshot),
        Some(AccessibilityOutcome::SelectionStarted)
    );
    assert_eq!(controller.phase(), SelectionPhase::Selected);
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("A  \n\n B ")
    );
    assert_eq!(controller.selected_line_count(), 3);
    assert_eq!(controller.selected_character_count(), 8);

    let copied = controller.perform_accessibility_action(AccessibilityAction::Copy, &snapshot);
    let Some(AccessibilityOutcome::Copied(copy)) = &copied else {
        panic!("expected a copy, got {copied:?}");
    };
    assert_eq!(copy.text(), "A  \n\n B ");
    assert_eq!(copy.feedback(), SelectionFeedback::CopyCompleted);
    assert_eq!(
        copied.map(|outcome| outcome.feedback()),
        Some(SelectionFeedback::CopyCompleted)
    );
    assert!(controller.selection().is_none());
}

#[test]
fn copy_returns_the_text_for_the_caller_to_place_on_the_clipboard() {
    let mut controller = SelectionController::default();
    controller.select_all(&snapshot(&["A  ", "", " B "]));
    let copy = controller.copy_selection().unwrap();
    assert_eq!(copy.feedback(), SelectionFeedback::CopyCompleted);
    assert_eq!(copy.into_text(), "A  \n\n B ");
    assert_eq!(controller.copy_selection(), None);
}

#[test]
fn select_all_on_an_empty_snapshot_does_nothing() {
    let mut controller = SelectionController::default();
    assert_eq!(controller.select_all(&snapshot(&["", ""])), None);
    assert!(controller.selection().is_none());
}

#[test]
fn cursor_rendering_requires_both_coordinates_in_bounds() {
    for (cursor, expected) in [
        (CursorPos::new(-1, -1), false),
        (CursorPos::new(-1, 0), false),
        (CursorPos::new(0, -1), false),
        (CursorPos::new(4, 0), false),
        (CursorPos::new(0, 3), false),
        (CursorPos::new(0, 0), true),
        (CursorPos::new(3, 2), true),
    ] {
        assert_eq!(
            TerminalLayoutPolicy::is_cursor_renderable(cursor, 4, 3),
            expected,
            "{cursor:?}"
        );
    }
}

#[test]
fn selected_character_count_counts_grapheme_clusters_like_swift() {
    let mut controller = SelectionController::default();
    controller.select_all(&snapshot(&["e\u{301}🇰🇷"]));
    assert_eq!(controller.selected_character_count(), 2);
}

// Swift bug the port already avoided: `TerminalSelectionController.swift:44` splits on the
// `Character` "\n". A row ending in a carriage return joins the line feed into one "\r\n"
// character, so Swift counts one line for two rows.
#[test]
fn a_row_ending_in_a_carriage_return_still_counts_as_its_own_line() {
    let mut controller = SelectionController::default();
    controller.select_all(&snapshot(&["A\r", "B"]));
    assert_eq!(
        controller.selection().map(Selection::text).as_deref(),
        Some("A\r\nB")
    );
    assert_eq!(controller.selected_line_count(), 2);
    assert_eq!(controller.selected_character_count(), 3);
}

/// Replaces one row the way the relay does, with a one-op `screen.diff`.
fn set_row(grid: &mut CellGrid, y: i64, raw: &str) {
    grid.apply_diff(&[cmux_proto::DiffOp::Row {
        y,
        text: raw.to_owned(),
    }])
    .unwrap();
}
