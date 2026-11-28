//! Lenient decoders for the cmux RPC results the stores read: the port of the payload types
//! in `Stores/RPCDecoding.swift`.
//!
//! `workspace.list` passes cmux's own workspace objects through, so their keys and types vary
//! between cmux versions and hooks. The workspace payload therefore reads loosely, as the
//! Swift one does, and doubles as the detector for agents that are waiting for input.
//!
//! Swift decodes every result with `JSONDecoder.keyDecodingStrategy = .convertFromSnakeCase`,
//! which renames each object key before the payload type sees it: `is_charging` and
//! `isCharging` both reach the `isCharging` property. [`swift_key`] ports that renaming, and
//! every decoder here looks keys up in the renamed map, as Swift does.

use cmux_proto::inbox::workspace_thread_id;
use cmux_proto::lenient::{append_string_leaves, int_value, string_value};
use cmux_proto::{CursorPos, NotificationRecord, Screen, Surface, Workspace};
use serde_json::{Map, Value};
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;

use crate::rpc::RpcCallError;

/// Keys whose text can say an agent needs input, in the order Swift checks them.
const NEEDS_INPUT_BODY_KEYS: [&str; 12] = [
    "status",
    "state",
    "reason",
    "message",
    "body",
    "summary",
    "subtitle",
    "agent_status",
    "agentStatus",
    "last_message",
    "lastMessage",
    "prompt",
];

/// Keys that can name the agent.
const SOURCE_KEYS: [&str; 7] = ["agent", "source", "app", "kind", "type", "title", "name"];

/// Phrases that mark a needs-input status, after normalization.
const NEEDS_INPUT_PHRASES: [&str; 7] = [
    "needs input",
    "waiting for your input",
    "needs your attention",
    "needs your approval",
    "needs your permission",
    "approval required",
    "permission prompt",
];

/// Longest synthetic workspace-alert id, in Swift `Character`s (grapheme clusters).
const ALERT_ID_CHARS: usize = 120;

fn decode_error(what: &str) -> RpcCallError {
    RpcCallError::Decode(format!("{what} has an unexpected shape"))
}

/// Foundation's `JSONDecoder.KeyDecodingStrategy.convertFromSnakeCase` for one key.
///
/// Leading and trailing underscores stay. The rest splits on `_` (empty parts dropped); a
/// key with one part is kept as is, otherwise the first part is lowercased and each later
/// part capitalized (first letter upper, rest lower) and the parts are joined.
pub fn swift_key(key: &str) -> String {
    let Some(start) = key.find(|c| c != '_') else {
        return key.to_owned();
    };
    let end = key.rfind(|c| c != '_').map_or(key.len(), |i| {
        i + key[i..].chars().next().map_or(0, char::len_utf8)
    });
    let core = &key[start..end];
    let parts: Vec<&str> = core.split('_').filter(|p| !p.is_empty()).collect();
    let mut out = String::with_capacity(key.len());
    out.push_str(&key[..start]);
    if parts.len() == 1 {
        out.push_str(core);
    } else {
        for (i, part) in parts.iter().enumerate() {
            if i == 0 {
                out.push_str(&part.to_lowercase());
            } else {
                let mut chars = part.chars();
                if let Some(first) = chars.next() {
                    out.extend(first.to_uppercase());
                    out.push_str(&chars.as_str().to_lowercase());
                }
            }
        }
    }
    out.push_str(&key[end..]);
    out
}

/// An object with every key renamed by [`swift_key`].
///
/// When two keys rename to the same name, Foundation leaves the winner unspecified. Here a
/// key already in Swift form (`surfaceId`) wins over one renamed to it (`surface_id`), and
/// among renamed keys the one that sorts first wins: `serde_json` is built without
/// `preserve_order`, so the payload's own key order is not available.
pub fn swift_keys(object: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    let (exact, renamed): (Vec<_>, Vec<_>) = object
        .iter()
        .map(|(key, value)| (swift_key(key), key, value))
        .partition(|(renamed_to, key, _)| renamed_to == *key);
    for (renamed_to, _, value) in exact.into_iter().chain(renamed) {
        out.entry(renamed_to).or_insert_with(|| value.clone());
    }
    out
}

/// The renamed object a payload decoder reads, or an error naming `what`.
fn swift_object(value: &Value, what: &str) -> Result<Map<String, Value>, RpcCallError> {
    value
        .as_object()
        .map(swift_keys)
        .ok_or_else(|| decode_error(what))
}

/// Swift's `decode(String.self, forKey:)` and `decodeIfPresent`: a missing key or `null` is
/// `None`, a string is `Some`, anything else is a type mismatch.
fn optional_string(
    object: &Map<String, Value>,
    key: &str,
    what: &str,
) -> Result<Option<String>, RpcCallError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(decode_error(what)),
    }
}

fn required_string(
    object: &Map<String, Value>,
    key: &str,
    what: &str,
) -> Result<String, RpcCallError> {
    optional_string(object, key, what)?.ok_or_else(|| decode_error(what))
}

/// Swift's `decode(Int.self, forKey:)` on a JSON number: an integer, or a float with no
/// fractional part that fits. Booleans and strings are type mismatches.
fn optional_int(
    object: &Map<String, Value>,
    key: &str,
    what: &str,
) -> Result<Option<i64>, RpcCallError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().and_then(integral_f64))
            .map(Some)
            .ok_or_else(|| decode_error(what)),
        Some(_) => Err(decode_error(what)),
    }
}

fn required_int(object: &Map<String, Value>, key: &str, what: &str) -> Result<i64, RpcCallError> {
    optional_int(object, key, what)?.ok_or_else(|| decode_error(what))
}

fn optional_bool(
    object: &Map<String, Value>,
    key: &str,
    what: &str,
) -> Result<Option<bool>, RpcCallError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(decode_error(what)),
    }
}

/// One workspace object from `workspace.list`.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkspacePayload {
    /// `id`, `workspace_id`, `workspaceId`, or `"unknown"`.
    pub id: String,
    /// The `title` key, when non-empty.
    pub title: Option<String>,
    /// The `name` key, when non-empty.
    pub name: Option<String>,
    /// The `index` key, or 0.
    pub index: i64,
    raw: Map<String, Value>,
}

impl WorkspacePayload {
    /// Reads one workspace object.
    ///
    /// # Errors
    ///
    /// Fails when `value` is not an object.
    pub fn from_value(value: &Value) -> Result<Self, RpcCallError> {
        let raw = swift_keys(value.as_object().ok_or_else(|| decode_error("workspace"))?);
        let id = ["id", "workspace_id", "workspaceId"]
            .iter()
            .find_map(|key| string_value(&raw, key))
            .unwrap_or("unknown")
            .to_owned();
        Ok(Self {
            id,
            title: string_value(&raw, "title").map(str::to_owned),
            name: string_value(&raw, "name").map(str::to_owned),
            index: int_value(raw.get("index")).unwrap_or(0),
            raw,
        })
    }

    /// The display model: title, then name, then id.
    pub fn model(&self) -> Workspace {
        Workspace {
            id: self.id.clone(),
            name: self.display_name().to_owned(),
            index: self.index,
        }
    }

    fn display_name(&self) -> &str {
        self.title
            .as_deref()
            .or(self.name.as_deref())
            .unwrap_or(&self.id)
    }

    fn string_leaves(&self) -> Vec<&str> {
        let mut leaves = Vec::new();
        for value in self.raw.values() {
            append_string_leaves(value, &mut leaves);
        }
        leaves
    }

    fn source_text(&self) -> Vec<&str> {
        SOURCE_KEYS
            .iter()
            .filter_map(|key| string_value(&self.raw, key))
            .chain(self.string_leaves())
            .collect()
    }

    fn needs_input_body(&self) -> Option<String> {
        let sources = self.source_text();
        NEEDS_INPUT_BODY_KEYS
            .iter()
            .filter_map(|key| string_value(&self.raw, key))
            .chain(self.string_leaves())
            .find(|value| {
                contains_needs_input_phrase(&normalized(value)) && has_known_source(value, &sources)
            })
            .map(str::to_owned)
    }

    fn needs_input_source_name(&self) -> &'static str {
        let text = normalized(&self.source_text().join(" "));
        if text.contains("codex") {
            "Codex"
        } else if text.contains("openai") {
            "OpenAI"
        } else if text.contains("claude") {
            "Claude Code"
        } else {
            "Agent"
        }
    }

    /// The inbox record for an agent in this workspace that is waiting for input, if any.
    /// `now` is the fallback timestamp in Unix seconds.
    pub fn needs_input_notification(&self, now: i64) -> Option<NotificationRecord> {
        let body = self.needs_input_body()?;
        let source = self.needs_input_source_name();
        let surface_id = [
            "active_surface_id",
            "activeSurfaceId",
            "surface_id",
            "surfaceId",
        ]
        .iter()
        .find_map(|key| string_value(&self.raw, key))
        .map(str::to_owned);
        // Swift looks up `updated_at` in a map whose keys `convertFromSnakeCase` has already
        // renamed to `updatedAt`, so it never finds it. That is a Swift bug; read the
        // renamed key (see "Swift bugs fixed in the port" in docs/porting-map.md).
        let ts = int_value(self.raw.get("ts"))
            .or_else(|| int_value(self.raw.get("updatedAt")))
            .unwrap_or(now);
        Some(NotificationRecord {
            id: self.alert_id(source, &body, surface_id.as_deref()),
            workspace_id: self.id.clone(),
            surface_id,
            title: format!("{source} needs input"),
            subtitle: Some(self.display_name().to_owned()),
            body,
            ts,
            thread_id: workspace_thread_id(&self.id),
        })
    }

    fn alert_id(&self, source: &str, body: &str, surface_id: Option<&str>) -> String {
        let raw = [
            "workspace-alert",
            &self.id,
            surface_id.unwrap_or(""),
            source,
            body,
        ]
        .join("|");
        // Each scalar outside `CharacterSet.alphanumerics` (categories L*, M*, N*) becomes
        // `-`, runs of `-` collapse, the ends are trimmed, and the first 120 Swift
        // `Character`s (grapheme clusters) are kept.
        let mut slug = String::with_capacity(raw.len());
        for c in raw.chars() {
            let c = if is_swift_alphanumeric(c) { c } else { '-' };
            if c == '-' && slug.ends_with('-') {
                continue;
            }
            slug.push(c);
        }
        slug.trim_matches('-')
            .graphemes(true)
            .take(ALERT_ID_CHARS)
            .collect()
    }
}

fn is_swift_alphanumeric(c: char) -> bool {
    matches!(
        c.general_category_group(),
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Mark | GeneralCategoryGroup::Number
    )
}

fn normalized(text: &str) -> String {
    text.to_lowercase().replace(['_', '-'], " ")
}

fn contains_needs_input_phrase(normalized: &str) -> bool {
    NEEDS_INPUT_PHRASES.iter().any(|p| normalized.contains(p))
}

fn has_known_source(value: &str, sources: &[&str]) -> bool {
    let mut text = String::from(value);
    for source in sources {
        text.push(' ');
        text.push_str(source);
    }
    let text = normalized(&text);
    text.contains("claude") || text.contains("codex") || text.contains("openai")
}

/// The `workspaces` array of a `workspace.list` result.
///
/// # Errors
///
/// Fails when `workspaces` is missing or an entry is not an object.
pub fn decode_workspace_list(result: &Value) -> Result<Vec<WorkspacePayload>, RpcCallError> {
    const WHAT: &str = "workspace.list result";
    swift_object(result, WHAT)?
        .get("workspaces")
        .and_then(Value::as_array)
        .ok_or_else(|| decode_error(WHAT))?
        .iter()
        .map(WorkspacePayload::from_value)
        .collect()
}

/// The surfaces of a `surface.list` result, each with `id`, `title` and `index`.
///
/// # Errors
///
/// Fails when the result does not have that shape.
pub fn decode_surface_list(result: &Value) -> Result<Vec<Surface>, RpcCallError> {
    const WHAT: &str = "surface.list result";
    swift_object(result, WHAT)?
        .get("surfaces")
        .and_then(Value::as_array)
        .ok_or_else(|| decode_error(WHAT))?
        .iter()
        .map(|surface| {
            let surface = swift_object(surface, WHAT)?;
            Ok(Surface {
                id: required_string(&surface, "id", WHAT)?,
                title: required_string(&surface, "title", WHAT)?,
                index: required_int(&surface, "index", WHAT)?,
            })
        })
        .collect()
}

/// The new surface's id from a `surface.create` result: `surface_id`, else `id`.
///
/// # Errors
///
/// Fails when neither key is present, or when the one Swift reads is not a string.
pub fn decode_surface_mutation(result: &Value) -> Result<String, RpcCallError> {
    const WHAT: &str = "surface.create result";
    let object = swift_object(result, WHAT)?;
    match optional_string(&object, "surfaceId", WHAT)? {
        Some(id) => Ok(id),
        None => required_string(&object, "id", WHAT),
    }
}

/// The `text` of a `surface.read_text` result.
///
/// # Errors
///
/// Fails when `text` is missing or not a string.
pub fn decode_read_text(result: &Value) -> Result<String, RpcCallError> {
    const WHAT: &str = "surface.read_text result";
    required_string(&swift_object(result, WHAT)?, "text", WHAT)
}

/// Turns `surface.read_text` output into a screen, as Swift's `ReadTextPayload.screen`:
/// one row per `\n` character, empty rows kept, the widest row's character count as the
/// column count, the cursor at the origin.
///
/// Swift splits and counts by `Character`, which is an extended grapheme cluster. So
/// `\r\n` is one character that does not equal `\n` and does not split a row, and a
/// letter with a combining accent counts as one column.
pub fn read_text_screen(text: &str, rev: i64) -> Screen {
    let mut rows = Vec::new();
    let mut row = String::new();
    let mut width = 0usize;
    let mut cols = 0usize;
    for grapheme in text.graphemes(true) {
        if grapheme == "\n" {
            rows.push(std::mem::take(&mut row));
            cols = cols.max(width);
            width = 0;
        } else {
            row.push_str(grapheme);
            width += 1;
        }
    }
    rows.push(row);
    cols = cols.max(width);
    Screen {
        rev,
        rows,
        cols: i64::try_from(cols).unwrap_or(i64::MAX),
        cursor: CursorPos::new(0, 0),
    }
}

/// The `host.battery` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostBatteryPayload {
    /// Whether the Mac reports a battery.
    pub available: bool,
    /// Charge percentage.
    pub percent: Option<i64>,
    /// `charged`, `charging`, `discharging` and so on.
    pub state: Option<String>,
    /// Whether it is charging.
    pub is_charging: Option<bool>,
    /// `AC Power` or `Battery Power`.
    pub power_source: Option<String>,
}

/// Reads a `host.battery` result.
///
/// # Errors
///
/// Fails when `available` is missing or not a boolean, or another key has the wrong type.
pub fn decode_host_battery(result: &Value) -> Result<HostBatteryPayload, RpcCallError> {
    const WHAT: &str = "host.battery result";
    let object = swift_object(result, WHAT)?;
    Ok(HostBatteryPayload {
        available: optional_bool(&object, "available", WHAT)?.ok_or_else(|| decode_error(WHAT))?,
        percent: optional_int(&object, "percent", WHAT)?,
        state: optional_string(&object, "state", WHAT)?,
        is_charging: optional_bool(&object, "isCharging", WHAT)?,
        power_source: optional_string(&object, "powerSource", WHAT)?,
    })
}

/// Swift's `Int` decoding accepts an integral float such as `88.0`.
fn integral_f64(value: f64) -> Option<i64> {
    const BOUND: f64 = 9_223_372_036_854_775_808.0;
    #[allow(clippy::cast_possible_truncation)] // integral and range-checked first
    ((value.fract() == 0.0) && (-BOUND..BOUND).contains(&value)).then_some(value as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn workspace_payload_reads_loose_keys() {
        let payload =
            WorkspacePayload::from_value(&json!({"workspaceId": "w9", "name": "n", "index": "3"}))
                .unwrap();
        assert_eq!(
            payload.model(),
            Workspace {
                id: "w9".into(),
                name: "n".into(),
                index: 3
            }
        );
        let payload = WorkspacePayload::from_value(&json!({"index": 1.7})).unwrap();
        assert_eq!(
            payload.model(),
            Workspace {
                id: "unknown".into(),
                name: "unknown".into(),
                index: 1
            }
        );
        let payload =
            WorkspacePayload::from_value(&json!({"id": "w1", "title": "", "name": "fallback"}))
                .unwrap();
        assert_eq!(payload.model().name, "fallback");
        assert!(WorkspacePayload::from_value(&json!([1])).is_err());
    }

    #[test]
    fn needs_input_alert_requires_a_known_agent() {
        let claude = WorkspacePayload::from_value(&json!({
            "id": "w1",
            "title": "말겨봐",
            "agent": "Claude Code",
            "status": "Claude is waiting for your input",
            "summary": "Claude needs your permission",
            "active_surface_id": "s1",
        }))
        .unwrap();
        let alert = claude.needs_input_notification(100).unwrap();
        assert_eq!(alert.workspace_id, "w1");
        assert_eq!(alert.surface_id.as_deref(), Some("s1"));
        assert_eq!(alert.title, "Claude Code needs input");
        assert_eq!(alert.subtitle.as_deref(), Some("말겨봐"));
        assert_eq!(alert.body, "Claude is waiting for your input");
        assert_eq!(alert.ts, 100);
        assert_eq!(alert.thread_id, "workspace-w1");
        assert!(
            alert
                .id
                .starts_with("workspace-alert-w1-s1-Claude-Code-Claude-is-waiting")
        );

        let billing = WorkspacePayload::from_value(&json!({
            "id": "w2", "source": "billing", "message": "approval required"
        }))
        .unwrap();
        assert_eq!(billing.needs_input_notification(0), None);

        let codex = WorkspacePayload::from_value(&json!({
            "id": "w3", "app": "codex-cli", "state": "needs_input", "updated_at": "77"
        }))
        .unwrap();
        let alert = codex.needs_input_notification(0).unwrap();
        assert_eq!(alert.title, "Codex needs input");
        assert_eq!(alert.ts, 77);
    }

    #[test]
    fn alert_ids_are_slugged_and_capped() {
        let payload = WorkspacePayload::from_value(&json!({
            "id": "w1", "agent": "claude", "status": format!("needs input {}", "x".repeat(300))
        }))
        .unwrap();
        let id = payload.needs_input_notification(0).unwrap().id;
        assert_eq!(id.chars().count(), 120);
        assert!(!id.contains("--"));
        assert!(!id.starts_with('-'));

        // Combining marks are alphanumeric to Swift and stay in the slug.
        let payload = WorkspacePayload::from_value(&json!({
            "id": "w\u{301}", "agent": "claude", "status": "needs input"
        }))
        .unwrap();
        assert!(
            payload
                .needs_input_notification(0)
                .unwrap()
                .id
                .starts_with("workspace-alert-w\u{301}-")
        );
    }

    #[test]
    fn surface_payloads_decode() {
        let shell = |index| Surface {
            id: "s1".into(),
            title: "shell".into(),
            index,
        };
        let one =
            |index: Value| json!({"surfaces": [{"id": "s1", "title": "shell", "index": index}]});
        assert_eq!(
            decode_surface_list(&one(json!(2.0))).unwrap(),
            vec![shell(2)]
        );
        assert!(decode_surface_list(&json!({})).is_err());
        assert!(decode_surface_list(&one(json!(1.5))).is_err());
        assert!(decode_surface_list(&one(json!("1"))).is_err());
        let mutation = |v: Value| decode_surface_mutation(&v);
        assert_eq!(mutation(json!({"surface_id": "s2"})).unwrap(), "s2");
        assert_eq!(mutation(json!({"surfaceId": "s4"})).unwrap(), "s4");
        assert_eq!(mutation(json!({"id": "s3"})).unwrap(), "s3");
        assert_eq!(
            mutation(json!({"surface_id": null, "id": "s5"})).unwrap(),
            "s5"
        );
        // Swift's decodeIfPresent throws on a present non-string instead of falling back.
        assert!(mutation(json!({"surface_id": 7, "id": "s6"})).is_err());
        assert!(mutation(json!({})).is_err());
    }

    #[test]
    fn read_text_keeps_empty_rows() {
        let screen = read_text_screen("a\n\nwide row", 4);
        assert_eq!(screen.rows, ["a", "", "wide row"]);
        assert_eq!(screen.cols, 8);
        assert_eq!(screen.rev, 4);
        assert_eq!(read_text_screen("", 1).rows, [""]);
        assert_eq!(read_text_screen("a\n", 1).rows, ["a", ""]);
        // CRLF is one Swift Character, so it does not split; e + combining acute is one column.
        let crlf = read_text_screen("a\r\nb\ne\u{301}x", 1);
        assert_eq!(crlf.rows, ["a\r\nb", "e\u{301}x"]);
        assert_eq!(crlf.cols, 3);
    }

    #[test]
    fn host_battery_decodes_snake_case() {
        let payload = decode_host_battery(&json!({
            "available": true, "percent": 88.0, "state": "charged", "is_charging": true,
            "power_source": "AC Power"
        }))
        .unwrap();
        assert_eq!(payload.percent, Some(88));
        assert_eq!(payload.is_charging, Some(true));
        assert!(decode_host_battery(&json!({"percent": 1})).is_err());
        assert!(decode_host_battery(&json!({"available": true, "percent": 1.5})).is_err());
        assert!(decode_host_battery(&json!({"available": 1})).is_err());
        let camel = decode_host_battery(
            &json!({"available": true, "isCharging": false, "powerSource": "Battery Power"}),
        )
        .unwrap();
        assert_eq!(camel.is_charging, Some(false));
        assert_eq!(camel.power_source.as_deref(), Some("Battery Power"));
    }

    #[test]
    fn a_key_already_in_swift_form_wins_over_one_renamed_to_it() {
        // `surfaceId` sorts before `surface_id` but after `Surface_id`, so both orders run.
        for (exact, renamed) in [("surfaceId", "surface_id"), ("surfaceId", "Surface_id")] {
            let object = json!({ exact: "exact", renamed: "renamed" });
            let out = swift_keys(object.as_object().unwrap());
            assert_eq!(out[exact], "exact", "{exact} vs {renamed}");
        }
        // Two renamed keys: the one that sorts first wins, every time.
        let object = json!({"surface_id": "b", "surface__id": "a"});
        assert_eq!(swift_keys(object.as_object().unwrap())["surfaceId"], "a");
    }

    #[test]
    fn swift_key_matches_convert_from_snake_case() {
        for (input, expected) in [
            ("is_charging", "isCharging"),
            ("isCharging", "isCharging"),
            ("IS_CHARGING", "isCharging"),
            ("power__source", "powerSource"),
            ("_leading_under", "_leadingUnder"),
            ("trailing_under__", "trailingUnder__"),
            ("__", "__"),
            ("", ""),
            ("Single", "Single"),
            ("a_bC_dE", "aBcDe"),
        ] {
            assert_eq!(swift_key(input), expected, "{input}");
        }
    }

    #[test]
    fn workspace_keys_are_renamed_before_lookup() {
        // `Agent_Status` renames to `agentStatus`, which Swift checks.
        let payload = WorkspacePayload::from_value(&json!({
            "workspace_id": "w7", "Agent_Status": "Claude needs your approval"
        }))
        .unwrap();
        assert_eq!(payload.id, "w7");
        assert_eq!(
            payload.needs_input_notification(0).unwrap().body,
            "Claude needs your approval"
        );
    }

    #[test]
    fn needs_input_alert_reads_updated_at() {
        // Swift bug fixed: Swift never sees `updated_at` after convertFromSnakeCase.
        let payload = WorkspacePayload::from_value(&json!({
            "id": "w1", "agent": "claude", "status": "needs input", "updated_at": 1234
        }))
        .unwrap();
        assert_eq!(payload.needs_input_notification(99).unwrap().ts, 1234);
    }
}
