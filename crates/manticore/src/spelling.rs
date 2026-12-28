//! Decides which words of a query to replace. Manticore's own `fuzzy` option
//! is not used: it made results worse, even for words without mistakes.

/// Each unknown word costs a request.
pub(crate) const MAX_CORRECTIONS: usize = 8;
/// Shorter words resemble too many others.
const MIN_LETTERS: usize = 4;
/// From this length, a word may have two mistakes.
const LONG_WORD: usize = 8;
const MIN_BEGINNING: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Word<'a> {
    pub(crate) text: &'a str,
    /// Where it starts in the query, in bytes.
    pub(crate) start: usize,
}

/// Splits like Manticore does, which takes every symbol as a space.
pub(crate) fn words(text: &str) -> Vec<Word<'_>> {
    let mut words = Vec::new();
    let mut rest = 0;
    for part in text.split(|c: char| !c.is_alphanumeric()) {
        if !part.is_empty() {
            words.push(Word {
                text: part,
                start: rest,
            });
        }
        rest += part.len();
        rest += text[rest..].chars().next().map_or(0, char::len_utf8);
    }
    words
}

/// Whether Manticore indexes these letters: Latin, Greek and Cyrillic. It skips
/// others, which would shift the positions of the words after them.
pub(crate) fn is_indexed(word: &str) -> bool {
    word.chars().all(|c| c < '\u{530}')
}

/// Whether `normalized` can be `word` in lowercase and without accents.
pub(crate) fn is_same_word(word: &str, normalized: &str) -> bool {
    word.chars().count() == normalized.chars().count()
        && word
            .chars()
            .zip(normalized.chars())
            .all(|(a, b)| !a.is_ascii() || a.eq_ignore_ascii_case(&b))
}

/// Codes such as `900` are close to many others that mean something else.
pub(crate) fn can_be_misspelled(word: &str) -> bool {
    word.chars().count() >= MIN_LETTERS && word.chars().all(char::is_alphabetic)
}

pub(crate) fn can_be_unfinished(word: &str) -> bool {
    word.chars().count() >= MIN_BEGINNING
}

/// The most similar suggestion; among equals, the one in more documents.
pub(crate) fn closest(word: &str, suggestions: Vec<(String, u64)>) -> Option<String> {
    let allowed = if word.chars().count() < LONG_WORD {
        1
    } else {
        2
    };
    suggestions
        .into_iter()
        .map(|(text, documents)| (mistakes(word, &text), std::cmp::Reverse(documents), text))
        .filter(|(mistakes, ..)| *mistakes <= allowed)
        .min()
        .map(|(.., text)| text)
}

/// Letters added, missing, changed or swapped with the next one.
fn mistakes(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut two_above = Vec::new();
    let mut above: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let changed = above[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut fewest = changed.min(above[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                fewest = fewest.min(two_above[j - 2] + 1);
            }
            row.push(fewest);
        }
        two_above = std::mem::replace(&mut above, row);
    }
    above[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistakes_count_swapped_letters_once() {
        for (a, b, expected) in [
            ("funda", "funda", 0),
            ("fubda", "funda", 1),
            ("fnda", "funda", 1),
            ("funnda", "funda", 1),
            ("fudna", "funda", 1),
            ("auricualres", "auriculares", 1),
            ("mesa", "silla", 4),
            ("", "ab", 2),
        ] {
            assert_eq!(mistakes(a, b), expected, "{a} and {b}");
            assert_eq!(mistakes(b, a), expected, "{b} and {a}");
        }
    }

    #[test]
    fn short_words_allow_one_mistake_and_long_words_two() {
        let suggest = |word, text: &str| closest(word, vec![(text.into(), 1)]);
        assert_eq!(suggest("fubda", "funda").as_deref(), Some("funda"));
        assert_eq!(suggest("fubfa", "funda"), None);
        assert_eq!(
            suggest("aurculrres", "auriculares").as_deref(),
            Some("auriculares")
        );
        assert_eq!(suggest("arclrres", "auriculares"), None);
        let tied = vec![("mesa".into(), 1), ("misa".into(), 9), ("masa".into(), 9)];
        assert_eq!(closest("mxsa", tied).as_deref(), Some("masa"));
    }

    #[test]
    fn words_keep_their_place_in_the_query() {
        let text = " ¿Funda, a_b wh-1000? é";
        let found = words(text);
        let texts: Vec<_> = found.iter().map(|word| word.text).collect();
        assert_eq!(texts, ["Funda", "a", "b", "wh", "1000", "é"]);
        for word in found {
            assert!(text[word.start..].starts_with(word.text), "{word:?}");
        }
        assert!(words(" ?* ").is_empty(), "symbols are not words");
    }

    #[test]
    fn a_word_is_recognized_without_its_accents() {
        assert!(is_same_word("Eléctrca", "electrca"));
        assert!(!is_same_word("mesa", "misa"), "another word");
        assert!(!is_same_word("mesas", "mesa"), "another length");
    }
}
