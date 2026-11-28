//! Lenient readers for loosely typed relay payloads.
//!
//! cmux passes some payloads through from its own hooks, so their fields arrive with mixed
//! types and key conventions. The iOS app reads them with small helpers in
//! `InboxNotification.swift` and `RPCDecoding.swift`; these are their Rust ports, shared by
//! [`crate::inbox`] and the client's payload decoders.

use serde_json::{Map, Value};

/// The value under `key` when it is a non-empty string.
pub fn string_value<'v>(payload: &'v Map<String, Value>, key: &str) -> Option<&'v str> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// Reads an integer the way Swift's `JSONValue` helpers do.
///
/// Integers pass through, floats are truncated toward zero, and decimal strings are parsed.
/// A float outside the `i64` range is `None` where Swift traps.
pub fn int_value(value: Option<&Value>) -> Option<i64> {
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

/// Appends every non-empty string leaf under `value`, depth first.
///
/// Object members are visited in the map's order. Swift visits dictionary values in an
/// unspecified order, so callers must not depend on the order of the leaves.
pub fn append_string_leaves<'v>(value: &'v Value, out: &mut Vec<&'v str>) {
    match value {
        Value::String(s) if !s.is_empty() => out.push(s),
        Value::Array(items) => items.iter().for_each(|v| append_string_leaves(v, out)),
        Value::Object(map) => map.values().for_each(|v| append_string_leaves(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn string_value_skips_empty_and_non_strings() {
        let map = json!({"a": "x", "b": "", "c": 3})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(string_value(&map, "a"), Some("x"));
        assert_eq!(string_value(&map, "b"), None);
        assert_eq!(string_value(&map, "c"), None);
        assert_eq!(string_value(&map, "missing"), None);
    }

    #[test]
    fn int_value_reads_ints_floats_and_strings() {
        assert_eq!(int_value(Some(&json!(7))), Some(7));
        assert_eq!(int_value(Some(&json!(7.9))), Some(7));
        assert_eq!(int_value(Some(&json!(-7.9))), Some(-7));
        assert_eq!(int_value(Some(&json!("42"))), Some(42));
        assert_eq!(int_value(Some(&json!("4.2"))), None);
        assert_eq!(int_value(Some(&json!(1e300))), None);
        assert_eq!(int_value(Some(&json!(true))), None);
        assert_eq!(int_value(None), None);
    }

    #[test]
    fn string_leaves_walk_nested_values() {
        let value = json!({"a": ["x", "", {"b": "y"}], "c": 1});
        let mut out = Vec::new();
        append_string_leaves(&value, &mut out);
        out.sort();
        assert_eq!(out, ["x", "y"]);
    }
}
