//! `paseka_toml_subset::parse` and `parse_lenient` over arbitrary text (the config files and the
//! files of other programs, ADR-0118 section 4.1, ADR-0136): `Ok` or `Err`, never a panic. An
//! error names a line of the text and one line of reason; the lenient parser reads everything the
//! strict one does ("on top of `parse`"), so a text the subset accepts parses the same both ways.
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_toml_subset::{Document, Error, parse, parse_lenient};

fn check_error(text: &str, e: &Error) {
    let lines = text.split('\n').count();
    assert!(e.line >= 1 && e.line <= lines + 1, "error line {} of {lines}", e.line);
    assert!(!e.reason.contains('\n'), "a reason of one line: {:?}", e.reason);
}

fn check_doc(text: &str, doc: &Document) {
    let lines = text.split('\n').count();
    let entries = doc.root.iter().chain(doc.tables.iter().flat_map(|t| t.entries.iter()));
    for e in entries {
        assert!(e.line >= 1 && e.line <= lines, "entry line {} of {lines}", e.line);
    }
    for t in &doc.tables {
        assert!(t.line >= 1 && t.line <= lines, "table line {} of {lines}", t.line);
    }
}

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let strict = parse(&text);
    let lenient = parse_lenient(&text);
    match &strict {
        Ok(doc) => check_doc(&text, doc),
        Err(e) => check_error(&text, e),
    }
    match &lenient {
        Ok(doc) => check_doc(&text, doc),
        Err(e) => check_error(&text, e),
    }
    if let Ok(doc) = &strict {
        assert_eq!(lenient.as_ref().ok(), Some(doc), "a subset text parses the same leniently");
    }
});
