//! The Russian texts of the program: one `key = text` line per key in `locale.ru.txt` (ADR-0155).
//! The English texts stand in the code.

const TEXTS: &str = include_str!("locale.ru.txt");

/// The Russian text of `key`; the key itself when the file has none.
pub(crate) fn text(key: &str) -> &str {
    TEXTS
        .lines()
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(" = "))
        .unwrap_or(key)
}

/// `template` with each `{name}` of `values` filled in, once: a value's own braces stay.
pub(crate) fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let known = after.split_once('}').and_then(|(name, tail)| {
            let (_, value) = values.iter().find(|(n, _)| *n == name)?;
            Some((*value, tail))
        });
        if let Some((value, tail)) = known {
            out.push_str(value);
            rest = tail;
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_has_one_key_and_a_text() {
        let mut keys = std::collections::BTreeSet::new();
        for line in TEXTS.lines() {
            let (key, words) = line.split_once(" = ").expect("a line without ` = `");
            assert!(keys.insert(key), "{key} twice");
            assert!(!words.trim().is_empty(), "{key} is empty");
            assert_eq!(text(key), words);
        }
        assert_eq!(text("no_such_key"), "no_such_key");
    }

    #[test]
    fn a_value_is_filled_in_once() {
        assert_eq!(
            fill("{a}: {b} {c}", &[("a", "{b}"), ("b", "2")]),
            "{b}: 2 {c}"
        );
    }
}
