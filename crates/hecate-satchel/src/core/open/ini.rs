//! The INI dialect of `.desktop` and `mimeapps.list` files: `[Group]` headers, `key=value`
//! lines, `#` comments. Parsed into an ordered model so a file that is edited and written back
//! keeps its comments, order and groups it doesn't know.

use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// A blank line or a `#` comment, kept as written.
    Raw(String),
    Entry {
        key: String,
        value: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ini {
    /// Lines before the first group.
    pub preamble: Vec<String>,
    pub groups: Vec<Group>,
}

impl Ini {
    pub fn parse(text: &str) -> Ini {
        let mut ini = Ini::default();
        for raw in text.lines() {
            let line = raw.trim_end_matches('\r');
            let t = line.trim();
            if let Some(name) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                ini.groups.push(Group {
                    name: name.to_string(),
                    lines: Vec::new(),
                });
                continue;
            }
            let entry = if t.is_empty() || t.starts_with('#') {
                None
            } else {
                t.split_once('=').map(|(k, v)| Line::Entry {
                    key: k.trim().to_string(),
                    value: v.trim_start().to_string(),
                })
            };
            match (ini.groups.last_mut(), entry) {
                (Some(g), Some(e)) => g.lines.push(e),
                (Some(g), None) => g.lines.push(Line::Raw(line.to_string())),
                (None, _) => ini.preamble.push(line.to_string()),
            }
        }
        ini
    }

    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| g.name == name)
    }

    pub fn group_mut(&mut self, name: &str) -> &mut Group {
        if let Some(i) = self.groups.iter().position(|g| g.name == name) {
            return &mut self.groups[i];
        }
        self.groups.push(Group {
            name: name.to_string(),
            lines: Vec::new(),
        });
        self.groups.last_mut().expect("just pushed")
    }

    pub fn get(&self, group: &str, key: &str) -> Option<&str> {
        self.group(group)?.get(key)
    }

    pub fn write(&self) -> String {
        let mut out = String::new();
        for l in &self.preamble {
            let _ = writeln!(out, "{l}");
        }
        for g in &self.groups {
            let _ = writeln!(out, "[{}]", g.name);
            for l in &g.lines {
                match l {
                    Line::Raw(r) => {
                        let _ = writeln!(out, "{r}");
                    }
                    Line::Entry { key, value } => {
                        let _ = writeln!(out, "{key}={value}");
                    }
                }
            }
        }
        out
    }
}

impl Group {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().find_map(|l| match l {
            Line::Entry { key: k, value } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.lines.iter().filter_map(|l| match l {
            Line::Entry { key, value } => Some((key.as_str(), value.as_str())),
            Line::Raw(_) => None,
        })
    }

    pub fn set(&mut self, key: &str, value: String) {
        for l in &mut self.lines {
            if let Line::Entry { key: k, value: v } = l
                && k == key
            {
                *v = value;
                return;
            }
        }
        self.lines.push(Line::Entry {
            key: key.to_string(),
            value,
        });
    }

    pub fn remove(&mut self, key: &str) {
        self.lines
            .retain(|l| !matches!(l, Line::Entry { key: k, .. } if k == key));
    }
}

/// The `string` escapes of the desktop entry spec (`\s \n \t \r \\`).
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// A `;`-separated list (`MimeType=a;b;`), where `\;` is a literal semicolon.
pub fn list(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' if it.peek() == Some(&';') => {
                cur.push(';');
                it.next();
            }
            ';' => {
                out.push(std::mem::take(&mut cur));
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.into_iter().filter(|s| !s.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# top\n[Default Applications]\ntext/plain=a.desktop;b.desktop;\n\n# comment\nimage/png = c.desktop\n[Added Associations]\nx/y=z.desktop;\n";

    #[test]
    fn parse_and_write_round_trip_keeps_comments_and_order() {
        let ini = Ini::parse(SAMPLE);
        assert_eq!(ini.preamble, ["# top"]);
        assert_eq!(ini.groups.len(), 2);
        assert_eq!(
            ini.get("Default Applications", "text/plain"),
            Some("a.desktop;b.desktop;")
        );
        // Whitespace around `=` is not kept, everything else is.
        let again = ini.write();
        assert!(again.contains("# comment"));
        assert!(again.contains("image/png=c.desktop"));
        assert_eq!(Ini::parse(&again), ini);
    }

    #[test]
    fn edit_in_place() {
        let mut ini = Ini::parse(SAMPLE);
        ini.group_mut("Default Applications")
            .set("text/plain", "q.desktop;".into());
        ini.group_mut("New").set("k", "v".into());
        ini.group_mut("Added Associations").remove("x/y");
        let w = ini.write();
        assert!(w.contains("text/plain=q.desktop;"));
        assert!(w.contains("[New]\nk=v"));
        assert!(!w.contains("x/y"));
    }

    #[test]
    fn entries_outside_a_group_go_to_the_preamble() {
        let ini = Ini::parse("junk=1\n[G]\na=b\n");
        assert_eq!(ini.preamble, ["junk=1"]);
        assert_eq!(ini.get("G", "a"), Some("b"));
    }

    #[test]
    fn crlf_is_tolerated() {
        let ini = Ini::parse("[G]\r\na=b\r\n");
        assert_eq!(ini.get("G", "a"), Some("b"));
    }

    #[test]
    fn values_with_equals_signs() {
        let ini = Ini::parse("[G]\nExec=env A=1 prog\n");
        assert_eq!(ini.get("G", "Exec"), Some("env A=1 prog"));
    }

    #[test]
    fn lists_and_escapes() {
        assert_eq!(list("a;b;"), ["a", "b"]);
        assert_eq!(list("a;b"), ["a", "b"]);
        assert_eq!(list(r"a\;b;c;"), ["a;b", "c"]);
        assert_eq!(list(""), Vec::<String>::new());
        assert_eq!(unescape("a\\sb\\\\c\\n"), "a b\\c\n");
        assert_eq!(unescape("\\q"), "\\q");
    }
}
