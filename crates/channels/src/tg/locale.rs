//! The texts of a locale file: one `key = text` line per key (ADR-0155).

use paseka_contracts::config::Language;

/// The line of `key` in `language`, else in English, else the key itself; `en` and `ru` are the
/// English and the Russian locale file.
pub(super) fn words(
    en: &'static str,
    ru: &'static str,
    language: Language,
    key: &'static str,
) -> &'static str {
    let find = |text: &'static str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "))
    };
    let own = match language {
        Language::Ru => find(ru),
        Language::En => None,
    };
    own.or_else(|| find(en)).unwrap_or(key)
}
