//! "Did you mean": the known name that a mistyped one is closest to, for the
//! core's diagnostics and for components' own.

/// The candidate closest to `word`, if it is close enough to be a likely
/// typo: within a third of the word's length in edits, case-insensitive,
/// with `_` and `-` equal. The first of several as close.
pub fn suggest<'c>(word: &str, candidates: &[&'c str]) -> Option<&'c str> {
    let norm = |text: &str| text.to_ascii_lowercase().replace('_', "-");
    let limit = word.chars().count().div_ceil(3).max(1);
    let word = norm(word);
    candidates
        .iter()
        .map(|c| (edit_distance(&word, &norm(c)), *c))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// The Levenshtein distance between two names, in characters: how many are
/// inserted, deleted or replaced to make one the other.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            let next = (prev + cost).min(row[j] + 1).min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_are_close_names() {
        assert_eq!(suggest("entyr", &["entry", "edition"]), Some("entry"));
        assert_eq!(
            suggest("Strict_paths", &["strict-paths"]),
            Some("strict-paths")
        );
        assert_eq!(suggest("colour", &["entry", "edition"]), None);
        assert_eq!(suggest("iee", &["apa", "ieee"]), Some("ieee"));
        assert_eq!(suggest("harvard", &["apa", "ieee"]), None);
        assert_eq!(suggest("ac", &["ab", "ad"]), Some("ab"));
    }

    #[test]
    fn distances() {
        assert_eq!(edit_distance("accent", "acent"), 1);
        assert_eq!(edit_distance("a", "b"), 1);
        assert_eq!(edit_distance("a", "A"), 1);
        assert_eq!(edit_distance("", "abc"), 3);
    }
}
