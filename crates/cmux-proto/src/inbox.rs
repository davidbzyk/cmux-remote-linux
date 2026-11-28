//! Which events belong in the inbox, and how to turn one into a [`NotificationRecord`].
//!
//! Ported from `SharedKit/InboxNotification.swift`. An event is an inbox event when it is a
//! cmux notification, or when it reads like a coding agent waiting on the user ("needs
//! input", "approval required", …) and names a known agent or says "needs input" directly.

use serde_json::{Map, Value};

use crate::models::{EventCategory, NotificationRecord};
use crate::wire::EventFrame;

/// Phrases that mean a human must act.
const NEEDS_HUMAN_PHRASES: [&str; 6] = [
    "needs input",
    "waiting for your input",
    "needs your attention",
    "needs your approval",
    "approval required",
    "permission prompt",
];

/// Payload keys whose values are searched before every other string leaf.
const SEARCH_KEYS: [&str; 20] = [
    "app",
    "source",
    "kind",
    "type",
    "status",
    "state",
    "reason",
    "title",
    "subtitle",
    "body",
    "message",
    "text",
    "summary",
    "workspace_title",
    "workspaceTitle",
    "surface_title",
    "surfaceTitle",
    "agent",
    "model",
    "role",
];

/// Maximum length, in characters, of the slug inside a synthetic needs-input id.
const SYNTHETIC_SLUG_CHARS: usize = 96;

/// Whether the event belongs in the inbox.
pub fn is_inbox_event(event: &EventFrame) -> bool {
    Classifier::new(event).is_inbox_event()
}

/// Whether the event asks the user for input. Only these raise a desktop banner.
pub fn requires_user_input(event: &EventFrame) -> bool {
    Classifier::new(event).is_needs_input()
}

/// Builds the inbox record for an event, or `None` when it is not an inbox event.
///
/// A payload that already is a complete notification record is used as is. Otherwise each
/// field falls back through the payload keys Swift checks, in the same order. `now` is the
/// Unix time in seconds used when the payload has no `ts`; `random_id` supplies the id for a
/// plain notification that carries none.
pub fn record_from_event(
    event: &EventFrame,
    now: i64,
    random_id: impl FnOnce() -> String,
) -> Option<NotificationRecord> {
    let classifier = Classifier::new(event);
    if !classifier.is_inbox_event() {
        return None;
    }
    if let Ok(record) = serde_json::from_value::<NotificationRecord>(event.payload.clone()) {
        return Some(record);
    }
    let Value::Object(payload) = &event.payload else {
        return None;
    };

    let workspace_id = first_string(
        payload,
        &["workspace_id", "workspaceId", "workspaceID", "workspace"],
    )
    .unwrap_or("unknown")
    .to_owned();
    let title = first_string(payload, &["title", "headline"])
        .map_or_else(|| classifier.title_fallback(), str::to_owned);
    let body = first_string(
        payload,
        &[
            "body", "message", "text", "summary", "reason", "status", "prompt",
        ],
    )
    .or_else(|| nested_string(payload, &["details", "message"]))
    .or_else(|| nested_string(payload, &["details", "body"]))
    .map_or_else(|| title.clone(), str::to_owned);
    let surface_id = first_string(
        payload,
        &["surface_id", "surfaceId", "surfaceID", "surface"],
    )
    .map(str::to_owned);
    let id = first_string(
        payload,
        &[
            "id",
            "notification_id",
            "notificationId",
            "event_id",
            "eventId",
        ],
    )
    .or_else(|| nested_string(payload, &["details", "id"]))
    .map(str::to_owned)
    .unwrap_or_else(|| {
        if classifier.is_needs_input() {
            synthetic_needs_input_id(
                &event.name,
                &workspace_id,
                surface_id.as_deref(),
                &title,
                &body,
            )
        } else {
            random_id()
        }
    });
    let subtitle = first_string(
        payload,
        &[
            "subtitle",
            "workspace_title",
            "workspaceTitle",
            "surface_title",
            "surfaceTitle",
        ],
    )
    .map(str::to_owned);
    let ts = int_value(payload.get("ts")).unwrap_or(now);
    let thread_id = first_string(payload, &["thread_id", "threadId"])
        .map_or_else(|| format!("workspace-{workspace_id}"), str::to_owned);

    Some(NotificationRecord {
        id,
        workspace_id,
        surface_id,
        title,
        subtitle,
        body,
        ts,
        thread_id,
    })
}

/// Classification state for one event, with the search text computed once.
struct Classifier<'a> {
    event: &'a EventFrame,
    search_text: String,
}

impl<'a> Classifier<'a> {
    fn new(event: &'a EventFrame) -> Self {
        Self {
            event,
            search_text: search_text(event),
        }
    }

    fn is_inbox_event(&self) -> bool {
        self.is_notification() || self.is_needs_input()
    }

    fn is_notification(&self) -> bool {
        self.event.category == EventCategory::Notification
            || self.event.name == "notification.created"
    }

    fn is_needs_input(&self) -> bool {
        let needs_human = NEEDS_HUMAN_PHRASES
            .iter()
            .any(|p| self.search_text.contains(p));
        needs_human && (self.has_known_agent_source() || self.is_direct_needs_input())
    }

    fn has_known_agent_source(&self) -> bool {
        ["claude", "codex", "openai"]
            .iter()
            .any(|s| self.search_text.contains(s))
    }

    fn is_direct_needs_input(&self) -> bool {
        self.search_text.contains("needs input")
            || normalize(&self.event.name).contains("needs input")
    }

    fn title_fallback(&self) -> String {
        if self.is_needs_input() {
            return format!("{} needs input", self.needs_input_source_name());
        }
        match self.event.name.as_str() {
            "notification.created" => "cmux notification".to_owned(),
            other => other.to_owned(),
        }
    }

    fn needs_input_source_name(&self) -> &'static str {
        let text = &self.search_text;
        if text.contains("codex") {
            "Codex"
        } else if text.contains("openai") {
            "OpenAI"
        } else if text.contains("claude") {
            "Claude Code"
        } else if self.event.category == EventCategory::Hook {
            "cmux hook"
        } else if self.event.category == EventCategory::Agent {
            "Agent"
        } else {
            "cmux"
        }
    }
}

/// Category, name, the listed payload keys, then every non-empty string leaf, joined with
/// spaces, lowercased, with `_` and `-` turned into spaces.
fn search_text(event: &EventFrame) -> String {
    let mut values: Vec<&str> = vec![event.category.as_str(), &event.name];
    if let Value::Object(payload) = &event.payload {
        values.extend(
            SEARCH_KEYS
                .iter()
                .filter_map(|key| string_value(payload, key)),
        );
        append_string_leaves(&event.payload, &mut values);
    }
    normalize(&values.join(" "))
}

fn normalize(text: &str) -> String {
    text.to_lowercase().replace(['_', '-'], " ")
}

fn append_string_leaves<'v>(value: &'v Value, out: &mut Vec<&'v str>) {
    match value {
        Value::String(s) if !s.is_empty() => out.push(s),
        Value::Array(items) => items.iter().for_each(|v| append_string_leaves(v, out)),
        Value::Object(map) => map.values().for_each(|v| append_string_leaves(v, out)),
        _ => {}
    }
}

/// The value for `key` when it is a non-empty string.
fn string_value<'v>(payload: &'v Map<String, Value>, key: &str) -> Option<&'v str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn first_string<'v>(payload: &'v Map<String, Value>, keys: &[&str]) -> Option<&'v str> {
    keys.iter().find_map(|key| string_value(payload, key))
}

/// Follows `path` through nested objects to a non-empty string.
fn nested_string<'v>(payload: &'v Map<String, Value>, path: &[&str]) -> Option<&'v str> {
    let (last, parents) = path.split_last()?;
    let mut current = payload;
    for key in parents {
        current = current.get(*key)?.as_object()?;
    }
    string_value(current, last)
}

/// Swift's `intValue(for:)`: an integer, a float truncated toward zero, or a decimal string.
fn int_value(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64().or_else(|| {
            // Saturating truncation; Swift traps on out-of-range values instead.
            #[allow(clippy::cast_possible_truncation)]
            n.as_f64().map(|f| f as i64)
        }),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// A stable id for a needs-input event that carries none, so repeats de-duplicate.
fn synthetic_needs_input_id(
    name: &str,
    workspace_id: &str,
    surface_id: Option<&str>,
    title: &str,
    body: &str,
) -> String {
    let raw = [name, workspace_id, surface_id.unwrap_or(""), title, body].join("|");
    let mut slug = String::with_capacity(raw.len());
    for c in raw.chars() {
        let c = if c.is_alphanumeric() { c } else { '-' };
        if c == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(c);
    }
    let trimmed: String = slug
        .trim_matches('-')
        .chars()
        .take(SYNTHETIC_SLUG_CHARS)
        .collect();
    format!("needs-input-{trimmed}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(category: EventCategory, name: &str, payload: Value) -> EventFrame {
        EventFrame {
            category,
            name: name.into(),
            payload,
        }
    }

    fn no_random_id() -> String {
        panic!("random id must not be used")
    }

    // The first three tests port `InboxNotificationTests.swift` with identical payloads.

    #[test]
    fn builds_record_from_partial_notification_event() {
        let e = event(
            EventCategory::Notification,
            "notification.created",
            json!({"id": "n-partial", "workspace_id": "w1", "message": "새 알림이 도착했습니다."}),
        );
        let record = record_from_event(&e, 42, no_random_id).unwrap();
        assert_eq!(record.id, "n-partial");
        assert_eq!(record.workspace_id, "w1");
        assert_eq!(record.title, "cmux notification");
        assert_eq!(record.body, "새 알림이 도착했습니다.");
        assert_eq!(record.thread_id, "workspace-w1");
        assert_eq!(record.ts, 42);
    }

    #[test]
    fn builds_needs_input_record_and_stable_synthetic_id() {
        let e = event(
            EventCategory::Hook,
            "codex.permission_prompt",
            json!({
                "workspace_id": "w2",
                "surface_id": "s2",
                "source": "Codex",
                "message": "approval required",
            }),
        );
        assert!(is_inbox_event(&e));
        assert!(requires_user_input(&e));
        let first = record_from_event(&e, 42, no_random_id).unwrap();
        let second = record_from_event(&e, 99, no_random_id).unwrap();
        assert_eq!(first.id, second.id);
        assert!(first.id.starts_with("needs-input-"));
        assert_eq!(first.title, "Codex needs input");
        assert_eq!(first.body, "approval required");
        assert_eq!(first.surface_id.as_deref(), Some("s2"));
    }

    #[test]
    fn ignores_generic_workspace_approval_noise() {
        let e = event(
            EventCategory::Workspace,
            "workspace.updated",
            json!({"workspace_id": "w3", "source": "billing", "message": "approval required"}),
        );
        assert!(!is_inbox_event(&e));
        assert!(record_from_event(&e, 42, no_random_id).is_none());
    }

    #[test]
    fn plain_notification_without_id_uses_random_id() {
        let e = event(
            EventCategory::Notification,
            "notification.created",
            json!({"body": "b"}),
        );
        let record = record_from_event(&e, 7, || "random".into()).unwrap();
        assert_eq!(record.id, "random");
        assert_eq!(record.workspace_id, "unknown");
        assert_eq!(record.ts, 7);
    }

    #[test]
    fn complete_record_payload_is_used_directly() {
        let e = event(
            EventCategory::Notification,
            "notification.created",
            json!({"id":"n1","workspace_id":"w","title":"t","body":"b","ts":5,"thread_id":"th"}),
        );
        let record = record_from_event(&e, 0, no_random_id).unwrap();
        assert_eq!(record.id, "n1");
        assert_eq!(record.thread_id, "th");
        assert_eq!(record.ts, 5);
    }

    #[test]
    fn direct_needs_input_name_without_agent_counts() {
        let e = event(
            EventCategory::System,
            "session_needs-input",
            json!({"message": "needs input now"}),
        );
        assert!(requires_user_input(&e));
        let record = record_from_event(&e, 0, no_random_id).unwrap();
        assert_eq!(record.title, "cmux needs input");
    }

    #[test]
    fn source_name_precedence() {
        let cases = [
            (
                EventCategory::Agent,
                json!({"agent": "claude", "status": "needs input"}),
                "Claude Code needs input",
            ),
            (
                EventCategory::Agent,
                json!({"model": "openai", "status": "needs input"}),
                "OpenAI needs input",
            ),
            (
                EventCategory::Hook,
                json!({"status": "needs input"}),
                "cmux hook needs input",
            ),
            (
                EventCategory::Agent,
                json!({"status": "needs input"}),
                "Agent needs input",
            ),
        ];
        for (category, payload, title) in cases {
            let record =
                record_from_event(&event(category, "x", payload), 0, no_random_id).unwrap();
            assert_eq!(record.title, title);
        }
    }

    #[test]
    fn nested_details_supply_body_and_id() {
        let e = event(
            EventCategory::Notification,
            "n",
            json!({"details": {"message": "deep", "id": "d1"}}),
        );
        let record = record_from_event(&e, 0, no_random_id).unwrap();
        assert_eq!(record.body, "deep");
        assert_eq!(record.id, "d1");
        assert_eq!(record.workspace_id, "unknown");
    }

    #[test]
    fn ts_accepts_int_float_and_string() {
        for (ts, expected) in [
            (json!(7), 7),
            (json!(7.9), 7),
            (json!("8"), 8),
            (json!("x"), 99),
        ] {
            let e = event(EventCategory::Notification, "n", json!({"ts": ts}));
            assert_eq!(
                record_from_event(&e, 99, || "r".into()).unwrap().ts,
                expected
            );
        }
    }

    #[test]
    fn empty_strings_are_skipped() {
        let e = event(
            EventCategory::Notification,
            "n",
            json!({"title": "", "headline": "H"}),
        );
        assert_eq!(record_from_event(&e, 0, || "r".into()).unwrap().title, "H");
    }

    #[test]
    fn synthetic_id_collapses_and_trims_dashes() {
        assert_eq!(
            synthetic_needs_input_id("a.b", "w 1", None, "--t--", "b!"),
            "needs-input-a-b-w-1-t-b"
        );
        let long = "x".repeat(500);
        let id = synthetic_needs_input_id(&long, "w", None, "t", "b");
        assert_eq!(id.len(), "needs-input-".len() + SYNTHETIC_SLUG_CHARS);
    }

    #[test]
    fn non_object_payload_without_record_returns_none() {
        let e = event(EventCategory::Notification, "n", json!("just text"));
        assert!(record_from_event(&e, 0, no_random_id).is_none());
    }
}
