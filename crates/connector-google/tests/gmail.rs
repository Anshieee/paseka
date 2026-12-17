//! `paseka-connector-gmail` over its C11 stdio seam against a fake Gmail behind a fake broker:
//! a first run over list pages, the item of a message, a rerun with nothing new, the bound of
//! `limit` and a resumed run, a message over the broker's cap, and the `error` line of each
//! failure.

mod common;

use common::{Gmail, LIST, base64, mail, mails, multipart_mail, request, run, run_with};
use paseka_contracts::generated::c11::{BrokerCallError, ErrorCode, LineType};
use serde_json::{Value, json};

#[test]
fn a_first_run_reads_every_list_page_and_puts_each_message_oldest_first() {
    let mails = mails(5);
    let run = run(&Gmail::new(mails.clone()), &request(None, 100));
    let ids: Vec<&str> = mails.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(run.ids(&mails), ids);
    run.assert_holds_no_subject(&mails);
    let first = format!("{LIST}&q=newer_than%3A30d");
    let mut want = vec![
        first.clone(),
        format!("{first}&pageToken=page-2"),
        format!("{first}&pageToken=page-4"),
    ];
    want.extend(
        mails
            .iter()
            .map(|m| format!("GET /gmail/v1/users/me/messages/{}?format=raw", m.id)),
    );
    assert_eq!(run.calls, want);
}

#[test]
fn an_item_carries_the_id_date_sender_subject_plain_text_and_the_original() {
    let mails = vec![mail(1), multipart_mail(2)];
    let run = run(&Gmail::new(mails.clone()), &request(None, 100));
    run.ids(&mails);
    let items: Vec<Value> = run
        .lines
        .iter()
        .filter(|l| l.r#type == LineType::Item)
        .map(|l| serde_json::to_value(l).expect("line"))
        .collect();
    let item = |n: usize, text: &str| {
        json!({
            "type": "item",
            "external_id": mails[n].id,
            "who": format!("Sender {} <sender-{}@example.test>", n + 1, n + 1),
            "at": mails[n].at,
            "kind": "message/rfc822",
            "text": text,
            "bytes_b64": base64(&mails[n].raw, false),
        })
    };
    assert_eq!(
        items,
        [
            item(0, "Plan 1\n\nBody of plan 1"),
            item(1, "Caf\u{e9} 2\n\nPlain caf\u{e9} 2"),
        ]
    );
}

#[test]
fn a_rerun_with_nothing_new_puts_nothing_and_fetches_no_message() {
    let mails = mails(3);
    let newest = &mails[2];
    let run = run(
        &Gmail::new(mails.clone()),
        &request(Some(&newest.cursor()), 100),
    );
    assert_eq!(run.ids(&mails), [] as [&str; 0]);
    let after = newest.ms / 1000 - 1;
    assert_eq!(run.calls, [format!("{LIST}&q=after%3A{after}")]);
}

#[test]
fn a_run_puts_at_most_limit_messages_and_a_cut_run_resumes_from_its_last_checkpoint() {
    let mails = mails(5);
    let gmail = Gmail::new(mails.clone());
    let first = run(&gmail, &request(None, 2));
    assert_eq!(
        first.ids(&mails),
        [mails[0].id.as_str(), mails[1].id.as_str()]
    );
    let stored = first.lines.last().and_then(|done| done.cursor.clone());
    assert_eq!(stored, Some(mails[1].cursor()));

    let failing = gmail.clone().fail_message(&mails[3].id);
    let cut = run(&failing, &request(stored.as_deref(), 100));
    let error = cut.error();
    assert_eq!(error.code, Some(ErrorCode::SourceUnavailable));
    let failed = format!("message {} answered HTTP 500 INTERNAL", mails[3].id);
    assert_eq!(error.message.as_deref(), Some(failed.as_str()));
    let put_ids: Vec<&str> = cut
        .lines
        .iter()
        .filter_map(|l| l.external_id.as_deref())
        .collect();
    assert_eq!(put_ids, [mails[2].id.as_str()]);
    let checkpoint = cut.lines.iter().rev().find_map(|l| l.cursor.clone());
    assert_eq!(checkpoint, Some(mails[2].cursor()));
    cut.assert_holds_no_subject(&mails);

    let resumed = run(&gmail, &request(checkpoint.as_deref(), 100));
    assert_eq!(
        resumed.ids(&mails),
        [mails[3].id.as_str(), mails[4].id.as_str()]
    );
}

#[test]
fn a_message_over_the_cap_is_too_large_the_next_is_put_and_a_rerun_skips_both() {
    let mails = mails(2);
    let (big, next) = (&mails[0], &mails[1]);
    let gmail = Gmail::new(mails.clone()).oversize(&big.id);
    let first = run(&gmail, &request(None, 100));
    assert_eq!(
        first.ids(&mails),
        [format!("too_large {}", big.id), next.id.clone()]
    );
    let message = "GET /gmail/v1/users/me/messages";
    assert_eq!(
        first.calls[1..],
        [
            format!("{message}/{}?format=raw", big.id),
            format!("{message}/{}?format=minimal", big.id),
            format!("{message}/{}?format=raw", next.id),
        ]
    );

    let after_big = run(&gmail, &request(Some(&big.cursor()), 100));
    assert_eq!(after_big.ids(&mails), std::slice::from_ref(&next.id));
    assert_eq!(
        after_big.calls[1..],
        [format!("{message}/{}?format=raw", next.id)]
    );
    let after_next = run(&gmail, &request(Some(&next.cursor()), 100));
    assert_eq!(after_next.ids(&mails), [] as [&str; 0]);
    let after = next.ms / 1000 - 1;
    assert_eq!(after_next.calls, [format!("{LIST}&q=after%3A{after}")]);
}

#[test]
fn a_refusal_of_the_broker_ends_the_run_in_its_error_code() {
    let ungranted = "the Google grant holds no gmail scope: the owner ticks Gmail for Google on \
                     Settings -> Connectors and allows it on Google's screen";
    let refresh = "the token refresh at oauth2.googleapis.com answered HTTP 400 invalid_grant";
    let cases = [
        (
            BrokerCallError::AuthFailed,
            ungranted,
            ErrorCode::AuthFailed,
        ),
        (BrokerCallError::AuthFailed, refresh, ErrorCode::AuthFailed),
        (
            BrokerCallError::KeyUnreadable,
            "the grant has no secret GOOGLE_OAUTH_TOKEN",
            ErrorCode::KeyUnreadable,
        ),
        (
            BrokerCallError::SourceUnavailable,
            "the token refresh at oauth2.googleapis.com answered HTTP 503",
            ErrorCode::SourceUnavailable,
        ),
        (
            BrokerCallError::NotDeclared,
            "the run has no grant",
            ErrorCode::Internal,
        ),
    ];
    for (refused, message, code) in cases {
        let gmail = Gmail::new(mails(1)).refuse(refused, message);
        let run = run(&gmail, &request(None, 100));
        assert_eq!(
            run.only_error(),
            (code, format!("the message list: {message}"))
        );
        assert_eq!(run.calls, [format!("{LIST}&q=newer_than%3A30d")]);
    }
}

#[test]
fn a_gmail_error_status_ends_in_its_error_without_the_answers_message() {
    let cases = [
        (
            403,
            json!({"error": {"code": 403, "message": "Gmail API is off", "status": "PERMISSION_DENIED"}}),
            ErrorCode::AuthFailed,
            "the message list answered HTTP 403 PERMISSION_DENIED",
        ),
        (
            429,
            json!({"error": {"code": 429, "message": "Too many", "status": "RESOURCE_EXHAUSTED"}}),
            ErrorCode::RateLimited,
            "the message list answered HTTP 429 RESOURCE_EXHAUSTED",
        ),
        (
            500,
            json!({}),
            ErrorCode::SourceUnavailable,
            "the message list answered HTTP 500",
        ),
    ];
    for (status, body, code, message) in cases {
        let gmail = Gmail::new(mails(1)).list_answer(status, &body);
        let run = run(&gmail, &request(None, 100));
        assert_eq!(run.only_error(), (code, message.to_owned()));
        assert_eq!(run.calls, [format!("{LIST}&q=newer_than%3A30d")]);
    }
}

#[test]
fn an_argument_or_a_bad_cursor_ends_the_run_before_any_call() {
    let gmail = Gmail::new(mails(1));
    let argued = run_with(&gmail, &request(None, 100), &["--loopback", "127.0.0.1:1"]);
    assert_eq!(
        argued.only_error(),
        (
            ErrorCode::BadRequest,
            r#"unknown arguments ["--loopback", "127.0.0.1:1"]"#.to_owned()
        )
    );
    let cursor = run(&gmail, &request(Some("not a cursor"), 100));
    assert_eq!(
        cursor.only_error(),
        (
            ErrorCode::BadCursor,
            "the cursor is not <ms>:<message id>".to_owned()
        )
    );
    assert_eq!(argued.calls, [] as [String; 0]);
    assert_eq!(cursor.calls, [] as [String; 0]);
}
