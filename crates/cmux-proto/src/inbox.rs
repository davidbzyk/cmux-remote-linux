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
///
/// A value outside the `i64` range gives `None` (the caller then uses the current time).
/// Swift traps on an out-of-range float instead.
fn int_value(value: Option<&Value>) -> Option<i64> {
    // 2^63 is exactly representable as an f64; every truncated float in [-2^63, 2^63) fits.
    const BOUND: f64 = 9_223_372_036_854_775_808.0;
    match value? {
        Value::Number(n) => n.as_i64().or_else(|| {
            let truncated = n.as_f64()?.trunc();
            #[allow(clippy::cast_possible_truncation)] // range checked on the line above
            (-BOUND..BOUND)
                .contains(&truncated)
                .then_some(truncated as i64)
        }),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

/// A stable id for a needs-input event that carries none, so repeats de-duplicate.
///
/// The readable slug is cut to [`SYNTHETIC_SLUG_CHARS`] as in Swift, which drops the prompt
/// text whenever the ids are UUIDs. A hash of the full input is appended so that two
/// different prompts on one surface never share an id.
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
    format!("needs-input-{trimmed}-{}", crate::hasher::row_hash(&raw))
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
        let id = synthetic_needs_input_id("a.b", "w 1", None, "--t--", "b!");
        let (slug, hash) = id.rsplit_once('-').unwrap();
        assert_eq!(slug, "needs-input-a-b-w-1-t-b");
        assert_eq!(hash, crate::hasher::row_hash("a.b|w 1||--t--|b!"));
        let long = "x".repeat(500);
        let id = synthetic_needs_input_id(&long, "w", None, "t", "b");
        assert_eq!(
            id.len(),
            "needs-input-".len() + SYNTHETIC_SLUG_CHARS + 1 + 16
        );
    }

    #[test]
    fn synthetic_ids_differ_when_only_the_prompt_differs() {
        // cmux ids are 36-character UUIDs, so the slug alone is cut off before the prompt
        // text. Two different approval prompts on one surface must still get different ids.
        let workspace = "EC6D3886-0000-4000-8000-00000000A001";
        let surface = "EC6D3886-0000-4000-8000-00000000A002";
        let ids: Vec<String> = ["run `rm -rf build/`", "push to origin/main"]
            .iter()
            .map(|body| {
                let e = event(
                    EventCategory::Agent,
                    "codex.permission_prompt",
                    json!({"workspace_id": workspace, "surface_id": surface,
                           "source": "Codex", "message": body}),
                );
                record_from_event(&e, 0, no_random_id).unwrap().id
            })
            .collect();
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn out_of_range_ts_falls_back_to_now() {
        for ts in [
            json!(1e300),
            json!(-1e300),
            json!(18_446_744_073_709_551_615_u64),
        ] {
            let e = event(EventCategory::Notification, "n", json!({"ts": ts}));
            assert_eq!(record_from_event(&e, 99, || "r".into()).unwrap().ts, 99);
        }
        let e = event(EventCategory::Notification, "n", json!({"ts": -9.2e18}));
        assert_eq!(
            record_from_event(&e, 99, || "r".into()).unwrap().ts,
            -9_200_000_000_000_000_000
        );
    }

    #[test]
    fn non_object_payload_without_record_returns_none() {
        let e = event(EventCategory::Notification, "n", json!("just text"));
        assert!(record_from_event(&e, 0, no_random_id).is_none());
    }

    // ---- Classification table -------------------------------------------------------------

    // The six phrases from `InboxNotification.swift`, written out so that a typo in
    // `NEEDS_HUMAN_PHRASES` cannot hide behind a test that reads the same constant.
    const SWIFT_PHRASES: [&str; 6] = [
        "needs input",
        "waiting for your input",
        "needs your attention",
        "needs your approval",
        "approval required",
        "permission prompt",
    ];

    /// The agent words `hasKnownAgentSource` looks for, with the name a title uses for each.
    const AGENT_SOURCES: [(&str, &str); 3] = [
        ("claude", "Claude Code"),
        ("codex", "Codex"),
        ("openai", "OpenAI"),
    ];

    fn assert_needs_input(e: &EventFrame, context: &str) {
        assert!(is_inbox_event(e), "{context}: is_inbox_event");
        assert!(requires_user_input(e), "{context}: requires_user_input");
    }

    fn assert_not_inbox(e: &EventFrame, context: &str) {
        assert!(!is_inbox_event(e), "{context}: is_inbox_event");
        assert!(!requires_user_input(e), "{context}: requires_user_input");
        assert!(
            record_from_event(e, 0, || "r".into()).is_none(),
            "{context}: record"
        );
    }

    #[test]
    fn phrase_list_matches_swift() {
        assert_eq!(NEEDS_HUMAN_PHRASES, SWIFT_PHRASES);
    }

    #[test]
    fn each_phrase_alone_needs_input_with_each_agent_source() {
        for phrase in SWIFT_PHRASES {
            for (source, display) in AGENT_SOURCES {
                let by_key = event(
                    EventCategory::System,
                    "x.y",
                    json!({"source": source, "message": phrase}),
                );
                let by_name = event(
                    EventCategory::System,
                    &format!("{source}.hook"),
                    json!({"message": phrase}),
                );
                let by_nested_leaf = event(
                    EventCategory::System,
                    "x.y",
                    json!({"extra": {"note": source}, "message": phrase}),
                );
                for e in [by_key, by_name, by_nested_leaf] {
                    let context = format!("{phrase} / {source}");
                    assert_needs_input(&e, &context);
                    let record = record_from_event(&e, 0, no_random_id).unwrap();
                    assert_eq!(record.title, format!("{display} needs input"), "{context}");
                    assert!(record.id.starts_with("needs-input-"), "{context}");
                }
            }
        }
    }

    #[test]
    fn without_an_agent_source_only_direct_needs_input_counts() {
        for phrase in SWIFT_PHRASES {
            let direct = phrase == "needs input";
            let plain = event(EventCategory::System, "x.y", json!({"message": phrase}));
            let other_source = event(
                EventCategory::Workspace,
                "workspace.updated",
                json!({"source": "billing", "message": phrase}),
            );
            for e in [plain, other_source] {
                if direct {
                    assert_needs_input(&e, phrase);
                } else {
                    assert_not_inbox(&e, phrase);
                }
            }
        }
    }

    #[test]
    fn phrases_match_across_case_underscores_and_dashes() {
        for phrase in SWIFT_PHRASES {
            for variant in [
                phrase.replace(' ', "_"),
                phrase.replace(' ', "-"),
                phrase.to_uppercase(),
                phrase.replace(' ', "_").to_uppercase(),
            ] {
                let e = event(
                    EventCategory::Agent,
                    "x",
                    json!({"agent": "CLAUDE", "message": variant}),
                );
                assert_needs_input(&e, &variant);
            }
        }
    }

    #[test]
    fn near_miss_phrases_do_not_count_even_with_an_agent_source() {
        for text in [
            "need input",
            "waiting for input",
            "waiting for you input",
            "needs attention",
            "needs you attention",
            "needs approval",
            "approval requested",
            "input needed",
            "permission",
        ] {
            let e = event(
                EventCategory::Agent,
                "x",
                json!({"agent": "claude", "message": text}),
            );
            assert_not_inbox(&e, text);
        }
    }

    #[test]
    fn agent_name_alone_carries_the_needs_input_signal() {
        for category in [
            EventCategory::Agent,
            EventCategory::Hook,
            EventCategory::System,
            EventCategory::Unknown,
        ] {
            let e = event(category, "claude.needs_input", json!({"status": "waiting"}));
            assert_needs_input(&e, category.as_str());
            let record = record_from_event(&e, 0, no_random_id).unwrap();
            assert_eq!(record.title, "Claude Code needs input");
            assert_eq!(record.body, "waiting");
        }
    }

    #[test]
    fn phrases_nested_in_objects_and_arrays_are_found() {
        for payload in [
            json!({"details": {"state": "approval required"}, "agent": "claude"}),
            json!({"note": "approval required", "agent": "claude"}),
            json!({"details": {"agent": "claude", "state": "approval required"}}),
            json!({"a": {"b": [{"c": "approval required"}]}, "agent": "claude"}),
            json!({"items": ["approval required"], "source": "codex"}),
        ] {
            let e = event(EventCategory::Agent, "x", payload.clone());
            assert_needs_input(&e, &payload.to_string());
        }
    }

    // ---- Plain notifications --------------------------------------------------------------

    #[test]
    fn partial_notification_event_is_not_needs_input() {
        let e = event(
            EventCategory::Notification,
            "notification.created",
            json!({"id": "n-partial", "workspace_id": "w1", "message": "새 알림이 도착했습니다."}),
        );
        assert!(is_inbox_event(&e));
        assert!(!requires_user_input(&e));
    }

    #[test]
    fn notification_created_name_is_an_inbox_event_in_every_category() {
        for category in EventCategory::ALL
            .into_iter()
            .chain([EventCategory::Unknown])
        {
            let e = event(category, "notification.created", json!({"body": "b"}));
            assert!(is_inbox_event(&e), "{category}");
            assert!(!requires_user_input(&e), "{category}");
            let record = record_from_event(&e, 5, || "r".into()).unwrap();
            assert_eq!(record.title, "cmux notification", "{category}");
            assert_eq!(record.body, "b", "{category}");
            assert_eq!(record.id, "r", "{category}");
        }
    }

    #[test]
    fn similar_names_outside_the_notification_category_are_not_inbox_events() {
        for category in [
            EventCategory::System,
            EventCategory::Unknown,
            EventCategory::Workspace,
            EventCategory::Surface,
            EventCategory::Agent,
            EventCategory::Hook,
        ] {
            for name in [
                "notification.updated",
                "notification",
                "Notification.created",
                "x.notification.created",
                "notification.created ",
            ] {
                assert_not_inbox(&event(category, name, json!({"body": "b"})), name);
            }
        }
    }

    #[test]
    fn title_falls_back_to_the_event_name() {
        let e = event(
            EventCategory::Notification,
            "custom.thing",
            json!({"body": "b"}),
        );
        assert_eq!(
            record_from_event(&e, 0, || "r".into()).unwrap().title,
            "custom.thing"
        );
    }

    // ---- Record fallbacks -----------------------------------------------------------------

    /// The record for a notification event whose payload cannot decode as a record (it has no
    /// `ts`), so the key-by-key fallbacks run.
    fn fallback(payload: Value) -> NotificationRecord {
        let e = event(EventCategory::Notification, "n", payload);
        record_from_event(&e, 123, || "random".into()).unwrap()
    }

    fn payload_of(pairs: &[(&str, &str)]) -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), json!(*v)))
                .collect(),
        )
    }

    /// Every key alone is read, and with all keys present the first one wins; dropping the
    /// winners one at a time promotes the next key, so the order is pinned.
    fn assert_key_chain(keys: &[&str], read: impl Fn(&NotificationRecord) -> Option<String>) {
        for key in keys {
            let record = fallback(payload_of(&[(key, "value")]));
            assert_eq!(read(&record).as_deref(), Some("value"), "{key} alone");
        }
        for start in 0..keys.len() {
            let values: Vec<(String, String)> = keys[start..]
                .iter()
                .map(|k| ((*k).to_owned(), format!("from-{k}")))
                .collect();
            let pairs: Vec<(&str, &str)> = values
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let record = fallback(payload_of(&pairs));
            assert_eq!(
                read(&record),
                Some(format!("from-{}", keys[start])),
                "winner among {:?}",
                &keys[start..]
            );
        }
    }

    #[test]
    fn record_fields_fall_back_through_swift_key_chains() {
        assert_key_chain(
            &["workspace_id", "workspaceId", "workspaceID", "workspace"],
            |r| Some(r.workspace_id.clone()),
        );
        assert_key_chain(&["title", "headline"], |r| Some(r.title.clone()));
        assert_key_chain(
            &[
                "body", "message", "text", "summary", "reason", "status", "prompt",
            ],
            |r| Some(r.body.clone()),
        );
        assert_key_chain(&["surface_id", "surfaceId", "surfaceID", "surface"], |r| {
            r.surface_id.clone()
        });
        assert_key_chain(
            &[
                "id",
                "notification_id",
                "notificationId",
                "event_id",
                "eventId",
            ],
            |r| Some(r.id.clone()),
        );
        assert_key_chain(
            &[
                "subtitle",
                "workspace_title",
                "workspaceTitle",
                "surface_title",
                "surfaceTitle",
            ],
            |r| r.subtitle.clone(),
        );
        assert_key_chain(&["thread_id", "threadId"], |r| Some(r.thread_id.clone()));
    }

    #[test]
    fn absent_keys_give_the_documented_defaults() {
        let record = fallback(json!({}));
        assert_eq!(record.id, "random");
        assert_eq!(record.workspace_id, "unknown");
        assert_eq!(record.surface_id, None);
        assert_eq!(record.title, "n", "falls back to the event name");
        assert_eq!(record.subtitle, None);
        assert_eq!(record.body, "n", "falls back to the title");
        assert_eq!(record.ts, 123);
        assert_eq!(record.thread_id, "workspace-unknown");

        let record = fallback(json!({"workspace_id": "w9"}));
        assert_eq!(record.thread_id, "workspace-w9");
    }

    #[test]
    fn body_falls_back_to_the_title_and_then_to_details() {
        assert_eq!(fallback(json!({"title": "T"})).body, "T");
        assert_eq!(fallback(json!({"headline": "H"})).body, "H");
        // An empty string does not count as a value.
        assert_eq!(
            fallback(json!({"title": "T", "body": "", "details": {"message": ""}})).body,
            "T"
        );
        assert_eq!(fallback(json!({"details": {"message": "dm"}})).body, "dm");
        assert_eq!(fallback(json!({"details": {"body": "db"}})).body, "db");
        assert_eq!(
            fallback(json!({"details": {"message": "dm", "body": "db"}})).body,
            "dm"
        );
        // Top-level keys beat `details`.
        assert_eq!(
            fallback(json!({"prompt": "p", "details": {"message": "dm"}})).body,
            "p"
        );
    }

    #[test]
    fn details_id_is_used_after_every_top_level_key() {
        assert_eq!(fallback(json!({"details": {"id": "did"}})).id, "did");
        assert_eq!(
            fallback(json!({"eventId": "e", "details": {"id": "did"}})).id,
            "e"
        );
        assert_eq!(fallback(json!({"details": {"id": ""}})).id, "random");
    }

    #[test]
    fn codex_wins_over_claude_and_openai_in_the_source_name() {
        for (payload, expected) in [
            (
                json!({"agent": "claude", "model": "codex", "status": "needs input"}),
                "Codex needs input",
            ),
            (
                json!({"agent": "codex", "model": "claude", "status": "needs input"}),
                "Codex needs input",
            ),
            (
                json!({"agent": "claude", "model": "openai", "status": "needs input"}),
                "OpenAI needs input",
            ),
            (
                json!({"agent": "codex", "model": "openai", "status": "needs input"}),
                "Codex needs input",
            ),
            (
                json!({"agent": "claude", "model": "openai", "source": "codex", "status": "needs input"}),
                "Codex needs input",
            ),
        ] {
            let e = event(EventCategory::Agent, "x", payload.clone());
            let record = record_from_event(&e, 0, no_random_id).unwrap();
            assert_eq!(record.title, expected, "{payload}");
        }
        // A named agent beats the category fallbacks.
        let e = event(
            EventCategory::Hook,
            "x",
            json!({"agent": "claude", "status": "needs input"}),
        );
        assert_eq!(
            record_from_event(&e, 0, no_random_id).unwrap().title,
            "Claude Code needs input"
        );
    }

    #[test]
    fn synthetic_id_depends_on_every_input() {
        let id_for = |name: &str, workspace: &str, surface: Option<&str>, message: &str| {
            let mut payload =
                json!({"workspace_id": workspace, "source": "Codex", "message": message});
            if let Some(surface) = surface {
                payload["surface_id"] = json!(surface);
            }
            let e = event(EventCategory::Hook, name, payload);
            record_from_event(&e, 0, no_random_id).unwrap().id
        };
        let base = id_for(
            "codex.permission_prompt",
            "w",
            Some("s1"),
            "approval required",
        );
        assert_eq!(
            base,
            id_for(
                "codex.permission_prompt",
                "w",
                Some("s1"),
                "approval required"
            ),
            "stable"
        );
        for other in [
            id_for(
                "codex.permission_prompt",
                "w",
                Some("s2"),
                "approval required",
            ),
            id_for("codex.permission_prompt", "w", None, "approval required"),
            id_for(
                "codex.permission_prompt",
                "w2",
                Some("s1"),
                "approval required",
            ),
            id_for(
                "codex.approval_required",
                "w",
                Some("s1"),
                "approval required",
            ),
            id_for(
                "codex.permission_prompt",
                "w",
                Some("s1"),
                "permission prompt",
            ),
        ] {
            assert_ne!(base, other);
        }
        // A missing surface and an empty one are the same input.
        assert_eq!(
            id_for("codex.permission_prompt", "w", None, "approval required"),
            id_for(
                "codex.permission_prompt",
                "w",
                Some(""),
                "approval required"
            )
        );
    }

    #[test]
    fn synthetic_ids_are_slug_then_hash_of_the_raw_string() {
        // Expected values computed independently with Python (`hashlib.sha256`, `str.isalnum`):
        // `needs-input-<slug cut to 96 characters>-<first 16 hex digits of sha256(raw)>`, where
        // raw is `name|workspace|surface|title|body`.
        let short = event(
            EventCategory::Hook,
            "codex.permission_prompt",
            json!({"workspace_id": "w2", "surface_id": "s2", "source": "Codex",
                   "message": "approval required"}),
        );
        assert_eq!(
            record_from_event(&short, 0, no_random_id).unwrap().id,
            "needs-input-codex-permission-prompt-w2-s2-Codex-needs-input-approval-required-142552380ba449fc"
        );

        // cmux ids are 36-character UUIDs, so the slug is cut inside the second one.
        let long = event(
            EventCategory::Hook,
            "codex.permission_prompt",
            json!({"workspace_id": "EC6D3886-0000-4000-8000-00000000A001",
                   "surface_id": "EC6D3886-0000-4000-8000-00000000A002",
                   "source": "Codex", "message": "run `rm -rf build/`"}),
        );
        let id = record_from_event(&long, 0, no_random_id).unwrap().id;
        assert_eq!(
            id,
            "needs-input-codex-permission-prompt-EC6D3886-0000-4000-8000-00000000A001-EC6D3886-0000-4000-8000-00000000A00-e7a19470252832d3"
        );
        let slug = id
            .strip_prefix("needs-input-")
            .and_then(|rest| rest.rsplit_once('-'))
            .map(|(slug, _hash)| slug)
            .unwrap();
        assert_eq!(slug.chars().count(), 96);

        // No surface; non-ASCII letters stay in the slug, symbols become dashes.
        let unicode = event(
            EventCategory::Agent,
            "claude.needs_input",
            json!({"workspace_id": "작업", "title": "Ünïcode ✓ title", "status": "needs input"}),
        );
        assert_eq!(
            record_from_event(&unicode, 0, no_random_id).unwrap().id,
            "needs-input-claude-needs-input-작업-Ünïcode-title-needs-input-e86564796e40b6a2"
        );
    }

    // ---- ts -------------------------------------------------------------------------------

    fn ts_of(ts: Value) -> i64 {
        let e = event(EventCategory::Notification, "n", json!({"ts": ts}));
        record_from_event(&e, 99, || "r".into()).unwrap().ts
    }

    #[test]
    fn ts_range_boundaries_fall_back_to_now_outside_i64() {
        // Inside i64.
        assert_eq!(ts_of(json!(i64::MAX)), i64::MAX);
        assert_eq!(ts_of(json!(i64::MIN)), i64::MIN);
        assert_eq!(ts_of(json!(-9_223_372_036_854_775_808.0_f64)), i64::MIN);
        // The largest f64 below 2^63.
        assert_eq!(
            ts_of(json!(9_223_372_036_854_774_784.0_f64)),
            9_223_372_036_854_774_784
        );
        // 2^63 as a float or as a u64, the next f64 below -2^63, and u64::MAX.
        assert_eq!(ts_of(json!(9_223_372_036_854_775_808.0_f64)), 99);
        assert_eq!(ts_of(json!(9_223_372_036_854_775_808_u64)), 99);
        assert_eq!(ts_of(json!(-9_223_372_036_854_777_856.0_f64)), 99);
        assert_eq!(ts_of(json!(u64::MAX)), 99);
        assert_eq!(ts_of(json!(1e19)), 99);
    }

    #[test]
    fn ts_truncates_floats_toward_zero_and_parses_decimal_strings() {
        assert_eq!(ts_of(json!(1e2)), 100);
        assert_eq!(ts_of(json!(7.9)), 7);
        assert_eq!(ts_of(json!(-7.9)), -7);
        assert_eq!(ts_of(json!(0.9)), 0);
        assert_eq!(ts_of(json!(-0.5)), 0);
        for (text, expected) in [
            ("8", 8),
            ("-8", -8),
            ("+8", 8),
            ("0", 0),
            ("9223372036854775807", i64::MAX),
            ("-9223372036854775808", i64::MIN),
            // Not a decimal Int64: Swift's `Int64(String)` returns nil for each, and the
            // record then uses `now`.
            ("9223372036854775808", 99),
            ("", 99),
            (" 8", 99),
            ("8 ", 99),
            ("8.5", 99),
            ("1e2", 99),
            ("0x10", 99),
            ("x", 99),
        ] {
            assert_eq!(ts_of(json!(text)), expected, "ts {text:?}");
        }
        for other in [json!(null), json!(true), json!([1]), json!({"a": 1})] {
            assert_eq!(ts_of(other.clone()), 99, "ts {other}");
        }
    }
}
