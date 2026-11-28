//! The selection lifecycle, free of gestures and the clipboard.
//!
//! Ported from `TerminalSelectionReducer` and its `Event`, `Effect`, and `Phase` types.
//! Every gesture event carries the grid epoch it started in; events from a different epoch
//! are ignored so a late callback cannot act on a screen that has since been replaced.

use std::fmt;

use crate::epoch::{EpochChangeReason, GridEpoch};
use crate::redact::Redacted;
use crate::selection::{Boundary, GridPosition, Selection, SelectionSnapshot};

/// Where the selection lifecycle is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SelectionPhase {
    /// No selection.
    #[default]
    Idle,
    /// A press was recognized and the user is dragging.
    Selecting,
    /// The drag ended; the selection can be copied or its boundaries adjusted.
    Selected,
}

/// One input to the reducer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionEvent {
    /// A long press landed on selectable text.
    RecognizedPress {
        /// The snapshot to select from.
        snapshot: SelectionSnapshot,
        /// The pressed position.
        at: GridPosition,
        /// The epoch the press began in.
        epoch: GridEpoch,
    },
    /// The drag moved. The reducer handles `Move` and `Reverse` the same way; the controller
    /// sends `Reverse` when the new focus is before the anchor and `Move` otherwise.
    Move {
        /// The new focus.
        to: GridPosition,
        /// The epoch the drag began in.
        epoch: GridEpoch,
    },
    /// The drag moved to before the anchor. Handled exactly like `Move`.
    Reverse {
        /// The new focus.
        to: GridPosition,
        /// The epoch the drag began in.
        epoch: GridEpoch,
    },
    /// The drag ended.
    End {
        /// The epoch the drag began in.
        epoch: GridEpoch,
    },
    /// A boundary handle moved.
    AdjustBoundary {
        /// The handle being dragged.
        boundary: Boundary,
        /// Where it moved to.
        to: GridPosition,
        /// The epoch the handle drag began in.
        epoch: GridEpoch,
    },
    /// The user dismissed the selection.
    Cancel,
    /// The user asked to copy.
    Copy {
        /// The epoch the selection belongs to.
        epoch: GridEpoch,
    },
    /// A zoom gesture began.
    Pinch,
    /// The grid entered a new epoch.
    EpochChanged {
        /// The new epoch.
        to: GridEpoch,
        /// Why it changed.
        reason: EpochChangeReason,
    },
    /// The relay revision advanced without a new epoch.
    OrdinaryRevisionChanged {
        /// The new revision.
        to: i64,
    },
}

/// Output the integration layer applies. `Debug` output leaves copied text out.
#[derive(Clone, PartialEq, Eq)]
pub enum SelectionEffect {
    /// A boundary moved; the named boundary is now the one being dragged.
    BoundaryAdjusted(Boundary),
    /// Put this text on the clipboard.
    CopyText(String),
}

impl fmt::Debug for SelectionEffect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BoundaryAdjusted(boundary) => {
                f.debug_tuple("BoundaryAdjusted").field(boundary).finish()
            }
            Self::CopyText(text) => f.debug_tuple("CopyText").field(&Redacted(text)).finish(),
        }
    }
}

/// The selection state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionReducer {
    epoch: GridEpoch,
    revision: i64,
    phase: SelectionPhase,
    selection: Option<Selection>,
}

impl Default for SelectionReducer {
    fn default() -> Self {
        Self::new(GridEpoch::INITIAL, 0)
    }
}

impl SelectionReducer {
    /// A reducer with no selection. A negative revision becomes 0.
    pub fn new(epoch: GridEpoch, revision: i64) -> Self {
        Self {
            epoch,
            revision: revision.max(0),
            phase: SelectionPhase::Idle,
            selection: None,
        }
    }

    /// The current epoch.
    pub fn epoch(&self) -> GridEpoch {
        self.epoch
    }

    /// The latest revision seen in this epoch.
    pub fn revision(&self) -> i64 {
        self.revision
    }

    /// The current phase.
    pub fn phase(&self) -> SelectionPhase {
        self.phase
    }

    /// The current selection.
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// Applies one event.
    pub fn reduce(&mut self, event: SelectionEvent) -> Option<SelectionEffect> {
        match event {
            SelectionEvent::RecognizedPress {
                snapshot,
                at,
                epoch,
            } => {
                if epoch != self.epoch || !snapshot.is_well_formed() {
                    return None;
                }
                let selection = Selection::new(snapshot, at, at)?;
                self.selection = Some(selection);
                self.phase = SelectionPhase::Selecting;
            }
            SelectionEvent::Move { to, epoch } | SelectionEvent::Reverse { to, epoch } => {
                self.update_focus(to, epoch);
            }
            SelectionEvent::End { epoch } => {
                if epoch == self.epoch
                    && self.phase == SelectionPhase::Selecting
                    && self.selection.is_some()
                {
                    self.phase = SelectionPhase::Selected;
                }
            }
            SelectionEvent::AdjustBoundary {
                boundary,
                to,
                epoch,
            } => {
                if epoch != self.epoch || self.phase != SelectionPhase::Selected {
                    return None;
                }
                let (selection, active) = self.selection.as_ref()?.adjusting(boundary, to)?;
                self.selection = Some(selection);
                return Some(SelectionEffect::BoundaryAdjusted(active));
            }
            SelectionEvent::Cancel | SelectionEvent::Pinch => self.clear_selection(),
            SelectionEvent::Copy { epoch } => {
                if epoch != self.epoch || self.phase != SelectionPhase::Selected {
                    return None;
                }
                let text = self.selection.as_ref()?.text();
                self.clear_selection();
                return Some(SelectionEffect::CopyText(text));
            }
            SelectionEvent::EpochChanged { to, reason: _ } => {
                if to > self.epoch {
                    self.epoch = to;
                    self.revision = 0;
                    self.clear_selection();
                }
            }
            SelectionEvent::OrdinaryRevisionChanged { to } => {
                if to >= self.revision {
                    self.revision = to;
                }
            }
        }
        None
    }

    fn update_focus(&mut self, to: GridPosition, epoch: GridEpoch) {
        if epoch != self.epoch || self.phase != SelectionPhase::Selecting {
            return;
        }
        if let Some(updated) = self.selection.as_ref().and_then(|s| s.updating_focus(to)) {
            self.selection = Some(updated);
        }
    }

    fn clear_selection(&mut self) {
        self.selection = None;
        self.phase = SelectionPhase::Idle;
    }
}
