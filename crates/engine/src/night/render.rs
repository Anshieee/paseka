//! The messages of stage c's transcripts, each cut to a character cap.

/// What a cut message ends with.
pub const CUT_MARK: &str = " [...]";

/// One message of a transcript.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// The entry's `seq`.
    pub seq: u64,
    /// The item's id.
    pub id: String,
    /// The author.
    pub who: String,
    /// Unix time of the message, when the source gave one.
    pub at: Option<f64>,
    /// The text, cut to the cap and marked when cut.
    pub text: String,
}

/// `text` cut to `chars` characters, marked when cut or when the archive cut it already.
#[must_use]
pub fn cut(text: &str, chars: usize, truncated: bool) -> String {
    let text = text.trim();
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}{CUT_MARK}", &text[..at]),
        None if truncated => format!("{text}{CUT_MARK}"),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_marks_long_and_archive_cut_text() {
        assert_eq!(cut("  hello  ", 10, false), "hello");
        assert_eq!(cut("привет мир", 6, false), "привет [...]");
        assert_eq!(cut("short", 10, true), "short [...]");
    }
}
