//! Typed JSON accessor helpers for `serde_json::Map<String, Value>` records.
//!
//! Reduces repetitive `.get(k).and_then(|v| v.as_str())` boilerplate across
//! `fold`, `audit`, `projection`, `search`, and `wasm`.

use serde_json::{Map, Value};

/// Convenience accessor trait for JSON object records (`Map<String, Value>`).
pub trait RecordExt {
    /// Returns the string value for `key`, or `default` if missing or not a string.
    fn str_or<'a>(&'a self, key: &str, default: &'a str) -> &'a str;

    /// Returns `Some(&str)` if `key` is present and is a JSON string.
    fn opt_str(&self, key: &str) -> Option<&str>;

    /// Returns `Some(f64)` if `key` is present and is a JSON number.
    fn opt_f64(&self, key: &str) -> Option<f64>;

    /// Returns `Some(bool)` or `default` if `key` is missing or not a boolean.
    fn bool_or(&self, key: &str, default: bool) -> bool;

    /// Collects all string elements from a JSON array at `key` (empty vec if missing/non-array).
    fn str_vec(&self, key: &str) -> Vec<String>;

    /// Returns `Some(&Map<String, Value>)` if `key` is present and is a JSON object.
    fn opt_obj(&self, key: &str) -> Option<&Map<String, Value>>;
}

impl RecordExt for Map<String, Value> {
    #[inline]
    fn str_or<'a>(&'a self, key: &str, default: &'a str) -> &'a str {
        self.get(key).and_then(Value::as_str).unwrap_or(default)
    }

    #[inline]
    fn opt_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Value::as_str)
    }

    #[inline]
    fn opt_f64(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }

    #[inline]
    fn bool_or(&self, key: &str, default: bool) -> bool {
        self.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    #[inline]
    fn str_vec(&self, key: &str) -> Vec<String> {
        self.get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    #[inline]
    fn opt_obj(&self, key: &str) -> Option<&Map<String, Value>> {
        self.get(key).and_then(Value::as_object)
    }
}

#[cfg(test)]
mod tests {
    use super::RecordExt;
    use serde_json::json;

    #[test]
    fn record_ext_extracts_typed_fields_with_defaults() {
        let val = json!({
            "id": "n1",
            "title": "Hello",
            "confidence": 0.85,
            "pinned": true,
            "tags": ["alpha", 42, "beta"],
            "meta": {"source": "unit-test"},
        });
        let map = val.as_object().unwrap();

        assert_eq!(map.str_or("id", "fallback"), "n1");
        assert_eq!(map.str_or("missing", "fallback"), "fallback");
        assert_eq!(map.opt_str("title"), Some("Hello"));
        assert_eq!(map.opt_str("confidence"), None);
        assert_eq!(map.opt_f64("confidence"), Some(0.85));
        assert_eq!(map.opt_f64("title"), None);
        assert!(map.bool_or("pinned", false));
        assert!(!map.bool_or("missing_flag", false));
        assert_eq!(map.str_vec("tags"), vec!["alpha", "beta"]);
        assert!(map.str_vec("missing_tags").is_empty());
        assert_eq!(
            map.opt_obj("meta").and_then(|m| m.opt_str("source")),
            Some("unit-test")
        );
        assert!(map.opt_obj("tags").is_none());
    }
}
