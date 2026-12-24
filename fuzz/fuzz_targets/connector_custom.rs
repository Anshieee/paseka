//! `paseka-connector-custom` over arbitrary output of the owner's source (ADR-0193): the bytes are
//! the JSON document a CLI program printed or the result an MCP server gave its tool's call, read
//! by a fixed synthetic recipe. First byte: bit 0 the kind of source, bit 1 the recipe (every field,
//! or only the required ones), the rest the request's limit; then the output. Never a panic; a page
//! holds at most the limit of items, the first entries of the recipe's array in their order, each
//! field of an item is the entry's field the recipe names, and the cursor is the last entry's.
#![no_main]
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use paseka_connector_custom::page_of;
use paseka_contracts::generated::c11::Request;
use serde_json::{Value, json};

/// The recipe with every field a source of its kind may have, and the one with the required ones.
/// Each names other fields, so an item cannot take its value from a field of the C11 name.
fn recipes(mcp: bool) -> &'static [Value; 2] {
    static CLI: OnceLock<[Value; 2]> = OnceLock::new();
    static MCP: OnceLock<[Value; 2]> = OnceLock::new();
    let cell = if mcp { &MCP } else { &CLI };
    cell.get_or_init(|| {
        let mut full = json!({"entries": "rows", "id": "n", "text": "t", "cursor": "c",
            "after": "--after", "limit": "--limit", "who": "w", "at": "a", "kind": "k", "bytes": "b"});
        let mut least = json!({"entries": "rows", "id": "n", "text": "t", "cursor": "n",
            "after": "--after"});
        if mcp {
            full["tool"] = json!("list");
            least["tool"] = json!("list");
        }
        [full, least]
    })
}

/// What the recipe reads of an MCP tool's result: its `structuredContent`, else its first text.
fn content(result: &Value) -> Value {
    assert_ne!(result["isError"], json!(true), "a page of an error result");
    if let Some(content) = result.get("structuredContent") {
        return content.clone();
    }
    let text = result["content"].as_array().expect("content blocks").iter().find_map(|b| b["text"].as_str());
    serde_json::from_slice(text.expect("a text block").as_bytes()).expect("the JSON of the text")
}

/// The string or integer `value` as the wrapper writes it.
fn scalar(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

fuzz_target!(|data: &[u8]| {
    let [first, output @ ..] = data else { return };
    let mcp = first & 1 == 1;
    let recipe = &recipes(mcp)[usize::from(first >> 1 & 1)];
    let request = Request {
        contract: "1.0.0".into(),
        cursor: Some("before".into()),
        limit: u64::from(first >> 2) + 1,
        key_file: None,
        data_dir: "/nonexistent".into(),
    };
    let Ok(page) = page_of(if mcp { "mcp" } else { "cli" }, recipe, &request, output) else { return };

    let printed: Value = serde_json::from_slice(output).expect("a page of no JSON");
    let content = if mcp { content(&printed) } else { printed };
    let entries = content["rows"].as_array().expect("a page without the recipe's array");
    let limit = usize::try_from(request.limit).expect("a small limit");
    assert_eq!(page.items.len(), entries.len().min(limit), "one item per entry, up to the limit");
    assert_eq!(page.more, entries.len() >= limit, "more exactly when the page is full");
    for (item, entry) in page.items.iter().zip(entries) {
        let field = |name: &str| recipe[name].as_str().map_or(&Value::Null, |f| &entry[f]);
        assert_eq!(item.external_id, scalar(field("id")), "the recipe's id");
        assert!((1..=512).contains(&item.external_id.len()), "a C11 ExternalId");
        assert_eq!(Some(item.text.as_str()), field("text").as_str(), "the recipe's text");
        assert_eq!(item.who.as_deref(), field("who").as_str(), "the recipe's who, or none");
        assert_eq!(item.at, field("at").as_f64(), "the recipe's at, or none");
        assert!(item.at.is_none_or(|at| at >= 0.0), "a Unix time");
        assert_eq!(item.kind, field("kind").as_str().unwrap_or("text/plain"), "the recipe's kind");
        if recipe["bytes"].is_string() {
            assert_eq!(Some(item.bytes_b64.as_str()), field("bytes").as_str(), "the recipe's bytes");
        }
        assert_eq!(item.bytes_b64.len() % 4, 0, "padded base64");
    }
    let last = page.items.len().checked_sub(1).map(|i| &entries[i][recipe["cursor"].as_str().expect("cursor")]);
    assert_eq!(page.cursor, Some(last.map_or_else(|| "before".to_owned(), scalar)), "the last entry's cursor");
    assert!(page.cursor.is_some_and(|c| c.len() <= 4096), "a C11 Cursor");
});
