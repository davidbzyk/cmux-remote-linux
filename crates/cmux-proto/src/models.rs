//! Workspace, surface, notification, and event-category models.
//!
//! Ported from `SharedKit/Models.swift`.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A cmux workspace as the relay reports it. Sort by `index`, which mirrors cmux's
/// `workspace:N` refs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// Stable workspace identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// cmux-defined ordering.
    pub index: i64,
}

/// A terminal surface inside a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Surface {
    /// Stable surface identifier.
    pub id: String,
    /// Display title.
    pub title: String,
    /// cmux-defined ordering within the workspace.
    pub index: i64,
}

/// A notification shown in the inbox.
///
/// Serialized with snake_case keys. Decoding also accepts the camelCase spellings, matching
/// Swift's `convertFromSnakeCase` decoding of event payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationRecord {
    /// Notification identifier, used for de-duplication and read state.
    pub id: String,
    /// Workspace the notification belongs to.
    #[serde(alias = "workspaceId")]
    pub workspace_id: String,
    /// Surface the notification points at, when known.
    #[serde(default, alias = "surfaceId", skip_serializing_if = "Option::is_none")]
    pub surface_id: Option<String>,
    /// Title line.
    pub title: String,
    /// Optional subtitle line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Body text.
    pub body: String,
    /// Unix timestamp in seconds.
    pub ts: i64,
    /// Grouping key, `workspace-<id>` by default.
    #[serde(alias = "threadId")]
    pub thread_id: String,
}

/// Relay boot identity. Swift encodes this with its default camelCase keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootInfo {
    /// Identifier of this relay process lifetime.
    #[serde(alias = "boot_id")]
    pub boot_id: String,
    /// Unix timestamp in seconds when the relay started.
    #[serde(alias = "started_at")]
    pub started_at: i64,
}

/// The category of an `event` push frame.
///
/// Unrecognized category strings decode as [`EventCategory::Unknown`] rather than failing,
/// so a newer relay cannot break event decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventCategory {
    /// Workspace lifecycle events.
    Workspace,
    /// Surface lifecycle events.
    Surface,
    /// cmux notifications.
    Notification,
    /// Relay or cmux system events, such as `cmux.reset`.
    System,
    /// Coding-agent events.
    Agent,
    /// cmux hook events.
    Hook,
    /// Any category this client does not know.
    Unknown,
}

impl EventCategory {
    /// The known categories, excluding [`EventCategory::Unknown`].
    pub const ALL: [EventCategory; 6] = [
        EventCategory::Workspace,
        EventCategory::Surface,
        EventCategory::Notification,
        EventCategory::System,
        EventCategory::Agent,
        EventCategory::Hook,
    ];

    /// The wire string for this category.
    pub fn as_str(self) -> &'static str {
        match self {
            EventCategory::Workspace => "workspace",
            EventCategory::Surface => "surface",
            EventCategory::Notification => "notification",
            EventCategory::System => "system",
            EventCategory::Agent => "agent",
            EventCategory::Hook => "hook",
            EventCategory::Unknown => "unknown",
        }
    }

    /// Parses a wire string, mapping anything unrecognized to [`EventCategory::Unknown`].
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "workspace" => EventCategory::Workspace,
            "surface" => EventCategory::Surface,
            "notification" => EventCategory::Notification,
            "system" => EventCategory::System,
            "agent" => EventCategory::Agent,
            "hook" => EventCategory::Hook,
            _ => EventCategory::Unknown,
        }
    }
}

impl fmt::Display for EventCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for EventCategory {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for EventCategory {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(EventCategory::from_wire(&raw))
    }
}

// `Workspace` is deliberately absent: iOS decodes workspace lists through a lenient payload
// (title, then name, then id) that the M2 store ports. `Surface` matches its payload exactly.
crate::rpc::serde_wire_decode!(Surface, NotificationRecord, BootInfo);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_round_trips() {
        let ws = Workspace {
            id: "w1".into(),
            name: "dev".into(),
            index: 0,
        };
        let text = serde_json::to_string(&ws).unwrap();
        assert_eq!(serde_json::from_str::<Workspace>(&text).unwrap(), ws);
    }

    #[test]
    fn surface_round_trips() {
        let s = Surface {
            id: "s1".into(),
            title: "zsh".into(),
            index: 0,
        };
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Surface>(&text).unwrap(), s);
    }

    #[test]
    fn notification_record_round_trips() {
        let n = NotificationRecord {
            id: "n1".into(),
            workspace_id: "w1".into(),
            surface_id: Some("s1".into()),
            title: "Build done".into(),
            subtitle: None,
            body: "ok".into(),
            ts: 1_714_000_000,
            thread_id: "w1".into(),
        };
        let text = serde_json::to_string(&n).unwrap();
        assert_eq!(
            serde_json::from_str::<NotificationRecord>(&text).unwrap(),
            n
        );
    }

    #[test]
    fn notification_record_accepts_camel_case_keys() {
        let n: NotificationRecord = serde_json::from_str(
            r#"{"id":"n","workspaceId":"w","surfaceId":"s","title":"t","body":"b","ts":1,"threadId":"th"}"#,
        )
        .unwrap();
        assert_eq!(n.workspace_id, "w");
        assert_eq!(n.surface_id.as_deref(), Some("s"));
        assert_eq!(n.thread_id, "th");
    }

    #[test]
    fn boot_info_round_trips_with_camel_case_keys() {
        let b = BootInfo {
            boot_id: "b".into(),
            started_at: 7,
        };
        let text = serde_json::to_string(&b).unwrap();
        assert_eq!(text, r#"{"bootId":"b","startedAt":7}"#);
        assert_eq!(serde_json::from_str::<BootInfo>(&text).unwrap(), b);
    }

    #[test]
    fn event_category_all_contains_agent_and_hook_but_not_unknown() {
        assert!(EventCategory::ALL.contains(&EventCategory::Agent));
        assert!(EventCategory::ALL.contains(&EventCategory::Hook));
        assert!(!EventCategory::ALL.contains(&EventCategory::Unknown));
    }

    #[test]
    fn event_category_round_trips_and_tolerates_unknown() {
        for category in EventCategory::ALL {
            let text = serde_json::to_string(&category).unwrap();
            assert_eq!(
                serde_json::from_str::<EventCategory>(&text).unwrap(),
                category
            );
        }
        assert_eq!(
            serde_json::from_str::<EventCategory>(r#""future_kind""#).unwrap(),
            EventCategory::Unknown
        );
        assert!(serde_json::from_str::<EventCategory>("3").is_err());
    }
}
