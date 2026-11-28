//! The state the UI draws: the ports of `Stores/WorkspaceStore.swift`, `SurfaceStore.swift`,
//! `HostStatusStore.swift` and `NotificationStore.swift`.
//!
//! Each Swift `@Observable` store becomes a cheap `Clone` handle over shared state. The egui
//! layer reads it with `snapshot()` (a cloned state struct) or `read(|state| ...)` (no
//! clone), and calls the async methods on the tokio runtime. Every mutation calls the
//! store's [`ChangeNotifier`](crate::ChangeNotifier), which the app points at
//! `request_repaint`.
//!
//! Swift runs these stores on the main actor, so state can change across every `await`.
//! The ports keep that model: state is locked only in short synchronous sections, never
//! across an `await`, and each guard Swift re-checks after an `await` is re-checked here.

mod host_status;
mod notification;
mod surface;
mod workspace;

#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod tests;

pub use host_status::{HostBatteryState, HostStatusStore};
pub use notification::{
    NOTIFICATION_LIMIT, NewNotificationHandler, NotificationDeliveryPolicy, NotificationState,
    NotificationStore,
};
pub use surface::{
    DEFAULT_SUBSCRIPTION_LINES, EpochReason, HISTORY_LINES, HistoryError, HistorySupport,
    InputStatus, SEND_STOPPED, SurfaceState, SurfaceStore, TerminalScreen,
};
pub use workspace::{ConnectionState, WorkspaceAlertHandler, WorkspaceState, WorkspaceStore};

use std::time::{SystemTime, UNIX_EPOCH};

/// The current Unix time in seconds, Swift's `Int64(Date().timeIntervalSince1970)`.
pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
