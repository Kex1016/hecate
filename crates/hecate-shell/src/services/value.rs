//! Lenient reads of D-Bus values: apps send `x` where the spec says `t`, `as` where it says
//! `s`, `o` for a string. Every service reads through these instead of failing on a type.

use std::collections::HashMap;

use zbus::zvariant::{OwnedValue, Value};

pub type Props = HashMap<String, OwnedValue>;

/// Unwraps nested variants.
fn inner<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(b) => inner(b),
        v => v,
    }
}

pub fn str(v: &Value<'_>) -> Option<String> {
    match inner(v) {
        Value::Str(s) => Some(s.to_string()),
        Value::ObjectPath(p) => Some(p.to_string()),
        Value::Signature(s) => Some(s.to_string()),
        Value::Array(a) => a.iter().find_map(str),
        _ => None,
    }
}

pub fn strs(v: &Value<'_>) -> Vec<String> {
    match inner(v) {
        Value::Array(a) => a.iter().filter_map(str).collect(),
        v => str(v).into_iter().collect(),
    }
}

pub fn i64(v: &Value<'_>) -> Option<i64> {
    Some(match inner(v) {
        Value::U8(n) => *n as i64,
        Value::I16(n) => *n as i64,
        Value::U16(n) => *n as i64,
        Value::I32(n) => *n as i64,
        Value::U32(n) => *n as i64,
        Value::I64(n) => *n,
        Value::U64(n) => (*n).min(i64::MAX as u64) as i64,
        Value::F64(n) => *n as i64,
        _ => return None,
    })
}

pub fn f64(v: &Value<'_>) -> Option<f64> {
    match inner(v) {
        Value::F64(n) => Some(*n),
        v => i64(v).map(|n| n as f64),
    }
}

pub fn bool(v: &Value<'_>) -> Option<bool> {
    match inner(v) {
        Value::Bool(b) => Some(*b),
        v => i64(v).map(|n| n != 0),
    }
}

/// A dict (`a{sv}`) as owned props.
pub fn dict(v: &Value<'_>) -> Props {
    let mut out = Props::new();
    if let Value::Dict(d) = inner(v) {
        for (k, v) in d.iter() {
            if let Some(k) = str(k)
                && let Ok(v) = v.try_clone()
                && let Ok(v) = OwnedValue::try_from(v)
            {
                out.insert(k, v);
            }
        }
    }
    out
}

/// Typed reads from a property map.
pub trait PropsExt {
    fn str(&self, k: &str) -> Option<String>;
    fn strs(&self, k: &str) -> Vec<String>;
    fn i64(&self, k: &str) -> Option<i64>;
    fn f64(&self, k: &str) -> Option<f64>;
    fn bool(&self, k: &str) -> Option<bool>;
    fn dict(&self, k: &str) -> Props;
}

impl PropsExt for Props {
    fn str(&self, k: &str) -> Option<String> {
        self.get(k).and_then(|v| str(v))
    }

    fn strs(&self, k: &str) -> Vec<String> {
        self.get(k).map(|v| strs(v)).unwrap_or_default()
    }

    fn i64(&self, k: &str) -> Option<i64> {
        self.get(k).and_then(|v| i64(v))
    }

    fn f64(&self, k: &str) -> Option<f64> {
        self.get(k).and_then(|v| f64(v))
    }

    fn bool(&self, k: &str) -> Option<bool> {
        self.get(k).and_then(|v| bool(v))
    }

    fn dict(&self, k: &str) -> Props {
        self.get(k).map(|v| dict(v)).unwrap_or_default()
    }
}

/// Owned props from `PropertiesChanged`'s borrowed map.
pub fn owned(changed: &HashMap<&str, Value<'_>>) -> Props {
    changed
        .iter()
        .filter_map(|(k, v)| Some((k.to_string(), OwnedValue::try_from(v.try_clone().ok()?).ok()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_reads() {
        assert_eq!(i64(&Value::U64(5)), Some(5));
        assert_eq!(i64(&Value::I32(-3)), Some(-3));
        assert_eq!(bool(&Value::U32(1)), Some(true));
        assert_eq!(str(&Value::from(vec!["a", "b"])), Some("a".into()));
        assert_eq!(strs(&Value::from("x")), vec!["x".to_string()]);
        assert_eq!(f64(&Value::I64(2)), Some(2.0));
        let nested = Value::Value(Box::new(Value::from("deep")));
        assert_eq!(str(&nested), Some("deep".into()));
    }
}
