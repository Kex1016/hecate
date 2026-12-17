//! A password in memory: one fixed buffer, never grown (a grown `String` leaves its old copies
//! behind in freed memory), zeroed when cleared or dropped, and never printed.

use zeroize::Zeroize;

/// The most a [`Secret`] holds, in bytes. Typing past it does nothing.
pub const CAPACITY: usize = 512;

pub struct Secret(Vec<u8>);

impl Default for Secret {
    fn default() -> Self {
        Secret::new()
    }
}

impl Secret {
    pub fn new() -> Secret {
        Secret(Vec::with_capacity(CAPACITY))
    }

    /// From bytes that are zeroed here once copied.
    pub fn from_bytes(bytes: &mut [u8]) -> Secret {
        let mut s = Secret::new();
        let n = bytes.len().min(CAPACITY);
        s.0.extend_from_slice(&bytes[..n]);
        bytes.zeroize();
        s
    }

    /// Append typed text. False (and nothing added) when it would not fit.
    pub fn push_str(&mut self, text: &str) -> bool {
        if self.0.len() + text.len() > CAPACITY {
            return false;
        }
        self.0.extend_from_slice(text.as_bytes());
        true
    }

    /// Remove the last character.
    pub fn pop(&mut self) {
        let cut = match std::str::from_utf8(&self.0) {
            Ok(s) => s.char_indices().last().map_or(0, |(i, _)| i),
            Err(_) => self.0.len().saturating_sub(1),
        };
        self.0[cut..].zeroize();
        // zeroize on a slice keeps the length; drop the zeroed tail.
        self.0.truncate(cut);
    }

    pub fn clear(&mut self) {
        // Zeroes the whole capacity, then empties it.
        self.0.zeroize();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many characters it holds (what the asterisks show).
    pub fn chars(&self) -> usize {
        std::str::from_utf8(&self.0).map_or(self.0.len(), |s| s.chars().count())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The text, for a prompt that is not secret (echo on).
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or("")
    }

    /// Moves the contents out, leaving this one empty.
    pub fn take(&mut self) -> Secret {
        std::mem::take(self)
    }

    /// A second copy, for a backend that zeroes its own once sent.
    pub fn duplicate(&self) -> Secret {
        let mut s = Secret::new();
        s.0.extend_from_slice(&self.0);
        s
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_in_place_and_hides_itself() {
        let mut s = Secret::new();
        let at = s.0.as_ptr();
        for _ in 0..100 {
            assert!(s.push_str("ä"));
        }
        assert_eq!(s.0.as_ptr(), at, "the buffer never moves");
        assert_eq!(s.chars(), 100);
        s.pop();
        assert_eq!(s.chars(), 99);
        assert_eq!(s.as_bytes().len(), 198);
        assert_eq!(format!("{s:?}"), "Secret(..)");
        assert!(!s.push_str(&"x".repeat(CAPACITY)), "nothing past the capacity");
        assert_eq!(s.chars(), 99);
        s.clear();
        assert!(s.is_empty());
        // SAFETY: within the allocation, which `clear` keeps.
        let spare = unsafe { std::slice::from_raw_parts(s.0.as_ptr(), 198) };
        assert!(spare.iter().all(|&b| b == 0), "cleared bytes are zero");
    }

    #[test]
    fn from_bytes_zeroes_the_source() {
        let mut src = *b"hunter2";
        let s = Secret::from_bytes(&mut src);
        assert_eq!(s.as_str(), "hunter2");
        assert_eq!(src, [0; 7]);
        let mut t = Secret::new();
        t.push_str("a");
        let u = t.take();
        assert!(t.is_empty() && u.as_str() == "a");
    }
}
