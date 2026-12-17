//! The web client, embedded in the binary (ADR-0130 section 5): plain files under `src/web/`,
//! served as they are, with their sha256 as a strong `ETag`, gzip-compressed once per daemon
//! life for a client that takes it (ADR-0146). `index.html` names every other file with
//! `?v=<`[`version`]`>`, the digest of all of them, so a browser keeps them as immutable until the
//! next build changes one; the index itself is revalidated on every load.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::OnceLock;

use sha2::{Digest as _, Sha256};

/// One embedded file.
#[derive(Debug)]
pub struct Asset {
    /// The request path that serves it.
    pub path: &'static str,
    /// Its `Content-Type`.
    pub content_type: &'static str,
    /// Its bytes.
    pub bytes: &'static [u8],
}

/// Every file of the client; `/` serves `index.html`.
pub const ASSETS: &[Asset] = &[
    Asset {
        path: "/index.html",
        content_type: "text/html; charset=utf-8",
        bytes: include_bytes!("web/index.html"),
    },
    Asset {
        path: "/app.js",
        content_type: "text/javascript; charset=utf-8",
        bytes: include_bytes!("web/app.js"),
    },
    Asset {
        path: "/views.js",
        content_type: "text/javascript; charset=utf-8",
        bytes: include_bytes!("web/views.js"),
    },
    Asset {
        path: "/calendar.js",
        content_type: "text/javascript; charset=utf-8",
        bytes: include_bytes!("web/calendar.js"),
    },
    Asset {
        path: "/i18n.js",
        content_type: "text/javascript; charset=utf-8",
        bytes: include_bytes!("web/i18n.js"),
    },
    Asset {
        path: "/base.css",
        content_type: "text/css; charset=utf-8",
        bytes: include_bytes!("web/base.css"),
    },
    Asset {
        path: "/theme-sheet.css",
        content_type: "text/css; charset=utf-8",
        bytes: include_bytes!("web/theme-sheet.css"),
    },
    Asset {
        path: "/theme-tetrad.css",
        content_type: "text/css; charset=utf-8",
        bytes: include_bytes!("web/theme-tetrad.css"),
    },
    Asset {
        path: "/theme-schitok.css",
        content_type: "text/css; charset=utf-8",
        bytes: include_bytes!("web/theme-schitok.css"),
    },
    Asset {
        path: "/theme-spisok.css",
        content_type: "text/css; charset=utf-8",
        bytes: include_bytes!("web/theme-spisok.css"),
    },
    Asset {
        path: "/icon.svg",
        content_type: "image/svg+xml",
        bytes: include_bytes!("web/icon.svg"),
    },
];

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
    let path = if path == "/" { "/index.html" } else { path };
    ASSETS.iter().enumerate().find(|(_, a)| a.path == path)
}

/// One file as it is served.
#[derive(Debug)]
pub struct Served {
    /// Its bytes: the file's, `index.html` with the version in its links.
    pub bytes: Cow<'static, [u8]>,
    /// The quoted strong `ETag` of [`Served::bytes`].
    pub etag: String,
    /// The same gzip-compressed, made on the first request that takes gzip.
    gzip: OnceLock<Option<Vec<u8>>>,
}

impl Served {
    /// The bytes gzip-compressed (once per daemon life), none when that is not smaller.
    pub fn gzip(&self) -> Option<&[u8]> {
        self.gzip
            .get_or_init(|| {
                Some(crate::gzip::compress(&self.bytes, crate::gzip::ASSET_LEVEL))
                    .filter(|gz| gz.len() < self.bytes.len())
            })
            .as_deref()
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// The version of the client: 12 hex digits of the sha256 of every embedded file, the query
/// `v` of their links in `index.html`.
pub fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let mut all = Sha256::new();
        for a in ASSETS {
            all.update(a.path.as_bytes());
            all.update(Sha256::digest(a.bytes));
        }
        hex(&all.finalize()[..6])
    })
}

/// `index.html` with `?v=<version>` after every local `href` and `src`, and the version in
/// `data-v` of `<html>`.
fn versioned_index(index: &[u8]) -> Vec<u8> {
    let v = version();
    let mut text = String::from_utf8_lossy(index).into_owned();
    for a in ASSETS.iter().filter(|a| a.path != "/index.html") {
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
    static SERVED: OnceLock<Vec<Served>> = OnceLock::new();
    SERVED
        .get_or_init(|| {
            ASSETS
                .iter()
                .map(|a| {
                    let bytes = if a.path == "/index.html" {
                        Cow::Owned(versioned_index(a.bytes))
                    } else {
                        Cow::Borrowed(a.bytes)
                    };
                    let etag = format!("\"{}\"", hex(&Sha256::digest(&bytes)[..16]));
                    Served {
                        bytes,
                        etag,
                        gzip: OnceLock::new(),
                    }
                })
                .collect()
        })
        .get(index)
}

/// The quoted strong `ETag` of the asset at `index` of [`ASSETS`] as it is served.
pub fn etag(index: usize) -> &'static str {
    served(index).map_or("\"\"", |s| s.etag.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_asset_is_there_and_every_component_has_a_renderer() {
        for asset in ASSETS {
            assert!(!asset.bytes.is_empty(), "{} is empty", asset.path);
        }
        let views = find("/views.js").map(|(_, a)| a.bytes).unwrap_or_default();
        let views = String::from_utf8_lossy(views);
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
        let index = String::from_utf8(served(0).unwrap().bytes.to_vec()).unwrap();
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
            let gz = s
                .gzip()
                .unwrap_or_else(|| panic!("{} is not compressed", a.path));
            let inflated = miniz_oxide::inflate::decompress_to_vec(&gz[10..gz.len() - 8]).unwrap();
            assert_eq!(inflated.as_slice(), &*s.bytes, "{}", a.path);
            raw += s.bytes.len();
            zipped += gz.len();
        }
        assert!(zipped * 3 < raw, "{zipped} of {raw}");
    }

    /// The read-only note of Settings → Models is for the owner: plain words, no config key
    /// (ADR-0130 section 9).
    #[test]
    fn the_read_only_note_of_the_models_page_names_no_config_key() {
        let i18n = find("/i18n.js").map(|(_, a)| a.bytes).unwrap_or_default();
        let i18n = String::from_utf8_lossy(i18n);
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
