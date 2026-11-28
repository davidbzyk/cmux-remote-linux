//! Ported from `ios/CmuxRemoteTests/TerminalGridLayoutTests.swift`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_term::{CellGrid, GridLayout, Rect};

const CELL_WIDTH: f64 = 7.0;
const LINE_HEIGHT: f64 = 12.0;

fn frames(raw: &str, cols: i64) -> (CellGrid, Vec<Rect>) {
    let mut grid = CellGrid::new(cols, 1);
    set_row(&mut grid, 0, raw);
    let layout = GridLayout::new(CELL_WIDTH, LINE_HEIGHT);
    let frames = grid.render_rows()[0]
        .runs
        .iter()
        .map(|run| layout.run_frame(run, 0))
        .collect();
    (grid, frames)
}

fn assert_adjacent_frames_do_not_overlap(frames: &[Rect]) {
    for pair in frames.windows(2) {
        assert!(pair[0].max_x() <= pair[1].min_x(), "{pair:?}");
    }
}

#[test]
fn mixed_cjk_run_frames_follow_terminal_columns() {
    let (_, frames) = frames("A한B", 4);
    assert_eq!(
        frames.iter().map(Rect::min_x).collect::<Vec<_>>(),
        [0.0, 7.0, 21.0]
    );
    assert_eq!(
        frames.iter().map(|f| f.width).collect::<Vec<_>>(),
        [7.0, 14.0, 7.0]
    );
    assert_adjacent_frames_do_not_overlap(&frames);
}

#[test]
fn consecutive_hangul_run_frames_do_not_overlap() {
    let (_, frames) = frames("한글테스", 8);
    assert_eq!(
        frames.iter().map(Rect::min_x).collect::<Vec<_>>(),
        [0.0, 14.0, 28.0, 42.0]
    );
    assert_eq!(
        frames.iter().map(|f| f.width).collect::<Vec<_>>(),
        [14.0, 14.0, 14.0, 14.0]
    );
    assert_adjacent_frames_do_not_overlap(&frames);
}

#[test]
fn wide_glyph_at_row_end_occupies_exactly_two_cells() {
    let (grid, frames) = frames("AB한", 4);
    let wide = frames.last().copied().unwrap();
    assert_eq!(wide.min_x(), 2.0 * CELL_WIDTH);
    assert_eq!(wide.width, 2.0 * CELL_WIDTH);
    #[allow(clippy::cast_precision_loss)]
    let grid_width = grid.cols() as f64 * CELL_WIDTH;
    assert_eq!(wide.max_x(), grid_width);
    assert_adjacent_frames_do_not_overlap(&frames);
}

/// Replaces one row the way the relay does, with a one-op `screen.diff`.
fn set_row(grid: &mut CellGrid, y: i64, raw: &str) {
    grid.apply_diff(&[cmux_proto::DiffOp::Row {
        y,
        text: raw.to_owned(),
    }])
    .unwrap();
}
