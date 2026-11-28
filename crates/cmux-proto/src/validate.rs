//! Field access helpers that reproduce Swift `Decodable` semantics for validated types.
//!
//! The Swift contract types distinguish a missing key (`c.contains(key) == false`) from a
//! present key whose value has the wrong type or fails a check. These helpers expose the same
//! distinction over a `serde_json` object.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value};

use crate::error::RemoteProtocolError;

/// A borrowed JSON object being validated.
pub(crate) struct Fields<'a>(&'a Map<String, Value>);

impl<'a> Fields<'a> {
    /// Borrows `value` as an object, or fails with [`RemoteProtocolError::NotAnObject`].
    pub(crate) fn of(value: &'a Value) -> Result<Self, RemoteProtocolError> {
        value
            .as_object()
            .map(Fields)
            .ok_or(RemoteProtocolError::NotAnObject)
    }

    /// Whether the key is present at all (Swift `contains`), including an explicit `null`.
    pub(crate) fn contains(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// The value as a string, when present and a JSON string.
    pub(crate) fn string(&self, key: &str) -> Option<&'a str> {
        self.0.get(key).and_then(Value::as_str)
    }

    /// The value as an integer, when present and integral (Swift `Int` decoding).
    pub(crate) fn int(&self, key: &str) -> Option<i64> {
        self.0.get(key).and_then(as_int)
    }

    /// The value as a boolean, when present and a JSON boolean.
    pub(crate) fn bool(&self, key: &str) -> Option<bool> {
        self.0.get(key).and_then(Value::as_bool)
    }
}

/// Converts a JSON number to `i64` the way Swift's `JSONDecoder` decodes `Int`: integers in
/// range pass, integral floats in range pass, anything else fails.
pub(crate) fn as_int(value: &Value) -> Option<i64> {
    let number = value.as_number()?;
    if let Some(i) = number.as_i64() {
        return Some(i);
    }
    if number.is_u64() {
        // Larger than i64::MAX.
        return None;
    }
    let f = number.as_f64()?;
    // `i64::MAX as f64` rounds up to 2^63, so the upper bound must be exclusive.
    const BOUND: f64 = 9_223_372_036_854_775_808.0;
    if f.fract() == 0.0 && (-BOUND..BOUND).contains(&f) {
        // Exact: integral and inside the i64 range.
        #[allow(clippy::cast_possible_truncation)]
        Some(f as i64)
    } else {
        None
    }
}

/// Decodes canonical padded base64, the way the Swift contract checks it: the string must
/// decode, and re-encoding the bytes must reproduce the string exactly.
pub(crate) fn decode_canonical_base64(text: &str) -> Option<Vec<u8>> {
    let bytes = STANDARD.decode(text).ok()?;
    (STANDARD.encode(&bytes) == text).then_some(bytes)
}

/// Encodes bytes as canonical padded base64.
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn as_int_matches_swift_int_decoding() {
        assert_eq!(as_int(&json!(5)), Some(5));
        assert_eq!(as_int(&json!(-5)), Some(-5));
        assert_eq!(as_int(&json!(5.0)), Some(5));
        assert_eq!(as_int(&json!(5.5)), None);
        assert_eq!(as_int(&json!(u64::MAX)), None);
        assert_eq!(as_int(&json!(1e300)), None);
        assert_eq!(as_int(&json!("5")), None);
        assert_eq!(as_int(&json!(null)), None);
    }

    #[test]
    fn canonical_base64_rejects_non_canonical_forms() {
        assert_eq!(decode_canonical_base64("aGVsbG8="), Some(b"hello".to_vec()));
        assert_eq!(decode_canonical_base64(""), Some(Vec::new()));
        assert_eq!(decode_canonical_base64("aGVsbG8"), None, "missing padding");
        assert_eq!(
            decode_canonical_base64("aGVsbG9="),
            None,
            "non-zero trailing bits"
        );
        assert_eq!(decode_canonical_base64("aGVs bG8="), None, "whitespace");
        assert_eq!(
            decode_canonical_base64("aGVsbG8=\n"),
            None,
            "trailing newline"
        );
    }

    #[test]
    fn as_int_range_boundaries() {
        // i64 integers pass at both ends.
        assert_eq!(as_int(&json!(i64::MAX)), Some(i64::MAX));
        assert_eq!(as_int(&json!(i64::MIN)), Some(i64::MIN));
        // Floats: -2^63 is exact and inside; 2^63 is the first value outside.
        assert_eq!(
            as_int(&json!(-9_223_372_036_854_775_808.0_f64)),
            Some(i64::MIN)
        );
        assert_eq!(as_int(&json!(9_223_372_036_854_775_808.0_f64)), None);
        // The largest f64 below 2^63, and the next one below -2^63.
        assert_eq!(
            as_int(&json!(9_223_372_036_854_774_784.0_f64)),
            Some(9_223_372_036_854_774_784)
        );
        assert_eq!(as_int(&json!(-9_223_372_036_854_777_856.0_f64)), None);
        // Integral floats pass, fractions and other types do not.
        assert_eq!(as_int(&json!(1e2)), Some(100));
        assert_eq!(as_int(&json!(-0.0_f64)), Some(0));
        assert_eq!(as_int(&json!(1.5)), None);
        assert_eq!(as_int(&json!(-1.5)), None);
        assert_eq!(as_int(&json!(true)), None);
        assert_eq!(as_int(&json!([1])), None);
        // u64 values above i64::MAX never pass.
        assert_eq!(as_int(&json!(9_223_372_036_854_775_808_u64)), None);
    }

    #[test]
    fn fields_distinguish_null_from_missing() {
        let value = json!({"s": "x", "n": null, "i": 5, "b": true});
        let f = Fields::of(&value).unwrap();
        assert!(f.contains("n"), "an explicit null is present");
        assert!(!f.contains("absent"));
        assert_eq!(f.string("n"), None);
        assert_eq!(f.int("n"), None);
        assert_eq!(f.bool("n"), None);
        assert_eq!(f.string("s"), Some("x"));
        assert_eq!(f.int("i"), Some(5));
        assert_eq!(f.bool("b"), Some(true));
        assert_eq!(f.string("i"), None);
        assert_eq!(f.bool("s"), None);
        assert!(matches!(
            Fields::of(&json!([1])),
            Err(RemoteProtocolError::NotAnObject)
        ));
    }
}
