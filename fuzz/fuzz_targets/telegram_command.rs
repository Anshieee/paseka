//! The owner's command parsers of Telegram ingress (`Command`, `StashRequest`, `FeedbackRequest`
//! of `paseka_channels::ingress`) over arbitrary text: `Some` or `None`, never a panic. Only a
//! text whose first word starts with `/` is a command.
#![no_main]
use libfuzzer_sys::fuzz_target;
use paseka_channels::ingress::{Command, FeedbackRequest, StashRequest};

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let command = Command::parse(&text).is_some();
    let stash = StashRequest::parse(&text).is_some();
    let feedback = FeedbackRequest::parse(&text);
    if command || stash || feedback.is_some() {
        assert!(text.trim_start().starts_with('/'), "a command starts with '/': {text:?}");
    }
    assert!(!(command && stash), "one text is one command: {text:?}");
    if let Some(FeedbackRequest::Send(h) | FeedbackRequest::No(h)) = &feedback {
        assert!(
            (8..=64).contains(&h.len()) && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "a feedback id is 8 to 64 lowercase hex digits: {h:?}"
        );
    }
});
