//! Canonical JSON and hashing helpers.
//!
//! [`canonical_json`] reproduces the exact byte sequence Python produces with
//! `json.dumps(payload, sort_keys=True, separators=(",", ":"))` (the default
//! `ensure_ascii=True` included), so bundle checksums computed by the Python
//! and Rust implementations agree for the same payload. Matching Python means:
//!
//! - object keys sorted, no insignificant whitespace;
//! - non-ASCII characters escaped as `\uXXXX` (surrogate pairs above the BMP);
//! - floats rendered with Python's `repr` rules (fixed notation for decimal
//!   exponents in `[-4, 16)`, scientific otherwise, at least two exponent
//!   digits, and a trailing `.0` for integral values).

use std::fmt::Write as _;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Serialize a JSON value exactly as Python's canonical `json.dumps` would.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_value(value, &mut out);
    out
}

/// SHA-256 of `bytes` as lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn write_value(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => {
            if number.is_f64() {
                out.push_str(&python_float_repr(number.as_f64().unwrap_or(0.0)));
            } else {
                out.push_str(&number.to_string());
            }
        }
        Value::String(text) => write_json_string(text, out),
        Value::Array(entries) => {
            out.push('[');
            for (index, entry) in entries.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_value(entry, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_value(&map[key], out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ch if (' '..='~').contains(&ch) => out.push(ch),
            ch => {
                let code = ch as u32;
                if code <= 0xFFFF {
                    let _ = write!(out, "\\u{code:04x}");
                } else {
                    let offset = code - 0x1_0000;
                    let high = 0xD800 + (offset >> 10);
                    let low = 0xDC00 + (offset & 0x3FF);
                    let _ = write!(out, "\\u{high:04x}\\u{low:04x}");
                }
            }
        }
    }
    out.push('"');
}

/// Render a finite float exactly like Python's `repr(float)`.
pub fn python_float_repr(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".to_owned()
        } else {
            "0.0".to_owned()
        };
    }
    let negative = value.is_sign_negative();
    let magnitude = value.abs();
    let shortest = serde_json::to_string(&magnitude).unwrap_or_else(|_| magnitude.to_string());
    let (mantissa, exponent) = match shortest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().unwrap_or(0)),
        None => (shortest.as_str(), 0),
    };
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let raw_digits = format!("{int_part}{frac_part}");
    let digits = raw_digits.trim_start_matches('0');
    let exp10 = exponent - frac_part.len() as i32;
    let mut rendered = String::new();
    if !digits.is_empty() {
        let len = digits.len() as i32;
        let scientific_exp = exp10 + len - 1;
        if (-4..16).contains(&scientific_exp) {
            let point = len + exp10;
            if point <= 0 {
                rendered.push_str("0.");
                for _ in 0..(-point) {
                    rendered.push('0');
                }
                rendered.push_str(digits);
            } else if point >= len {
                rendered.push_str(digits);
                for _ in 0..(point - len) {
                    rendered.push('0');
                }
                rendered.push_str(".0");
            } else {
                let (whole, fraction) = digits.split_at(point as usize);
                rendered.push_str(whole);
                rendered.push('.');
                rendered.push_str(fraction);
            }
        } else {
            rendered.push_str(&digits[..1]);
            if digits.len() > 1 {
                rendered.push('.');
                rendered.push_str(&digits[1..]);
            }
            let sign = if scientific_exp < 0 { '-' } else { '+' };
            let _ = write!(rendered, "e{sign}{:02}", scientific_exp.unsigned_abs());
        }
    }
    if negative {
        rendered.insert(0, '-');
    }
    rendered
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn python_float_repr_matches_reference_values() {
        // Reference values produced by CPython 3.x `repr(float)`.
        let cases: &[(f64, &str)] = &[
            (1.0, "1.0"),
            (-1.0, "-1.0"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (0.5, "0.5"),
            (123.456, "123.456"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (0.00000123, "1.23e-06"),
            (10_000_000_000_000_000.0, "1e+16"),
            (1_000_000_000_000_000.0, "1000000000000000.0"),
            (1e20, "1e+20"),
            (1.5e20, "1.5e+20"),
            (1.2345e-7, "1.2345e-07"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
        ];
        for (value, expected) in cases {
            assert_eq!(&python_float_repr(*value), expected, "value {value}");
        }
    }

    #[test]
    fn canonical_json_sorts_keys_and_formats_numbers() {
        let value = json!({
            "b": 1,
            "a": [1.0, 0.0001, 0.00001, 1e16, 2],
            "nested": {"z": null, "y": true}
        });
        assert_eq!(
            canonical_json(&value),
            r#"{"a":[1.0,0.0001,1e-05,1e+16,2],"b":1,"nested":{"y":true,"z":null}}"#
        );
    }

    #[test]
    fn canonical_json_escapes_like_python_ensure_ascii() {
        let value = json!("café 😀 \n\t\"quoted\" \\");
        assert_eq!(
            canonical_json(&value),
            r#""caf\u00e9 \ud83d\ude00 \n\t\"quoted\" \\""#
        );
    }

    #[test]
    fn canonical_json_is_compact() {
        let value = json!([1, 2, {"a": "b"}]);
        assert_eq!(canonical_json(&value), r#"[1,2,{"a":"b"}]"#);
    }

    #[test]
    fn sha256_hex_matches_known_digest() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(b"").len(), 64);
    }
}
