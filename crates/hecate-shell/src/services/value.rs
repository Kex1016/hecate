//! Lenient reads of D-Bus values: apps send `x` where the spec says `t`, `as` where it says
//! `s`, `o` for a string. Every service reads through these instead of failing on a type.

use std::collections::HashMap;

use serde::de::{IgnoredAny, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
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

/// A variant from a program that may put anything in it, read without [`Value`]'s cost: a byte
/// there is a whole `Value`, so a picture of 8 MB became half a gigabyte. What has no place here
/// is stepped over and not kept.
#[derive(Debug, Clone, Default)]
pub enum Lean {
    #[default]
    Nothing,
    /// A number, a switch or a text.
    One(OwnedValue),
    Texts(Vec<String>),
    /// `(iiibiiay)`: a notification's picture.
    Picture(Box<Picture>),
    /// `a(iiay)`: a tray icon, by size.
    Icons(Vec<Scaled>),
    /// `(sa(iiay)ss)`: a tray item's tooltip.
    Tooltip(Box<(String, Vec<Scaled>, String, String)>),
}

/// Width, height, row stride, alpha, bits per sample, channels, pixels.
pub type Picture = (i32, i32, i32, bool, i32, i32, Vec<u8>);
/// Width, height, pixels.
pub type Scaled = (i32, i32, Vec<u8>);

impl zbus::zvariant::Type for Lean {
    const SIGNATURE: &'static zbus::zvariant::Signature = &zbus::zvariant::Signature::Variant;
}

impl<'de> Deserialize<'de> for Lean {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Variant;

        impl<'de> Visitor<'de> for Variant {
            type Value = Lean;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a variant")
            }

            // a variant comes as its signature, then its value
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Lean, A::Error> {
                fn next<'de, T: Deserialize<'de>, A: SeqAccess<'de>>(seq: &mut A) -> Result<T, A::Error> {
                    seq.next_element()?
                        .ok_or_else(|| serde::de::Error::custom("a variant without a value"))
                }
                let signature: String = next(&mut seq)?;
                let one = |v: Value<'static>| {
                    OwnedValue::try_from(v)
                        .map(Lean::One)
                        .map_err(serde::de::Error::custom)
                };
                match signature.as_str() {
                    "y" => one(Value::U8(next(&mut seq)?)),
                    "b" => one(Value::Bool(next(&mut seq)?)),
                    "n" => one(Value::I16(next(&mut seq)?)),
                    "q" => one(Value::U16(next(&mut seq)?)),
                    "i" => one(Value::I32(next(&mut seq)?)),
                    "u" => one(Value::U32(next(&mut seq)?)),
                    "x" => one(Value::I64(next(&mut seq)?)),
                    "t" => one(Value::U64(next(&mut seq)?)),
                    "d" => one(Value::F64(next(&mut seq)?)),
                    "s" | "o" | "g" => one(Value::from(next::<String, _>(&mut seq)?)),
                    "v" => next(&mut seq),
                    "as" => Ok(Lean::Texts(next(&mut seq)?)),
                    "(iiibiiay)" => Ok(Lean::Picture(next(&mut seq)?)),
                    "a(iiay)" => Ok(Lean::Icons(next(&mut seq)?)),
                    "(sa(iiay)ss)" => Ok(Lean::Tooltip(next(&mut seq)?)),
                    _ => next::<IgnoredAny, _>(&mut seq).map(|_| Lean::Nothing),
                }
            }
        }

        d.deserialize_any(Variant)
    }
}

/// A map of [`Lean`] variants: an `a{sv}` of somebody's.
pub type LeanProps = HashMap<String, Lean>;

/// The numbers, switches and texts of `all`.
pub fn plain(all: &LeanProps) -> Props {
    all.iter()
        .filter_map(|(k, v)| {
            let v = match v {
                Lean::One(v) => v.try_clone().ok()?,
                Lean::Texts(t) => OwnedValue::try_from(Value::from(t.clone())).ok()?,
                _ => return None,
            };
            Some((k.clone(), v))
        })
        .collect()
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

/// As `Props` read, for a map read leanly.
impl PropsExt for LeanProps {
    fn str(&self, k: &str) -> Option<String> {
        match self.get(k)? {
            Lean::One(v) => str(v),
            Lean::Texts(t) => t.first().cloned(),
            _ => None,
        }
    }

    fn strs(&self, k: &str) -> Vec<String> {
        match self.get(k) {
            Some(Lean::One(v)) => strs(v),
            Some(Lean::Texts(t)) => t.clone(),
            _ => Vec::new(),
        }
    }

    fn i64(&self, k: &str) -> Option<i64> {
        match self.get(k)? {
            Lean::One(v) => i64(v),
            _ => None,
        }
    }

    fn f64(&self, k: &str) -> Option<f64> {
        match self.get(k)? {
            Lean::One(v) => f64(v),
            _ => None,
        }
    }

    fn bool(&self, k: &str) -> Option<bool> {
        match self.get(k)? {
            Lean::One(v) => bool(v),
            _ => None,
        }
    }

    /// Never kept in a lean map.
    fn dict(&self, _: &str) -> Props {
        Props::new()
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
    fn a_variant_is_read_without_its_weight() {
        let picture = (2, 1, 8, true, 8, 4, vec![7u8; 8]);
        let icon = (1, 1, vec![1u8, 2, 3, 4]);
        let sent: HashMap<&str, Value<'_>> = HashMap::from([
            ("n", Value::from(5i32)),
            ("s", Value::from("text")),
            ("list", Value::from(vec!["a", "b"])),
            ("nested", Value::Value(Box::new(Value::from(true)))),
            (
                "picture",
                Value::from(zbus::zvariant::Structure::from(picture.clone())),
            ),
            ("icons", Value::from(vec![icon.clone()])),
            ("tip", Value::from(("name", vec![icon.clone()], "title", "text"))),
            ("bytes", Value::from(vec![0u8; 100_000])),
            ("dict", Value::from(HashMap::from([("k", Value::from(1u8))]))),
            ("last", Value::from(9u32)),
        ]);
        let m = zbus::Message::method_call("/", "M")
            .unwrap()
            .build(&(sent,))
            .unwrap();
        let all: LeanProps = m.body().deserialize().unwrap();
        assert_eq!(all.len(), 10);
        let p = plain(&all);
        assert_eq!((p.i64("n"), p.i64("last")), (Some(5), Some(9)));
        assert_eq!(p.str("s").as_deref(), Some("text"));
        assert_eq!(p.strs("list"), ["a", "b"]);
        assert_eq!(p.bool("nested"), Some(true));
        assert!(matches!(&all["picture"], Lean::Picture(got) if **got == picture));
        assert!(matches!(&all["icons"], Lean::Icons(got) if *got == [icon.clone()]));
        assert!(matches!(&all["tip"], Lean::Tooltip(got) if got.1 == [icon.clone()] && got.3 == "text"));
        assert!(matches!(&all["bytes"], Lean::Nothing));
        assert!(matches!(&all["dict"], Lean::Nothing));
    }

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
