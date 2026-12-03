//! Word and phrase corrections applied to every transcript, from top to bottom.

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Replacement {
    pub find: String,
    pub replacement: String,
    pub match_case: bool,
    pub whole_words: bool,
}

impl Default for Replacement {
    fn default() -> Self {
        Self { find: String::new(), replacement: String::new(), match_case: false, whole_words: true }
    }
}

pub fn apply(rules: &[Replacement], text: &str) -> String {
    rules.iter().fold(text.to_owned(), |text, rule| {
        if rule.find.is_empty() {
            return text;
        }
        let Ok(pattern) = RegexBuilder::new(&regex::escape(&rule.find)).case_insensitive(!rule.match_case).build() else {
            return text;
        };
        let mut out = String::with_capacity(text.len());
        let mut copied = 0;
        for found in pattern.find_iter(&text) {
            // The regex crate has no lookaround, so the neighbors are checked here.
            if rule.whole_words && (ends_in_word(&text[..found.start()]) || starts_in_word(&text[found.end()..])) {
                continue;
            }
            out.push_str(&text[copied..found.start()]);
            out.push_str(&rule.replacement);
            copied = found.end();
        }
        out.push_str(&text[copied..]);
        out
    })
}

static WORD_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}_]").unwrap());
static WORD_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{M}\p{N}_]$").unwrap());

fn starts_in_word(text: &str) -> bool {
    WORD_START.is_match(text)
}

fn ends_in_word(text: &str) -> bool {
    WORD_END.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(find: &str, replacement: &str) -> Replacement {
        Replacement { find: find.into(), replacement: replacement.into(), ..Default::default() }
    }

    #[test]
    fn whole_words_leave_longer_words_alone() {
        let rules = [rule("salute", "salut")];
        assert_eq!(apply(&rules, "Salute, saluted. salute"), "salut, saluted. salut");
    }

    #[test]
    fn inside_words_and_case_follow_the_rule() {
        let inside = Replacement { whole_words: false, ..rule("cat", "dog") };
        assert_eq!(apply(&[inside], "Cat concat"), "dog condog");
        let exact = Replacement { match_case: true, ..rule("Cat", "dog") };
        assert_eq!(apply(&[exact], "Cat cat"), "dog cat");
    }

    #[test]
    fn rules_run_in_order_and_replacement_is_literal() {
        let rules = [rule("a.b", "$1"), rule("$1", "done")];
        assert_eq!(apply(&rules, "a.b axb"), "done axb");
    }
}
