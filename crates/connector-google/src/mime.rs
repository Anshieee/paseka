//! What a connector indexes of an RFC 5322 message: a header field unfolded with its RFC 2047
//! encoded words decoded, and the first `text/plain` part of its MIME body (RFC 2045, RFC 2046)
//! that is not an attachment, its transfer encoding and charset decoded. UTF-8, US-ASCII and
//! ISO-8859-1 are decoded; any other charset is read as UTF-8 with replacement characters.

use crate::b64;

/// Most levels of nested multipart bodies read.
const MAX_DEPTH: usize = 8;

/// The first header field `name` of `message`, unfolded, its encoded words decoded and trimmed;
/// none when the message has no such field.
pub fn header(message: &[u8], name: &str) -> Option<String> {
    let (head, _) = split(message);
    field(head, name).map(|value| decode_words(&value).trim().to_owned())
}

/// The first `text/plain` part of `message` that is not an attachment, decoded; none without
/// one.
pub fn plain_text(message: &[u8]) -> Option<String> {
    part_text(message, 0)
}

/// The plain text of the part `part` at nesting level `depth`.
fn part_text(part: &[u8], depth: usize) -> Option<String> {
    let (head, body) = split(part);
    let (media, params) = match field(head, "Content-Type") {
        Some(value) => media_type(&value),
        None => ("text/plain".to_owned(), Vec::new()),
    };
    if media.starts_with("multipart/") {
        if depth >= MAX_DEPTH {
            return None;
        }
        let boundary = param(&params, "boundary")?;
        return parts(body, boundary)
            .into_iter()
            .find_map(|inner| part_text(inner, depth + 1));
    }
    let attachment = field(head, "Content-Disposition")
        .is_some_and(|d| d.trim().to_ascii_lowercase().starts_with("attachment"));
    if media != "text/plain" || attachment {
        return None;
    }
    let encoding = field(head, "Content-Transfer-Encoding")
        .map(|e| e.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let bytes = match encoding.as_str() {
        "base64" => b64::decode(body)?,
        "quoted-printable" => quoted_printable(body, false),
        _ => body.to_vec(),
    };
    let charset = param(&params, "charset").unwrap_or("us-ascii");
    Some(
        known_text(charset, &bytes).unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned()),
    )
}

/// The header block and the body of `part`, split at its first empty line.
fn split(part: &[u8]) -> (&[u8], &[u8]) {
    for blank in [&b"\r\n"[..], &b"\n"[..]] {
        if let Some(body) = part.strip_prefix(blank) {
            return (&part[..0], body);
        }
    }
    let ends = [
        find(part, b"\r\n\r\n").map(|at| (at, at + 4)),
        find(part, b"\n\n").map(|at| (at, at + 2)),
    ];
    match ends.into_iter().flatten().min() {
        Some((end, start)) => (&part[..end], &part[start..]),
        None => (part, &part[part.len()..]),
    }
}

/// Where `needle` first starts in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The value of the first field `name` of the header block `head`, unfolded.
fn field(head: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    let mut found: Option<String> = None;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with([' ', '\t']) {
            if let Some(value) = found.as_mut() {
                value.push_str(line);
            }
            continue;
        }
        if found.is_some() {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.trim().eq_ignore_ascii_case(name)
        {
            found = Some(value.to_owned());
        }
    }
    found
}

/// The media type of a `Content-Type` value, lowercase, and its parameters, names lowercase and
/// values unquoted.
fn media_type(value: &str) -> (String, Vec<(String, String)>) {
    let mut pieces = value.split(';');
    let media = pieces
        .next()
        .map(|m| m.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let params = pieces
        .filter_map(|piece| {
            let (name, value) = piece.split_once('=')?;
            Some((
                name.trim().to_ascii_lowercase(),
                value.trim().trim_matches('"').to_owned(),
            ))
        })
        .collect();
    (media, params)
}

/// The value of the parameter `name`.
fn param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// The parts of the multipart `body` delimited by `boundary`; a part left open at the end of the
/// body counts.
fn parts<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let delimiter = format!("--{boundary}");
    let mut parts = Vec::new();
    let mut open: Option<usize> = None;
    let mut at = 0;
    while at < body.len() {
        let end = body[at..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(body.len(), |p| at + p + 1);
        let line = body[at..end].trim_ascii_end();
        if let Some(rest) = line.strip_prefix(delimiter.as_bytes())
            && (rest.is_empty() || rest.starts_with(b"--"))
        {
            if let Some(start) = open {
                parts.push(without_line_break(&body[start..at]));
            }
            if !rest.is_empty() {
                return parts;
            }
            open = Some(end);
        }
        at = end;
    }
    if let Some(start) = open {
        parts.push(&body[start..]);
    }
    parts
}

/// `bytes` without the line break that ends it, which belongs to the next delimiter.
fn without_line_break(bytes: &[u8]) -> &[u8] {
    bytes
        .strip_suffix(b"\r\n")
        .or_else(|| bytes.strip_suffix(b"\n"))
        .unwrap_or(bytes)
}

/// The bytes of quoted-printable `body` (RFC 2045 section 6.7), or of the `Q` encoding of an
/// encoded word when `word`, where `_` is a space.
fn quoted_printable(body: &[u8], word: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len());
    let mut at = 0;
    while at < body.len() {
        let byte = body[at];
        if byte == b'=' {
            let rest = &body[at + 1..];
            if rest.starts_with(b"\r\n") {
                at += 3;
                continue;
            }
            if rest.starts_with(b"\n") {
                at += 2;
                continue;
            }
            let digits = (
                rest.first().copied().and_then(hex),
                rest.get(1).copied().and_then(hex),
            );
            if let (Some(high), Some(low)) = digits {
                out.push((high << 4) | low);
                at += 3;
                continue;
            }
        }
        out.push(if word && byte == b'_' { b' ' } else { byte });
        at += 1;
    }
    out
}

/// The value of the hex digit `byte`.
fn hex(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

/// `bytes` in `charset` as text, for UTF-8, US-ASCII and ISO-8859-1; none for another charset.
fn known_text(charset: &str, bytes: &[u8]) -> Option<String> {
    match charset.to_ascii_lowercase().as_str() {
        "utf-8" | "utf8" | "us-ascii" | "ascii" => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        "iso-8859-1" | "iso8859-1" | "latin1" => {
            Some(bytes.iter().copied().map(char::from).collect())
        }
        _ => None,
    }
}

/// `value` with each encoded word `=?charset?B|Q?text?=` of a known charset decoded, and the
/// white space between two adjacent encoded words dropped (RFC 2047 section 6.2).
fn decode_words(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    let mut after_word = false;
    while let Some(start) = rest.find("=?") {
        let (before, from) = rest.split_at(start);
        if let Some((text, len)) = encoded_word(from) {
            if !(after_word && before.trim().is_empty()) {
                out.push_str(before);
            }
            out.push_str(&text);
            rest = &from[len..];
            after_word = true;
        } else {
            out.push_str(before);
            out.push_str("=?");
            rest = &from[2..];
            after_word = false;
        }
    }
    out.push_str(rest);
    out
}

/// The text of the encoded word at the start of `from` and its length in bytes; none when it is
/// no encoded word or its charset is unknown.
fn encoded_word(from: &str) -> Option<(String, usize)> {
    let inner = from.strip_prefix("=?")?;
    let (charset, after) = inner.split_once('?')?;
    let (encoding, after) = after.split_once('?')?;
    let end = after.find("?=")?;
    let text = &after[..end];
    if [charset, encoding, text]
        .iter()
        .any(|piece| piece.contains(char::is_whitespace))
    {
        return None;
    }
    let bytes = match encoding {
        "B" | "b" => b64::decode(text.as_bytes())?,
        "Q" | "q" => quoted_printable(text.as_bytes(), true),
        _ => return None,
    };
    let len = 2 + charset.len() + 1 + encoding.len() + 1 + end + 2;
    let charset = charset.split('*').next().unwrap_or(charset);
    Some((known_text(charset, &bytes)?, len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folded_field_unfolds_and_its_encoded_words_decode() {
        let message = b"From: =?UTF-8?B?U2VuZGVyIMOJ?=\r\n <one@example.test>\r\nSubject: =?utf-8?Q?caf=C3=A9_plan?= =?ISO-8859-1?Q?_=E9t=E9?= and more\r\n\r\nbody";
        assert_eq!(
            header(message, "from").as_deref(),
            Some("Sender \u{c9} <one@example.test>")
        );
        assert_eq!(
            header(message, "Subject").as_deref(),
            Some("caf\u{e9} plan \u{e9}t\u{e9} and more")
        );
        assert_eq!(header(message, "Date"), None);
        assert_eq!(
            decode_words("a =?x-unknown?Q?b?= c"),
            "a =?x-unknown?Q?b?= c"
        );
    }

    #[test]
    fn the_first_plain_part_of_nested_multiparts_decodes_and_attachments_are_skipped() {
        let message = b"Content-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
preamble\r\n\
--outer\r\n\
Content-Type: text/plain\r\n\
Content-Disposition: attachment; filename=a.txt\r\n\r\n\
not this\r\n\
--outer\r\n\
Content-Type: multipart/alternative; boundary=inner\r\n\r\n\
--inner\r\n\
Content-Type: text/html\r\n\r\n\
<p>no</p>\r\n\
--inner\r\n\
Content-Type: text/plain; charset=\"utf-8\"\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\r\n\
caf=C3=A9 at noon, a soft=\r\n\
\x20break\r\n\
--inner--\r\n\
--outer--\r\n";
        assert_eq!(
            plain_text(message).as_deref(),
            Some("caf\u{e9} at noon, a soft break")
        );
        let encoded = b"Content-Type: text/plain; charset=iso-8859-1\r\n\
Content-Transfer-Encoding: base64\r\n\r\n6XTp\r\n";
        assert_eq!(plain_text(encoded).as_deref(), Some("\u{e9}t\u{e9}"));
        assert_eq!(
            plain_text(b"Subject: s\n\nplain body\n").as_deref(),
            Some("plain body\n")
        );
        assert_eq!(plain_text(b"Content-Type: text/html\r\n\r\n<p>x</p>"), None);
    }
}
