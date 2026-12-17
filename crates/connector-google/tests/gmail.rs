//! `paseka-connector-gmail` over its C11 stdio seam, against the fake Google REST server through
//! the fake broker: a first run over list pages, the item of a message, a rerun with nothing new,
//! the bound of `limit` and a resumed run, and the `error` line of each refusal.

mod common;

use common::{
    ACCESS_TOKEN, CALENDAR_SCOPE, CLIENT_ID, CLIENT_SECRET, GMAIL_SCOPE, Google, LIST,
    REFRESH_TOKEN, base64, calls, client_json, gmail_key, grant_json, key_file, key_text, mail,
    mails, multipart_mail, request, run, scratch,
};
use paseka_contracts::generated::c11::{ErrorCode, LineType};
use serde_json::{Value, json};

#[test]
fn a_first_run_reads_every_list_page_and_puts_each_message_oldest_first() {
    let mails = mails(5);
    let google = Google::start(mails.clone());
    let run = run(&google, &request(None, 100, Some(&gmail_key())));
    let ids: Vec<&str> = mails.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(run.ids(&mails), ids);
    run.assert_holds_no_secret(&mails);
    let seen = google.take_seen();
    let first = format!("{LIST}&q=newer_than%3A30d");
    let mut want = vec![
        "POST /token".to_owned(),
        first.clone(),
        format!("{first}&pageToken=page-2"),
        format!("{first}&pageToken=page-4"),
    ];
    want.extend(
        mails
            .iter()
            .map(|m| format!("GET /gmail/v1/users/me/messages/{}?format=raw", m.id)),
    );
    assert_eq!(calls(&seen), want);
    assert_eq!(
        seen[0].body,
        format!(
            "grant_type=refresh_token&client_id={CLIENT_ID}&client_secret={CLIENT_SECRET}\
             &refresh_token={REFRESH_TOKEN}"
        )
    );
    assert_eq!(seen[0].authorization, None);
    let bearer = format!("Bearer {ACCESS_TOKEN}");
    for read in &seen[1..] {
        assert_eq!(read.authorization.as_deref(), Some(bearer.as_str()));
    }
    // One connection for the token and one kept alive for every Gmail read.
    let entry = google.addr.to_string();
    assert_eq!(run.broker, [entry.clone(), entry]);
}

#[test]
fn an_item_carries_the_id_date_sender_subject_plain_text_and_the_original() {
    let mails = vec![mail(1), multipart_mail(2)];
    let google = Google::start(mails.clone());
    let run = run(&google, &request(None, 100, Some(&gmail_key())));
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
    let google = Google::start(mails.clone());
    let newest = &mails[2];
    let run = run(
        &google,
        &request(Some(&newest.cursor()), 100, Some(&gmail_key())),
    );
    assert_eq!(run.ids(&mails), [] as [&str; 0]);
    let after = newest.ms / 1000 - 1;
    assert_eq!(
        calls(&google.take_seen()),
        [
            "POST /token".to_owned(),
            format!("{LIST}&q=after%3A{after}")
        ]
    );
}

#[test]
fn a_run_puts_at_most_limit_messages_and_a_cut_run_resumes_from_its_last_checkpoint() {
    let mails = mails(5);
    let key = gmail_key();
    let google = Google::start(mails.clone());
    let first = run(&google, &request(None, 2, Some(&key)));
    assert_eq!(
        first.ids(&mails),
        [mails[0].id.as_str(), mails[1].id.as_str()]
    );
    let stored = first.lines.last().and_then(|done| done.cursor.clone());
    assert_eq!(stored, Some(mails[1].cursor()));

    google.fail_message(&mails[3].id);
    let cut = run(&google, &request(stored.as_deref(), 100, Some(&key)));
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
    cut.assert_holds_no_secret(&mails);

    let healed = Google::start(mails.clone());
    let resumed = run(&healed, &request(checkpoint.as_deref(), 100, Some(&key)));
    assert_eq!(
        resumed.ids(&mails),
        [mails[3].id.as_str(), mails[4].id.as_str()]
    );
}

#[test]
fn a_grant_without_gmail_ends_in_auth_failed_before_any_call() {
    let google = Google::start(mails(1));
    let key = key_file(&key_text(
        Some(&client_json()),
        Some(&grant_json(CALENDAR_SCOPE)),
    ));
    let run = run(&google, &request(None, 100, Some(&key)));
    assert_eq!(
        run.only_error(),
        (
            ErrorCode::AuthFailed,
            "the Google grant holds no gmail scope: the owner ticks Gmail for Google on \
             Settings -> Connectors and allows it on Google's screen"
                .to_owned()
        )
    );
    assert_eq!(run.broker, [] as [String; 0]);
    assert_eq!(calls(&google.take_seen()), [] as [String; 0]);
}

#[test]
fn a_refused_or_failed_token_refresh_ends_in_an_error_and_reads_nothing() {
    let refresh = "the token refresh at oauth2.googleapis.com answered HTTP";
    let ungranted = "the Google grant holds no gmail scope: the owner ticks Gmail for Google \
                     on Settings -> Connectors and allows it on Google's screen";
    let cases = [
        (
            400,
            json!({"error": "invalid_grant", "error_description": "Token has been revoked."}),
            ErrorCode::AuthFailed,
            format!("{refresh} 400 invalid_grant"),
        ),
        (
            401,
            json!({"error": "invalid_client"}),
            ErrorCode::AuthFailed,
            format!("{refresh} 401 invalid_client"),
        ),
        (
            503,
            json!({}),
            ErrorCode::SourceUnavailable,
            format!("{refresh} 503"),
        ),
        (
            200,
            json!({"access_token": ACCESS_TOKEN, "scope": CALENDAR_SCOPE}),
            ErrorCode::AuthFailed,
            ungranted.to_owned(),
        ),
    ];
    for (status, body, code, message) in cases {
        let google = Google::start(mails(1));
        google.token_answer(status, &body);
        let run = run(&google, &request(None, 100, Some(&gmail_key())));
        assert_eq!(run.only_error(), (code, message));
        assert_eq!(calls(&google.take_seen()), ["POST /token"]);
    }
}

#[test]
fn a_missing_or_malformed_secret_ends_in_key_unreadable_naming_it() {
    let (client, grant) = (client_json(), grant_json(GMAIL_SCOPE));
    let absent = scratch().join("absent.key");
    let absent = absent.to_str().expect("UTF-8 path").to_owned();
    let not_a_string = format!(
        "GOOGLE_OAUTH_CLIENT={client}\n{}",
        key_text(None, Some(&grant))
    );
    let cases = [
        (
            Some(key_file(&key_text(Some(&client), None))),
            "the key file has no GOOGLE_OAUTH_TOKEN".to_owned(),
        ),
        (
            Some(key_file(&key_text(None, Some(&grant)))),
            "the key file has no GOOGLE_OAUTH_CLIENT".to_owned(),
        ),
        (
            Some(key_file(&not_a_string)),
            "GOOGLE_OAUTH_CLIENT in the key file is not a JSON string".to_owned(),
        ),
        (
            Some(key_file(&key_text(
                Some(r#"{"installed": {"client_id": "a"}}"#),
                Some(&grant),
            ))),
            "GOOGLE_OAUTH_CLIENT is not the JSON of a Web application OAuth client from Google \
             Cloud Console"
                .to_owned(),
        ),
        (
            Some(key_file(&key_text(Some(&client), Some(r#"{"scope": ""}"#)))),
            "GOOGLE_OAUTH_TOKEN is not the grant paseka writes".to_owned(),
        ),
        (
            None,
            "the request names no key file; the owner sets connectors.<name>.secrets = \
             \"GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN\""
                .to_owned(),
        ),
        (
            Some(absent.clone()),
            format!("key file {absent}: No such file or directory (os error 2)"),
        ),
    ];
    for (key, message) in cases {
        let google = Google::start(mails(1));
        let run = run(&google, &request(None, 100, key.as_deref()));
        assert_eq!(run.only_error(), (ErrorCode::KeyUnreadable, message));
        assert_eq!(run.broker, [] as [String; 0]);
        assert_eq!(calls(&google.take_seen()), [] as [String; 0]);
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
        let google = Google::start(mails(1));
        google.list_answer(status, &body);
        let run = run(&google, &request(None, 100, Some(&gmail_key())));
        assert_eq!(run.only_error(), (code, message.to_owned()));
        assert_eq!(
            calls(&google.take_seen()),
            [
                "POST /token".to_owned(),
                format!("{LIST}&q=newer_than%3A30d")
            ]
        );
    }
}
