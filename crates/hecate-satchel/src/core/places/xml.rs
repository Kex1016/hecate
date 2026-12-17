//! A small XML tree, enough for `user-places.xbel` and `recently-used.xbel`: elements,
//! attributes, text, and comments and processing instructions kept verbatim. Whitespace is kept
//! too, so a file edited and written back differs only where it was edited.
//!
//! No DTDs, no entities beyond the five and numeric references; nesting is limited so a hostile
//! file can't overflow the stack.

use std::fmt;

const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Element(Element),
    /// Character data, entities already resolved.
    Text(String),
    /// A comment or processing instruction, as written.
    Raw(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    /// Everything before the root element (declaration, doctype, comments), as written.
    pub prolog: String,
    pub root: Element,
}

#[derive(Debug, PartialEq, Eq)]
pub struct XmlError {
    pub offset: usize,
    pub message: &'static str,
}

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "XML error at byte {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for XmlError {}

struct P<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> P<'a> {
    fn err<T>(&self, message: &'static str) -> Result<T, XmlError> {
        Err(XmlError {
            offset: self.i,
            message,
        })
    }

    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    fn starts(&self, p: &str) -> bool {
        self.rest().starts_with(p)
    }

    fn skip_ws(&mut self) {
        let t = self.rest().trim_start_matches(|c: char| c.is_ascii_whitespace());
        self.i = self.s.len() - t.len();
    }

    /// Moves past `end`, returning what was passed.
    fn until(&mut self, end: &str, what: &'static str) -> Result<&'a str, XmlError> {
        match self.rest().find(end) {
            Some(n) => {
                let out = &self.s[self.i..self.i + n + end.len()];
                self.i += n + end.len();
                Ok(out)
            }
            None => self.err(what),
        }
    }

    fn name(&mut self) -> Result<&'a str, XmlError> {
        let n = self
            .rest()
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '>' | '/' | '<' | '"' | '\''))
            .unwrap_or(self.rest().len());
        if n == 0 {
            return self.err("expected a name");
        }
        let out = &self.s[self.i..self.i + n];
        self.i += n;
        Ok(out)
    }

    fn element(&mut self, depth: usize) -> Result<Element, XmlError> {
        if depth > MAX_DEPTH {
            return self.err("nested too deeply");
        }
        self.i += 1; // `<`
        let name = self.name()?.to_string();
        let mut attrs = Vec::new();
        loop {
            self.skip_ws();
            if self.starts("/>") {
                self.i += 2;
                return Ok(Element {
                    name,
                    attrs,
                    children: Vec::new(),
                });
            }
            if self.starts(">") {
                self.i += 1;
                break;
            }
            let key = self.name()?.to_string();
            self.skip_ws();
            if !self.starts("=") {
                return self.err("expected `=` after an attribute name");
            }
            self.i += 1;
            self.skip_ws();
            let Some(q) = self.rest().chars().next().filter(|c| *c == '"' || *c == '\'') else {
                return self.err("expected a quoted attribute value");
            };
            self.i += 1;
            let end = match self.rest().find(q) {
                Some(n) => n,
                None => return self.err("unterminated attribute value"),
            };
            let raw = &self.s[self.i..self.i + end];
            self.i += end + 1;
            attrs.push((key, decode(raw)));
        }
        let mut children = Vec::new();
        loop {
            if self.i >= self.s.len() {
                return self.err("unexpected end inside an element");
            }
            if self.starts("</") {
                self.i += 2;
                let close = self.name()?;
                if close != name {
                    return self.err("closing tag does not match");
                }
                self.skip_ws();
                if !self.starts(">") {
                    return self.err("expected `>`");
                }
                self.i += 1;
                return Ok(Element {
                    name,
                    attrs,
                    children,
                });
            } else if self.starts("<!--") {
                children.push(Node::Raw(self.until("-->", "unterminated comment")?.to_string()));
            } else if self.starts("<![CDATA[") {
                let raw = self.until("]]>", "unterminated CDATA")?;
                children.push(Node::Text(raw["<![CDATA[".len()..raw.len() - 3].to_string()));
            } else if self.starts("<?") {
                children.push(Node::Raw(
                    self.until("?>", "unterminated processing instruction")?
                        .to_string(),
                ));
            } else if self.starts("<") {
                children.push(Node::Element(self.element(depth + 1)?));
            } else {
                let n = self.rest().find('<').unwrap_or(self.rest().len());
                children.push(Node::Text(decode(&self.s[self.i..self.i + n])));
                self.i += n;
            }
        }
    }
}

/// Resolves `&amp; &lt; &gt; &quot; &apos; &#N; &#xN;`. Anything else is kept as written.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

pub fn escape_attr(s: &str) -> String {
    escape_text(s).replace('"', "&quot;")
}

impl Doc {
    pub fn parse(text: &str) -> Result<Doc, XmlError> {
        let mut p = P { s: text, i: 0 };
        loop {
            p.skip_ws();
            if p.starts("<?") {
                p.until("?>", "unterminated declaration")?;
            } else if p.starts("<!--") {
                p.until("-->", "unterminated comment")?;
            } else if p.starts("<!") {
                // A doctype, with an internal subset in [...] if it has one.
                let mut depth = 0i32;
                loop {
                    let Some(c) = p.rest().chars().next() else {
                        return p.err("unterminated doctype");
                    };
                    p.i += c.len_utf8();
                    match c {
                        '[' => depth += 1,
                        ']' => depth -= 1,
                        '>' if depth <= 0 => break,
                        _ => {}
                    }
                }
            } else if p.starts("<") {
                break;
            } else {
                return p.err("no root element");
            }
        }
        // The prolog is kept up to the root element, whitespace before it included.
        let root_at = p.i;
        let root = p.element(0)?;
        Ok(Doc {
            prolog: text[..root_at].to_string(),
            root,
        })
    }

    pub fn write(&self) -> String {
        let mut out = self.prolog.clone();
        self.root.write(&mut out);
        out.push('\n');
        out
    }
}

impl Element {
    pub fn new(name: &str) -> Element {
        Element {
            name: name.to_string(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, name: &str, value: &str) {
        match self.attrs.iter_mut().find(|(k, _)| k == name) {
            Some((_, v)) => *v = value.to_string(),
            None => self.attrs.push((name.to_string(), value.to_string())),
        }
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|e| e.name == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Element> {
        self.children.iter_mut().find_map(|n| match n {
            Node::Element(e) if e.name == name => Some(e),
            _ => None,
        })
    }

    /// The text directly inside, concatenated.
    pub fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|n| match n {
                Node::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Replaces the text inside with `t` (children elements stay).
    pub fn set_text(&mut self, t: &str) {
        self.children.retain(|n| !matches!(n, Node::Text(_)));
        self.children.insert(0, Node::Text(t.to_string()));
    }

    /// Adds `child` as the last element, laid out like its siblings: a line of its own at
    /// `indent` spaces. `indent` is the child's, the closing tag goes one level out.
    pub fn push_indented(&mut self, child: Element, indent: usize) {
        let pad = format!("\n{}", " ".repeat(indent));
        let closing = format!("\n{}", " ".repeat(indent.saturating_sub(1)));
        // Drop the whitespace-only tail, which is the closing tag's indentation.
        if let Some(Node::Text(t)) = self.children.last()
            && t.trim().is_empty()
        {
            self.children.pop();
        }
        self.children.push(Node::Text(pad));
        self.children.push(Node::Element(child));
        self.children.push(Node::Text(closing));
    }

    /// Removes the child at element position `idx` with the whitespace in front of it.
    pub fn remove_element(&mut self, idx: usize) {
        let mut seen = 0;
        let mut at = None;
        for (i, n) in self.children.iter().enumerate() {
            if matches!(n, Node::Element(_)) {
                if seen == idx {
                    at = Some(i);
                    break;
                }
                seen += 1;
            }
        }
        let Some(i) = at else { return };
        self.children.remove(i);
        if i > 0
            && let Some(Node::Text(t)) = self.children.get(i - 1)
            && t.trim().is_empty()
        {
            self.children.remove(i - 1);
        }
    }

    pub fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.name);
        for (k, v) in &self.attrs {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            out.push_str(&escape_attr(v));
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for c in &self.children {
            match c {
                Node::Element(e) => e.write(out),
                Node::Text(t) => out.push_str(&escape_text(t)),
                Node::Raw(r) => out.push_str(r),
            }
        }
        out.push_str("</");
        out.push_str(&self.name);
        out.push('>');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xbel>
<xbel xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks">
 <!-- a comment -->
 <bookmark href="file:///home/u/a%20b">
  <title>A &amp; B</title>
  <info/>
 </bookmark>
</xbel>
"#;

    #[test]
    fn round_trip_is_byte_identical_for_tidy_files() {
        let d = Doc::parse(SAMPLE).unwrap();
        assert_eq!(d.write(), SAMPLE);
    }

    #[test]
    fn reads_attributes_text_and_entities() {
        let d = Doc::parse(SAMPLE).unwrap();
        assert_eq!(d.root.name, "xbel");
        let b = d.root.child("bookmark").unwrap();
        assert_eq!(b.attr("href"), Some("file:///home/u/a%20b"));
        assert_eq!(b.child("title").unwrap().text(), "A & B");
        assert!(b.child("info").unwrap().children.is_empty());
    }

    #[test]
    fn entities() {
        assert_eq!(
            decode("a &lt;b&gt; &amp; &quot;c&quot; &apos;d&apos; &#65;&#x42;"),
            "a <b> & \"c\" 'd' AB"
        );
        assert_eq!(decode("fish & chips"), "fish & chips");
        assert_eq!(decode("&bogus; &#xZZ;"), "&bogus; &#xZZ;");
        assert_eq!(escape_attr("a\"<&"), "a&quot;&lt;&amp;");
    }

    #[test]
    fn cdata_and_single_quotes() {
        let d = Doc::parse("<r a='x\"y'><![CDATA[<raw>]]></r>").unwrap();
        assert_eq!(d.root.attr("a"), Some("x\"y"));
        assert_eq!(d.root.text(), "<raw>");
        assert!(d.write().contains("&lt;raw&gt;"));
    }

    #[test]
    fn malformed_input_is_an_error_not_a_panic() {
        for bad in [
            "",
            "plain",
            "<a>",
            "<a></b>",
            "<a b></a>",
            "<a b=c></a>",
            "<a b=\"x></a>",
            "<!-- x",
            "<a><!-- x</a>",
            "<a/><",
        ] {
            let r = Doc::parse(bad);
            if bad == "<a/><" {
                // Trailing junk after the root is ignored.
                assert!(r.is_ok());
            } else {
                assert!(r.is_err(), "{bad:?} parsed as {r:?}");
            }
        }
    }

    #[test]
    fn deep_nesting_is_refused() {
        let deep = "<a>".repeat(200) + &"</a>".repeat(200);
        assert!(Doc::parse(&deep).is_err());
        let ok = "<a>".repeat(50) + &"</a>".repeat(50);
        assert!(Doc::parse(&ok).is_ok());
    }

    #[test]
    fn push_and_remove_keep_the_layout() {
        let mut d = Doc::parse(SAMPLE).unwrap();
        let mut b = Element::new("bookmark");
        b.set_attr("href", "file:///x");
        d.root.push_indented(b, 1);
        let w = d.write();
        assert!(
            w.ends_with(" </bookmark>\n <bookmark href=\"file:///x\"/>\n</xbel>\n"),
            "{w}"
        );
        d.root.remove_element(0);
        let w = d.write();
        assert!(!w.contains("a%20b"));
        assert!(w.contains("<!-- a comment -->"));
        assert!(w.contains("href=\"file:///x\""));
        // Writing and parsing again gives the same tree.
        assert_eq!(Doc::parse(&w).unwrap(), d);
    }

    #[test]
    fn set_text_and_attr() {
        let mut e = Element::new("t");
        e.set_text("a<b");
        e.set_attr("k", "1");
        e.set_attr("k", "2");
        let mut s = String::new();
        e.write(&mut s);
        assert_eq!(s, "<t k=\"2\">a&lt;b</t>");
    }

    #[test]
    fn unicode_survives() {
        let d = Doc::parse("<r>ünïcødé 猫</r>").unwrap();
        assert_eq!(d.root.text(), "ünïcødé 猫");
    }
}
