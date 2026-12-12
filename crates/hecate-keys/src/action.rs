//! A command as yazi writes it in `run`: `arrow -50%`, `cd --interactive`, `sort mtime --reverse`,
//! `shell "kitty -d ." --block`, `plugin zoxide`.

use std::fmt;

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ActionError {
    #[error("empty command")]
    Empty,
    #[error("unterminated quote in `{0}`")]
    Quote(String),
}

/// One command with its arguments. Flags keep the order they were written in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub name: String,
    /// Positional arguments (`-50%` and `-1` count: a dash followed by a digit is a value).
    pub args: Vec<String>,
    /// `--name` and `--name=value`.
    pub flags: Vec<(String, Option<String>)>,
}

impl Action {
    pub fn parse(s: &str) -> Result<Action, ActionError> {
        let words = split_words(s)?;
        let mut words = words.into_iter();
        let name = words.next().ok_or(ActionError::Empty)?;
        let mut args = Vec::new();
        let mut flags = Vec::new();
        for w in words {
            match w.strip_prefix("--") {
                Some(flag) if !flag.is_empty() => match flag.split_once('=') {
                    Some((k, v)) => flags.push((k.to_string(), Some(v.to_string()))),
                    None => flags.push((flag.to_string(), None)),
                },
                _ => args.push(w),
            }
        }
        Ok(Action { name, args, flags })
    }

    pub fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|(k, _)| k == name)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(k, _)| k == name)
            .and_then(|(_, v)| v.as_deref())
    }

    pub fn arg(&self, i: usize) -> Option<&str> {
        self.args.get(i).map(String::as_str)
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)?;
        for a in &self.args {
            write!(f, " {}", quote(a))?;
        }
        for (k, v) in &self.flags {
            match v {
                Some(v) => write!(f, " --{k}={}", quote(v))?,
                None => write!(f, " --{k}")?,
            }
        }
        Ok(())
    }
}

fn quote(s: &str) -> String {
    if !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
        return s.to_string();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Splits on whitespace with `'single'` and `"double"` quotes; inside double quotes a
/// backslash escapes `"` and `\`.
pub fn split_words(s: &str) -> Result<Vec<String>, ActionError> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut has = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if has {
                    words.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            '\'' => {
                has = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err(ActionError::Quote(s.to_string())),
                    }
                }
            }
            '"' => {
                has = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(e @ ('"' | '\\')) => cur.push(e),
                            Some(e) => {
                                cur.push('\\');
                                cur.push(e);
                            }
                            None => return Err(ActionError::Quote(s.to_string())),
                        },
                        Some(c) => cur.push(c),
                        None => return Err(ActionError::Quote(s.to_string())),
                    }
                }
            }
            c => {
                has = true;
                cur.push(c);
            }
        }
    }
    if has {
        words.push(cur);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_commands() {
        let a = Action::parse("quit").unwrap();
        assert_eq!(a.name, "quit");
        assert!(a.args.is_empty() && a.flags.is_empty());
    }

    #[test]
    fn negative_numbers_are_values_not_flags() {
        let a = Action::parse("arrow -50%").unwrap();
        assert_eq!(a.args, ["-50%"]);
        let a = Action::parse("arrow -1").unwrap();
        assert_eq!(a.arg(0), Some("-1"));
    }

    #[test]
    fn flags_with_and_without_values() {
        let a = Action::parse("sort mtime --reverse --dir-first=no").unwrap();
        assert_eq!(a.args, ["mtime"]);
        assert!(a.flag("reverse"));
        assert_eq!(a.value("dir-first"), Some("no"));
        assert_eq!(a.value("reverse"), None);
    }

    #[test]
    fn quoted_arguments() {
        let a = Action::parse(r#"shell "kitty -d ." --block"#).unwrap();
        assert_eq!(a.args, ["kitty -d ."]);
        assert!(a.flag("block"));
        let a = Action::parse(r#"shell 'echo "hi"'"#).unwrap();
        assert_eq!(a.args, [r#"echo "hi""#]);
        let a = Action::parse(r#"shell "a \"b\" c""#).unwrap();
        assert_eq!(a.args, [r#"a "b" c"#]);
        let a = Action::parse(r#"find """#).unwrap();
        assert_eq!(a.args, [""]);
    }

    #[test]
    fn errors() {
        assert_eq!(Action::parse("  ").unwrap_err(), ActionError::Empty);
        assert!(matches!(
            Action::parse("shell \"oops"),
            Err(ActionError::Quote(_))
        ));
    }

    #[test]
    fn display_parses_back() {
        for s in [
            "arrow -1",
            "sort mtime --reverse",
            r#"shell "a b" --block"#,
            "quit",
        ] {
            let a = Action::parse(s).unwrap();
            assert_eq!(Action::parse(&a.to_string()).unwrap(), a, "{s}");
        }
    }
}
