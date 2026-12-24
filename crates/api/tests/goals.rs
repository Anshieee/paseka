//! `paseka-api`'s routes of the goals (ADR-0130 section 4) over a fake plugin host: each request
//! as the host receives it, its answer or refusal passed through, and the requests refused before
//! the host is asked.

#![allow(clippy::unwrap_used)]

mod common;

use common::bed::{Bed, bed_of, body, request, sign_in};
use paseka_api::http::Response;
use serde_json::{Value, json};

/// The routes of one goal: method, path after the id, and a body the host is asked for.
const OF_ONE: [(&str, &str, &str); 3] = [
    ("GET", "", ""),
    ("POST", "/state", r#"{"state": "done"}"#),
    ("POST", "/edit", r#"{"due": null}"#),
];

/// The list the host answers: a live goal of each step owner, one without a step, more left out.
fn heads() -> Value {
    json!({"aims": [
        {"id": 7, "state": "open", "gist": "a synthetic permit is issued", "done_when": "it is in hand",
         "next_step": {"text": "call the synthetic office", "owner": "owner"}, "due": "2027-01-20",
         "created_at": 1_799_990_000,
         "last": {"id": 31, "aim": 7, "at": 1_799_995_000, "text": "the synthetic office wrote",
            "source": "site:page:https://example.invalid/case/7", "link": "https://example.invalid/case/7"}},
        {"id": 6, "state": "draft", "gist": "a synthetic report is sent", "done_when": "it is received",
         "next_step": {"text": "draft the synthetic report", "owner": "agent"}, "created_at": 1_799_980_000,
         "last": {"id": 30, "aim": 6, "at": 1_799_981_000, "text": "the draft began",
            "source": "chat:turn:synthetic-6"}},
        {"id": 5, "state": "looks_done", "gist": "a synthetic parcel arrives", "done_when": "it is here",
         "next_step": {"text": "deliver the synthetic parcel", "owner": "third_party"},
         "created_at": 1_799_970_000},
        {"id": 4, "state": "open", "gist": "a synthetic garden is planted", "done_when": "it grows",
         "created_at": 1_799_960_000},
    ], "cut": true})
}

/// The goal the host answers whole, with a source that opens and one that does not.
fn whole() -> Value {
    json!({"id": 7, "gist": "a synthetic permit is issued", "done_when": "it is in hand",
        "next_step": {"text": "call the synthetic office", "owner": "owner"},
        "links": [
            {"source": "site:page:https://example.invalid/case/7", "link": "https://example.invalid/case/7"},
            {"source": "chat:turn:synthetic-7"}],
        "state": "open", "revision": 3, "created_at": 1_799_990_000,
        "journal": [
            {"id": 29, "aim": 7, "at": 1_799_991_000, "text": "the case was opened",
             "source": "chat:turn:synthetic-7"},
            {"id": 31, "aim": 7, "at": 1_799_995_000, "text": "the synthetic office wrote",
             "source": "site:page:https://example.invalid/case/7", "link": "https://example.invalid/case/7"}]})
}

/// The goal the host answers after a write.
fn written() -> Value {
    json!({"id": 7, "gist": "a synthetic permit is issued", "done_when": "it is in hand",
        "links": ["chat:turn:synthetic-7"], "state": "done", "revision": 4,
        "created_at": 1_799_990_000, "journal": []})
}

fn answers(asked: &Value) -> Value {
    let result = match asked["op"].as_str().unwrap() {
        "aims_heads" => heads(),
        "aim_get" => whole(),
        "aim_state" | "aim_edit" => written(),
        op => panic!("unexpected op {op}"),
    };
    json!({"ok": true, "result": result})
}

/// The refusal a host gives goal 1, 2 and any other, and a list of an unknown state and any other.
fn refuses(asked: &Value) -> Value {
    let (code, message) = match (asked["aim"].as_i64(), asked["state"].as_str()) {
        (Some(1), _) => ("not_found", "no goal 1"),
        (Some(2), _) | (None, Some("someday")) => ("invalid", "a synthetic refused value"),
        _ => ("internal", "aims.sqlite: no such table: aim"),
    };
    json!({"ok": false, "refusal": {"code": code, "message": message}})
}

fn send(bed: &Bed, cookie: &str, method: &str, target: &str, text: &str) -> Response {
    let headers = [("cookie", cookie)];
    bed.server.handle(&request(method, target, &headers, text))
}

/// The requests the host received since the last call.
fn asked(bed: &Bed) -> Vec<Value> {
    std::mem::take(&mut *bed.seen.lock().unwrap())
}

#[test]
fn the_list_passes_through_with_its_cut_and_tells_each_step_owner_apart() {
    let bed = bed_of(Some(answers), None);
    let cookie = sign_in(&bed);
    let all = send(&bed, &cookie, "GET", "/api/goals", "");
    assert_eq!((all.status, body(&all)), (200, heads()));
    assert_eq!(asked(&bed), [json!({"op": "aims_heads"})]);

    let answer = body(&all);
    let owners: Vec<(&Value, &Value)> = answer["aims"]
        .as_array()
        .unwrap()
        .iter()
        .map(|goal| (&goal["id"], &goal["next_step"]["owner"]))
        .collect();
    assert_eq!(
        json!(owners),
        json!([[7, "owner"], [6, "agent"], [5, "third_party"], [4, null]])
    );

    let open = send(&bed, &cookie, "GET", "/api/goals?state=open", "");
    assert_eq!((open.status, body(&open)), (200, heads()));
    assert_eq!(asked(&bed), [json!({"op": "aims_heads", "state": "open"})]);
}

#[test]
fn one_goal_passes_through_with_its_journal_and_source_links() {
    let bed = bed_of(Some(answers), None);
    let cookie = sign_in(&bed);
    let goal = send(&bed, &cookie, "GET", "/api/goals/7", "");
    assert_eq!((goal.status, body(&goal)), (200, whole()));
    assert_eq!(asked(&bed), [json!({"op": "aim_get", "aim": 7})]);
}

#[test]
fn the_owner_closes_a_goal_with_a_reason_or_the_fixed_one() {
    let bed = bed_of(Some(answers), None);
    let cookie = sign_in(&bed);
    for (sent, state, reason) in [
        (json!({"state": "done"}), "done", "changed in the dashboard"),
        (
            json!({"state": "rejected", "reason": "the synthetic permit is not needed"}),
            "rejected",
            "the synthetic permit is not needed",
        ),
    ] {
        let target = "/api/goals/7/state";
        let closed = send(&bed, &cookie, "POST", target, &sent.to_string());
        assert_eq!((closed.status, body(&closed)), (200, written()), "{sent}");
        let cause = json!({"actor": "owner", "reason": reason});
        assert_eq!(
            asked(&bed),
            [json!({"op": "aim_state", "aim": 7, "state": state, "cause": cause})]
        );
    }
}

#[test]
fn the_owner_changes_one_field_of_a_goal() {
    let bed = bed_of(Some(answers), None);
    let cookie = sign_in(&bed);
    let step = |owner: &str| json!({"text": "a synthetic step", "owner": owner});
    for edit in [
        json!({"gist": "a synthetic permit is renewed"}),
        json!({"due": "2027-02-01"}),
        json!({"due": null}),
        json!({"next_step": step("owner")}),
        json!({"next_step": step("agent")}),
        json!({"next_step": step("third_party")}),
        json!({"next_step": null}),
    ] {
        for (given, reason) in [
            (None, "changed in the dashboard"),
            (Some("the synthetic plan moved"), "the synthetic plan moved"),
        ] {
            let mut sent = edit.clone();
            if let Some(given) = given {
                sent["reason"] = json!(given);
            }
            let changed = send(
                &bed,
                &cookie,
                "POST",
                "/api/goals/7/edit",
                &sent.to_string(),
            );
            assert_eq!((changed.status, body(&changed)), (200, written()), "{sent}");
            let cause = json!({"actor": "owner", "reason": reason});
            assert_eq!(
                asked(&bed),
                [json!({"op": "aim_edit", "aim": 7, "edit": edit, "cause": cause})]
            );
        }
    }
}

#[test]
fn a_refusal_of_the_host_keeps_its_code_and_words() {
    let bed = bed_of(Some(refuses), None);
    let cookie = sign_in(&bed);
    let invalid = json!({"code": "invalid", "message": "a synthetic refused value"});
    let internal = json!({"code": "internal", "message": "aims.sqlite: no such table: aim"});
    for (target, status, refusal) in [
        ("/api/goals?state=someday", 400, &invalid),
        ("/api/goals", 502, &internal),
    ] {
        let answer = send(&bed, &cookie, "GET", target, "");
        assert_eq!(answer.status, status, "{target}");
        assert_eq!(body(&answer), json!({"refusal": refusal}), "{target}");
    }
    let not_found = json!({"code": "not_found", "message": "no goal 1"});
    for (method, action, text) in OF_ONE {
        for (id, status, refusal) in [
            (1, 404, &not_found),
            (2, 400, &invalid),
            (3, 502, &internal),
        ] {
            let target = format!("/api/goals/{id}{action}");
            let answer = send(&bed, &cookie, method, &target, text);
            assert_eq!(answer.status, status, "{method} {target}");
            assert_eq!(body(&answer), json!({"refusal": refusal}), "{target}");
        }
    }
}

#[test]
fn a_host_that_does_not_answer_is_503_on_every_goal_route() {
    let bed = bed_of(None, None);
    let cookie = sign_in(&bed);
    let list = send(&bed, &cookie, "GET", "/api/goals", "");
    let of_one = OF_ONE.map(|(method, action, text)| {
        send(
            &bed,
            &cookie,
            method,
            &format!("/api/goals/7{action}"),
            text,
        )
    });
    for answer in std::iter::once(&list).chain(&of_one) {
        let given = body(answer);
        assert_eq!(answer.status, 503, "{given}");
        assert_eq!(given["refusal"]["code"], "unavailable");
        assert_eq!(given.as_object().unwrap().len(), 1, "{given}");
    }
}

#[test]
fn an_id_that_is_no_positive_whole_number_is_404_without_the_host() {
    let bed = bed_of(Some(answers), None);
    let cookie = sign_in(&bed);
    for id in ["", "0", "-1", "+7", "7.5", "seven", "9223372036854775808"] {
        for (method, action, text) in OF_ONE {
            let target = format!("/api/goals/{id}{action}");
            let answer = send(&bed, &cookie, method, &target, text);
            assert_eq!(answer.status, 404, "{method} {target}");
            assert_eq!(body(&answer)["refusal"]["code"], "not_found", "{target}");
        }
    }
    assert_eq!(asked(&bed), Vec::<Value>::new());
}

#[test]
fn a_body_outside_the_owners_changes_is_400_without_the_host() {
    let bed = bed_of(Some(answers), None);
    let cookie = sign_in(&bed);
    let state = [
        r#"{"state": "open"}"#,
        r#"{"state": "draft"}"#,
        r#"{"state": "looks_done"}"#,
        r#"{"state": "someday"}"#,
        r#"{"state": null}"#,
        r#"{"state": "done", "gist": "a synthetic gist"}"#,
        r#"{"state": "done", "cause": {"actor": "agent", "reason": "x"}}"#,
        r#"{"state": "done", "reason": 5}"#,
        r#"{"gist": "a synthetic gist"}"#,
        r#"{"reason": "no state"}"#,
    ];
    let edit = [
        r#"{"gist": "a synthetic gist", "due": null}"#,
        r#"{"gist": "a synthetic gist", "actor": "agent"}"#,
        r#"{"gist": null}"#,
        r#"{"gist": "a synthetic gist", "reason": null}"#,
        r#"{"due": 20270201}"#,
        r#"{"next_step": "a step without its owner"}"#,
        r#"{"next_step": {"text": "a step without its owner"}}"#,
        r#"{"next_step": {"text": "a synthetic step", "owner": "nobody"}}"#,
        r#"{"done_when": "it is in hand"}"#,
        r#"{"links": []}"#,
        r#"{"state": "done"}"#,
        r#"{"reason": "no field"}"#,
    ];
    let no_object = ["", "{", "{}", "[]", "null", r#""done""#];
    for (action, refused) in [
        ("state", state.as_slice()),
        ("edit", edit.as_slice()),
        ("state", no_object.as_slice()),
        ("edit", no_object.as_slice()),
    ] {
        for text in refused {
            let target = format!("/api/goals/7/{action}");
            let answer = send(&bed, &cookie, "POST", &target, text);
            assert_eq!(answer.status, 400, "{action} {text}");
            assert_eq!(body(&answer)["refusal"]["code"], "invalid", "{text}");
        }
    }
    assert_eq!(asked(&bed), Vec::<Value>::new());
}

#[test]
fn a_write_needs_a_session_this_origin_and_a_json_body() {
    let bed = bed_of(Some(answers), None);
    let cookie = sign_in(&bed);
    let session = ("cookie", cookie.as_str());
    for (method, action, text) in OF_ONE.into_iter().filter(|(method, ..)| *method == "POST") {
        let target = format!("/api/goals/7{action}");
        for (headers, status) in [
            (vec![], 401),
            (vec![session, ("origin", "https://example.invalid")], 403),
            (vec![session, ("content-type", "text/plain")], 415),
        ] {
            let answer = bed.server.handle(&request(method, &target, &headers, text));
            assert_eq!(answer.status, status, "{target} {status}");
        }
    }
    assert_eq!(asked(&bed), Vec::<Value>::new());
}
