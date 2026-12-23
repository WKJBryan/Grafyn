//! Whether a text holds the words of a private one. `is_copy_of_any` finds equal texts only.
//! This also finds one sentence of a longer text, and ignores capitals, spaces and punctuation.

use super::constitution::without_note_prefix;
use crate::services::words::is_cjk;

/// A shared sentence with fewer words is no sign of a copy: many texts have a "Yes." in them.
const MIN_SHARED_WORDS: usize = 3;
const MIN_SHARED_CJK_LETTERS: usize = 4;

/// The words of a text, with each Chinese, Japanese or Korean letter as a word of its own.
pub(super) struct Words {
    all: Vec<String>,
    /// The index in `all` after the last word of each sentence.
    ends: Vec<usize>,
}

impl Words {
    pub(super) fn new(text: &str) -> Self {
        let mut all = Vec::new();
        let mut ends = Vec::new();
        let mut word = String::new();
        let mut chars = without_note_prefix(text).chars().peekable();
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
            let ends_sentence = matches!(c, '。' | '！' | '？' | '…' | '\n')
                || matches!(c, '.' | '!' | '?')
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
        Self { all, ends }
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
                cjk_letters >= MIN_SHARED_CJK_LETTERS
                    || sentence.len() - cjk_letters >= MIN_SHARED_WORDS
            })
            .any(|sentence| {
                other
                    .all
                    .windows(sentence.len())
                    .any(|part| part == sentence)
            })
    }

    /// Whether `text` holds the words of this private text: the whole of it as whole sentences,
    /// however short, or a longer sentence of either one inside the other.
    pub(super) fn are_in(&self, text: &Self) -> bool {
        let is_whole = |start: usize| {
            let end = start + self.all.len();
            text.ends.contains(&end) && text.all[start..end] == self.all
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
            (
                "Yes. I left because of my boss.",
                "Yes. We go on Monday.",
                false,
            ),
            ("免费。", "还是收费吧，免费的话没人来。", false),
            ("I hate travel.", "I like travel.", false),
            ("We are art.", "We are artists now.", false),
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
}
