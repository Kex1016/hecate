//! Steam's text VDF (KeyValues: `libraryfolders.vdf`, `appmanifest_*.acf`, `localconfig.vdf`)
//! and binary VDF (`shortcuts.vdf`), into one tree.
//!
//! Both parsers are forgiving: a truncated file gives what was read up to there, and `None`
//! only when there is nothing usable at all. Keys are looked up case-insensitively everywhere,
//! because Steam writes `LastPlayed`, `lastplayed` and `Apps`/`apps` as it pleases.

/// One value of the tree.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    /// A binary int32 (read as unsigned, as Steam's app ids are) or uint64/int64.
    Num(u64),
    Float(f32),
    /// Keys in file order; a key may repeat.
    Map(Vec<(String, Value)>),
}

impl Value {
    /// The first child called `key`, whatever its case.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    /// Follow `keys` down through nested maps.
    pub fn path(&self, keys: &[&str]) -> Option<&Value> {
        keys.iter().try_fold(self, |v, k| v.get(k))
    }

    /// The children, empty for anything but a map.
    pub fn entries(&self) -> &[(String, Value)] {
        match self {
            Value::Map(m) => m,
            _ => &[],
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A number, from a binary int or a string of digits.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    /// Shorthand: `get(key)` as a string.
    pub fn str_of(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str()
    }

    /// Shorthand: `get(key)` as a number.
    pub fn num_of(&self, key: &str) -> Option<u64> {
        self.get(key)?.as_u64()
    }
}

// ---- text ----

#[derive(Debug, PartialEq)]
enum Tok {
    Str(String),
    Open,
    Close,
}

fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut it = text.chars().peekable();
    while let Some(&c) = it.peek() {
        match c {
            c if c.is_whitespace() || c == '\u{feff}' => {
                it.next();
            }
            '/' => {
                it.next();
                if it.peek() == Some(&'/') {
                    for c in it.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                } else {
                    // a lone slash starts an unquoted word
                    let mut s = String::from("/");
                    word(&mut it, &mut s);
                    out.push(Tok::Str(s));
                }
            }
            '{' => {
                it.next();
                out.push(Tok::Open);
            }
            '}' => {
                it.next();
                out.push(Tok::Close);
            }
            '"' => {
                it.next();
                let mut s = String::new();
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => match it.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some('\\') => s.push('\\'),
                            Some('"') => s.push('"'),
                            // unknown escape: keep it as written
                            Some(o) => {
                                s.push('\\');
                                s.push(o);
                            }
                            None => break,
                        },
                        c => s.push(c),
                    }
                }
                out.push(Tok::Str(s));
            }
            _ => {
                let mut s = String::new();
                word(&mut it, &mut s);
                // `[$WIN32]`, `[!$X360]`: a platform conditional, not a key or a value
                if !(s.starts_with("[$") || s.starts_with("[!$")) {
                    out.push(Tok::Str(s));
                }
            }
        }
    }
    out
}

/// An unquoted word: up to whitespace, a quote or a brace.
fn word(it: &mut std::iter::Peekable<std::str::Chars<'_>>, s: &mut String) {
    while let Some(&c) = it.peek() {
        if c.is_whitespace() || matches!(c, '"' | '{' | '}') {
            break;
        }
        s.push(c);
        it.next();
    }
}

/// Parse text VDF. The result is a map of the file's top-level keys.
pub fn parse_text(text: &str) -> Option<Value> {
    let toks = tokens(text);
    let mut pos = 0;
    let map = text_map(&toks, &mut pos, 0);
    (!map.is_empty()).then_some(Value::Map(map))
}

fn text_map(toks: &[Tok], pos: &mut usize, depth: usize) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    while let Some(tok) = toks.get(*pos) {
        *pos += 1;
        let key = match tok {
            Tok::Str(k) => k.clone(),
            Tok::Close => return out,
            Tok::Open => continue,
        };
        match toks.get(*pos) {
            Some(Tok::Str(v)) => {
                *pos += 1;
                out.push((key, Value::Str(v.clone())));
            }
            Some(Tok::Open) if depth < 64 => {
                *pos += 1;
                let inner = text_map(toks, pos, depth + 1);
                out.push((key, Value::Map(inner)));
            }
            _ => {}
        }
    }
    out
}

// ---- binary ----

/// Parse binary VDF (`shortcuts.vdf`): `0x00` opens a map under a name, `0x01` is a string,
/// `0x02` an int32, `0x03` a float, `0x07` a uint64, `0x0a` an int64, `0x08` closes a map.
/// The result is a map of the file's top-level keys.
pub fn parse_binary(bytes: &[u8]) -> Option<Value> {
    let mut pos = 0;
    let map = binary_map(bytes, &mut pos, 0);
    (!map.is_empty()).then_some(Value::Map(map))
}

fn cstr(b: &[u8], pos: &mut usize) -> Option<String> {
    let rest = b.get(*pos..)?;
    let end = rest.iter().position(|&c| c == 0)?;
    *pos += end + 1;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

fn take<const N: usize>(b: &[u8], pos: &mut usize) -> Option<[u8; N]> {
    let a: [u8; N] = b.get(*pos..*pos + N)?.try_into().ok()?;
    *pos += N;
    Some(a)
}

fn binary_map(b: &[u8], pos: &mut usize, depth: usize) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    while let Some(&kind) = b.get(*pos) {
        *pos += 1;
        if kind == 0x08 {
            return out;
        }
        let Some(key) = cstr(b, pos) else {
            return out;
        };
        let value = match kind {
            0x00 if depth < 64 => Value::Map(binary_map(b, pos, depth + 1)),
            0x01 => match cstr(b, pos) {
                Some(s) => Value::Str(s),
                None => return out,
            },
            0x02 | 0x04 | 0x06 => match take::<4>(b, pos) {
                Some(n) => Value::Num(u32::from_le_bytes(n) as u64),
                None => return out,
            },
            0x03 => match take::<4>(b, pos) {
                Some(n) => Value::Float(f32::from_le_bytes(n)),
                None => return out,
            },
            0x07 | 0x0a => match take::<8>(b, pos) {
                Some(n) => Value::Num(u64::from_le_bytes(n)),
                None => return out,
            },
            // a wide string or something we don't know: the rest can't be trusted
            _ => return out,
        };
        out.push((key, value));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_quotes_nesting_and_case() {
        let v = parse_text(
            r#"
            "AppState"
            {
                "appid"     "440"
                "Name"      "Team Fortress 2"
                "UserConfig" { "language" "english" }
            }
            "#,
        )
        .unwrap();
        assert_eq!(v.path(&["appstate", "APPID"]).and_then(Value::as_u64), Some(440));
        assert_eq!(
            v.path(&["AppState", "name"]).and_then(Value::as_str),
            Some("Team Fortress 2")
        );
        assert_eq!(
            v.path(&["AppState", "userconfig", "language"])
                .and_then(Value::as_str),
            Some("english")
        );
        assert!(v.path(&["AppState", "nothing"]).is_none());
    }

    #[test]
    fn text_escapes() {
        let v = parse_text(r#""k" "C:\\Games\\a \"b\"\nline" "t" "x\ty" "u" "a\qb""#).unwrap();
        assert_eq!(v.str_of("k"), Some("C:\\Games\\a \"b\"\nline"));
        assert_eq!(v.str_of("t"), Some("x\ty"));
        assert_eq!(v.str_of("u"), Some("a\\qb"));
    }

    #[test]
    fn text_comments_and_conditionals() {
        let v = parse_text(
            "// a comment\n\"root\" // trailing\n{\n  \"a\" \"1\" [$WIN32]\n  \"b\" \"2\" // two\n  \"c\" { \"d\" \"3\" } [!$X360]\n}\n",
        )
        .unwrap();
        assert_eq!(v.path(&["root", "a"]).and_then(Value::as_u64), Some(1));
        assert_eq!(v.path(&["root", "b"]).and_then(Value::as_u64), Some(2));
        assert_eq!(v.path(&["root", "c", "d"]).and_then(Value::as_u64), Some(3));
        // a `//` inside a quoted string is not a comment
        let v = parse_text(r#""u" "http://x/y""#).unwrap();
        assert_eq!(v.str_of("u"), Some("http://x/y"));
    }

    #[test]
    fn text_unquoted_words_and_repeats() {
        let v = parse_text("a 1\nb { c 2 }\na 3").unwrap();
        assert_eq!(v.str_of("a"), Some("1"));
        assert_eq!(v.entries().iter().filter(|(k, _)| k == "a").count(), 2);
        assert_eq!(v.path(&["b", "c"]).and_then(Value::as_u64), Some(2));
    }

    #[test]
    fn text_truncated_and_empty() {
        assert!(parse_text("").is_none());
        assert!(parse_text("// only a comment").is_none());
        let v = parse_text(r#""a" { "b" "1" "c" { "d" "#).unwrap();
        assert_eq!(v.path(&["a", "b"]).and_then(Value::as_u64), Some(1));
    }

    fn bin_str(out: &mut Vec<u8>, key: &str, val: &str) {
        out.push(0x01);
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        out.extend_from_slice(val.as_bytes());
        out.push(0);
    }

    #[test]
    fn binary_all_kinds() {
        let mut b = vec![0x00];
        b.extend_from_slice(b"shortcuts\0");
        b.push(0x00);
        b.extend_from_slice(b"0\0");
        b.push(0x02);
        b.extend_from_slice(b"appid\0");
        b.extend_from_slice(&(-1_234_567_i32).to_le_bytes());
        bin_str(&mut b, "AppName", "Some Game");
        b.push(0x07);
        b.extend_from_slice(b"big\0");
        b.extend_from_slice(&0x0123_4567_89ab_cdef_u64.to_le_bytes());
        b.push(0x03);
        b.extend_from_slice(b"f\0");
        b.extend_from_slice(&1.5_f32.to_le_bytes());
        b.push(0x00);
        b.extend_from_slice(b"tags\0");
        bin_str(&mut b, "0", "fav");
        b.push(0x08); // tags
        b.push(0x08); // entry 0
        b.push(0x08); // shortcuts
        b.push(0x08); // root
        let v = parse_binary(&b).unwrap();
        let e = v.path(&["shortcuts", "0"]).unwrap();
        // int32 is read unsigned, as Steam's shortcut app ids are
        assert_eq!(e.num_of("appid"), Some((-1_234_567_i32) as u32 as u64));
        assert_eq!(e.str_of("appname"), Some("Some Game"));
        assert_eq!(e.num_of("big"), Some(0x0123_4567_89ab_cdef));
        assert_eq!(e.get("f"), Some(&Value::Float(1.5)));
        assert_eq!(e.path(&["tags", "0"]).and_then(Value::as_str), Some("fav"));
    }

    #[test]
    fn binary_truncated_and_garbage() {
        assert!(parse_binary(&[]).is_none());
        assert!(parse_binary(&[0x09, b'x', 0]).is_none());
        let mut b = vec![0x00];
        b.extend_from_slice(b"shortcuts\0");
        bin_str(&mut b, "a", "ok");
        // cut in the middle of the next string
        b.push(0x01);
        b.extend_from_slice(b"b\0cut");
        let v = parse_binary(&b).unwrap();
        assert_eq!(v.path(&["shortcuts", "a"]).and_then(Value::as_str), Some("ok"));
        assert!(v.path(&["shortcuts", "b"]).is_none());
    }
}
