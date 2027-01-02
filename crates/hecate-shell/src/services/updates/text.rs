//! What a package, a remote or a device says, made safe to draw.

/// No control characters, nothing that turns text around or takes no room, runs of space made
/// one, and cut in the middle past `max` characters, so that both ends can still be read.
pub fn plain(s: &str, max: usize) -> String {
    let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let all: Vec<char> = words.chars().collect();
    let seen: Vec<char> = (0..all.len())
        .filter(|&i| visible(all[i]) || shapes(&all, i))
        .map(|i| all[i])
        .collect();
    if seen.len() <= max {
        return seen.into_iter().collect();
    }
    let head = max / 2;
    let tail = max.saturating_sub(head + 1);
    seen[..head]
        .iter()
        .chain(['…'].iter())
        .chain(&seen[seen.len() - tail..])
        .collect()
}

/// A zero-width non-joiner between two Arabic letters. Persian spells with it, and it changes how
/// the letters look, so there it isn't hidden.
fn shapes(all: &[char], i: usize) -> bool {
    let letter = |c: Option<&char>| {
        c.is_some_and(|c| {
            c.is_alphabetic()
                && matches!(c, '\u{620}'..='\u{6ff}' | '\u{750}'..='\u{77f}' | '\u{8a0}'..='\u{8ff}')
        })
    };
    all[i] == '\u{200c}' && i > 0 && letter(all.get(i - 1)) && letter(all.get(i + 1))
}

/// Whether a character draws as itself.
pub fn visible(c: char) -> bool {
    !c.is_control()
        && !matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_go_and_long_text_is_cut_in_the_middle() {
        assert_eq!(plain("a\u{202e}b\u{200b}c\u{7}\n d", 20), "abc d");
        assert_eq!(plain("abcdefghij", 7), "abc…hij");
        assert_eq!(plain("short", 7), "short");
    }

    /// Persian writes a mark without width inside its words, and the letters change shape with it.
    #[test]
    fn the_mark_inside_persian_words_stays_and_hides_nowhere_else() {
        let word = "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645}";
        assert_eq!(plain(word, 20), word);
        assert_eq!(
            plain("a\u{200c}b \u{200c}\u{645}\u{200c} \u{645}", 20),
            "ab \u{645} \u{645}"
        );
        assert_eq!(plain("\u{645}\u{200c}\u{200c}\u{645}", 20), "\u{645}\u{645}");
        assert_eq!(
            plain("\u{645}\u{200b}\u{200d}\u{202e}\u{645}", 20),
            "\u{645}\u{645}"
        );
    }
}
