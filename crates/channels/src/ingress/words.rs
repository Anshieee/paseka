//! The texts of the ingress in the install language: the command replies the owner reads and the
//! labels and notes the agent reads. The words are in `ingress.en.txt` and `ingress.ru.txt`.

use paseka_contracts::config::Language;

use crate::locale;

const EN: &str = include_str!("ingress.en.txt");
/// The same in Russian (ADR-0155).
const RU: &str = include_str!("ingress.ru.txt");

/// The text of `key` in `language`, else in English.
pub(super) fn words(language: Language, key: &'static str) -> &'static str {
    locale::words(EN, RU, language, key)
}

/// The text of `key` with its placeholder `{name}` filled with `value`.
pub(super) fn filled(language: Language, key: &'static str, name: &str, value: &str) -> String {
    words(language, key).replace(&format!("{{{name}}}"), value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_have_the_same_keys_and_placeholders() {
        let lines = |text: &'static str| -> Vec<(&str, usize)> {
            text.lines()
                .map(|line| {
                    let (key, words) = line.split_once(" = ").unwrap_or((line, ""));
                    assert!(!words.is_empty(), "{line}");
                    (key, words.matches('{').count())
                })
                .collect()
        };
        assert_eq!(lines(EN), lines(RU));
    }
}
