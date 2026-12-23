//! The files of the web dashboard under `src/web/`, embedded as the raw deflate streams the build
//! script makes of them (ADR-0196).

/// One embedded file.
#[derive(Debug)]
pub struct Asset {
    /// The request path that serves it.
    pub path: &'static str,
    /// Its `Content-Type`.
    pub content_type: &'static str,
    /// Its bytes as a raw deflate stream (RFC 1951).
    pub deflated: &'static [u8],
}

macro_rules! asset {
    ($file:literal, $content_type:literal) => {
        Asset {
            path: concat!("/", $file),
            content_type: $content_type,
            deflated: include_bytes!(concat!(env!("OUT_DIR"), "/", $file, ".deflate")),
        }
    };
}

/// Every file of the client.
pub const ASSETS: &[Asset] = &[
    asset!("index.html", "text/html; charset=utf-8"),
    asset!("app.js", "text/javascript; charset=utf-8"),
    asset!("views.js", "text/javascript; charset=utf-8"),
    asset!("calendar.js", "text/javascript; charset=utf-8"),
    asset!("i18n.js", "text/javascript; charset=utf-8"),
    asset!("base.css", "text/css; charset=utf-8"),
    asset!("theme-sheet.css", "text/css; charset=utf-8"),
    asset!("theme-tetrad.css", "text/css; charset=utf-8"),
    asset!("theme-schitok.css", "text/css; charset=utf-8"),
    asset!("theme-spisok.css", "text/css; charset=utf-8"),
    asset!("icon.svg", "image/svg+xml"),
];
