//! The C10 `sources` and `list` of a fake archive over one shared store of entries, and the
//! builders of its entries, for the engine's tests. A test crate uses it with
//! `mod fake_gateway; mod fake_archive;` and adds the archive's other methods it needs.

#![allow(dead_code, reason = "each test crate uses its own part of the fake")]

use std::sync::{Arc, Mutex};

use paseka_engine::wire::c10;
use serde_json::json;

use crate::fake_gateway::{FakeGateway, json_bytes};

/// The archive's entries with their source, in the order stored.
pub(crate) type Entries = Arc<Mutex<Vec<(String, c10::Listed)>>>;

/// `entries` with each of `listed` stored under `source`.
pub(crate) fn entries(source: &str, listed: Vec<c10::Listed>) -> Entries {
    Arc::new(Mutex::new(
        listed.into_iter().map(|e| (source.to_owned(), e)).collect(),
    ))
}

/// `entries` with each `(source, entry)` of `listed` stored in order.
pub(crate) fn of_sources(listed: Vec<(&str, c10::Listed)>) -> Entries {
    Arc::new(Mutex::new(
        listed
            .into_iter()
            .map(|(source, e)| (source.to_owned(), e))
            .collect(),
    ))
}

/// A fake archive answering C10 `sources` and `list` from `entries`.
pub(crate) fn start(entries: &Entries) -> FakeGateway {
    let fake = FakeGateway::start(vec![]);
    serve(&fake, entries);
    fake
}

/// Answers C10 `sources` and `list` on `fake` from `entries`, by `seq`.
pub(crate) fn serve(fake: &FakeGateway, entries: &Entries) {
    let named = Arc::clone(entries);
    fake.respond(
        "POST /v1/sources",
        Box::new(move |_| {
            let entries = named.lock().unwrap();
            let mut sources: Vec<c10::SourceStats> = Vec::new();
            for (source, e) in entries.iter() {
                match sources.iter_mut().find(|s| s.source == *source) {
                    Some(s) => {
                        s.entries += 1;
                        s.last_seq = s.last_seq.max(e.seq);
                    }
                    None => sources.push(c10::SourceStats {
                        source: source.clone(),
                        entries: 1,
                        last_seq: e.seq,
                    }),
                }
            }
            sources.sort_by(|a, b| a.source.cmp(&b.source));
            let answer = c10::SourcesResponse { sources };
            json_bytes(200, &serde_json::to_vec(&answer).unwrap())
        }),
    );
    let listed = Arc::clone(entries);
    fake.respond(
        "POST /v1/list",
        Box::new(move |request| {
            let list: c10::ListRequest = serde_json::from_slice(&request.body).unwrap();
            let after = list.after.unwrap_or(0);
            let limit = usize::try_from(list.limit.unwrap_or(100)).unwrap();
            let entries = listed.lock().unwrap();
            let rest: Vec<&c10::Listed> = entries
                .iter()
                .filter(|(source, e)| list.source == *source && e.seq > after)
                .map(|(_, e)| e)
                .collect();
            let page: Vec<&c10::Listed> = rest.iter().take(limit).copied().collect();
            let answer = json!({"entries": page, "more": rest.len() > limit});
            json_bytes(200, &serde_json::to_vec(&answer).unwrap())
        }),
    );
}

/// An entry `seq` of `external_id` by `who` made at `at`, stored at `1.0`.
pub(crate) fn entry(seq: u64, external_id: &str, who: &str, at: f64, text: &str) -> c10::Listed {
    c10::Listed {
        seq,
        id: format!("{seq:064x}"),
        external_id: external_id.to_owned(),
        who: Some(who.to_owned()),
        at: Some(at),
        kind: "application/json".to_owned(),
        put_at: 1.0,
        text: text.to_owned(),
        text_truncated: None,
        text_len: None,
    }
}

/// An [`entry`] of media type `kind`, without an author when `who` is `None`.
pub(crate) fn of_kind(
    kind: &str,
    seq: u64,
    external_id: &str,
    who: Option<&str>,
    at: f64,
    text: &str,
) -> c10::Listed {
    c10::Listed {
        who: who.map(str::to_owned),
        kind: kind.to_owned(),
        ..entry(seq, external_id, "", at, text)
    }
}

/// An [`entry`] stored at `put_at` and made a second before it.
pub(crate) fn stored(
    seq: u64,
    external_id: &str,
    who: &str,
    put_at: f64,
    text: &str,
) -> c10::Listed {
    c10::Listed {
        put_at,
        ..entry(seq, external_id, who, put_at - 1.0, text)
    }
}
