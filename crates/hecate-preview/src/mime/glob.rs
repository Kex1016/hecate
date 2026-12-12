//! The few globs that aren't a literal name or `*.ext`: `fnmatch` without flags (`*`, `?`,
//! `[...]` with ranges and `!`/`^`), on bytes.

pub fn has_wildcards(p: &[u8]) -> bool {
    p.iter().any(|b| matches!(b, b'*' | b'?' | b'['))
}

#[derive(Debug, Clone)]
pub struct Pattern {
    pat: Vec<u8>,
    cs: bool,
}

impl Pattern {
    pub fn new(pattern: &[u8], cs: bool) -> Self {
        Pattern {
            pat: if cs {
                pattern.to_vec()
            } else {
                pattern.to_ascii_lowercase()
            },
            cs,
        }
    }

    /// `name` as given and lowercased (computed once by the caller for every pattern).
    pub fn matches(&self, name: &[u8], lower: &[u8]) -> bool {
        fnmatch(&self.pat, if self.cs { name } else { lower })
    }
}

fn fnmatch(p: &[u8], s: &[u8]) -> bool {
    // Iterative matcher with backtracking on the last `*`.
    let (mut pi, mut si) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        if pi < p.len() {
            match p[pi] {
                b'*' => {
                    star = Some((pi, si));
                    pi += 1;
                    continue;
                }
                b'?' => {
                    pi += 1;
                    si += 1;
                    continue;
                }
                b'[' => {
                    if let Some((ok, next)) = class(&p[pi..], s[si])
                        && ok
                    {
                        pi += next;
                        si += 1;
                        continue;
                    }
                }
                c if c == s[si] => {
                    pi += 1;
                    si += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some((sp, ss)) => {
                pi = sp + 1;
                si = ss + 1;
                star = Some((sp, ss + 1));
            }
            None => return false,
        }
    }
    p[pi..].iter().all(|&c| c == b'*')
}

/// A `[...]` class at the start of `p`: whether `c` is in it and the class's length. `None`
/// when the bracket isn't closed (then it is a literal `[`, which can't match here).
fn class(p: &[u8], c: u8) -> Option<(bool, usize)> {
    let mut i = 1;
    let negate = matches!(p.get(i), Some(b'!' | b'^'));
    if negate {
        i += 1;
    }
    let mut hit = false;
    let mut first = true;
    while i < p.len() {
        let a = p[i];
        if a == b']' && !first {
            return Some((hit != negate, i + 1));
        }
        first = false;
        if p.get(i + 1) == Some(&b'-') && p.get(i + 2).is_some_and(|&b| b != b']') {
            let b = p[i + 2];
            if a <= c && c <= b {
                hit = true;
            }
            i += 3;
        } else {
            if a == c {
                hit = true;
            }
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::fnmatch;

    #[test]
    fn globs() {
        assert!(fnmatch(b"*.so.[0-9]*", b"libfoo.so.1.2"));
        assert!(!fnmatch(b"*.so.[0-9]*", b"libfoo.so.x"));
        assert!(fnmatch(b"readme*", b"readme.md"));
        assert!(fnmatch(b"[mm]akefile", b"makefile"));
        assert!(fnmatch(b"core.?", b"core.1"));
        assert!(!fnmatch(b"core.?", b"core.12"));
        assert!(fnmatch(b"*", b""));
        assert!(fnmatch(b"a*b*c", b"axxbyyc"));
        assert!(!fnmatch(b"a*b*c", b"axxbyy"));
        assert!(fnmatch(b"[!a]x", b"bx"));
        assert!(!fnmatch(b"[!a]x", b"ax"));
    }
}
