//! The Mac's battery: the port of `Stores/HostStatusStore.swift`.

use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::decoding::{HostBatteryPayload, decode_host_battery};
use crate::rpc::{RpcDispatch, unwrap_result};
use crate::util::{ChangeNotifier, lock};

/// What the toolbar shows about the Mac's battery: Swift's `HostBatteryState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostBatteryState {
    /// Whether the Mac reported a battery.
    pub available: bool,
    /// Charge percentage, clamped to 0..=100.
    pub percent: Option<i64>,
    /// The relay's state string, such as `charged`.
    pub state: Option<String>,
    /// Whether it is charging.
    pub is_charging: Option<bool>,
    /// `AC Power` or `Battery Power`.
    pub power_source: Option<String>,
}

impl HostBatteryState {
    /// Before the first refresh.
    pub const UNKNOWN: HostBatteryState = HostBatteryState {
        available: false,
        percent: None,
        state: None,
        is_charging: None,
        power_source: None,
    };

    /// After a failed refresh.
    pub const UNAVAILABLE: HostBatteryState = HostBatteryState {
        available: false,
        percent: None,
        state: None,
        is_charging: Some(false),
        power_source: None,
    };

    fn from_payload(payload: HostBatteryPayload) -> Self {
        Self {
            available: payload.available,
            percent: payload.percent.map(|p| p.clamp(0, 100)),
            state: payload.state,
            is_charging: payload.is_charging,
            power_source: payload.power_source,
        }
    }

    /// The toolbar label: `88%`, `88% ↯` while charging, `AC` or `--`.
    pub fn display_text(&self) -> String {
        match (self.available, self.percent) {
            (true, Some(percent)) => {
                if self.is_charging == Some(true) {
                    format!("{percent}% ↯")
                } else {
                    format!("{percent}%")
                }
            }
            _ => {
                if self.power_source.as_deref() == Some("AC Power") {
                    "AC".to_owned()
                } else {
                    "--".to_owned()
                }
            }
        }
    }

    /// The screen-reader label.
    pub fn accessibility_text(&self) -> String {
        match (self.available, self.percent) {
            (true, Some(percent)) if self.is_charging == Some(true) => {
                format!("MacBook battery {percent} percent, charging")
            }
            (true, Some(percent)) => format!("MacBook battery {percent} percent"),
            _ => "MacBook battery unavailable".to_owned(),
        }
    }
}

impl Default for HostBatteryState {
    fn default() -> Self {
        Self::UNKNOWN
    }
}

/// The Mac's battery state.
#[derive(Clone)]
pub struct HostStatusStore {
    inner: Arc<Inner>,
}

struct Inner {
    rpc: Arc<dyn RpcDispatch>,
    notifier: ChangeNotifier,
    battery: Mutex<HostBatteryState>,
}

impl std::fmt::Debug for HostStatusStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostStatusStore")
            .field("battery", &self.battery())
            .finish_non_exhaustive()
    }
}

impl HostStatusStore {
    /// A store that calls `rpc` and reports changes to `notifier`.
    pub fn new(rpc: Arc<dyn RpcDispatch>, notifier: ChangeNotifier) -> Self {
        Self {
            inner: Arc::new(Inner {
                rpc,
                notifier,
                battery: Mutex::new(HostBatteryState::UNKNOWN),
            }),
        }
    }

    /// The current battery state.
    pub fn battery(&self) -> HostBatteryState {
        lock(&self.inner.battery).clone()
    }

    fn set(&self, battery: HostBatteryState) {
        *lock(&self.inner.battery) = battery;
        self.inner.notifier.notify();
    }

    /// Calls `host.battery`. Any failure shows the battery as unavailable.
    pub async fn refresh_battery(&self) {
        let result = async {
            let response = self.inner.rpc.call("host.battery", json!({})).await?;
            decode_host_battery(&unwrap_result(response)?)
        }
        .await;
        self.set(match result {
            Ok(payload) => HostBatteryState::from_payload(payload),
            Err(_) => HostBatteryState::UNAVAILABLE,
        });
    }

    /// Forgets the battery state, on disconnect.
    pub fn reset(&self) {
        self.set(HostBatteryState::UNKNOWN);
    }
}
