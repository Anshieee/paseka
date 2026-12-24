//! The Russian texts of the crate: a locale file has one `key = text` line per key (ADR-0155). The
//! English is in the code.

/// The text of `key` in the locale file `file`, else `english`.
pub(crate) fn russian(file: &'static str, key: &str, english: &'static str) -> &'static str {
    file.lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "))
        .unwrap_or(english)
}
