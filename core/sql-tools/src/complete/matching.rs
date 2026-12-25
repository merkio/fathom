//! How well a typed word matches a name: exact, prefix, starts of words (`usad` and `ua` find
//! `user_address`), then a subsequence that begins at a word start.

use std::cell::RefCell;
use std::ops::Range;

/// Better matches compare lower.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Tier {
    Exact,
    Prefix,
    Words,
    Subsequence,
}

/// Longer typed words are only matched as prefixes: nobody abbreviates that far.
const MAX_FUZZY: usize = 40;
/// Longer names are only matched as prefixes, which bounds the word-start search.
const MAX_NAME: usize = 200;

pub(super) fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

pub(super) struct Pattern {
    typed: Vec<char>,
    /// Working memory, reused from name to name: thousands are matched on a keystroke.
    scratch: RefCell<Scratch>,
}

#[derive(Default)]
struct Scratch {
    /// Byte offset and character of the name.
    chars: Vec<(usize, char)>,
    lower: Vec<char>,
    starts: Vec<usize>,
    /// Positions of the word-start search that led nowhere.
    failed: Vec<bool>,
    /// Matched runs, as character positions.
    runs: Vec<(usize, usize)>,
}

impl Pattern {
    pub(super) fn new(typed: &str) -> Self {
        Self {
            typed: typed.chars().map(lower).collect(),
            scratch: RefCell::default(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.typed.is_empty()
    }

    /// How well `name` matches, without saying where.
    pub(super) fn tier(&self, name: &str) -> Option<Tier> {
        let q = &self.typed;
        if q.is_empty() {
            return Some(Tier::Prefix);
        }
        // Every tier is a subsequence: reject without doing more.
        let mut rest = name.chars().map(lower);
        if !q.iter().all(|c| rest.any(|n| n == *c)) {
            return None;
        }
        let mut head = name.chars().map(lower);
        if q.iter().all(|c| head.next() == Some(*c)) {
            return Some(if head.next().is_none() {
                Tier::Exact
            } else {
                Tier::Prefix
            });
        }
        if q.len() > MAX_FUZZY || name.len() > MAX_NAME {
            return None;
        }
        let scratch = &mut *self.scratch.borrow_mut();
        let Scratch {
            chars,
            lower: cand,
            starts,
            failed,
            runs,
        } = scratch;
        chars.clear();
        chars.extend(name.char_indices());
        cand.clear();
        cand.extend(chars.iter().map(|(_, c)| lower(*c)));
        word_starts(chars, starts);
        failed.clear();
        failed.resize((q.len() + 1) * (starts.len() + 1), false);
        runs.clear();
        if match_words(q, cand, starts, 0, 0, failed, runs) {
            runs.reverse();
            return Some(Tier::Words);
        }
        if q.len() < 2 {
            return None;
        }
        let first = starts.iter().copied().find(|s| cand[*s] == q[0])?;
        runs.clear();
        runs.push((first, first + 1));
        let mut at = first + 1;
        for c in &q[1..] {
            let found = at + cand[at..].iter().position(|n| n == c)?;
            match runs.last_mut() {
                Some(last) if last.1 == found => last.1 = found + 1,
                _ => runs.push((found, found + 1)),
            }
            at = found + 1;
        }
        Some(Tier::Subsequence)
    }

    /// The tier and the matched byte ranges of `name`.
    pub(super) fn matches(&self, name: &str) -> Option<(Tier, Vec<Range<usize>>)> {
        let tier = self.tier(name)?;
        if self.typed.is_empty() {
            return Some((tier, Vec::new()));
        }
        let byte = |at: usize| name.char_indices().nth(at).map_or(name.len(), |(b, _)| b);
        let ranges = match tier {
            Tier::Exact | Tier::Prefix => std::iter::once(0..byte(self.typed.len())).collect(),
            Tier::Words | Tier::Subsequence => self
                .scratch
                .borrow()
                .runs
                .iter()
                .map(|&(a, b)| byte(a)..byte(b))
                .collect(),
        };
        Some((tier, ranges))
    }
}

/// Character positions where words start: after `_`, `-`, space or `.`, at a capital after a
/// lower-case letter, at the last capital of a run, and where digits begin.
fn word_starts(chars: &[(usize, char)], starts: &mut Vec<usize>) {
    let separator = |c: char| matches!(c, '_' | '-' | ' ' | '.' | '$');
    starts.clear();
    starts.extend((0..chars.len()).filter(|&i| {
        let c = chars[i].1;
        if separator(c) {
            return false;
        }
        let Some(prev) = i.checked_sub(1).map(|p| chars[p].1) else {
            return true;
        };
        separator(prev)
            || (c.is_uppercase() && !prev.is_uppercase())
            || (c.is_uppercase() && chars.get(i + 1).is_some_and(|(_, n)| n.is_lowercase()))
            || (c.is_ascii_digit() && !prev.is_ascii_digit())
    }));
}

/// Splits `q[qi..]` into pieces that are each a prefix of a later word. Runs come out reversed.
fn match_words(
    q: &[char],
    cand: &[char],
    starts: &[usize],
    qi: usize,
    word: usize,
    failed: &mut [bool],
    runs: &mut Vec<(usize, usize)>,
) -> bool {
    if qi == q.len() {
        return true;
    }
    let state = qi * (starts.len() + 1) + word;
    if failed.get(state) == Some(&true) {
        return false;
    }
    for (w, &start) in starts.iter().enumerate().skip(word) {
        let length = q[qi..]
            .iter()
            .zip(&cand[start..])
            .take_while(|(a, b)| a == b)
            .count();
        for take in (1..=length).rev() {
            if match_words(q, cand, starts, qi + take, w + 1, failed, runs) {
                runs.push((start, start + take));
                return true;
            }
        }
    }
    if let Some(f) = failed.get_mut(state) {
        *f = true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier(typed: &str, name: &str) -> Option<Tier> {
        Pattern::new(typed).matches(name).map(|m| m.0)
    }

    fn marked(typed: &str, name: &str) -> String {
        let ranges = Pattern::new(typed).matches(name).expect("match").1;
        ranges
            .iter()
            .map(|r| &name[r.clone()])
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn tiers() {
        assert_eq!(tier("user", "User"), Some(Tier::Exact));
        assert_eq!(tier("use", "user_address"), Some(Tier::Prefix));
        assert_eq!(tier("usad", "user_address"), Some(Tier::Words));
        assert_eq!(tier("ua", "user_address"), Some(Tier::Words));
        assert_eq!(tier("oi", "orderItems"), Some(Tier::Words));
        assert_eq!(tier("addr", "user_address"), Some(Tier::Words));
        assert_eq!(tier("hs", "HTTPServer"), Some(Tier::Words));
        assert_eq!(tier("urds", "user_address"), Some(Tier::Subsequence));
        assert_eq!(tier("sr", "user_address"), None, "not at a word start");
        assert_eq!(tier("i", "email"), None, "one letter must start a word");
        assert_eq!(tier("x", "user"), None);
    }

    #[test]
    fn matched_ranges() {
        assert_eq!(marked("usad", "user_address"), "us|ad");
        assert_eq!(marked("oi", "orderItems"), "o|I");
        assert_eq!(marked("use", "USER"), "USE");
        assert_eq!(marked("éa", "été_an"), "é|a");
    }

    #[test]
    fn repeated_letters_do_not_explode() {
        let name = "a_".repeat(90);
        assert_eq!(tier(&format!("{}b", "a".repeat(30)), &name), None);
    }
}
