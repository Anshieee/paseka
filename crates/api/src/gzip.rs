//! `Content-Encoding: gzip` (RFC 1952) of an answer: a deflate stream of `miniz_oxide` in the
//! gzip frame, its CRC-32 computed here (ADR-0146).

use std::sync::OnceLock;

/// The level of `index.html`, compressed once per daemon life.
pub const INDEX_LEVEL: u8 = 9;
/// The level of a JSON answer, compressed per request: fast, most of the gain.
pub const ANSWER_LEVEL: u8 = 3;
/// The smallest body worth compressing.
pub const MIN_BYTES: usize = 1024;

/// `data` as a raw deflate stream at `level` (0 to 10).
pub fn deflate(data: &[u8], level: u8) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec(data, level)
}

/// `data` as a gzip member at deflate `level` (0 to 10).
pub fn compress(data: &[u8], level: u8) -> Vec<u8> {
    member(&deflate(data, level), crc32(data), data.len())
}

/// The gzip member of the raw deflate stream `deflated`, whose data has `len` bytes and the
/// CRC-32 `crc`.
pub fn member(deflated: &[u8], crc: u32, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(deflated.len() + 18);
    // ID1 ID2, CM deflate, no flags, no mtime, no extra flags, OS unknown.
    out.extend_from_slice(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff]);
    out.extend_from_slice(deflated);
    out.extend_from_slice(&crc.to_le_bytes());
    // ISIZE: the length modulo 2^32 (RFC 1952 section 2.3.1).
    out.extend_from_slice(
        &u32::try_from(len & 0xffff_ffff)
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    out
}

/// Whether the request's `Accept-Encoding` takes gzip (a `q=0` refuses it).
pub fn accepted(accept_encoding: Option<&str>) -> bool {
    accept_encoding.is_some_and(|value| {
        value.split(',').any(|item| {
            let mut parts = item.split(';').map(str::trim);
            let name = parts.next().unwrap_or("");
            (name.eq_ignore_ascii_case("gzip") || name == "*")
                && !parts.any(|p| {
                    p.strip_prefix("q=")
                        .is_some_and(|q| q.parse::<f32>().is_ok_and(|q| q <= 0.0))
                })
        })
    })
}

/// The CRC-32 of ISO 3309 that gzip carries.
pub fn crc32(data: &[u8]) -> u32 {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [0u32; 256];
        for (n, slot) in (0u32..).zip(table.iter_mut()) {
            let mut c = n;
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *slot = c;
        }
        table
    });
    !data.iter().fold(!0u32, |c, &b| {
        table[usize::from(c.to_le_bytes()[0] ^ b)] ^ (c >> 8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gzip_member_inflates_to_its_data_and_carries_its_crc_and_size() {
        let data = "Пасека, the dashboard. ".repeat(400);
        let gz = compress(data.as_bytes(), INDEX_LEVEL);
        assert!(gz.len() * 5 < data.len(), "{} of {}", gz.len(), data.len());
        assert_eq!(&gz[..3], &[0x1f, 0x8b, 8]);
        let body = &gz[10..gz.len() - 8];
        let inflated = miniz_oxide::inflate::decompress_to_vec(body).unwrap();
        assert_eq!(inflated, data.as_bytes());
        let trailer = &gz[gz.len() - 8..];
        assert_eq!(trailer[..4], crc32(data.as_bytes()).to_le_bytes());
        assert_eq!(
            trailer[4..],
            u32::try_from(data.len()).unwrap().to_le_bytes()
        );
    }

    #[test]
    fn crc32_of_the_check_string() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn accept_encoding() {
        assert!(accepted(Some("gzip, deflate, br")));
        assert!(accepted(Some("br;q=1.0, GZIP;q=0.5")));
        assert!(accepted(Some("*")));
        assert!(!accepted(Some("gzip;q=0")));
        assert!(!accepted(Some("br, deflate")));
        assert!(!accepted(Some("gzipx")));
        assert!(!accepted(None));
    }
}
