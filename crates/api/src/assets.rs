//! The web client's files (`paseka-dashboard`) as they are served (ADR-0130 section 5, ADR-0196):
//! their sha256 is a strong `ETag`, and a client that takes gzip gets the stored deflate stream.
//! `index.html` names every other file with `?v=<`[`version`]`>`, the digest of all of them, so a
//! browser keeps them as immutable until the next build changes one; the index itself is
//! revalidated on every load.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::OnceLock;

use miniz_oxide::inflate::decompress_to_vec_with_limit;
use paseka_dashboard::{ASSETS, Asset};
use sha2::{Digest as _, Sha256};

use crate::gzip;

/// The request path of the index, which `/` serves too.
const INDEX: &str = "/index.html";

/// The theme names, the suffix of their `theme-<name>.css`.
pub const THEMES: &[&str] = &["sheet", "tetrad", "schitok", "spisok"];

/// The component types of a C12 view spec (ADR-0126 section 7, ADR-0130 section 13) the client renders.
pub const COMPONENTS: &[&str] = &[
    "stat",
    "ledger",
    "matrix",
    "series",
    "list",
    "waiting",
    "form",
    "cards",
    "catalogue",
    "settings",
];

/// The file `path` serves, `/` the index.
pub fn find(path: &str) -> Option<(usize, &'static Asset)> {
    let path = if path == "/" { INDEX } else { path };
    ASSETS.iter().enumerate().find(|(_, a)| a.path == path)
}

/// One file as it is served: the embedded one, `index.html` with the version in its links.
#[derive(Debug)]
pub struct Served {
    /// The quoted strong `ETag` of [`Served::plain`].
    pub etag: String,
    deflated: Cow<'static, [u8]>,
    crc32: u32,
    len: usize,
}

impl Served {
    /// `plain` as it is served, `deflated` its raw deflate stream and `digest` its sha256.
    fn new(deflated: Cow<'static, [u8]>, plain: &[u8], digest: &[u8]) -> Self {
        Self {
            etag: format!("\"{}\"", hex(&digest[..16])),
            deflated,
            crc32: gzip::crc32(plain),
            len: plain.len(),
        }
    }

    /// Its bytes.
    pub fn plain(&self) -> Vec<u8> {
        inflate(&self.deflated, self.len)
    }

    /// Its bytes gzip-compressed.
    pub fn gzip(&self) -> Vec<u8> {
        gzip::member(&self.deflated, self.crc32, self.len)
    }
}

/// The data of at most `max` bytes of a deflate stream this build or this daemon made.
fn inflate(deflated: &[u8], max: usize) -> Vec<u8> {
    decompress_to_vec_with_limit(deflated, max)
        .unwrap_or_else(|e| panic!("a deflate stream of the web client: {e}"))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Every file as it is served, in the order of [`ASSETS`], and their version.
struct Client {
    version: String,
    files: Vec<Served>,
}

/// The client, prepared on the first request for a file.
fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        let mut all = Sha256::new();
        let mut files: Vec<Served> = ASSETS
            .iter()
            .map(|a| {
                let plain = inflate(a.deflated, usize::MAX);
                let digest = Sha256::digest(&plain);
                all.update(a.path.as_bytes());
                all.update(digest);
                Served::new(Cow::Borrowed(a.deflated), &plain, &digest)
            })
            .collect();
        let version = hex(&all.finalize()[..6]);
        for (file, _) in files
            .iter_mut()
            .zip(ASSETS)
            .filter(|(_, a)| a.path == INDEX)
        {
            let index = versioned_index(&file.plain(), &version);
            let deflated = gzip::deflate(&index, gzip::INDEX_LEVEL);
            *file = Served::new(Cow::Owned(deflated), &index, &Sha256::digest(&index));
        }
        Client { version, files }
    })
}

/// The version of the client: 12 hex digits of the sha256 of every embedded file, the query
/// `v` of their links in `index.html`.
pub fn version() -> &'static str {
    &client().version
}

/// `index.html` with `?v=<version>` after every local `href` and `src`, and the version in
/// `data-v` of `<html>`.
fn versioned_index(index: &[u8], v: &str) -> Vec<u8> {
    let mut text = String::from_utf8_lossy(index).into_owned();
    for a in ASSETS.iter().filter(|a| a.path != INDEX) {
        for attr in ["href", "src"] {
            text = text.replace(
                &format!("{attr}=\"{}\"", a.path),
                &format!("{attr}=\"{}?v={v}\"", a.path),
            );
        }
    }
    text.replacen("<html ", &format!("<html data-v=\"{v}\" "), 1)
        .into_bytes()
}

/// The asset at `index` of [`ASSETS`] as it is served.
pub fn served(index: usize) -> Option<&'static Served> {
    client().files.get(index)
}

/// The quoted strong `ETag` of the asset at `index` of [`ASSETS`] as it is served.
pub fn etag(index: usize) -> &'static str {
    served(index).map_or("\"\"", |s| s.etag.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(index: usize) -> String {
        String::from_utf8(served(index).unwrap().plain()).unwrap()
    }

    #[test]
    fn every_asset_is_there_and_every_component_has_a_renderer() {
        for (i, asset) in ASSETS.iter().enumerate() {
            assert!(!text(i).is_empty(), "{} is empty", asset.path);
        }
        let views = find("/views.js").map(|(i, _)| text(i)).unwrap_or_default();
        for component in COMPONENTS {
            assert!(
                views.contains(&format!("RENDERERS.{component} = ")),
                "no renderer of component {component} in views.js"
            );
        }
        for theme in THEMES {
            assert!(
                find(&format!("/theme-{theme}.css")).is_some(),
                "theme {theme}"
            );
        }
        assert!(find("/").is_some_and(|(_, a)| a.path == "/index.html"));
        assert_ne!(etag(0), etag(1));
    }

    /// The index names every file it loads with the version; every text file has a smaller
    /// gzip body that inflates to it.
    #[test]
    fn the_index_links_carry_the_version_and_the_files_are_compressed() {
        let v = version();
        assert_eq!(v.len(), 12);
        let index = text(0);
        assert!(index.contains(&format!("<html data-v=\"{v}\" ")), "{index}");
        for path in [
            "/app.js",
            "/views.js",
            "/i18n.js",
            "/calendar.js",
            "/base.css",
            "/theme-sheet.css",
            "/icon.svg",
        ] {
            assert!(
                index.contains(&format!("\"{path}?v={v}\"")),
                "{path} in {index}"
            );
        }
        let mut raw = 0;
        let mut zipped = 0;
        for (i, a) in ASSETS.iter().enumerate() {
            let s = served(i).unwrap();
            let plain = s.plain();
            let gz = s.gzip();
            let inflated = miniz_oxide::inflate::decompress_to_vec(&gz[10..gz.len() - 8]).unwrap();
            assert_eq!(inflated, plain, "{}", a.path);
            raw += plain.len();
            zipped += gz.len();
        }
        assert!(zipped * 3 < raw, "{zipped} of {raw}");
    }

    /// The read-only note of Settings → Models is for the owner: plain words, no config key
    /// (ADR-0130 section 9).
    #[test]
    fn the_read_only_note_of_the_models_page_names_no_config_key() {
        let i18n = find("/i18n.js").map(|(i, _)| text(i)).unwrap_or_default();
        let notes: Vec<&str> = i18n
            .lines()
            .filter(|line| line.trim_start().starts_with("mod_why_read_only:"))
            .collect();
        assert_eq!(notes.len(), 2, "one note per language");
        for note in notes {
            assert!(
                !note.contains("models_edit") && !note.contains("= false"),
                "a config key in the owner's note: {note}"
            );
        }
    }
}
