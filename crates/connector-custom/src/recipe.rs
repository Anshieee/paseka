//! The connector's `recipe.json`: the listing call and the field mapping of its entries to C11
//! `Item`s, and the `Page` it makes of one answer.

use std::fs;
use std::io;
use std::path::Path;

use paseka_contracts::generated::c11::{Error, Item, Page, Request};
use serde_json::Value;

use crate::{Kind, MAX_CURSOR, internal};

/// The scheme of a recipe's path that names its own host.
pub(crate) const HTTPS: &str = "https://";

/// Most UTF-8 bytes of a C11 `ExternalId`.
const MAX_EXTERNAL_ID: usize = 512;
/// The fields a recipe may hold.
const FIELDS: [&str; 12] = [
    "tool", "path", "entries", "id", "text", "cursor", "after", "limit", "who", "at", "kind",
    "bytes",
];

/// The field mapping of a recipe; each value names a field of the source's answer or argv.
#[derive(Debug)]
pub(crate) struct Recipe {
    /// `mcp`: the listing tool; another recipe names none.
    pub(crate) tool: Option<String>,
    /// `api`: the listing path with its fixed query, or an `https://` URL; another recipe names
    /// none.
    pub(crate) path: Option<String>,
    /// The array of entries in the answer.
    pub(crate) entries: String,
    pub(crate) id: String,
    pub(crate) text: String,
    /// The entry field whose value on the page's last entry is the page's cursor.
    pub(crate) cursor: String,
    /// The tool argument, the program's flag or the query parameter that carries the cursor.
    pub(crate) after: String,
    /// The tool argument, the program's flag or the query parameter that carries the request's
    /// limit.
    pub(crate) limit: Option<String>,
    pub(crate) who: Option<String>,
    pub(crate) at: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) bytes: Option<String>,
}

impl Recipe {
    /// The recipe at `path` for a source of `kind`.
    ///
    /// # Errors
    /// No file at `path` (the connector is unexplored), or one that is no recipe; the text says
    /// which.
    pub(crate) fn read(path: &Path, kind: Kind) -> Result<Self, String> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(format!(
                    "unexplored: no recipe at {}; the source is not mapped yet",
                    path.display()
                ));
            }
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("{} is not JSON: {e}", path.display()))?;
        Self::parse(&value, kind).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The recipe `value` holds for a source of `kind`.
    ///
    /// # Errors
    /// Why `value` is no recipe of that kind.
    pub(crate) fn parse(value: &Value, kind: Kind) -> Result<Self, String> {
        let object = value.as_object().ok_or("the recipe is not a JSON object")?;
        if let Some(unknown) = object.keys().find(|k| !FIELDS.contains(&k.as_str())) {
            return Err(format!("unknown field {unknown}"));
        }
        let take = |field: &str| match object.get(field) {
            None => Ok(None),
            Some(Value::String(name)) if !name.is_empty() => Ok(Some(name.clone())),
            Some(_) => Err(format!("{field} is not a non-empty string")),
        };
        let need = |field: &str| take(field)?.ok_or_else(|| format!("the recipe lacks {field}"));
        let (tool, path) = (take("tool")?, take("path")?);
        match (kind, &tool, &path) {
            (Kind::Mcp, None, _) => return Err("the recipe names no tool to call".to_owned()),
            (Kind::Api, _, None) => return Err("the recipe names no path to read".to_owned()),
            (Kind::Cli | Kind::Api, Some(_), _) => {
                return Err("the recipe names a tool, which only an mcp source has".to_owned());
            }
            (Kind::Mcp | Kind::Cli, _, Some(_)) => {
                return Err("the recipe names a path, which only an api source has".to_owned());
            }
            (Kind::Api, None, Some(path))
                if !(path.starts_with('/') || path.starts_with(HTTPS)) =>
            {
                return Err(format!("path {path:?} is neither /PATH nor an {HTTPS} URL"));
            }
            _ => {}
        }
        Ok(Self {
            tool,
            path,
            entries: need("entries")?,
            id: need("id")?,
            text: need("text")?,
            cursor: need("cursor")?,
            after: need("after")?,
            limit: take("limit")?,
            who: take("who")?,
            at: take("at")?,
            kind: take("kind")?,
            bytes: take("bytes")?,
        })
    }

    /// The page of `content`, the answer of `from`, for `request`.
    ///
    /// # Errors
    /// `internal` when the answer holds no entries array or an entry maps to no C11 `Item`.
    pub(crate) fn page(
        &self,
        from: &str,
        request: &Request,
        content: &Value,
    ) -> Result<Page, Error> {
        let entries = content[&self.entries]
            .as_array()
            .ok_or_else(|| internal(format!("{from} answered no array {:?}", self.entries)))?;
        let limit = usize::try_from(request.limit).unwrap_or(usize::MAX);
        let kept = &entries[..entries.len().min(limit)];
        let mut items = Vec::with_capacity(kept.len());
        for (k, entry) in kept.iter().enumerate() {
            items.push(
                self.item(entry)
                    .map_err(|m| internal(format!("entry {}: {m}", k + 1)))?,
            );
        }
        let cursor = match kept.last() {
            Some(last) => {
                let cursor = scalar(last, &self.cursor)
                    .map_err(|m| internal(format!("entry {}: {m}", kept.len())))?;
                if cursor.len() > MAX_CURSOR {
                    return Err(internal(format!("its cursor is over {MAX_CURSOR} bytes")));
                }
                Some(cursor)
            }
            None => request.cursor.clone(),
        };
        Ok(Page {
            items,
            cursor,
            more: entries.len() >= limit,
        })
    }

    /// The `Item` of one entry.
    fn item(&self, entry: &Value) -> Result<Item, String> {
        let external_id = scalar(entry, &self.id)?;
        if external_id.is_empty() || external_id.len() > MAX_EXTERNAL_ID {
            return Err(format!("{} is not 1 to {MAX_EXTERNAL_ID} bytes", self.id));
        }
        let text = string(entry, &self.text)?;
        let who = match &self.who {
            Some(field) if !entry[field].is_null() => Some(string(entry, field)?),
            _ => None,
        };
        let at = match &self.at {
            Some(field) if !entry[field].is_null() => Some(
                entry[field]
                    .as_f64()
                    .filter(|at| *at >= 0.0)
                    .ok_or_else(|| format!("{field} is not a Unix time"))?,
            ),
            _ => None,
        };
        let kind = match &self.kind {
            Some(field) => string(entry, field).and_then(|kind| {
                if kind.is_empty() {
                    Err(format!("{field} is empty"))
                } else {
                    Ok(kind)
                }
            })?,
            None => "text/plain".to_owned(),
        };
        let bytes_b64 = match &self.bytes {
            Some(field) => string(entry, field).and_then(|bytes| {
                if is_base64(&bytes) {
                    Ok(bytes)
                } else {
                    Err(format!("{field} is not padded standard base64"))
                }
            })?,
            None => base64(text.as_bytes()),
        };
        Ok(Item {
            external_id,
            who,
            at,
            kind,
            text,
            bytes_b64,
        })
    }
}

/// The string `field` of `entry`.
fn string(entry: &Value, field: &str) -> Result<String, String> {
    entry[field]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{field} is not a string"))
}

/// The string or integer `field` of `entry` as a string.
fn scalar(entry: &Value, field: &str) -> Result<String, String> {
    match &entry[field] {
        Value::String(text) => Ok(text.clone()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        _ => Err(format!("{field} is neither a string nor an integer")),
    }
}

/// Standard base64 with padding (RFC 4648 section 4).
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, &b)| acc | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(group >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Whether `text` is standard base64 with padding.
fn is_base64(text: &str) -> bool {
    let bytes = text.as_bytes();
    let body = bytes
        .strip_suffix(b"==")
        .or_else(|| bytes.strip_suffix(b"="))
        .unwrap_or(bytes);
    bytes.len().is_multiple_of(4)
        && body
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
}
