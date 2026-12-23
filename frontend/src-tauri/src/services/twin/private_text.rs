//! Whether a text holds the words of a private one. `is_copy_of_any` finds equal texts only.
//! This also finds one sentence of a longer text, and ignores capitals, spaces and punctuation.

use super::constitution::without_note_prefix;
use super::shared::EXCERPT_MAX_CHARS;
use crate::services::words::is_cjk;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

/// A shared sentence with fewer words is no sign of a copy: many texts have a "Yes." in them.
const MIN_SHARED_WORDS: usize = 3;
const MIN_SHARED_CJK_LETTERS: usize = 4;
/// A sentence that is only a part of both texts needs more: many questions end in "What do you
/// think?".
const MIN_PART_WORDS: usize = 5;
const MIN_PART_CJK_LETTERS: usize = 7;

/// The words of a text, with each Chinese, Japanese or Korean letter as a word of its own.
pub(super) struct Words {
    all: Vec<String>,
    /// The index in `all` after the last word of each sentence.
    ends: Vec<usize>,
    /// Every run of three words, to rule out most sentences without a search.
    runs: HashSet<u64>,
}

fn run_hash(run: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    run.hash(&mut hasher);
    hasher.finish()
}

impl Words {
    pub(super) fn new(text: &str) -> Self {
        let mut all = Vec::new();
        let mut ends = Vec::new();
        let mut word = String::new();
        let text = without_note_prefix(text);
        // `excerpt` can cut inside a word, which then equals no word of the full text.
        let is_cut = text.ends_with("...") && text.chars().count() == EXCERPT_MAX_CHARS + 3;
        let in_cut_word = |c: char| is_cut && !c.is_whitespace() && !is_cjk(c);
        let mut chars = text.trim_end_matches(in_cut_word).chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_alphanumeric() && !is_cjk(c) {
                word.extend(c.to_lowercase());
                continue;
            }
            // Models and phones change the apostrophe of "don't".
            if matches!(c, '\'' | '’') {
                continue;
            }
            if !word.is_empty() {
                all.push(std::mem::take(&mut word));
            }
            if is_cjk(c) {
                all.push(c.to_string());
            }
            // Not in "3.5" or "grafyn.app".
            let ends_sentence = matches!(
                c,
                '。' | '．' | '｡' | '！' | '？' | '؟' | '۔' | '।' | '…' | '\n'
            ) || matches!(c, '.' | '!' | '?')
                && chars
                    .peek()
                    .is_none_or(|next| !next.is_alphanumeric() || is_cjk(*next));
            if ends_sentence {
                ends.push(all.len());
            }
        }
        if !word.is_empty() {
            all.push(word);
        }
        ends.push(all.len());
        ends.dedup();
        ends.retain(|end| *end > 0);
        let runs = all.windows(MIN_SHARED_WORDS).map(run_hash).collect();
        Self { all, ends, runs }
    }

    fn starts(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(0).chain(self.ends.iter().copied())
    }

    fn has_long_sentence_in(&self, other: &Self) -> bool {
        let sentences = self.starts().zip(&self.ends);
        sentences
            .map(|(start, end)| &self.all[start..*end])
            .filter(|sentence| {
                let is_cjk_word = |word: &&String| word.starts_with(is_cjk);
                let cjk_letters = sentence.iter().filter(is_cjk_word).count();
                let (min_letters, min_words) = if sentence.len() == self.all.len() {
                    (MIN_SHARED_CJK_LETTERS, MIN_SHARED_WORDS)
                } else {
                    (MIN_PART_CJK_LETTERS, MIN_PART_WORDS)
                };
                cjk_letters >= min_letters || sentence.len() - cjk_letters >= min_words
            })
            .filter(|sentence| {
                other
                    .runs
                    .contains(&run_hash(&sentence[..MIN_SHARED_WORDS]))
            })
            .any(|sentence| {
                other
                    .all
                    .windows(sentence.len())
                    .any(|part| part == sentence)
            })
    }

    /// One word, such as "No." or "Money", is in many texts that have nothing in common.
    pub(super) fn is_one_word(&self) -> bool {
        self.all.len() < 2
    }

    /// Whether `text` holds the words of this private text: the whole of it as whole sentences
    /// (one word only when it is all of `text`), or a longer sentence of either one inside the
    /// other.
    pub(super) fn are_in(&self, text: &Self) -> bool {
        let is_whole = |start: usize| {
            let end = start + self.all.len();
            text.ends.contains(&end)
                && text.all[start..end] == self.all
                && (!self.is_one_word() || text.is_one_word())
        };
        !self.all.is_empty()
            && (text.starts().any(is_whole)
                || self.has_long_sentence_in(text)
                || text.has_long_sentence_in(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_found_with_a_label_other_punctuation_or_only_one_sentence() {
        let cases = [
            // private text, other text, whether the other one must stay hidden
            ("I hate travel.", "I hate travel.", true),
            ("I hate travel", "I hate travel.", true),
            (
                "I hate travel.",
                "I hate travel. So I took the remote job.",
                true,
            ),
            (
                "Note-backed preference: I hate travel",
                "I hate travel.",
                true,
            ),
            ("I hate travel.", "Interview finding: i hate  TRAVEL", true),
            (
                "I left because of my boss. I never told anyone.",
                "I never told anyone.",
                true,
            ),
            (
                "I left because of my boss",
                "I left because of my boss, so I took the offer.",
                true,
            ),
            (
                "I left because of my boss, so I took the offer.",
                "I left because of my boss.",
                true,
            ),
            ("I don't trust him.", "I don’t trust him!", true),
            ("我讨厌出差。", "我讨厌出差，所以选了远程的工作。", true),
            ("我讨厌出差，所以选了远程的工作。", "我讨厌出差。", true),
            ("我讨厌出差。", "我喜欢出差。", false),
            // Short, but the whole private text and whole sentences of the other one.
            ("Yes.", "Yes.", true),
            ("No. Never.", "Sell it? No. Never. We stay.", true),
            ("I quit.", "\"I quit.\" That is what I said.", true),
            ("I quit.", "**I quit.** Then I slept.", true),
            ("I quit.", "I quit… Then I slept.", true),
            ("不干。", "不干.我走了", true),
            ("Version 3", "Version 3.5 is out", false),
            ("Yes.", "Yes, we go on Monday.", false),
            ("Yes.", "Yes. We go on Monday.", false),
            (
                "Yes. I left because of my boss.",
                "Yes. We go on Monday.",
                false,
            ),
            ("免费。", "还是收费吧，免费的话没人来。", false),
            ("I hate travel.", "I like travel.", false),
            ("We are art.", "We are artists now.", false),
            // A common sentence in two longer texts.
            (
                "My ex wants the house. What do you think?",
                "Buy the red bike? What do you think?",
                false,
            ),
            ("我想离婚。你怎么看？", "买自行车吗？你怎么看？", false),
            (
                "I have debts at two banks. Do I sell?",
                "I have debts at two banks. Do I tell her?",
                true,
            ),
            (
                "मुझे नौकरी से नफ़रत है। कल बताऊँगा।",
                "मुझे नौकरी से नफ़रत है। अब सोता हूँ।",
                true,
            ),
            (
                "هل أترك عملي بسبب مديري اليوم؟ نعم.",
                "هل أترك عملي بسبب مديري اليوم؟ لا.",
                true,
            ),
            // The known limit: the same thing in other words.
            (
                "I left because of my boss.",
                "My boss was the reason I quit.",
                false,
            ),
            ("", "Anything", false),
            ("...", "", false),
        ];
        for (private, text, hidden) in cases {
            assert_eq!(
                Words::new(private).are_in(&Words::new(text)),
                hidden,
                "{private:?} in {text:?}"
            );
        }
    }

    #[test]
    fn a_sentence_cut_for_an_excerpt_is_found_in_the_full_one() {
        let full = format!("I left {} because of my boss", "very ".repeat(60));
        let cut = crate::services::twin::shared::excerpt(&full);
        assert!(cut.ends_with("ver...") || cut.ends_with("very..."));
        for text in [&full, &format!("{full}. I slept.")] {
            assert!(Words::new(&cut).are_in(&Words::new(text)));
        }
        // These scripts have few spaces, so little goes with the last word.
        let start = "用 Python 你说过很多话。我讨厌我的工作因为老板很坏。";
        let cut = crate::services::twin::shared::excerpt(&format!("{start}{}", "很".repeat(220)));
        assert!(Words::new("我讨厌我的工作因为老板很坏").are_in(&Words::new(&cut)));
        // The user's own dots cut nothing.
        assert!(!Words::new("I hate my job...").are_in(&Words::new("I hate my car.")));
    }
}
