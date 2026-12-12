//! Fuzzy matching for the jump (`Z`): a subsequence of the query must appear in the text, and
//! the best alignment scores higher for consecutive characters, characters after a separator
//! or a lower-to-upper change, and the start of the text. Smart case.

const SCORE_MATCH: i32 = 16;
const BONUS_CONSECUTIVE: i32 = 18;
const BONUS_BOUNDARY: i32 = 8;
const BONUS_FIRST: i32 = 4;
const PENALTY_GAP: i32 = 1;
const MAX_TEXT: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    /// Character indexes of the matched characters in the text, for highlighting.
    pub positions: Vec<usize>,
}

fn boundary(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => matches!(p, '/' | '-' | '_' | '.' | ' ' | ':') || (p.is_lowercase() && c.is_uppercase()),
    }
}

/// Scores `text` against `query`, or `None` if the query is not a subsequence of it.
pub fn fuzzy_match(query: &str, text: &str) -> Option<Match> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            positions: vec![],
        });
    }
    let t: Vec<char> = text.chars().collect();
    if t.len() > MAX_TEXT || q.len() > t.len() {
        return None;
    }
    let smart_insensitive = !q.iter().any(|c| c.is_uppercase());
    let eq = |a: char, b: char| {
        if smart_insensitive {
            a.to_lowercase().eq(b.to_lowercase())
        } else {
            a == b
        }
    };
    let (n, m) = (t.len(), q.len());
    // best[j][i]: best score matching q[..=j] with q[j] at t[i]; from[j][i]: where q[j-1] was.
    const NONE: i32 = i32::MIN / 2;
    let mut best = vec![vec![NONE; n]; m];
    let mut from = vec![vec![usize::MAX; n]; m];
    for j in 0..m {
        // Best of the previous row up to each column, to keep this O(n*m).
        let mut run_best = NONE;
        let mut run_at = usize::MAX;
        for i in 0..n {
            // The best previous-row entry at a column before `i - 1`, less a gap point for
            // every column between it and `i`. The entry right before `i` is handled apart:
            // it gets the consecutive bonus, which can make it win over a better score.
            if j > 0 && i >= 2 {
                if run_best > NONE {
                    run_best -= PENALTY_GAP;
                }
                let k = best[j - 1][i - 2];
                if k > NONE && k - PENALTY_GAP >= run_best {
                    run_best = k - PENALTY_GAP;
                    run_at = i - 2;
                }
            }
            if !eq(q[j], t[i]) {
                continue;
            }
            let bonus = if boundary(if i == 0 { None } else { Some(t[i - 1]) }, t[i]) {
                if i == 0 {
                    BONUS_BOUNDARY + BONUS_FIRST
                } else {
                    BONUS_BOUNDARY
                }
            } else {
                0
            };
            if j == 0 {
                best[j][i] = SCORE_MATCH + bonus - PENALTY_GAP * (i.min(3) as i32);
            } else if i >= 1 {
                let adj = best[j - 1][i - 1];
                let adj = if adj > NONE { adj + BONUS_CONSECUTIVE } else { NONE };
                let (prev, at) = if adj >= run_best {
                    (adj, i - 1)
                } else {
                    (run_best, run_at)
                };
                if prev > NONE {
                    best[j][i] = prev + SCORE_MATCH + bonus;
                    from[j][i] = at;
                }
            }
        }
    }
    let (mut at, mut score) = (usize::MAX, NONE);
    for (i, &b) in best[m - 1].iter().enumerate() {
        if b > score {
            score = b;
            at = i;
        }
    }
    if at == usize::MAX {
        return None;
    }
    let mut positions = vec![0; m];
    let mut i = at;
    for j in (0..m).rev() {
        positions[j] = i;
        if j > 0 {
            i = from[j][i];
        }
    }
    Some(Match { score, positions })
}

/// The best `limit` of `items`, highest score first; ties keep the order given (so the caller's
/// ranking, say frecency, breaks them).
pub fn rank<'a, T>(
    query: &str,
    items: &'a [T],
    text: impl Fn(&T) -> String,
    limit: usize,
) -> Vec<(&'a T, Match)> {
    let mut v: Vec<(usize, &T, Match)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, it)| fuzzy_match(query, &text(it)).map(|m| (i, it, m)))
        .collect();
    v.sort_by(|a, b| b.2.score.cmp(&a.2.score).then(a.0.cmp(&b.0)));
    v.into_iter().take(limit).map(|(_, it, m)| (it, m)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(q: &str, t: &str) -> Option<i32> {
        fuzzy_match(q, t).map(|m| m.score)
    }

    #[test]
    fn subsequences_only() {
        assert!(s("hct", "hecate").is_some());
        assert!(s("hcx", "hecate").is_none());
        assert!(s("abc", "ab").is_none());
        assert_eq!(s("", "anything"), Some(0));
    }

    #[test]
    fn smart_case() {
        assert!(s("hec", "HECATE").is_some());
        assert!(s("Hec", "hecate").is_none());
        assert!(s("Hec", "Hecate").is_some());
    }

    #[test]
    fn consecutive_beats_scattered() {
        assert!(s("cat", "hecate").unwrap() > s("cat", "c_a_t").unwrap());
        assert!(s("sat", "satchel").unwrap() > s("sat", "a_s_a_t").unwrap());
    }

    #[test]
    fn boundaries_and_the_start_win() {
        // The `s` of `src` after a slash beats one in the middle of a word.
        assert!(s("src", "a/src").unwrap() > s("src", "aasrc").unwrap());
        assert!(s("sc", "satchel").unwrap() > s("sc", "xxsatchel").unwrap());
        assert!(s("fb", "foo_bar").unwrap() > s("fb", "foobar").unwrap());
        assert!(s("fb", "fooBar").unwrap() > s("fb", "foobar").unwrap());
    }

    #[test]
    fn positions_point_at_the_matched_characters() {
        let m = fuzzy_match("sat", "a/satchel").unwrap();
        assert_eq!(m.positions, [2, 3, 4]);
        let m = fuzzy_match("hl", "hecate/hl").unwrap();
        // The consecutive pair at the end beats the two scattered characters at the start.
        assert_eq!(m.positions, [7, 8]);
        for (q, t) in [("abc", "aXbXc"), ("ee", "eeee"), ("xyz", "x y z")] {
            let m = fuzzy_match(q, t).unwrap();
            let chars: Vec<char> = t.chars().collect();
            let got: String = m.positions.iter().map(|&i| chars[i]).collect();
            assert_eq!(got, q);
            assert!(m.positions.windows(2).all(|w| w[0] < w[1]));
        }
    }

    #[test]
    fn rank_orders_and_breaks_ties_by_input_order() {
        let items = ["xx/hecate", "hecate", "h_e_c", "nothing", "hecate2"];
        let r = rank("hec", &items, |s| s.to_string(), 10);
        let names: Vec<&str> = r.iter().map(|(s, _)| **s).collect();
        assert_eq!(names[0], "hecate");
        assert!(!names.contains(&"nothing"));
        assert_eq!(names.len(), 4);
        let r = rank("hec", &items, |s| s.to_string(), 2);
        assert_eq!(r.len(), 2);
        // Equal scores: the earlier item first.
        let same = ["ab", "ab"];
        let r = rank("ab", &same, |s| s.to_string(), 2);
        assert!(std::ptr::eq(r[0].0, &same[0]));
    }

    #[test]
    fn long_texts_are_refused_not_slow() {
        let long = "a".repeat(MAX_TEXT + 1);
        assert!(fuzzy_match("a", &long).is_none());
        let ok = "a".repeat(MAX_TEXT);
        assert!(fuzzy_match("aaaa", &ok).is_some());
    }

    #[test]
    fn unicode() {
        assert!(s("café", "Le Café").is_some());
        assert_eq!(fuzzy_match("é", "café").unwrap().positions, [3]);
    }
}
