//! What a package, a remote or a device says, made safe to draw.

/// No control characters, nothing that turns text around or takes no room, runs of space made
/// one, and cut in the middle past `max` characters, so that both ends can still be read.
pub fn plain(s: &str, max: usize) -> String {
    let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let seen: Vec<char> = words.chars().filter(|&c| visible(c)).collect();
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
}
