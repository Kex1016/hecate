//! The binary `magic` file: sections `[priority:type]`, each a tree of byte rules
//! (`[indent]>offset=<u16 length><value>[&mask][~word-size][+range]`).

use super::Mime;

#[derive(Debug, Clone)]
pub struct MagicRule {
    pub indent: u32,
    pub offset: usize,
    pub value: Vec<u8>,
    pub mask: Option<Vec<u8>>,
    /// How many offsets after `offset` the value may also start at (1 = only `offset`).
    pub range: usize,
}

impl MagicRule {
    fn matches(&self, data: &[u8]) -> bool {
        let n = self.value.len();
        (0..self.range.max(1)).any(|d| {
            let at = self.offset + d;
            let Some(window) = data.get(at..at + n) else {
                return false;
            };
            match &self.mask {
                None => window == self.value.as_slice(),
                Some(mask) => window
                    .iter()
                    .zip(mask)
                    .zip(&self.value)
                    .all(|((b, m), v)| b & m == v & m),
            }
        })
    }

    fn extent(&self) -> usize {
        self.offset + self.range.max(1) - 1 + self.value.len()
    }
}

#[derive(Debug, Clone)]
pub struct Match {
    pub priority: u32,
    pub mime: Mime,
    pub rules: Vec<MagicRule>,
}

impl Match {
    /// A rule at indent `n` matches when it matches and, if rules at indent `n + 1` follow it,
    /// one of those matches too. The section matches when a top-level rule does.
    pub fn matches(&self, data: &[u8]) -> bool {
        tree(&self.rules, 0, data)
    }

    pub fn extent(&self) -> usize {
        self.rules.iter().map(MagicRule::extent).max().unwrap_or(0)
    }
}

/// Whether any rule at `indent` in `rules` (a run of siblings and their descendants) matches.
fn tree(rules: &[MagicRule], indent: u32, data: &[u8]) -> bool {
    let mut i = 0;
    while i < rules.len() {
        let r = &rules[i];
        // The children of this rule: the following rules with a deeper indent.
        let end = rules[i + 1..]
            .iter()
            .position(|x| x.indent <= indent)
            .map_or(rules.len(), |p| i + 1 + p);
        if r.indent == indent && r.matches(data) {
            let children = &rules[i + 1..end];
            if children.is_empty() || tree(children, indent + 1, data) {
                return true;
            }
        }
        i = end;
    }
    false
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("not a MIME-Magic file")]
    Header,
    #[error("bad magic at byte {0}")]
    Syntax(usize),
}

pub fn parse(data: &[u8]) -> Result<Vec<Match>, Error> {
    let mut p = Parser { d: data, i: 0 };
    if !data.starts_with(b"MIME-Magic\0\n") {
        return Err(Error::Header);
    }
    p.i = 12;
    let mut out = Vec::new();
    while p.i < data.len() {
        // [priority:type]\n
        p.expect(b'[')?;
        let priority = p.number()?;
        p.expect(b':')?;
        let start = p.i;
        while p.peek()? != b']' {
            p.i += 1;
        }
        let mime = std::str::from_utf8(&data[start..p.i]).map_err(|_| Error::Syntax(start))?;
        let mime = Mime::new(mime);
        p.i += 1;
        p.expect(b'\n')?;
        let mut rules = Vec::new();
        while p.i < data.len() && data[p.i] != b'[' {
            rules.push(p.rule()?);
        }
        out.push(Match {
            priority: priority as u32,
            mime,
            rules,
        });
    }
    Ok(out)
}

struct Parser<'a> {
    d: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Result<u8, Error> {
        self.d.get(self.i).copied().ok_or(Error::Syntax(self.i))
    }
    fn expect(&mut self, b: u8) -> Result<(), Error> {
        if self.peek()? != b {
            return Err(Error::Syntax(self.i));
        }
        self.i += 1;
        Ok(())
    }
    fn number(&mut self) -> Result<usize, Error> {
        let start = self.i;
        while self.peek()?.is_ascii_digit() {
            self.i += 1;
        }
        std::str::from_utf8(&self.d[start..self.i])
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(Error::Syntax(start))
    }
    fn bytes(&mut self, n: usize) -> Result<Vec<u8>, Error> {
        let v = self
            .d
            .get(self.i..self.i + n)
            .ok_or(Error::Syntax(self.i))?
            .to_vec();
        self.i += n;
        Ok(v)
    }
    fn rule(&mut self) -> Result<MagicRule, Error> {
        let indent = if self.peek()? == b'>' {
            0
        } else {
            self.number()? as u32
        };
        self.expect(b'>')?;
        let offset = self.number()?;
        self.expect(b'=')?;
        let len = u16::from_be_bytes([
            self.peek()?,
            *self.d.get(self.i + 1).ok_or(Error::Syntax(self.i))?,
        ]) as usize;
        self.i += 2;
        let mut value = self.bytes(len)?;
        let mut mask = None;
        let mut word = 1;
        let mut range = 1;
        loop {
            match self.peek()? {
                b'&' => {
                    self.i += 1;
                    mask = Some(self.bytes(len)?);
                }
                b'~' => {
                    self.i += 1;
                    word = self.number()?;
                }
                b'+' => {
                    self.i += 1;
                    range = self.number()?;
                }
                b'\n' => {
                    self.i += 1;
                    break;
                }
                _ => return Err(Error::Syntax(self.i)),
            }
        }
        // Values of a word size are stored big-endian: swap them on little-endian hosts.
        if cfg!(target_endian = "little") && (word == 2 || word == 4) && len.is_multiple_of(word) {
            for chunk in value.chunks_mut(word) {
                chunk.reverse();
            }
            if let Some(m) = mask.as_mut() {
                for chunk in m.chunks_mut(word) {
                    chunk.reverse();
                }
            }
        }
        Ok(MagicRule {
            indent,
            offset,
            value,
            mask,
            range,
        })
    }
}
