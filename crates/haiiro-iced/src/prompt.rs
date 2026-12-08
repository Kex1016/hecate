//! PromptLine: the fake shell prompt that introduces a section, `@ ~/about » cat details.md`.

use iced::Element;

use crate::text::{Seg, cells, rich, seg};
use crate::tokens::Ink;

/// A prompt line, built part by part. Parts are joined with spaces.
///
/// ```ignore
/// PromptLine::new().at().path("~/attic").arrow().cmd("status").arg("--all")
/// ```
#[derive(Clone, Debug, Default)]
pub struct PromptLine {
    segs: Vec<Seg>,
}

impl PromptLine {
    /// An empty prompt.
    pub fn new() -> Self {
        Self::default()
    }

    /// `@ <path> » <cmd>`, the usual shape.
    pub fn shell(path: impl Into<String>, cmd: impl Into<String>) -> Self {
        Self::new().at().path(path).arrow().cmd(cmd)
    }

    fn push(mut self, text: impl Into<String>, ink: Ink) -> Self {
        self.segs.push(seg(text, ink));
        self
    }

    /// The love `@`.
    pub fn at(self) -> Self {
        self.push("@", Ink::Love)
    }

    /// A path or user, in foam.
    pub fn path(self, path: impl Into<String>) -> Self {
        self.push(path, Ink::Foam)
    }

    /// The rose `»`.
    pub fn arrow(self) -> Self {
        self.push("»", Ink::Rose)
    }

    /// A command, in gold.
    pub fn cmd(self, cmd: impl Into<String>) -> Self {
        self.push(cmd, Ink::Gold)
    }

    /// A file or argument, in iris.
    pub fn arg(self, arg: impl Into<String>) -> Self {
        self.push(arg, Ink::Iris)
    }

    /// Plain words, in text.
    pub fn plain(self, words: impl Into<String>) -> Self {
        self.push(words, Ink::Text)
    }

    /// The segments with the spaces between them.
    pub fn segments(&self) -> Vec<Seg> {
        let mut out = Vec::with_capacity(self.segs.len() * 2);
        for (index, part) in self.segs.iter().enumerate() {
            if index > 0 {
                out.push(seg(" ", Ink::Text));
            }
            out.push(part.clone());
        }
        out
    }

    /// The width in cells.
    pub fn cells(&self) -> usize {
        self.segs.iter().map(|p| cells(&p.text)).sum::<usize>() + self.segs.len().saturating_sub(1)
    }
}

impl<'a, M: 'a> From<PromptLine> for Element<'a, M> {
    fn from(line: PromptLine) -> Self {
        rich(line.segments())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_joined_with_spaces() {
        let line = PromptLine::shell("~/attic", "status");
        let joined: String = line.segments().iter().map(|s| s.text.clone()).collect();
        assert_eq!(joined, "@ ~/attic » status");
        assert_eq!(line.cells(), 18);
    }
}
