//! Labels, and the places they go to. Pure: no Neovim here.

/// `n` labels made of `keys` (at least two), the shortest first. None is the
/// start of another, so the last key of one is enough to know it.
pub fn labels(keys: &[char], n: usize) -> Vec<String> {
    let mut short: Vec<String> = keys.iter().map(char::to_string).collect();
    let mut long = Vec::new();
    // Too few: the last of the shortest makes way for longer ones.
    while short.len() + long.len() < n {
        if let Some(label) = short.pop() {
            long.extend(keys.iter().map(|k| format!("{label}{k}")));
        }
        if short.is_empty() {
            short = std::mem::take(&mut long);
        }
    }
    short.append(&mut long);
    short.truncate(n);
    short
}

/// The byte columns the words of `line` start at.
pub fn word_starts(line: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut in_word = false;
    for (i, c) in line.char_indices() {
        let word = c.is_alphanumeric() || c == '_';
        if word && !in_word {
            starts.push(i);
        }
        in_word = word;
    }
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_short_as_they_can_be() {
        let keys = ['a', 'b', 'c'];
        assert_eq!(labels(&keys, 2), ["a", "b"]);
        assert_eq!(labels(&keys, 5), ["a", "b", "ca", "cb", "cc"]);
        assert_eq!(labels(&keys, 6), ["a", "ca", "cb", "cc", "ba", "bb"]);
        assert!(labels(&keys, 0).is_empty());
    }

    #[test]
    fn none_starts_another() {
        for n in [1, 26, 27, 700, 3000] {
            let keys: Vec<char> = ('a'..='z').collect();
            let l = labels(&keys, n);
            assert_eq!(l.len(), n);
            assert!(l.is_sorted_by_key(|l| l.len()));
            let mut sorted = l.clone();
            sorted.sort();
            assert!(sorted.windows(2).all(|w| !w[1].starts_with(&w[0])));
        }
    }

    #[test]
    fn words() {
        assert_eq!(word_starts("a_b(c, été)-1"), [0, 4, 7, 14]);
        assert!(word_starts(" -> ").is_empty());
    }
}
