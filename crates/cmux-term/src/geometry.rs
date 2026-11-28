//! Points, rectangles, and the mapping between canvas points and grid positions.
//!
//! Ported from `TerminalGridLayout`, `TerminalGridGeometry`,
//! `TerminalSelectionOverlayGeometry`, and `TerminalSelectionGesturePolicy`. Coordinates are
//! `f64`, like Swift's `CGFloat`; the M4 view converts to egui's `f32` when it draws.
//! `max` and `min` follow Swift's definitions, NaN included, and rectangle edges follow
//! `CGRect`'s standardized edges for negative sizes.

use crate::epoch::GridEpoch;
use crate::reducer::SelectionPhase;
use crate::render::RenderRun;
use crate::selection::{Boundary, GridPosition, Selection, SelectionSnapshot};

/// A point in canvas coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    /// Horizontal coordinate.
    pub x: f64,
    /// Vertical coordinate.
    pub y: f64,
}

impl Point {
    /// Creates a point.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

/// An axis-aligned rectangle with `CGRect` semantics: the edges are those of the standardized
/// rectangle, so a negative width or height extends left or up from the origin.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub width: f64,
    /// Height.
    pub height: f64,
}

impl Rect {
    /// Creates a rectangle from its origin and size.
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Left edge.
    pub fn min_x(&self) -> f64 {
        if self.width < 0.0 {
            self.x + self.width
        } else {
            self.x
        }
    }

    /// Right edge.
    pub fn max_x(&self) -> f64 {
        if self.width < 0.0 {
            self.x
        } else {
            self.x + self.width
        }
    }

    /// Top edge.
    pub fn min_y(&self) -> f64 {
        if self.height < 0.0 {
            self.y + self.height
        } else {
            self.y
        }
    }

    /// Bottom edge.
    pub fn max_y(&self) -> f64 {
        if self.height < 0.0 {
            self.y
        } else {
            self.y + self.height
        }
    }

    /// Horizontal center.
    pub fn mid_x(&self) -> f64 {
        self.x + self.width / 2.0
    }

    /// Vertical center.
    pub fn mid_y(&self) -> f64 {
        self.y + self.height / 2.0
    }

    /// The rectangle moved by `dx`, `dy`.
    pub fn offset_by(self, dx: f64, dy: f64) -> Self {
        Self::new(self.x + dx, self.y + dy, self.width, self.height)
    }

    /// Whether the point lies inside. Left and top edges are inside, right and bottom edges
    /// are not, as with `CGRect.contains`.
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.min_x()
            && point.x < self.max_x()
            && point.y >= self.min_y()
            && point.y < self.max_y()
    }

    /// Whether the two rectangles overlap with positive area. Rectangles that only touch do
    /// not intersect; that edge case is not verified against `CGRect.intersects`.
    pub fn intersects(&self, other: &Rect) -> bool {
        self.min_x() < other.max_x()
            && other.min_x() < self.max_x()
            && self.min_y() < other.max_y()
            && other.min_y() < self.max_y()
    }
}

/// Converts grid cells to canvas frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLayout {
    /// Width of one column.
    pub cell_width: f64,
    /// Height of one row.
    pub line_height: f64,
}

impl GridLayout {
    /// Creates a layout from font metrics.
    pub const fn new(cell_width: f64, line_height: f64) -> Self {
        Self {
            cell_width,
            line_height,
        }
    }

    /// The frame of `columns` cells starting at `start_column` on `row`, relative to the
    /// grid's top-left corner.
    #[allow(clippy::cast_precision_loss)] // the same rounding as Swift's CGFloat(Int)
    pub fn frame(&self, start_column: i64, columns: i64, row: i64) -> Rect {
        Rect::new(
            start_column as f64 * self.cell_width,
            row as f64 * self.line_height,
            columns as f64 * self.cell_width,
            self.line_height,
        )
    }

    /// The frame of a render run on row `row`.
    pub fn run_frame(&self, run: &RenderRun, row: usize) -> Rect {
        self.frame(to_i64(run.start_column), to_i64(run.columns), to_i64(row))
    }
}

/// Maps canvas points to selection positions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridGeometry {
    /// Where the grid's first cell starts on the canvas.
    pub origin: Point,
    /// Width of one column.
    pub cell_width: f64,
    /// Height of one row.
    pub line_height: f64,
}

impl GridGeometry {
    /// The canvas origin iOS uses: a 16-point left inset and an 8-point top inset.
    pub const CANVAS_ORIGIN: Point = Point::new(16.0, 8.0);

    /// Geometry with the default canvas origin.
    pub const fn new(cell_width: f64, line_height: f64) -> Self {
        Self::with_origin(Self::CANVAS_ORIGIN, cell_width, line_height)
    }

    /// Geometry with a custom origin.
    pub const fn with_origin(origin: Point, cell_width: f64, line_height: f64) -> Self {
        Self {
            origin,
            cell_width,
            line_height,
        }
    }

    /// The position under `point`, only when it hits selectable text. Used for the press that
    /// starts a selection.
    pub fn strict_position(
        &self,
        point: Point,
        snapshot: &SelectionSnapshot,
    ) -> Option<GridPosition> {
        if !self.has_valid_inputs(point, snapshot) {
            return None;
        }
        let local_x = point.x - self.origin.x;
        let local_y = point.y - self.origin.y;
        if local_x < 0.0 || local_y < 0.0 {
            return None;
        }
        let column = strict_index(local_x, self.cell_width)?;
        let row = strict_index(local_y, self.line_height)?;
        let canonical = snapshot.row(row)?.canonical_column(column)?;
        Some(GridPosition::new(row, canonical))
    }

    /// The nearest selectable position to `point`, for drags that leave the text.
    pub fn clamped_position(
        &self,
        point: Point,
        snapshot: &SelectionSnapshot,
    ) -> Option<GridPosition> {
        if !self.has_valid_inputs(point, snapshot) {
            return None;
        }
        let raw_column = clamped_index(point.x - self.origin.x, self.cell_width)?;
        let raw_row = clamped_index(point.y - self.origin.y, self.line_height)?;
        let row = nearest_selectable_row(raw_row, snapshot)?;
        let column = snapshot.row(row)?.clamped_canonical_column(raw_column)?;
        Some(GridPosition::new(row, column))
    }

    fn has_valid_inputs(&self, point: Point, snapshot: &SelectionSnapshot) -> bool {
        self.origin.is_finite()
            && point.is_finite()
            && self.cell_width.is_finite()
            && self.cell_width > 0.0
            && self.line_height.is_finite()
            && self.line_height > 0.0
            && snapshot.is_well_formed()
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)] // range checked first
fn strict_index(value: f64, stride: f64) -> Option<i64> {
    let quotient = (value / stride).floor();
    (quotient.is_finite() && quotient >= i64::MIN as f64 && quotient < i64::MAX as f64)
        .then_some(quotient as i64)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)] // range checked first
fn clamped_index(value: f64, stride: f64) -> Option<i64> {
    let quotient = (value / stride).floor();
    if !quotient.is_finite() {
        return None;
    }
    if quotient <= i64::MIN as f64 {
        return Some(i64::MIN);
    }
    if quotient >= i64::MAX as f64 {
        return Some(i64::MAX);
    }
    Some(quotient as i64)
}

/// The closest row with selectable text; ties go to the upper row.
///
/// Swift measures the distance in `Double` (`TerminalGridGeometry.swift:93-94`). For a target
/// more than 2^53 rows away, about 1e17 points from the text, nearby rows round to the same
/// distance and the tie selected the first selectable row. Touch input cannot reach such a
/// target. The port measures the distance exactly.
fn nearest_selectable_row(target: i64, snapshot: &SelectionSnapshot) -> Option<i64> {
    (0i64..)
        .zip(snapshot.rows())
        .filter(|(_, row)| !row.spans().is_empty())
        .map(|(index, _)| index)
        .min_by_key(|index| (index.abs_diff(target), *index))
}

/// Highlight frames and handle positions for a selection.
#[derive(Debug, Clone, Copy)]
pub struct OverlayGeometry;

impl OverlayGeometry {
    /// Highlight frames in canvas coordinates, using the default canvas origin.
    pub fn frames(selection: &Selection, layout: GridLayout) -> Vec<Rect> {
        Self::frames_with_origin(selection, layout, GridGeometry::CANVAS_ORIGIN)
    }

    /// Highlight frames in canvas coordinates. Adjacent selected spans merge into one frame;
    /// an empty row strictly inside the selection gets a one-cell frame so the selection
    /// reads as continuous.
    pub fn frames_with_origin(
        selection: &Selection,
        layout: GridLayout,
        origin: Point,
    ) -> Vec<Rect> {
        let range = selection.range();
        let mut frames = Vec::new();
        for row_index in range.start().row..=range.end().row {
            // Swift indexes `rows[rowIndex]` and traps on a missing row
            // (`TerminalSelectionOverlayGeometry.swift:14`); the port skips it.
            let Some(row) = selection.snapshot().row(row_index) else {
                continue;
            };
            let lower = (row_index == range.start().row).then_some(range.start().column);
            let upper = (row_index == range.end().row).then_some(range.end().column);
            let mut spans = row.selected_spans(lower, upper);
            let Some(first) = spans.next() else {
                if row_index > range.start().row && row_index < range.end().row {
                    frames.push(layout.frame(0, 1, row_index).offset_by(origin.x, origin.y));
                }
                continue;
            };
            let mut group_start = first.columns.start;
            let mut group_end = first.columns.end;
            for span in spans {
                if span.columns.start == group_end {
                    group_end = span.columns.end;
                } else {
                    frames.push(
                        layout
                            .frame(
                                group_start,
                                group_end.saturating_sub(group_start),
                                row_index,
                            )
                            .offset_by(origin.x, origin.y),
                    );
                    group_start = span.columns.start;
                    group_end = span.columns.end;
                }
            }
            frames.push(
                layout
                    .frame(
                        group_start,
                        group_end.saturating_sub(group_start),
                        row_index,
                    )
                    .offset_by(origin.x, origin.y),
            );
        }
        frames
    }

    /// Where a boundary handle is drawn: the left middle of the first frame, or the right
    /// middle of the last.
    pub fn handle_center(
        boundary: Boundary,
        selection: &Selection,
        layout: GridLayout,
    ) -> Option<Point> {
        Self::handle_center_with_origin(boundary, selection, layout, GridGeometry::CANVAS_ORIGIN)
    }

    /// [`OverlayGeometry::handle_center`] with a custom origin.
    pub fn handle_center_with_origin(
        boundary: Boundary,
        selection: &Selection,
        layout: GridLayout,
        origin: Point,
    ) -> Option<Point> {
        let frames = Self::frames_with_origin(selection, layout, origin);
        match boundary {
            Boundary::Start => frames.first().map(|f| Point::new(f.min_x(), f.mid_y())),
            Boundary::End => frames.last().map(|f| Point::new(f.max_x(), f.mid_y())),
        }
    }

    /// The grid position a handle at `visual_center` selects: half a cell inside the
    /// selection from the handle, clamped to the text.
    pub fn adjustment_position(
        boundary: Boundary,
        visual_center: Point,
        selection: &Selection,
        geometry: GridGeometry,
    ) -> Option<GridPosition> {
        let inside = geometry.cell_width / 2.0;
        let x = match boundary {
            Boundary::Start => visual_center.x + inside,
            Boundary::End => visual_center.x - inside,
        };
        geometry.clamped_position(Point::new(x, visual_center.y), selection.snapshot())
    }
}

/// Gesture thresholds and handle hit-testing for terminal selection.
#[derive(Debug, Clone, Copy)]
pub struct GesturePolicy;

impl GesturePolicy {
    /// How long a press must last to start a selection.
    pub const MINIMUM_PRESS_DURATION_SECS: f64 = 0.4;
    /// How far a press may move and still count as a press.
    pub const MAXIMUM_PRESS_DISTANCE: f64 = 12.0;
    /// The drag distance before a handle drag starts.
    pub const MINIMUM_DRAG_DISTANCE: f64 = 0.0;
    /// The drawn handle ring's diameter.
    pub const VISIBLE_HANDLE_DIAMETER: f64 = 12.0;
    /// The drawn handle ring's outline width.
    pub const VISIBLE_HANDLE_OUTLINE_WIDTH: f64 = 2.0;
    /// The handle's hit target.
    pub const HANDLE_HIT_DIAMETER: f64 = 44.0;

    /// Scrolling stays enabled except while a selection drag is in progress.
    pub fn allows_scrolling(phase: SelectionPhase) -> bool {
        phase != SelectionPhase::Selecting
    }

    /// The handle's 44-point hit frame, clamped inside `visible` on each axis. On an axis where
    /// `visible` is shorter than 44 points, the frame is centered on `visible` instead. `None`
    /// when the drawn ring is fully outside `visible`.
    pub fn bounded_hit_frame(visible_center: Point, visible: Rect) -> Option<Rect> {
        let side = Self::VISIBLE_HANDLE_DIAMETER;
        let ring = Rect::new(
            visible_center.x - side / 2.0,
            visible_center.y - side / 2.0,
            side,
            side,
        );
        if !ring.intersects(&visible) {
            return None;
        }
        let side = Self::HANDLE_HIT_DIAMETER;
        let half = side / 2.0;
        let (min_x, max_x) = (visible.min_x(), visible.max_x() - side);
        let (min_y, max_y) = (visible.min_y(), visible.max_y() - side);
        let x = if min_x <= max_x {
            swift_min(swift_max(visible_center.x - half, min_x), max_x)
        } else {
            visible.mid_x() - half
        };
        let y = if min_y <= max_y {
            swift_min(swift_max(visible_center.y - half, min_y), max_y)
        } else {
            visible.mid_y() - half
        };
        Some(Rect::new(x, y, side, side))
    }

    /// The handle under `point`, preferring the one whose ring center is closer.
    pub fn boundary(
        point: Point,
        start_center: Point,
        end_center: Point,
        bounds: Rect,
    ) -> Option<Boundary> {
        let mut best: Option<(Boundary, f64)> = None;
        for (boundary, center) in [(Boundary::Start, start_center), (Boundary::End, end_center)] {
            let Some(hit) = Self::bounded_hit_frame(center, bounds) else {
                continue;
            };
            if !hit.contains(point) {
                continue;
            }
            let dx = point.x - center.x;
            let dy = point.y - center.y;
            let distance = dx * dx + dy * dy;
            // `min(by: <)` keeps the first of equal candidates.
            if best.is_none_or(|(_, smallest)| distance < smallest) {
                best = Some((boundary, distance));
            }
        }
        best.map(|(boundary, _)| boundary)
    }
}

/// A phase of a handle drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BoundaryDragUpdate {
    /// The drag began.
    Began,
    /// The drag moved.
    Changed,
    /// The drag ended.
    Ended,
}

/// One handle drag. It remembers where in the handle the user grabbed it, so the handle
/// follows the pointer without jumping, and survives the boundaries swapping mid-drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundaryDragSession {
    epoch: GridEpoch,
    active_boundary: Boundary,
    initial_visual_center: Point,
    grab_offset: Point,
    reference_visual_center: Point,
    reference_translation: Point,
}

impl BoundaryDragSession {
    /// Starts a drag on `active_boundary`, whose handle is drawn at `initial_visual_center`,
    /// from a pointer at `initial_touch`.
    pub fn new(
        epoch: GridEpoch,
        active_boundary: Boundary,
        initial_visual_center: Point,
        initial_touch: Point,
    ) -> Self {
        Self {
            epoch,
            active_boundary,
            initial_visual_center,
            grab_offset: Point::new(
                initial_touch.x - initial_visual_center.x,
                initial_touch.y - initial_visual_center.y,
            ),
            reference_visual_center: initial_visual_center,
            reference_translation: Point::default(),
        }
    }

    /// The epoch the drag began in.
    pub fn epoch(&self) -> GridEpoch {
        self.epoch
    }

    /// The handle being dragged.
    pub fn active_boundary(&self) -> Boundary {
        self.active_boundary
    }

    /// Where the handle was when the drag began.
    pub fn initial_visual_center(&self) -> Point {
        self.initial_visual_center
    }

    /// The pointer's offset from the handle center.
    pub fn grab_offset(&self) -> Point {
        self.grab_offset
    }

    /// Where the handle should be for the drag's total `translation`. `None` for
    /// [`BoundaryDragUpdate::Began`], which never moves the selection.
    pub fn adjustment_center(
        &self,
        update: BoundaryDragUpdate,
        translation: Point,
    ) -> Option<Point> {
        (update != BoundaryDragUpdate::Began).then(|| self.target_center(translation))
    }

    /// Switches the drag to `boundary`, now drawn at `visual_center`, keeping the pointer's
    /// position.
    pub fn retarget(&mut self, boundary: Boundary, visual_center: Point, translation: Point) {
        let previous = self.target_center(translation);
        let finger = Point::new(
            previous.x + self.grab_offset.x,
            previous.y + self.grab_offset.y,
        );
        self.active_boundary = boundary;
        self.reference_visual_center = visual_center;
        self.reference_translation = translation;
        self.grab_offset = Point::new(finger.x - visual_center.x, finger.y - visual_center.y);
    }

    fn target_center(&self, translation: Point) -> Point {
        Point::new(
            self.reference_visual_center.x + translation.x - self.reference_translation.x,
            self.reference_visual_center.y + translation.y - self.reference_translation.y,
        )
    }
}

/// Swift's `max(_:_:)`: `y >= x ? y : x`.
pub(crate) fn swift_max(x: f64, y: f64) -> f64 {
    if y >= x { y } else { x }
}

/// Swift's `min(_:_:)`: `y < x ? y : x`.
pub(crate) fn swift_min(x: f64, y: f64) -> f64 {
    if y < x { y } else { x }
}

fn to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
