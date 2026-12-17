//! The read-only guard over a dial that records what reaches it: the token refresh and Gmail's
//! reads pass, and every call that sends, modifies, trashes, deletes or labels is refused before
//! a connection is dialed or a byte written.

mod common;

use common::Recorder;
use paseka_connector_google::guard::ReadOnly;
use paseka_https::Https;

const GMAIL: &str = "gmail.googleapis.com";
const MESSAGE: &str = "/gmail/v1/users/me/messages/18c0000000000001";

#[test]
fn send_modify_trash_delete_and_label_calls_are_refused_before_a_byte_is_sent() {
    let recorder = Recorder::default();
    let mut https = ReadOnly::new(recorder.clone());
    let (modify, trash, untrash) = (
        format!("{MESSAGE}/modify"),
        format!("{MESSAGE}/trash"),
        format!("{MESSAGE}/untrash"),
    );
    let refused = [
        ("POST", GMAIL, "/gmail/v1/users/me/messages/send"),
        ("POST", GMAIL, "/upload/gmail/v1/users/me/messages/send"),
        ("POST", GMAIL, "/gmail/v1/users/me/drafts/send"),
        ("POST", GMAIL, "/gmail/v1/users/me/messages"),
        ("POST", GMAIL, "/gmail/v1/users/me/messages/import"),
        ("GET", GMAIL, "/gmail/v1/users/me/messages/send"),
        ("POST", GMAIL, modify.as_str()),
        ("POST", GMAIL, "/gmail/v1/users/me/messages/batchModify"),
        (
            "POST",
            GMAIL,
            "/gmail/v1/users/me/threads/18c0000000000001/modify",
        ),
        ("POST", GMAIL, trash.as_str()),
        ("POST", GMAIL, untrash.as_str()),
        ("DELETE", GMAIL, MESSAGE),
        ("POST", GMAIL, "/gmail/v1/users/me/messages/batchDelete"),
        ("PUT", GMAIL, MESSAGE),
        ("POST", GMAIL, "/gmail/v1/users/me/labels"),
        ("PATCH", GMAIL, "/gmail/v1/users/me/labels/Label_1"),
        ("DELETE", GMAIL, "/gmail/v1/users/me/labels/Label_1"),
        ("GET", GMAIL, "/gmail/v1/users/me/settings/filters"),
        ("GET", "oauth2.googleapis.com", "/token"),
        ("POST", "oauth2.googleapis.com", "/revoke"),
        ("POST", "token.example.test", "/token"),
        ("GET", "www.googleapis.com", "/gmail/v1/users/me/messages"),
    ];
    for (method, host, path) in refused {
        assert_eq!(
            https.request(method, host, &format!("{path}?alt=json"), &[], b"body"),
            Err(format!("the read-only guard refused {method} {host}{path}")),
        );
    }
    let recorded = recorder.0.borrow();
    assert_eq!(recorded.hosts, [] as [String; 0]);
    assert_eq!(String::from_utf8_lossy(&recorded.written), "");
}

#[test]
fn the_token_refresh_and_the_gmail_reads_pass_to_the_connection() {
    let recorder = Recorder::default();
    let mut https = ReadOnly::new(recorder.clone());
    let list = "/gmail/v1/users/me/messages?maxResults=500&q=after%3A1";
    let message = format!("{MESSAGE}?format=raw");
    let passed = [
        ("POST", "oauth2.googleapis.com", "/token"),
        ("GET", GMAIL, list),
        ("GET", GMAIL, message.as_str()),
    ];
    for (method, host, path) in passed {
        let reply = https.request(method, host, path, &[], b"");
        assert_eq!(reply.map(|r| r.status), Ok(200), "{method} {host}{path}");
    }
    let recorded = recorder.0.borrow();
    assert_eq!(recorded.hosts, ["oauth2.googleapis.com", GMAIL, GMAIL]);
    let written = String::from_utf8_lossy(&recorded.written);
    let lines: Vec<&str> = written
        .lines()
        .filter(|line| line.contains(" HTTP/1.1"))
        .collect();
    let (list, message) = (
        format!("GET {list} HTTP/1.1"),
        format!("GET {message} HTTP/1.1"),
    );
    assert_eq!(
        lines,
        ["POST /token HTTP/1.1", list.as_str(), message.as_str()]
    );
}
