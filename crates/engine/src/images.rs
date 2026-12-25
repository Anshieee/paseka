// Port: THIRD_PARTY_NOTICES.md#ref-agent
//! The owner's images of a turn as the model sees them: each local file read and attached inline
//! as an image block after the turn's text, as the reference attaches user images natively for a
//! model that takes them (ADR-0085). The journal keeps the text alone; only the copy of the input
//! each request of the turn sends carries the blocks.
//!
//! The requests label every image the owner's messages point to as `[Image imgN: …]`
//! ([`label`]); only the turn's own images come as pixels, an earlier one the model opens with
//! `view_image` (ADR-0184, a change on top of the reference).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::agent::block;
use crate::tools::VIEW_IMAGE;
use crate::wire::c4g::{Block, BlockType, MediaType, Message, Role};

/// How the channel points to an image of an owner message in its text, on a line of its own
/// (ADR-0085): this prefix, the path, `]`.
pub const POINTER: &str = "[Image attached at: ";

/// The images a request points to, `(id, path)` in order of first appearance: `img1`, `img2`, …
pub type Ids = Vec<(String, String)>;

/// A text block [`label`] changed: the index of its message, its own index in that message and
/// its text before the change.
pub type Original = (usize, usize, String);

/// Largest image file attached: its base64 stays within the 5 MiB a vendor takes per image.
pub const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024 / 4 * 3;

/// How much of an image file is read and encoded at a time, so that the file and its base64 are
/// never both in memory: a multiple of 3, for no padding in between.
const PIECE_BYTES: usize = 48 * 1024;

/// Rough tokens of one attached image in a pre-flight count, the reference's flat cost per
/// image instead of the length of its base64.
pub const IMAGE_TOKENS: usize = 1500;

/// The blocks of `paths` in order: an image block per file that can be attached, else a text
/// block that says the image could not be attached and why.
#[must_use]
pub fn blocks(paths: &[String]) -> Vec<Block> {
    paths
        .iter()
        .map(|path| match image(Path::new(path)) {
            Ok(block) => block,
            Err(reason) => text(&format!(
                "[The user sent an image saved at {path}, but it could not be attached ({reason}), \
                 so you cannot view it; do not describe its content.]"
            )),
        })
        .collect()
}

/// The path of the image `id` among `ids`, the id taken without surrounding whitespace.
#[must_use]
pub fn path_of<'a>(ids: &'a [(String, String)], id: &str) -> Option<&'a str> {
    let id = id.trim();
    ids.iter()
        .find(|(held, _)| held == id)
        .map(|(_, path)| path.as_str())
}

/// Labels the owner's images in `messages`: each pointer line of a user message's text block
/// becomes `[Image imgN: …]`, one id per path in order of first appearance. The pointers of the
/// message at `current`, the turn's input whose images the request attaches, say the image is
/// attached below; every other one says it is not shown and that `view_image` shows it. Each
/// label keeps the path, so tools that take a path still reach the file. Gives the ids and the
/// text blocks it changed as they were, for [`unlabel`].
pub fn label(messages: &mut [Message], current: Option<usize>) -> (Ids, Vec<Original>) {
    let mut ids = Ids::new();
    let mut originals = Vec::new();
    for (at, message) in messages.iter_mut().enumerate() {
        if message.role != Role::User {
            continue;
        }
        let attached = current == Some(at);
        for (index, block) in message.content.iter_mut().enumerate() {
            if block.r#type != BlockType::Text {
                continue;
            }
            let Some(text) = block.text.as_mut() else {
                continue;
            };
            if let Some(labelled) = label_text(text, attached, &mut ids) {
                originals.push((at, index, std::mem::replace(text, labelled)));
            }
        }
    }
    (ids, originals)
}

/// Gives the text blocks [`label`] changed in `messages` their texts back.
pub fn unlabel(messages: &mut [Message], originals: &[Original]) {
    for (at, index, text) in originals {
        if let Some(block) = messages
            .get_mut(*at)
            .and_then(|message| message.content.get_mut(*index))
        {
            block.text = Some(text.clone());
        }
    }
}

/// `text` with its pointer lines labelled, `None` when it has none.
fn label_text(text: &str, attached: bool, ids: &mut Ids) -> Option<String> {
    if !text.contains(POINTER) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 128);
    let mut changed = false;
    for line in text.split_inclusive('\n') {
        let (body, end) = line
            .strip_suffix('\n')
            .map_or((line, ""), |body| (body, "\n"));
        match pointed(body) {
            Some(path) => {
                let id = id_of(ids, path);
                out.push_str(&label_line(&id, path, attached));
                out.push_str(end);
                changed = true;
            }
            None => out.push_str(line),
        }
    }
    changed.then_some(out)
}

/// The path of a pointer line.
fn pointed(line: &str) -> Option<&str> {
    let path = line.trim().strip_prefix(POINTER)?.strip_suffix(']')?;
    (!path.is_empty()).then_some(path)
}

/// The id of `path`, a new one when `ids` do not hold it yet.
fn id_of(ids: &mut Ids, path: &str) -> String {
    if let Some((id, _)) = ids.iter().find(|(_, held)| held == path) {
        return id.clone();
    }
    let id = format!("img{}", ids.len() + 1);
    ids.push((id.clone(), path.to_owned()));
    id
}

/// The label of the image `id` at `path`.
fn label_line(id: &str, path: &str, attached: bool) -> String {
    if attached {
        format!("[Image {id}: attached below; saved at {path}]")
    } else {
        format!(
            "[Image {id}: sent by the owner earlier; not shown here, {VIEW_IMAGE}(\"{id}\") \
             shows it; saved at {path}]"
        )
    }
}

/// Whether `message` carries an image block.
#[must_use]
pub fn has_image(message: &Message) -> bool {
    message
        .content
        .iter()
        .any(|block| block.r#type == BlockType::Image)
}

/// `message` without its image blocks.
#[must_use]
pub fn without_images(mut message: Message) -> Message {
    if has_image(&message) {
        message
            .content
            .retain(|block| block.r#type != BlockType::Image);
    }
    message
}

/// A copy of `message` without its image blocks, which are not copied on the way.
#[must_use]
pub fn copy_without_images(message: &Message) -> Message {
    Message {
        role: message.role,
        content: message
            .content
            .iter()
            .filter(|block| block.r#type != BlockType::Image)
            .cloned()
            .collect(),
    }
}

/// Whether the file at `path` can be attached as an image, else why not.
///
/// # Errors
/// The reason, as [`blocks`] says it.
pub fn check(path: &Path) -> Result<(), String> {
    image(path).map(drop)
}

/// The image block of the file at `path`.
fn image(path: &Path) -> Result<Block, String> {
    if !path.is_absolute() {
        return Err("not an absolute path".to_owned());
    }
    let file = File::open(path).map_err(|e| format!("cannot open it: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot read it: {e}"))?;
    if !meta.is_file() {
        return Err("not a regular file".to_owned());
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(format!("{} bytes, more than {MAX_IMAGE_BYTES}", meta.len()));
    }
    let mut file = file.take(MAX_IMAGE_BYTES + 1);
    let expected = usize::try_from(meta.len()).unwrap_or(0);
    let mut encoded = String::with_capacity(expected.div_ceil(3) * 4);
    let mut piece = Vec::with_capacity(PIECE_BYTES);
    let (mut size, mut kind) = (0u64, None);
    loop {
        piece.clear();
        file.by_ref()
            .take(PIECE_BYTES as u64)
            .read_to_end(&mut piece)
            .map_err(|e| format!("cannot read it: {e}"))?;
        if kind.is_none() {
            kind = Some(media_type(&piece).ok_or("not a PNG, JPEG, GIF or WebP image")?);
        }
        size += piece.len() as u64;
        encode(&piece, &mut encoded);
        if piece.len() < PIECE_BYTES {
            break;
        }
    }
    if size > MAX_IMAGE_BYTES {
        return Err(format!("more than {MAX_IMAGE_BYTES} bytes"));
    }
    Ok(Block {
        media_type: kind,
        base64: Some(encoded),
        ..block(BlockType::Image)
    })
}

/// The media type of `bytes` by their signature: what the image is, whatever its name says.
#[must_use]
pub fn media_type(bytes: &[u8]) -> Option<MediaType> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(MediaType::ImagePng)
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(MediaType::ImageJpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(MediaType::ImageGif)
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(MediaType::ImageWebp)
    } else {
        None
    }
}

/// Standard base64 with padding.
#[must_use]
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    encode(bytes, &mut out);
    out
}

/// Appends the base64 of `bytes` to `out`.
fn encode(bytes: &[u8], out: &mut String) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
}

fn text(text: &str) -> Block {
    Block {
        text: Some(text.to_owned()),
        ..block(BlockType::Text)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn user(text: &str) -> Message {
        crate::agent::text_message(Role::User, text)
    }

    fn texts(messages: &[Message]) -> Vec<&str> {
        messages
            .iter()
            .map(|m| m.content[0].text.as_deref().unwrap_or_default())
            .collect()
    }

    #[test]
    fn pointers_become_labels_with_ids_in_order_and_come_back() {
        let stored = vec![
            user("Receipt\n\n[Image attached at: /tmp/a.png]\n[Image attached at: /tmp/b.png]"),
            crate::agent::text_message(Role::Assistant, "[Image attached at: /tmp/z.png]"),
            user("Again\n[Image attached at: /tmp/a.png]"),
            user("the path [Image attached at: /tmp/c.png] inline"),
            user("New\n\n[Image attached at: /tmp/d.png]\n\n[message_id: 3]"),
        ];
        let mut messages = stored.clone();
        let (ids, originals) = label(&mut messages, Some(4));
        let earlier = |id: &str, path: &str| {
            format!(
                "[Image {id}: sent by the owner earlier; not shown here, view_image(\"{id}\") \
                 shows it; saved at {path}]"
            )
        };
        assert_eq!(
            texts(&messages),
            [
                format!(
                    "Receipt\n\n{}\n{}",
                    earlier("img1", "/tmp/a.png"),
                    earlier("img2", "/tmp/b.png")
                )
                .as_str(),
                "[Image attached at: /tmp/z.png]",
                format!("Again\n{}", earlier("img1", "/tmp/a.png")).as_str(),
                "the path [Image attached at: /tmp/c.png] inline",
                "New\n\n[Image img3: attached below; saved at /tmp/d.png]\n\n[message_id: 3]",
            ]
        );
        assert_eq!(
            ids,
            [
                ("img1".to_owned(), "/tmp/a.png".to_owned()),
                ("img2".to_owned(), "/tmp/b.png".to_owned()),
                ("img3".to_owned(), "/tmp/d.png".to_owned()),
            ]
        );
        assert_eq!(path_of(&ids, " img2 "), Some("/tmp/b.png"));
        assert_eq!(path_of(&ids, "img4"), None);
        assert_eq!(originals.len(), 3);
        unlabel(&mut messages, &originals);
        assert_eq!(messages, stored);
    }

    #[test]
    fn without_a_current_message_every_image_is_an_earlier_one() {
        let mut messages = vec![user("[Image attached at: /tmp/a.png]")];
        let (ids, _) = label(&mut messages, None);
        assert_eq!(ids.len(), 1);
        assert!(
            texts(&messages)[0].contains("not shown here, view_image(\"img1\")"),
            "{messages:?}"
        );
    }

    #[test]
    fn a_message_keeps_its_text_without_its_images() {
        let mut message = user("Look.");
        let text = message.clone();
        message.content.push(Block {
            media_type: Some(MediaType::ImagePng),
            base64: Some("AAAA".into()),
            ..block(BlockType::Image)
        });
        assert!(has_image(&message));
        assert_eq!(without_images(message), text);
    }

    #[test]
    fn a_file_read_in_pieces_is_the_base64_of_the_whole() {
        let path = std::env::temp_dir().join(format!("paseka-image-{}.png", std::process::id()));
        for size in [
            8,
            PIECE_BYTES - 1,
            PIECE_BYTES,
            PIECE_BYTES + 1,
            3 * PIECE_BYTES + 2,
        ] {
            let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
            bytes.extend((0_u8..=250).cycle().take(size - bytes.len()));
            std::fs::write(&path, &bytes).unwrap();
            let block = image(&path);
            std::fs::remove_file(&path).unwrap();
            let block = block.unwrap();
            assert_eq!(block.media_type, Some(MediaType::ImagePng));
            assert!(
                block.base64.is_some_and(|text| text == base64(&bytes)),
                "{size}"
            );
        }
    }

    #[test]
    fn base64_matches_the_standard_vectors() {
        for (input, want) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), want, "{input}");
        }
        assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    }

    #[test]
    fn the_signature_names_the_media_type() {
        assert_eq!(
            media_type(b"\x89PNG\r\n\x1a\nrest"),
            Some(MediaType::ImagePng)
        );
        assert_eq!(media_type(b"\xff\xd8\xff\xe0"), Some(MediaType::ImageJpeg));
        assert_eq!(media_type(b"GIF89a.."), Some(MediaType::ImageGif));
        assert_eq!(
            media_type(b"RIFF\0\0\0\0WEBPVP8 "),
            Some(MediaType::ImageWebp)
        );
        assert_eq!(media_type(b"BM...."), None);
        assert_eq!(media_type(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn a_rough_count_takes_an_image_at_a_flat_cost() {
        use crate::agent::text_message;
        use crate::compress::messages_tokens_rough;
        use crate::wire::c4g::Role;
        let text = text_message(Role::User, "Look.");
        let mut with_image = text.clone();
        with_image.content.push(Block {
            media_type: Some(MediaType::ImagePng),
            base64: Some("A".repeat(400_000)),
            ..block(BlockType::Image)
        });
        assert_eq!(
            messages_tokens_rough(&[with_image]),
            messages_tokens_rough(&[text]) + IMAGE_TOKENS
        );
    }
}
