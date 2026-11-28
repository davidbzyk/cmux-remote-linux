//! Grid lifetimes for the selection model.
//!
//! Ported from `TerminalGridEpoch` and `TerminalGridEpochChangeReason`. A selection belongs
//! to one grid epoch; a full snapshot that rebuilds the grid, a clear, a reset, or a surface
//! change starts a new epoch and drops it. Ordinary row updates keep the epoch.

/// A grid lifetime number. Never negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GridEpoch(i64);

impl GridEpoch {
    /// The first epoch.
    pub const INITIAL: GridEpoch = GridEpoch(0);

    /// An epoch, or `None` for a negative value.
    pub const fn new(raw: i64) -> Option<Self> {
        if raw >= 0 { Some(Self(raw)) } else { None }
    }

    /// The raw value.
    pub const fn raw(self) -> i64 {
        self.0
    }

    /// The next epoch, or `None` at `i64::MAX`.
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

/// The only grid boundaries that start a new [`GridEpoch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EpochChangeReason {
    /// A full snapshot rebuilt the grid.
    FullSnapshot,
    /// A `clear` diff op blanked the grid.
    Clear,
    /// The relay or the session reset.
    Reset,
    /// The viewer switched to another surface.
    SurfaceChanged,
}

impl EpochChangeReason {
    /// Every reason.
    pub const ALL: [EpochChangeReason; 4] = [
        Self::FullSnapshot,
        Self::Clear,
        Self::Reset,
        Self::SurfaceChanged,
    ];
}
