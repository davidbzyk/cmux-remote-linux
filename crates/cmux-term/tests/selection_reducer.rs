//! Ported from `ios/CmuxRemoteTests/TerminalSelectionReducerTests.swift`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_term::{
    Boundary, CellGrid, ColumnSpan, EpochChangeReason, GridEpoch, GridGeometry, GridPosition,
    Point, Selection, SelectionEffect, SelectionEvent, SelectionPhase, SelectionReducer,
    SelectionRow, SelectionSnapshot,
};

fn pos(row: i64, column: i64) -> GridPosition {
    GridPosition::new(row, column)
}

fn epoch(raw: i64) -> GridEpoch {
    GridEpoch::new(raw).unwrap()
}

fn snapshot(raw_rows: &[&str]) -> SelectionSnapshot {
    let mut grid = CellGrid::new(80, i64::try_from(raw_rows.len()).unwrap());
    for (index, raw) in raw_rows.iter().enumerate() {
        set_row(&mut grid, i64::try_from(index).unwrap(), raw);
    }
    grid.selection_snapshot()
}

fn press(snapshot: SelectionSnapshot, at: GridPosition, epoch: GridEpoch) -> SelectionEvent {
    SelectionEvent::RecognizedPress {
        snapshot,
        at,
        epoch,
    }
}

fn text(reducer: &SelectionReducer) -> Option<String> {
    reducer.selection().map(Selection::text)
}

#[test]
fn recognized_press_move_reverse_and_end_are_deterministic() {
    let e = epoch(2);
    let mut reducer = SelectionReducer::new(e, 10);

    assert_eq!(
        reducer.reduce(press(snapshot(&["ABCD"]), pos(0, 2), e)),
        None
    );
    assert_eq!(reducer.phase(), SelectionPhase::Selecting);
    assert_eq!(text(&reducer).as_deref(), Some("C"));

    reducer.reduce(SelectionEvent::Move {
        to: pos(0, 3),
        epoch: e,
    });
    assert_eq!(text(&reducer).as_deref(), Some("CD"));

    reducer.reduce(SelectionEvent::Reverse {
        to: pos(0, 0),
        epoch: e,
    });
    let selection = reducer.selection().unwrap();
    assert_eq!(selection.anchor(), pos(0, 2));
    assert_eq!(selection.focus(), pos(0, 0));
    assert_eq!(selection.text(), "ABC");

    reducer.reduce(SelectionEvent::End { epoch: e });
    assert_eq!(reducer.phase(), SelectionPhase::Selected);
    assert_eq!(text(&reducer).as_deref(), Some("ABC"));
}

fn selected(raw: &str, from: i64, to: i64, e: GridEpoch) -> SelectionReducer {
    let mut reducer = SelectionReducer::new(e, 0);
    reducer.reduce(press(snapshot(&[raw]), pos(0, from), e));
    reducer.reduce(SelectionEvent::Move {
        to: pos(0, to),
        epoch: e,
    });
    reducer.reduce(SelectionEvent::End { epoch: e });
    reducer
}

fn adjust(boundary: Boundary, column: i64, e: GridEpoch) -> SelectionEvent {
    SelectionEvent::AdjustBoundary {
        boundary,
        to: pos(0, column),
        epoch: e,
    }
}

#[test]
fn selected_start_boundary_expands_and_contracts() {
    let e = epoch(2);
    let mut reducer = selected("ABCDE", 2, 4, e);

    assert_eq!(
        reducer.reduce(adjust(Boundary::Start, 1, e)),
        Some(SelectionEffect::BoundaryAdjusted(Boundary::Start))
    );
    let range = reducer.selection().unwrap().range();
    assert_eq!((range.start(), range.end()), (pos(0, 1), pos(0, 4)));
    assert_eq!(text(&reducer).as_deref(), Some("BCDE"));

    assert_eq!(
        reducer.reduce(adjust(Boundary::Start, 3, e)),
        Some(SelectionEffect::BoundaryAdjusted(Boundary::Start))
    );
    let range = reducer.selection().unwrap().range();
    assert_eq!((range.start(), range.end()), (pos(0, 3), pos(0, 4)));
    assert_eq!(text(&reducer).as_deref(), Some("DE"));
}

#[test]
fn selected_end_boundary_expands_and_contracts() {
    let e = epoch(2);
    let mut reducer = selected("ABCDE", 1, 3, e);

    assert_eq!(
        reducer.reduce(adjust(Boundary::End, 4, e)),
        Some(SelectionEffect::BoundaryAdjusted(Boundary::End))
    );
    let range = reducer.selection().unwrap().range();
    assert_eq!((range.start(), range.end()), (pos(0, 1), pos(0, 4)));
    assert_eq!(text(&reducer).as_deref(), Some("BCDE"));

    assert_eq!(
        reducer.reduce(adjust(Boundary::End, 2, e)),
        Some(SelectionEffect::BoundaryAdjusted(Boundary::End))
    );
    let range = reducer.selection().unwrap().range();
    assert_eq!((range.start(), range.end()), (pos(0, 1), pos(0, 2)));
    assert_eq!(text(&reducer).as_deref(), Some("BC"));
}

#[test]
fn crossing_swaps_the_active_boundary_and_continues_without_jumping() {
    let initial = Selection::new(snapshot(&["ABCDEF"]), pos(0, 1), pos(0, 3)).unwrap();

    let (crossed, active) = initial.adjusting(Boundary::Start, pos(0, 4)).unwrap();
    assert_eq!(active, Boundary::End);
    assert_eq!(crossed.range().start(), pos(0, 3));
    assert_eq!(crossed.range().end(), pos(0, 4));
    assert_eq!(crossed.text(), "DE");

    let (continued, active) = crossed.adjusting(active, pos(0, 5)).unwrap();
    assert_eq!(active, Boundary::End);
    assert_eq!(continued.range().start(), pos(0, 3));
    assert_eq!(continued.range().end(), pos(0, 5));
    assert_eq!(continued.text(), "DEF");
}

#[test]
fn stale_boundary_adjustment_is_ignored() {
    let current = epoch(3);
    let stale = epoch(2);
    let mut reducer = selected("ABCD", 1, 2, current);
    let before = reducer.selection().cloned();

    assert_eq!(reducer.reduce(adjust(Boundary::End, 3, stale)), None);
    assert_eq!(reducer.selection().cloned(), before);
    assert_eq!(reducer.phase(), SelectionPhase::Selected);
}

#[test]
fn boundary_adjustment_preserves_the_immutable_snapshot_text() {
    let e = epoch(1);
    let mut grid = CellGrid::new(8, 1);
    set_row(&mut grid, 0, "ABCDE");
    let immutable = grid.selection_snapshot();
    let mut reducer = SelectionReducer::new(e, 0);
    reducer.reduce(press(immutable.clone(), pos(0, 1), e));
    reducer.reduce(SelectionEvent::Move {
        to: pos(0, 2),
        epoch: e,
    });
    reducer.reduce(SelectionEvent::End { epoch: e });

    set_row(&mut grid, 0, "changed");
    reducer.reduce(SelectionEvent::OrdinaryRevisionChanged { to: 1 });
    reducer.reduce(adjust(Boundary::End, 4, e));

    assert_eq!(reducer.selection().unwrap().snapshot(), &immutable);
    assert_eq!(text(&reducer).as_deref(), Some("BCDE"));
    assert_eq!(grid.render_rows()[0].plain_text, "changed");
}

#[test]
fn copy_exposes_plain_text_without_writing_clipboard_and_clears_state() {
    let e = epoch(0);
    let mut reducer = SelectionReducer::new(e, 0);
    reducer.reduce(press(snapshot(&["A한B"]), pos(0, 3), e));
    reducer.reduce(SelectionEvent::Reverse {
        to: pos(0, 1),
        epoch: e,
    });
    reducer.reduce(SelectionEvent::End { epoch: e });

    let effect = reducer.reduce(SelectionEvent::Copy { epoch: e });

    assert_eq!(effect, Some(SelectionEffect::CopyText("한B".into())));
    assert!(reducer.selection().is_none());
    assert_eq!(reducer.phase(), SelectionPhase::Idle);
}

#[test]
fn cancel_pinch_and_repeated_interruptions_always_clear() {
    let e = epoch(4);
    let event = press(snapshot(&["ABC"]), pos(0, 1), e);
    let mut reducer = SelectionReducer::new(e, 0);

    reducer.reduce(event.clone());
    reducer.reduce(SelectionEvent::Cancel);
    reducer.reduce(SelectionEvent::Cancel);
    assert!(reducer.selection().is_none());
    assert_eq!(reducer.phase(), SelectionPhase::Idle);

    reducer.reduce(event.clone());
    reducer.reduce(SelectionEvent::Pinch);
    reducer.reduce(SelectionEvent::Pinch);
    assert!(reducer.selection().is_none());
    assert_eq!(reducer.phase(), SelectionPhase::Idle);

    reducer.reduce(event);
    assert_eq!(text(&reducer).as_deref(), Some("B"));
}

#[test]
fn ordinary_revision_preserves_immutable_snapshot_and_selection() {
    let e = epoch(1);
    let mut grid = CellGrid::new(4, 1);
    set_row(&mut grid, 0, "A한B");
    let immutable = grid.selection_snapshot();
    let mut reducer = SelectionReducer::new(e, 7);
    reducer.reduce(press(immutable.clone(), pos(0, 1), e));

    set_row(&mut grid, 0, "changed");
    reducer.reduce(SelectionEvent::OrdinaryRevisionChanged { to: 8 });
    reducer.reduce(SelectionEvent::Move {
        to: pos(0, 3),
        epoch: e,
    });

    assert_eq!(reducer.revision(), 8);
    assert_eq!(reducer.phase(), SelectionPhase::Selecting);
    assert_eq!(reducer.selection().unwrap().snapshot(), &immutable);
    assert_eq!(text(&reducer).as_deref(), Some("한B"));
    assert_eq!(grid.render_rows()[0].plain_text, "changed");
}

#[test]
fn epoch_change_clears_but_same_and_stale_epoch_events_do_not_corrupt_state() {
    let e = epoch(5);
    let stale = epoch(4);
    let next = epoch(6);
    let mut reducer = SelectionReducer::new(e, 11);
    reducer.reduce(press(snapshot(&["AB"]), pos(0, 0), e));

    reducer.reduce(SelectionEvent::EpochChanged {
        to: e,
        reason: EpochChangeReason::FullSnapshot,
    });
    assert_eq!(text(&reducer).as_deref(), Some("A"));
    reducer.reduce(SelectionEvent::EpochChanged {
        to: stale,
        reason: EpochChangeReason::Clear,
    });
    assert_eq!(reducer.epoch(), e);
    assert_eq!(text(&reducer).as_deref(), Some("A"));

    reducer.reduce(SelectionEvent::EpochChanged {
        to: next,
        reason: EpochChangeReason::SurfaceChanged,
    });
    assert_eq!(reducer.epoch(), next);
    assert!(reducer.selection().is_none());
    assert_eq!(reducer.phase(), SelectionPhase::Idle);
    assert_eq!(reducer.revision(), 0);
}

/// Fails to compile when a reason is added, so `ALL` and the test below get updated with it.
fn reason_index(reason: EpochChangeReason) -> usize {
    match reason {
        EpochChangeReason::FullSnapshot => 0,
        EpochChangeReason::Clear => 1,
        EpochChangeReason::Reset => 2,
        EpochChangeReason::SurfaceChanged => 3,
    }
}

#[test]
fn all_lists_every_epoch_change_reason_once_in_declaration_order() {
    let indices: Vec<usize> = EpochChangeReason::ALL
        .into_iter()
        .map(reason_index)
        .collect();
    assert_eq!(indices, [0, 1, 2, 3]);
}

#[test]
fn every_defined_grid_invalidation_boundary_clears_selection() {
    for reason in EpochChangeReason::ALL {
        let e = epoch(0);
        let next = epoch(1);
        let mut reducer = SelectionReducer::new(e, 0);
        reducer.reduce(press(snapshot(&["A"]), pos(0, 0), e));

        reducer.reduce(SelectionEvent::EpochChanged { to: next, reason });

        assert_eq!(reducer.epoch(), next);
        assert!(reducer.selection().is_none());
        assert_eq!(reducer.phase(), SelectionPhase::Idle);
    }
}

#[test]
fn stale_gesture_and_copy_events_are_rejected_without_mutation() {
    let current = epoch(3);
    let stale = epoch(2);
    let mut reducer = SelectionReducer::new(current, 0);

    reducer.reduce(press(snapshot(&["AB"]), pos(0, 0), stale));
    assert!(reducer.selection().is_none());

    reducer.reduce(press(snapshot(&["AB"]), pos(0, 0), current));
    reducer.reduce(SelectionEvent::Move {
        to: pos(0, 1),
        epoch: stale,
    });
    reducer.reduce(SelectionEvent::Reverse {
        to: pos(0, 1),
        epoch: stale,
    });
    reducer.reduce(SelectionEvent::End { epoch: stale });
    assert_eq!(text(&reducer).as_deref(), Some("A"));
    assert_eq!(reducer.phase(), SelectionPhase::Selecting);
    assert_eq!(reducer.reduce(SelectionEvent::Copy { epoch: stale }), None);
    assert_eq!(text(&reducer).as_deref(), Some("A"));
}

#[test]
fn malformed_snapshot_positions_ranges_epochs_and_revisions_reject_deterministically() {
    assert!(GridEpoch::new(-1).is_none());
    let e = epoch(0);
    let malformed = SelectionSnapshot::new(vec![SelectionRow::new(vec![
        ColumnSpan::new(1..2, "B"),
        ColumnSpan::new(0..1, "A"),
    ])]);
    let mut reducer = SelectionReducer::new(e, 2);

    reducer.reduce(press(malformed, pos(0, 0), e));
    reducer.reduce(press(snapshot(&["A"]), pos(0, -1), e));
    reducer.reduce(SelectionEvent::OrdinaryRevisionChanged { to: -1 });
    reducer.reduce(SelectionEvent::OrdinaryRevisionChanged { to: 1 });

    assert!(reducer.selection().is_none());
    assert_eq!(reducer.phase(), SelectionPhase::Idle);
    assert_eq!(reducer.revision(), 2);
}

#[test]
fn boundary_observables_end_to_end() {
    let geometry = GridGeometry::new(8.0, 12.0);
    let snapshot = snapshot(&["A한B"]);
    let e = epoch(1);
    let next = epoch(2);
    let x16 = geometry
        .strict_position(Point::new(16.0, 8.0), &snapshot)
        .unwrap();
    let cjk_first = geometry
        .strict_position(Point::new(24.0, 8.0), &snapshot)
        .unwrap();
    let cjk_second = geometry
        .strict_position(Point::new(32.0, 8.0), &snapshot)
        .unwrap();
    let mut reducer = SelectionReducer::new(e, 1);
    reducer.reduce(press(snapshot, pos(0, 3), e));
    reducer.reduce(SelectionEvent::Reverse {
        to: pos(0, 1),
        epoch: e,
    });
    reducer.reduce(SelectionEvent::End { epoch: e });
    let reverse_text = text(&reducer);
    reducer.reduce(SelectionEvent::OrdinaryRevisionChanged { to: 2 });
    let revision_preserved = text(&reducer) == reverse_text;
    reducer.reduce(SelectionEvent::EpochChanged {
        to: next,
        reason: EpochChangeReason::Reset,
    });

    assert_eq!(x16.column, 0);
    assert_eq!(cjk_first, cjk_second);
    assert_eq!(reverse_text.as_deref(), Some("한B"));
    assert!(revision_preserved);
    assert!(reducer.selection().is_none());
}

#[test]
fn negative_initial_revision_is_clamped_to_zero() {
    assert_eq!(SelectionReducer::new(GridEpoch::INITIAL, -5).revision(), 0);
}

/// Replaces one row the way the relay does, with a one-op `screen.diff`.
fn set_row(grid: &mut CellGrid, y: i64, raw: &str) {
    grid.apply_diff(&[cmux_proto::DiffOp::Row {
        y,
        text: raw.to_owned(),
    }])
    .unwrap();
}
