//! Bridges selection gestures and actions to the reducer.
//!
//! Ported from `TerminalSelectionController`. The iOS controller writes the clipboard and
//! plays haptics through injected seams. This one returns what happened instead: the copied
//! text, and a [`SelectionFeedback`] the app may turn into a sound or a visual cue.

use std::fmt;

use crate::epoch::{EpochChangeReason, GridEpoch};
use crate::geometry::{GesturePolicy, GridGeometry, OverlayGeometry, Point};
use crate::redact::Redacted;
use crate::reducer::{SelectionEffect, SelectionEvent, SelectionPhase, SelectionReducer};
use crate::selection::{Boundary, GridPosition, Selection, SelectionSnapshot};

/// A moment iOS marks with a haptic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelectionFeedback {
    /// A selection began.
    SelectionStarted,
    /// Text was copied.
    CopyCompleted,
}

/// The selection actions offered to assistive technology.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessibilityAction {
    /// Select every row with text.
    SelectAll,
    /// Copy the selection.
    Copy,
}

/// What an accessibility action produced. `Debug` output leaves copied text out.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum AccessibilityOutcome {
    /// A selection began.
    SelectionStarted,
    /// The selection was copied. Put the text on the clipboard.
    Copied(String),
}

impl fmt::Debug for AccessibilityOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SelectionStarted => f.write_str("SelectionStarted"),
            Self::Copied(text) => f.debug_tuple("Copied").field(&Redacted(text)).finish(),
        }
    }
}

impl AccessibilityOutcome {
    /// The feedback iOS gives for this outcome.
    pub fn feedback(&self) -> SelectionFeedback {
        match self {
            Self::SelectionStarted => SelectionFeedback::SelectionStarted,
            Self::Copied(_) => SelectionFeedback::CopyCompleted,
        }
    }
}

/// The selection state for one terminal view.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SelectionController {
    reducer: SelectionReducer,
}

impl SelectionController {
    /// A controller starting at `epoch` and `revision`.
    pub fn new(epoch: GridEpoch, revision: i64) -> Self {
        Self {
            reducer: SelectionReducer::new(epoch, revision),
        }
    }

    /// The current grid epoch.
    pub fn epoch(&self) -> GridEpoch {
        self.reducer.epoch()
    }

    /// The current phase.
    pub fn phase(&self) -> SelectionPhase {
        self.reducer.phase()
    }

    /// The current selection.
    pub fn selection(&self) -> Option<&Selection> {
        self.reducer.selection()
    }

    /// Whether the terminal may scroll now.
    pub fn allows_scrolling(&self) -> bool {
        GesturePolicy::allows_scrolling(self.phase())
    }

    /// Whether the copy and dismiss controls should show.
    pub fn shows_action_controls(&self) -> bool {
        self.phase() == SelectionPhase::Selected && self.selection().is_some()
    }

    /// The number of Unicode scalars selected.
    pub fn selected_character_count(&self) -> usize {
        self.selection().map_or(0, |s| s.text().chars().count())
    }

    /// The number of lines selected, counting empty ones.
    pub fn selected_line_count(&self) -> usize {
        self.selection().map_or(0, |s| s.text().split('\n').count())
    }

    /// A long press at `point`. Starts a selection when the point hits selectable text.
    pub fn recognize_press(
        &mut self,
        point: Point,
        snapshot: &SelectionSnapshot,
        geometry: GridGeometry,
    ) -> Option<SelectionFeedback> {
        let position = geometry.strict_position(point, snapshot)?;
        let previous = self.phase();
        self.reducer.reduce(SelectionEvent::RecognizedPress {
            snapshot: snapshot.clone(),
            at: position,
            epoch: self.epoch(),
        });
        (previous != SelectionPhase::Selecting && self.phase() == SelectionPhase::Selecting)
            .then_some(SelectionFeedback::SelectionStarted)
    }

    /// The selection drag moved to `point`.
    pub fn move_selection(&mut self, point: Point, geometry: GridGeometry) {
        let Some(selection) = self.selection() else {
            return;
        };
        let Some(position) = geometry.clamped_position(point, selection.snapshot()) else {
            return;
        };
        let epoch = self.epoch();
        let event = if position < selection.anchor() {
            SelectionEvent::Reverse {
                to: position,
                epoch,
            }
        } else {
            SelectionEvent::Move {
                to: position,
                epoch,
            }
        };
        self.reducer.reduce(event);
    }

    /// The selection drag ended.
    pub fn end_selection(&mut self) {
        let epoch = self.epoch();
        self.reducer.reduce(SelectionEvent::End { epoch });
    }

    /// A boundary handle moved to `visual_center`, in a drag that began in `epoch`. Returns
    /// the boundary now being dragged, which differs from `boundary` after a crossing.
    pub fn adjust_selection_boundary(
        &mut self,
        boundary: Boundary,
        visual_center: Point,
        geometry: GridGeometry,
        epoch: GridEpoch,
    ) -> Option<Boundary> {
        if self.phase() != SelectionPhase::Selected {
            return None;
        }
        let position = OverlayGeometry::adjustment_position(
            boundary,
            visual_center,
            self.selection()?,
            geometry,
        )?;
        match self.reducer.reduce(SelectionEvent::AdjustBoundary {
            boundary,
            to: position,
            epoch,
        }) {
            Some(SelectionEffect::BoundaryAdjusted(active)) => Some(active),
            _ => None,
        }
    }

    /// Dismisses the selection.
    pub fn cancel_selection(&mut self) {
        self.reducer.reduce(SelectionEvent::Cancel);
    }

    /// Copies and dismisses the selection. Returns the text for the caller to put on the
    /// clipboard; iOS follows a copy with [`SelectionFeedback::CopyCompleted`].
    pub fn copy_selection(&mut self) -> Option<String> {
        let epoch = self.epoch();
        match self.reducer.reduce(SelectionEvent::Copy { epoch }) {
            Some(SelectionEffect::CopyText(text)) => Some(text),
            _ => None,
        }
    }

    /// A zoom gesture began; it dismisses the selection.
    pub fn pinch_began(&mut self) {
        self.reducer.reduce(SelectionEvent::Pinch);
    }

    /// The relay revision advanced without replacing the grid.
    pub fn ordinary_revision_changed(&mut self, revision: i64) {
        self.reducer
            .reduce(SelectionEvent::OrdinaryRevisionChanged { to: revision });
    }

    /// The grid was replaced; drops the selection and moves to the next epoch.
    pub fn advance_grid_epoch(&mut self, reason: EpochChangeReason) {
        match self.epoch().next() {
            Some(to) => {
                self.reducer
                    .reduce(SelectionEvent::EpochChanged { to, reason });
            }
            None => self.cancel_selection(),
        }
    }

    /// Selects from the first selectable glyph to the last.
    pub fn select_all(&mut self, snapshot: &SelectionSnapshot) -> Option<SelectionFeedback> {
        let mut rows = (0i64..)
            .zip(snapshot.rows())
            .filter(|(_, row)| !row.spans().is_empty());
        let (first_row, first) = rows.next()?;
        let (last_row, last) = rows.last().unwrap_or((first_row, first));
        let start = GridPosition::new(first_row, first.spans().first()?.columns.start);
        let end = GridPosition::new(last_row, last.spans().last()?.columns.start);

        let previous = self.phase();
        let epoch = self.epoch();
        self.reducer.reduce(SelectionEvent::RecognizedPress {
            snapshot: snapshot.clone(),
            at: start,
            epoch,
        });
        self.reducer.reduce(SelectionEvent::Move { to: end, epoch });
        self.reducer.reduce(SelectionEvent::End { epoch });
        (previous == SelectionPhase::Idle && self.phase() == SelectionPhase::Selected)
            .then_some(SelectionFeedback::SelectionStarted)
    }

    /// Runs an accessibility action.
    pub fn perform_accessibility_action(
        &mut self,
        action: AccessibilityAction,
        snapshot: &SelectionSnapshot,
    ) -> Option<AccessibilityOutcome> {
        match action {
            AccessibilityAction::SelectAll => self
                .select_all(snapshot)
                .map(|_| AccessibilityOutcome::SelectionStarted),
            AccessibilityAction::Copy => self.copy_selection().map(AccessibilityOutcome::Copied),
        }
    }
}
