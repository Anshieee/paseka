//! `paseka-api` against a fake plugin host on a Unix socket (ADR-0130): sessions, the pass-through
//! of `view`, `call` and `toggle`, refusals passed through, and the request checks.

#![allow(clippy::unwrap_used)]

mod common;

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use common::{Scratch, asset_text};
use paseka_api::config::Settings;
use paseka_api::host::Socket;
use paseka_api::http::{Request, Response};
use paseka_api::server::Server;
use paseka_api::session::{COOKIE, LOGIN_SECONDS};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const HOST: &str = "127.0.0.1:8760";
const NOW: u64 = 1_800_000_000;

/// The fake host: answers each request with the answer its `op` gets from `answer`, and keeps
/// every request it received.
fn fake_host(path: &Path, answer: fn(&Value) -> Value) -> Arc<Mutex<Vec<Value>>> {
    let listener = UnixListener::bind(path).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let reply = answer(&request);
            kept.lock().unwrap().push(request);
            stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
    });
    seen
}

/// The host's canned answers: nutrition is on, `budget` is off.
fn answers(request: &Value) -> Value {
    let plugin = request["plugin"].as_str().unwrap_or_default();
    if plugin == "budget" {
        return json!({"ok": false, "refusal": {"code": "off", "message": "budget is off; its data is kept"}});
    }
    match request["op"].as_str().unwrap_or_default() {
        "plugins" => {
            json!({"ok": true, "result": [{"name": "nutrition", "version": "0.1.0", "class": "product",
            "enabled": true, "title": "Питание", "summary": "КБЖУ", "has_program": true, "tabs": ["web"],
            "settings_count": 5, "reads": [], "writes": []}]})
        }
        "toggle" => json!({"ok": true, "result": {"name": plugin, "enabled": request["enabled"]}}),
        "view" => json!({"ok": true, "result": {"components": [{"type": "stat", "id": "energy",
            "title": "Энергия", "tool": "nutrition_day", "args": {"day": "$day"}}]}}),
        "call" => {
            json!({"ok": true, "result": {"value": null, "target": {"min": 1800, "max": 2200},
            "state": "unknown", "unit": "kcal"}})
        }
        "core_settings" => json!({"ok": true, "result": [{"key": "summary_time", "type": "time",
            "value": "21:30", "default": "21:30", "label": "Вечерняя сводка в", "dated": false}]}),
        "core_settings_set" => json!({"ok": true, "result": {"key": "summary_time", "type": "time",
            "value": request["value"], "default": "21:30", "label": "Вечерняя сводка в", "dated": false}}),
        "connectors" => json!({"ok": true, "result": [{"name": "garmin", "title": "Garmin",
            "capabilities": ["source"], "secret": "GARMIN_API_KEY", "state": "failing",
            "observed": "paseka-tg connector: the key-for-token exchange at \
            personal.connectapi.garmin.com answered HTTP 503",
            "todo": "check again later: the service is limiting calls, failing or unreachable"}]}),
        "connector_authorize" => json!({"ok": true, "result": {"url":
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=id-0000&state=state-0000"}}),
        "connector_grant" if request["state"] == "state-good-0000" => {
            json!({"ok": true, "result": {"granted": true}})
        }
        "connector_grant" => {
            json!({"ok": true, "result": {"granted": false, "reason": "state"}})
        }
        "days" => {
            json!({"ok": true, "result": {"plugins": [{"plugin": "nutrition", "title": "Nutrition",
            "days": {"from": request["from"], "to": request["to"], "layers": [{"id": "food", "label": "Food",
            "unit": "kcal", "days": [{"day": request["from"], "state": "met", "value": 1732,
            "lines": ["protein 104 g"]}], "total": {"sum": 1732, "average": 1732, "met": 1, "judged": 1}}]}}]}})
        }
        "waiting" => json!({"ok": true, "result": [{"plugin": "nutrition", "id": "w1",
            "question": "Один кусок или два?", "options": ["один", "два"], "created_at": 1_799_990_000,
            "url": "https://example.invalid/questions/w1", "copy": "w1: one piece"}]}),
        "aims_today" => json!({"ok": true, "result": [{"id": 4,
            "gist": "a synthetic permit is issued", "draft": true,
            "next_step": {"text": "call the synthetic office", "owner": "owner"},
            "due": "2027-01-16", "last": {"id": 9, "aim": 4, "at": 1_799_990_000,
            "text": "the synthetic office wrote", "source": "site:page:https://example.invalid/case/4"},
            "link": "https://example.invalid/case/4"}]}),
        _ => json!({"ok": false, "refusal": {"code": "invalid", "message": "unexpected op"}}),
    }
}

/// [`answers`] with the goals of Today refused.
fn goals_refused(request: &Value) -> Value {
    if request["op"] == "aims_today" {
        return json!({"ok": false, "refusal": {"code": "internal", "message": "aims.sqlite: no such table: aim"}});
    }
    answers(request)
}

struct Bed {
    server: Server,
    clock: Arc<AtomicU64>,
    seen: Arc<Mutex<Vec<Value>>>,
    dir: Scratch,
}

fn bed(host_up: bool) -> Bed {
    bed_with(host_up, None)
}

fn bed_with(host_up: bool, day_start: Option<&str>) -> Bed {
    bed_of(host_up.then_some(answers as fn(&Value) -> Value), day_start)
}

/// A bed whose host answers with `answer`, or is down without it.
fn bed_of(answer: Option<fn(&Value) -> Value>, day_start: Option<&str>) -> Bed {
    let dir = Scratch::new();
    let socket = dir.0.join("plugins.sock");
    let seen = match answer {
        Some(answer) => fake_host(&socket, answer),
        None => Arc::new(Mutex::new(Vec::new())),
    };
    let settings = Settings {
        listen: HOST.parse().unwrap(),
        url: format!("http://{HOST}"),
        socket: socket.clone(),
        state: dir.0.join("state"),
        language: "ru",
        timezone: Some("Europe/Belgrade".into()),
        day_start: day_start.map(str::to_owned),
        hive: None,
        engine: None,
        qb: None,
        aims_run: Some(dir.0.join("aims_run.json")),
    };
    let clock = Arc::new(AtomicU64::new(NOW));
    let read = Arc::clone(&clock);
    let server = Server::with(
        settings,
        Box::new(Socket::new(&socket)),
        Box::new(move || read.load(Ordering::SeqCst)),
    );
    Bed {
        server,
        clock,
        seen,
        dir,
    }
}

fn request(method: &str, target: &str, headers: &[(&str, &str)], body: &str) -> Request {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let mut all = vec![("host".to_owned(), HOST.to_owned())];
    if method != "GET" {
        all.push(("content-type".to_owned(), "application/json".to_owned()));
    }
    for (name, value) in headers {
        all.retain(|(n, _)| n.as_str() != *name);
        all.push(((*name).to_owned(), (*value).to_owned()));
    }
    Request {
        method: method.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        headers: all,
        body: body.as_bytes().to_vec(),
    }
}

fn body(response: &Response) -> Value {
    serde_json::from_slice(&response.body).unwrap_or(Value::Null)
}

fn header<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// Spends a fresh login link and returns the `Cookie` header of its session.
fn sign_in(bed: &Bed) -> String {
    let token = bed.server.store().issue_login(NOW).unwrap();
    let answer = bed.server.handle(&request(
        "POST",
        "/api/login",
        &[],
        &json!({"token": token}).to_string(),
    ));
    assert_eq!(answer.status, 204, "{:?}", body(&answer));
    let cookie = header(&answer, "Set-Cookie").unwrap();
    for part in ["HttpOnly", "SameSite=Strict", "Path=/"] {
        assert!(cookie.contains(part), "{cookie}");
    }
    cookie.split(';').next().unwrap().to_owned()
}

#[test]
fn no_session_is_401() {
    let bed = bed(true);
    for target in ["/api/plugins", "/api/home", "/api/settings", "/api/session"] {
        let answer = bed.server.handle(&request("GET", target, &[], ""));
        assert_eq!(answer.status, 401, "{target}");
        assert_eq!(body(&answer)["refusal"]["code"], "session");
    }
    let forged = format!("{COOKIE}={}", "a".repeat(64));
    let answer = bed.server.handle(&request(
        "GET",
        "/api/plugins",
        &[("cookie", forged.as_str())],
        "",
    ));
    assert_eq!(answer.status, 401);
    assert!(
        bed.seen.lock().unwrap().is_empty(),
        "the host was asked without a session"
    );
}

#[test]
fn a_scratch_under_a_long_temp_dir_still_holds_the_hosts_socket() {
    let long = PathBuf::from(format!("/{}", "t".repeat(199)));
    let dir = Scratch::under(&long);
    let socket = dir.0.join("plugins.sock");
    assert!(socket.as_os_str().len() < 107, "{}", socket.display());
    let mode = fs::metadata(&dir.0).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    UnixListener::bind(&socket).unwrap();
}

#[test]
fn a_login_link_works_once() {
    let bed = bed(true);
    let token = bed.server.store().issue_login(NOW).unwrap();
    let login = json!({"token": token}).to_string();
    let first = bed
        .server
        .handle(&request("POST", "/api/login", &[], &login));
    assert_eq!(first.status, 204);
    let second = bed
        .server
        .handle(&request("POST", "/api/login", &[], &login));
    assert_eq!(second.status, 401);
    assert_eq!(body(&second)["refusal"]["code"], "login_refused");
    assert!(header(&second, "Set-Cookie").is_none());
    let unknown = json!({"token": "b".repeat(64)}).to_string();
    let answer = bed
        .server
        .handle(&request("POST", "/api/login", &[], &unknown));
    assert_eq!(answer.status, 401);
}

#[test]
fn an_expired_login_link_is_refused() {
    let bed = bed(true);
    let token = bed.server.store().issue_login(NOW).unwrap();
    bed.clock.store(NOW + LOGIN_SECONDS, Ordering::SeqCst);
    let answer = bed.server.handle(&request(
        "POST",
        "/api/login",
        &[],
        &json!({"token": token}).to_string(),
    ));
    assert_eq!(answer.status, 401);
    assert_eq!(body(&answer)["refusal"]["code"], "login_expired");
}

#[test]
fn logout_ends_the_session() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let ok = bed.server.handle(&request(
        "GET",
        "/api/session",
        &[("cookie", cookie.as_str())],
        "",
    ));
    assert_eq!(ok.status, 200);
    assert_eq!(body(&ok)["language"], "ru");
    let out = bed.server.handle(&request(
        "POST",
        "/api/logout",
        &[("cookie", cookie.as_str())],
        "{}",
    ));
    assert_eq!(out.status, 204);
    assert!(header(&out, "Set-Cookie").unwrap().contains("Max-Age=0"));
    let after = bed.server.handle(&request(
        "GET",
        "/api/session",
        &[("cookie", cookie.as_str())],
        "",
    ));
    assert_eq!(after.status, 401);
}

#[test]
fn view_call_and_toggle_pass_through_unchanged() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];

    let view = bed.server.handle(&request(
        "GET",
        "/api/plugins/nutrition/view/web?lang=en",
        &c,
        "",
    ));
    assert_eq!(view.status, 200);
    assert_eq!(body(&view), answers(&json!({"op": "view"}))["result"]);

    let args = json!({"day": "2026-11-30"});
    let call = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/call/nutrition_day",
        &c,
        &args.to_string(),
    ));
    assert_eq!(call.status, 200);
    let result = body(&call);
    assert_eq!(result, answers(&json!({"op": "call"}))["result"]);
    assert!(result["value"].is_null(), "unknown stays null, never 0");

    let toggle = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/toggle",
        &c,
        r#"{"enabled": false}"#,
    ));
    assert_eq!(toggle.status, 200);
    assert_eq!(
        body(&toggle),
        json!({"name": "nutrition", "enabled": false})
    );

    let seen = bed.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            json!({"op": "view", "plugin": "nutrition", "view": "web", "lang": "en"}),
            json!({"op": "call", "plugin": "nutrition", "tool": "nutrition_day", "args": args, "lang": "ru"}),
            json!({"op": "toggle", "plugin": "nutrition", "enabled": false, "lang": "ru"}),
        ]
    );
}

#[test]
fn the_core_settings_pass_through_to_the_host() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];

    let list = bed
        .server
        .handle(&request("GET", "/api/core-settings", &c, ""));
    assert_eq!(list.status, 200);
    assert_eq!(body(&list)[0]["key"], "summary_time");
    assert_eq!(body(&list)[0]["value"], "21:30");

    let set = bed.server.handle(&request(
        "POST",
        "/api/core-settings",
        &c,
        r#"{"key": "summary_time", "value": "21:45"}"#,
    ));
    assert_eq!(set.status, 200);
    assert_eq!(body(&set)["value"], "21:45");

    // A value that is not text never reaches the host.
    let wrong = bed.server.handle(&request(
        "POST",
        "/api/core-settings",
        &c,
        r#"{"key": "summary_time", "value": 2145}"#,
    ));
    assert_eq!(wrong.status, 400);

    let seen = bed.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            json!({"op": "core_settings", "lang": "ru"}),
            json!({"op": "core_settings_set", "key": "summary_time", "value": "21:45", "lang": "ru"}),
        ]
    );
}

#[test]
fn the_connectors_pass_through_unchanged_with_a_session_only() {
    let bed = bed(true);
    let refused = bed
        .server
        .handle(&request("GET", "/api/connectors", &[], ""));
    assert_eq!(refused.status, 401);
    assert_eq!(bed.seen.lock().unwrap().len(), 0);

    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let list = bed
        .server
        .handle(&request("GET", "/api/connectors?lang=en", &c, ""));
    assert_eq!(list.status, 200);
    assert_eq!(
        body(&list),
        answers(&json!({"op": "connectors"}))["result"].clone()
    );
    assert_eq!(
        bed.seen.lock().unwrap().clone(),
        vec![json!({"op": "connectors", "lang": "en", "dashboard": format!("http://{HOST}")})]
    );
}

/// The session id the host gets for the session of `cookie`: not its token.
fn session_id(bed: &Bed, cookie: &str) -> String {
    let answer = bed.server.handle(&request(
        "POST",
        "/api/connectors/google/authorize",
        &[("cookie", cookie)],
        "{}",
    ));
    assert_eq!(answer.status, 200);
    let seen = bed.seen.lock().unwrap().clone();
    let id = seen.last().unwrap()["session"].as_str().unwrap().to_owned();
    assert!(!cookie.contains(&id), "the host got the session token");
    id
}

#[test]
fn the_consent_page_passes_through_with_the_dashboard_and_a_session_id_only() {
    let bed = bed(true);
    let refused = bed.server.handle(&request(
        "POST",
        "/api/connectors/google/authorize",
        &[],
        "{}",
    ));
    assert_eq!(refused.status, 401);
    assert_eq!(bed.seen.lock().unwrap().len(), 0);

    let cookie = sign_in(&bed);
    let answer = bed.server.handle(&request(
        "POST",
        "/api/connectors/google/authorize?lang=en",
        &[("cookie", cookie.as_str())],
        "{}",
    ));
    assert_eq!(answer.status, 200);
    assert_eq!(
        body(&answer),
        answers(&json!({"op": "connector_authorize"}))["result"]
    );
    let seen = bed.seen.lock().unwrap().clone();
    let id = seen[0]["session"].as_str().unwrap();
    assert_eq!(id.len(), 64);
    assert!(!cookie.contains(id));
    assert_eq!(
        seen,
        vec![json!({"op": "connector_authorize", "connector": "google",
            "dashboard": format!("http://{HOST}"), "session": id, "lang": "en"})]
    );
    let other = sign_in(&bed);
    assert_ne!(session_id(&bed, &other), id, "each session has its own id");
}

/// The `Location` of a consent's redirect, checked to hold no code or state.
fn outcome(answer: &Response) -> String {
    assert_eq!(
        answer.status,
        303,
        "{:?}",
        String::from_utf8_lossy(&answer.body)
    );
    let location = header(answer, "Location").unwrap().to_owned();
    for value in ["code-code-0000", "state-good-0000", "state-bad-0000"] {
        assert!(!location.contains(value), "{location}");
    }
    location
}

#[test]
fn a_callback_with_a_good_state_redirects_granted_and_hands_the_decoded_code_to_the_host() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let id = session_id(&bed, &cookie);

    let granted = bed.server.handle(&request(
        "GET",
        "/api/connectors/google/callback?state=state-good-0000&code=4%2Fcode-code-0000&scope=x",
        &c,
        "",
    ));
    assert_eq!(
        outcome(&granted),
        "/#/settings/connectors?connector=google&outcome=granted"
    );
    let refused = bed.server.handle(&request(
        "GET",
        "/api/connectors/google/callback?state=state-bad-0000&code=4%2Fcode-code-0000",
        &c,
        "",
    ));
    assert_eq!(
        outcome(&refused),
        "/#/settings/connectors?connector=google&outcome=refused&reason=state"
    );
    let seen = bed.seen.lock().unwrap().clone();
    assert_eq!(
        seen[1..],
        [
            json!({"op": "connector_grant", "connector": "google", "session": id,
                "state": "state-good-0000", "code": "4/code-code-0000"}),
            json!({"op": "connector_grant", "connector": "google", "session": id,
                "state": "state-bad-0000", "code": "4/code-code-0000"}),
        ]
    );
}

#[test]
fn googles_error_or_a_missing_code_redirects_with_a_reason_and_asks_the_host_nothing() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    for (query, reason) in [
        ("error=access_denied&state=state-good-0000", "denied"),
        ("state=state-good-0000", "state"),
        ("code=code-code-0000", "state"),
    ] {
        let answer = bed.server.handle(&request(
            "GET",
            &format!("/api/connectors/google/callback?{query}"),
            &c,
            "",
        ));
        assert_eq!(
            outcome(&answer),
            format!("/#/settings/connectors?connector=google&outcome=refused&reason={reason}")
        );
    }
    assert!(bed.seen.lock().unwrap().is_empty());
}

#[test]
fn a_callback_without_the_session_cookie_reloads_once_from_this_origin_then_refuses() {
    let bed = bed(true);
    let query = "state=state-good-0000&code=4%2Fcode-code-0000";
    let bounce = bed.server.handle(&request(
        "GET",
        &format!("/api/connectors/google/callback?{query}"),
        &[],
        "",
    ));
    assert_eq!(bounce.status, 200);
    assert_eq!(header(&bounce, "Cache-Control"), Some("no-store"));
    let page = String::from_utf8(bounce.body.clone()).unwrap();
    assert!(
        page.contains(
            "content=\"0;url=/api/connectors/google/callback?state=state-good-0000&amp;\
             code=4%2Fcode-code-0000&amp;paseka_bounced=1\""
        ),
        "{page}"
    );

    let refused = bed.server.handle(&request(
        "GET",
        &format!("/api/connectors/google/callback?{query}&paseka_bounced=1"),
        &[],
        "",
    ));
    assert_eq!(
        outcome(&refused),
        "/#/settings/connectors?connector=google&outcome=refused&reason=session"
    );
    let odd = bed.server.handle(&request(
        "GET",
        "/api/connectors/google/callback?state=%22%3E<script>",
        &[],
        "",
    ));
    assert_eq!(
        outcome(&odd),
        "/#/settings/connectors?connector=google&outcome=refused&reason=session"
    );
    assert!(bed.seen.lock().unwrap().is_empty());
}

#[test]
fn a_refused_connectors_request_keeps_the_hosts_code() {
    let bed = bed_of(
        Some(
            |_| json!({"ok": false, "refusal": {"code": "unavailable", "message": "the host is busy"}}),
        ),
        None,
    );
    let cookie = sign_in(&bed);
    let answer = bed.server.handle(&request(
        "GET",
        "/api/connectors",
        &[("cookie", cookie.as_str())],
        "",
    ));
    assert_eq!(answer.status, 503);
    assert_eq!(
        body(&answer),
        json!({"refusal": {"code": "unavailable", "message": "the host is busy"}})
    );
}

#[test]
fn the_refusal_off_is_passed_through() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    for (method, target, payload) in [
        ("GET", "/api/plugins/budget/view/web", ""),
        ("POST", "/api/plugins/budget/call/budget_month", "{}"),
    ] {
        let answer = bed.server.handle(&request(method, target, &c, payload));
        assert_eq!(answer.status, 409, "{target}");
        assert_eq!(
            body(&answer),
            json!({"refusal": {"code": "off", "message": "budget is off; its data is kept"}})
        );
    }
}

#[test]
fn home_shows_waiting_and_says_what_is_not_available() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let answer = bed.server.handle(&request(
        "GET",
        "/api/home",
        &[("cookie", cookie.as_str())],
        "",
    ));
    assert_eq!(answer.status, 200);
    let home = body(&answer);
    assert_eq!(home["waiting"][0]["id"], "w1");
    // The host's epoch stays; the API adds its wall time in the install's zone.
    assert_eq!(home["waiting"][0]["created_at"], 1_799_990_000);
    let (local, today) = if belgrade() {
        ("2027-01-15 06:13", "2027-01-15")
    } else {
        ("2027-01-15 05:13", "2027-01-15")
    };
    assert_eq!(home["waiting"][0]["created_local"], local);
    // A question's link and copy text (ADR-0177 section 19) pass through unchanged.
    assert_eq!(
        home["waiting"][0]["url"],
        "https://example.invalid/questions/w1"
    );
    assert_eq!(home["waiting"][0]["copy"], "w1: one piece");
    assert_eq!(home["today"], today);
    assert!(home["done"].is_null() && home["done_reason"] == "not_available");
    assert!(home["next"].is_null() && home["next_reason"] == "not_available");
    // The goals of Today pass through as the host answers them.
    assert_eq!(
        home["goals"],
        answers(&json!({"op": "aims_today"}))["result"]
    );
    assert!(home["goals_refusal"].is_null());
}

#[test]
fn home_shows_the_goals_run_that_left_items_for_the_next_run() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let home = body(&bed.server.handle(&request("GET", "/api/home", &c, "")));
    assert!(home["goals_run"].is_null(), "no run yet");
    let state = json!({"version": 1, "series": "card-1", "stopped": 0, "last": {
        "started_at": 1_799_990_000.5, "status": "partial", "error": null, "left_out": 120,
        "behind_from": "2027-01-14T09:00:00Z", "stopped": "night.aims_max_calls, 10 requests, reached",
        "shown": {"items": 300, "from": "2027-01-13T08:00:00Z", "to": "2027-01-14T08:59:00Z"},
        "calls": 10}});
    fs::write(bed.dir.0.join("aims_run.json"), state.to_string()).unwrap();

    let home = body(&bed.server.handle(&request("GET", "/api/home", &c, "")));

    assert_eq!(home["goals_run"]["status"], "partial");
    assert_eq!(home["goals_run"]["left_out"], 120);
    assert_eq!(home["goals_run"]["behind_from"], "2027-01-14T09:00:00Z");
    assert_eq!(home["goals_run"]["shown"]["items"], 300);
}

#[test]
fn a_refused_goals_list_is_its_refusal_and_never_an_empty_list() {
    let bed = bed_of(Some(goals_refused as fn(&Value) -> Value), None);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let home = body(&bed.server.handle(&request("GET", "/api/home", &c, "")));
    assert!(home["goals"].is_null());
    assert_eq!(
        home["goals_refusal"],
        json!({"code": "internal", "message": "aims.sqlite: no such table: aim"})
    );
    assert_eq!(home["waiting"][0]["id"], "w1");
    assert!(home["waiting_refusal"].is_null());
}

#[test]
fn days_pass_the_hosts_answer_through() {
    // The calendar, the Today tiles and the day page read the plugins' days (ADR-0187) as the
    // host answers them: the API names the range and the language and computes nothing.
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let answer = bed.server.handle(&request(
        "GET",
        "/api/days?from=2026-12-14&to=2026-12-20&lang=en",
        &c,
        "",
    ));
    assert_eq!(answer.status, 200);
    let days = body(&answer);
    let entry = &days["plugins"][0];
    assert_eq!(entry["plugin"], "nutrition");
    assert_eq!(entry["days"]["layers"][0]["days"][0]["state"], "met");
    assert_eq!(entry["days"]["layers"][0]["total"]["sum"], 1732);
    let asked = bed
        .seen
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|r| r["op"] == "days")
        .cloned()
        .unwrap();
    assert_eq!(
        asked,
        json!({"op": "days", "from": "2026-12-14", "to": "2026-12-20", "lang": "en"})
    );
    for target in ["/api/days", "/api/days?from=2026-12-14"] {
        let answer = bed.server.handle(&request("GET", target, &c, ""));
        assert_eq!(answer.status, 400, "{target}");
        assert_eq!(body(&answer)["refusal"]["code"], "invalid");
    }
}

/// Whether the zone database holds the test's zone; without it the API falls back to UTC.
fn belgrade() -> bool {
    paseka_civil::ZONEINFO_DIRS
        .iter()
        .any(|dir| Path::new(dir).join("Europe/Belgrade").is_file())
}

#[test]
fn the_logical_day_is_the_installs_not_the_browsers() {
    // NOW is 2027-01-15 08:00 UTC, 09:00 in Belgrade: before a day start of 10:00 the owner's
    // day is still the 14th, after one of 08:30 it is the 15th.
    for (day_start, today) in [
        (None, "2027-01-15"),
        (Some("10:00"), "2027-01-14"),
        (Some("08:30"), "2027-01-15"),
    ] {
        let bed = bed_with(false, day_start);
        let cookie = sign_in(&bed);
        let c = [("cookie", cookie.as_str())];
        let settings = body(&bed.server.handle(&request("GET", "/api/settings", &c, "")));
        if belgrade() || day_start.is_none() {
            assert_eq!(settings["today"], today, "day start {day_start:?}");
        }
    }
}

#[test]
fn a_plugins_settings_form_has_one_place() {
    // ADR-0130 section 10 (the owner's remark 9): a plugin's form is drawn only on Settings →
    // Plugins → <plugin>; a view's `settings` component and the tab link there instead.
    let text = asset_text;
    let views = text("/views.js");
    let renderer = views
        .split("RENDERERS.settings = ")
        .nth(1)
        .and_then(|rest| rest.split("\n  };").next())
        .expect("the settings renderer");
    assert!(
        !renderer.contains("settingsForm(") && !renderer.contains("/settings'"),
        "a view's settings component draws a second form: {renderer}"
    );
    assert!(renderer.contains("'#/settings/plugins/'"), "{renderer}");
    let app = text("/app.js");
    // The core's own form (the evening summary's time, ADR-0139) on Settings → General is not a
    // plugin's form.
    assert_eq!(
        app.matches("V.settingsForm(").count() - app.matches("V.settingsForm('core'").count(),
        2,
        "the plugin's page and the search draw the form, nothing else"
    );
    assert_eq!(
        app.matches("V.settingsForm('core'").count(),
        1,
        "one core form"
    );
    for route in ["'plugins' && parts[2]", "renderSettingsPlugins()", "a.gear"] {
        assert!(app.contains(route), "app.js lacks {route}");
    }
}

#[test]
fn the_settings_search_finds_the_evening_summary() {
    // ADR-0130 section 10 with ADR-0139: the summary's time lives on Settings → General, so the
    // search index of the general settings carries a row for it.
    let app = asset_text("/app.js");
    let index = app
        .split("function generalSettings() {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the index of the general settings");
    assert!(index.contains("t('set_summary_time')"), "{index}");
    let i18n = asset_text("/i18n.js");
    assert_eq!(i18n.matches("set_summary_time:").count(), 2, "ru and en");
    assert_eq!(i18n.matches("set_summary_words:").count(), 2, "ru and en");
}

#[test]
fn a_tab_change_asks_for_settings_and_plugins_at_once() {
    // Through the tunnel every request costs a round trip (~80 ms); the settings and the plugins
    // do not depend on each other, so a tab change and the first load ask for them together
    // instead of one after the other.
    let app = asset_text("/app.js");
    assert!(
        app.contains("Promise.all([refreshSettings(), loadPlugins()])"),
        "no joint refresh of the settings and the plugins"
    );
    assert!(
        !app.contains("refreshSettings().then(loadPlugins)"),
        "a tab change asks for the settings, then for the plugins"
    );
    let boot = app
        .split("function boot() {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the boot function");
    assert!(
        !boot.contains(".then(loadPlugins)"),
        "the first load asks for the plugins after the settings: {boot}"
    );
    assert!(
        boot.contains("'/api/bootstrap'") && !boot.contains("loadPlugins()"),
        "the first load does not take the session, the settings and the plugins in one request: {boot}"
    );
    assert!(
        boot.contains("prefetchPage(parts)"),
        "the first load does not ask for the page's data beside the bootstrap: {boot}"
    );
}

#[test]
fn a_views_identical_calls_go_once_in_one_batch() {
    // The nutrition tab's components asked 11 calls, 8 of them the same `nutrition_day`, each a
    // round trip: the calls of one drawing go as one `/calls` request, identical ones once.
    let app = asset_text("/app.js");
    let tab = app
        .split("function renderTab(name) {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("renderTab");
    assert!(
        tab.contains("return batched(comp.plugin || name, comp.tool, args);"),
        "{tab}"
    );
    assert!(app.contains("'/calls'") && app.contains("x.key === key"));
}

#[test]
fn the_client_converts_no_epoch() {
    // Times are shown as the plugin or the API writes them in the install's zone (ADR-0130
    // section 4); a Date of Unix seconds would show them in the browser's zone.
    for name in ["/app.js", "/views.js", "/calendar.js"] {
        let text = asset_text(name);
        for banned in [
            "* 1000",
            "*1000",
            "Date.now",
            "getHours",
            "getTimezoneOffset",
        ] {
            assert!(!text.contains(banned), "{name} holds {banned}");
        }
        for (at, _) in text.match_indices("new Date(") {
            assert!(
                text[at..].starts_with("new Date(day + 'T12:00:00Z')"),
                "{name}: a Date not of a YYYY-MM-DD day at {at}"
            );
        }
    }
}

#[test]
fn a_host_that_is_down_is_unavailable() {
    let bed = bed(false);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let answer = bed.server.handle(&request("GET", "/api/plugins", &c, ""));
    assert_eq!(answer.status, 503);
    assert_eq!(body(&answer)["refusal"]["code"], "unavailable");
    let home = bed.server.handle(&request("GET", "/api/home", &c, ""));
    assert_eq!(home.status, 200);
    assert_eq!(body(&home)["waiting_refusal"]["code"], "unavailable");
    assert_eq!(body(&home)["goals_refusal"]["code"], "unavailable");
    assert!(body(&home)["goals"].is_null());
    let settings = bed.server.handle(&request("GET", "/api/settings", &c, ""));
    assert_eq!(settings.status, 200);
    assert_eq!(body(&settings)["timezone"], "Europe/Belgrade");
    assert_eq!(body(&settings)["writable"], false);
}

#[test]
fn foreign_hosts_origins_and_bodies_are_refused() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let rebound = bed.server.handle(&request(
        "GET",
        "/api/plugins",
        &[("cookie", cookie.as_str()), ("host", "evil.test:8760")],
        "",
    ));
    assert_eq!(rebound.status, 403);
    let cross = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/toggle",
        &[("cookie", cookie.as_str()), ("origin", "http://evil.test")],
        r#"{"enabled": true}"#,
    ));
    assert_eq!(cross.status, 403);
    let form = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/toggle",
        &[("cookie", cookie.as_str()), ("content-type", "text/plain")],
        r#"{"enabled": true}"#,
    ));
    assert_eq!(form.status, 415);
    let same = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/toggle",
        &[
            ("cookie", cookie.as_str()),
            ("origin", "http://127.0.0.1:8760"),
        ],
        r#"{"enabled": true}"#,
    ));
    assert_eq!(same.status, 200);
    let bad_name = bed.server.handle(&request(
        "GET",
        "/api/plugins/..%2f/view/web",
        &[("cookie", cookie.as_str())],
        "",
    ));
    assert_eq!(bad_name.status, 404);
}

#[test]
fn the_client_is_served_with_its_policy() {
    let bed = bed(true);
    let index = bed.server.handle(&request("GET", "/", &[], ""));
    assert_eq!(index.status, 200);
    assert!(String::from_utf8_lossy(&index.body).contains("app.js"));
    assert!(
        header(&index, "Content-Security-Policy")
            .unwrap()
            .contains("default-src 'self'")
    );
    let tag = header(&index, "ETag").unwrap().to_owned();
    let again = bed.server.handle(&request(
        "GET",
        "/index.html",
        &[("if-none-match", tag.as_str())],
        "",
    ));
    assert_eq!(again.status, 304);
    let missing = bed.server.handle(&request("GET", "/nope.js", &[], ""));
    assert_eq!(missing.status, 404);
}

#[test]
fn the_files_go_compressed_and_the_versioned_ones_are_immutable() {
    let bed = bed(true);
    let v = paseka_api::assets::version();
    let gz = [("accept-encoding", "gzip, deflate, br")];
    let index = bed.server.handle(&request("GET", "/", &gz, ""));
    assert_eq!(header(&index, "Content-Encoding"), Some("gzip"));
    assert_eq!(header(&index, "Cache-Control"), Some("no-cache"));
    let html =
        miniz_oxide::inflate::decompress_to_vec(&index.body[10..index.body.len() - 8]).unwrap();
    assert!(
        String::from_utf8(html)
            .unwrap()
            .contains(&format!("/app.js?v={v}"))
    );

    let app = bed
        .server
        .handle(&request("GET", &format!("/app.js?v={v}"), &gz, ""));
    assert_eq!(app.status, 200);
    assert_eq!(
        header(&app, "Cache-Control"),
        Some(paseka_api::server::IMMUTABLE)
    );
    assert_eq!(header(&app, "Content-Encoding"), Some("gzip"));
    assert_eq!(header(&app, "Vary"), Some("Accept-Encoding"));
    let file = asset_text("/app.js");
    assert!(
        app.body.len() * 3 < file.len(),
        "{} of {}",
        app.body.len(),
        file.len()
    );
    let tag = header(&app, "ETag").unwrap().to_owned();
    assert!(tag.ends_with("-gz\""), "{tag}");
    let again = bed.server.handle(&request(
        "GET",
        &format!("/app.js?v={v}"),
        &[("accept-encoding", "gzip"), ("if-none-match", tag.as_str())],
        "",
    ));
    assert_eq!((again.status, again.body.len()), (304, 0));

    // Without gzip or with another version: the plain file, revalidated.
    let plain = bed
        .server
        .handle(&request("GET", "/app.js?v=000000000000", &[], ""));
    assert_eq!(plain.body, file.as_bytes());
    assert_eq!(header(&plain, "Content-Encoding"), None);
    assert_eq!(header(&plain, "Cache-Control"), Some("no-cache"));
}

/// Every file is served as its source, the index with the version of all of them in its links,
/// plain and inflated from gzip, under the `ETag` of the plain bytes.
#[test]
fn every_file_of_the_client_is_served_as_its_source_plain_and_from_gzip() {
    let hex = |bytes: &[u8]| {
        bytes.iter().fold(String::new(), |mut out, b| {
            write!(out, "{b:02x}").unwrap();
            out
        })
    };
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../dashboard/src/web");
    let mut files: Vec<(&str, Vec<u8>)> = paseka_dashboard::ASSETS
        .iter()
        .map(|a| (a.path, fs::read(source.join(&a.path[1..])).unwrap()))
        .collect();
    assert_eq!(files.len(), fs::read_dir(&source).unwrap().count());
    let mut all = Sha256::new();
    for (path, bytes) in &files {
        all.update(path);
        all.update(Sha256::digest(bytes));
    }
    let version = hex(&all.finalize()[..6]);
    assert_eq!(paseka_api::assets::version(), version);
    let mut index = String::from_utf8(files[0].1.clone()).unwrap();
    for (path, _) in &files[1..] {
        index = index.replace(&format!("=\"{path}\""), &format!("=\"{path}?v={version}\""));
    }
    files[0].1 = index
        .replacen("<html ", &format!("<html data-v=\"{version}\" "), 1)
        .into_bytes();

    let bed = bed(true);
    for (path, want) in &files {
        let tag = hex(&Sha256::digest(want)[..16]);
        let plain = bed.server.handle(&request("GET", path, &[], ""));
        assert_eq!(plain.status, 200, "{path}");
        assert!(plain.body == *want, "{path} differs from its source");
        assert_eq!(header(&plain, "Content-Encoding"), None, "{path}");
        assert_eq!(header(&plain, "ETag"), Some(format!("\"{tag}\"").as_str()));
        let gz = [("accept-encoding", "gzip")];
        let zipped = bed.server.handle(&request("GET", path, &gz, ""));
        assert_eq!(header(&zipped, "Content-Encoding"), Some("gzip"), "{path}");
        assert_eq!(
            header(&zipped, "ETag"),
            Some(format!("\"{tag}-gz\"").as_str())
        );
        let (frame, trailer) = zipped.body.split_at(zipped.body.len() - 8);
        let inflated = miniz_oxide::inflate::decompress_to_vec(&frame[10..]).unwrap();
        assert!(inflated == *want, "{path} differs from its source in gzip");
        assert_eq!(
            trailer[..4],
            paseka_api::gzip::crc32(want).to_le_bytes(),
            "{path}"
        );
        assert_eq!(
            trailer[4..],
            u32::try_from(want.len()).unwrap().to_le_bytes(),
            "{path}"
        );
    }
}

#[test]
fn one_connection_serves_several_requests() {
    let bed = bed(true);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = Arc::new(bed.server);
    let serving = Arc::clone(&server);
    thread::spawn(move || serving.serve(&listener));
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    stream
        .write_all(
            format!(
                "GET /icon.svg HTTP/1.1\r\nHost: {HOST}\r\n\r\nGET /icon.svg HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .unwrap();
    let mut out = String::new();
    std::io::Read::read_to_string(&mut stream, &mut out).unwrap();
    assert_eq!(out.matches("HTTP/1.1 200 OK").count(), 2, "{out}");
    let keep = out.find("Connection: keep-alive").unwrap();
    let close = out.find("Connection: close").unwrap();
    assert!(keep < close, "{out}");
}

#[test]
fn bootstrap_and_batched_calls_save_round_trips() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let boot = bed.server.handle(&request("GET", "/api/bootstrap", &c, ""));
    assert_eq!(boot.status, 200);
    let boot = body(&boot);
    assert_eq!(boot["session"]["language"], "ru");
    assert_eq!(boot["settings"]["language"], "ru");
    assert_eq!(boot["plugins"][0]["name"], "nutrition");
    assert!(boot["plugins_refusal"].is_null());

    let calls = json!({"calls": [
        {"tool": "nutrition_day", "args": {"day": "2026-11-30"}},
        {"tool": "nutrition_period", "args": {"days": 7}},
        {"tool": "../x", "args": {}},
    ]});
    let answer = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/calls",
        &c,
        &calls.to_string(),
    ));
    assert_eq!(answer.status, 200);
    let results = body(&answer)["results"].as_array().unwrap().clone();
    assert_eq!(results.len(), 3);
    assert_eq!(
        results[0],
        json!({"status": 200, "body": answers(&json!({"op": "call"}))["result"]})
    );
    assert_eq!(results[1]["status"], 200);
    assert_eq!(results[2]["status"], 400);
    let off = bed.server.handle(&request(
        "POST",
        "/api/plugins/budget/calls",
        &c,
        r#"{"calls": [{"tool": "budget_month", "args": {}}]}"#,
    ));
    assert_eq!(body(&off)["results"][0]["body"]["refusal"]["code"], "off");
    let none = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/calls",
        &c,
        r#"{"calls": []}"#,
    ));
    assert_eq!(none.status, 400);
    let seen = bed.seen.lock().unwrap().clone();
    let tools: Vec<&str> = seen
        .iter()
        .filter(|r| r["op"] == "call")
        .map(|r| r["tool"].as_str().unwrap())
        .collect();
    assert_eq!(
        tools,
        ["nutrition_day", "nutrition_period", "budget_month"],
        "the bad call never reached the host"
    );
    assert_eq!(
        seen.iter()
            .find(|r| r["tool"] == "nutrition_period")
            .unwrap()["args"],
        json!({"days": 7})
    );

    // A JSON answer of 1 KiB or more goes compressed to a client that takes it.
    let many = json!({"calls": (0..12).map(|i| json!({"tool": "nutrition_day", "args": {"day": format!("2026-11-{:02}", i + 1)}})).collect::<Vec<_>>()});
    let zipped = bed.server.handle(&request(
        "POST",
        "/api/plugins/nutrition/calls",
        &[c[0], ("accept-encoding", "gzip")],
        &many.to_string(),
    ));
    assert_eq!(header(&zipped, "Content-Encoding"), Some("gzip"));
    let raw =
        miniz_oxide::inflate::decompress_to_vec(&zipped.body[10..zipped.body.len() - 8]).unwrap();
    let value: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(value["results"].as_array().unwrap().len(), 12);
}

#[test]
fn the_nutrition_tab_is_drawn_only_by_known_renderers() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/nutrition/views/web.json");
    let text = fs::read_to_string(&path).unwrap();
    let _view: paseka_contracts::generated::c12::View = serde_json::from_str(&text).unwrap();
    let spec: Value = serde_json::from_str(&text).unwrap();
    for component in spec["components"].as_array().unwrap() {
        let kind = component["type"].as_str().unwrap();
        assert!(
            paseka_api::assets::COMPONENTS.contains(&kind),
            "no renderer of {kind}"
        );
    }
}

/// The owner, msg:18550: the day is one summary (energy and protein first), then the meals and the Monday-to-Sunday
/// week; no weight, no catalogue and no 30-day chart on the nutrition tab.
#[test]
fn the_nutrition_tab_shows_kbzhu_fat_and_carbs_included() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/nutrition/views/web.json");
    let spec: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let components = spec["components"].as_array().unwrap();
    let ids: Vec<&str> = components.iter().filter_map(|c| c["id"].as_str()).collect();
    assert_eq!(ids, ["day", "meals", "week", "waiting", "settings"]);
    let metrics = |id: &str| -> Vec<String> {
        let component = components.iter().find(|c| c["id"] == id).unwrap();
        component["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m.as_str().map(str::to_owned))
            .collect()
    };
    for id in ["day", "week"] {
        let have = metrics(id);
        assert_eq!(
            have[..4],
            ["energy_kcal", "protein_g", "fat_g", "carbs_g"],
            "{id}: {have:?}"
        );
        assert!(!have.iter().any(|m| m == "weight"), "{id} shows the weight");
    }
    let week = components.iter().find(|c| c["id"] == "week").unwrap();
    assert_eq!(week["args"]["week"], true);
    assert!(week["args"].get("days").is_none());
}

/// A hive board that answers `snapshot` with its value, or fails with its text.
struct FakeBoard(Result<Value, String>);

impl paseka_api::board::Board for FakeBoard {
    fn snapshot(&self) -> Result<Value, String> {
        self.0.clone()
    }

    fn card(&self, id: &str) -> Result<Option<paseka_api::board::CardRead>, String> {
        let snapshot = self.0.clone()?;
        if id != "h_0000000b" {
            return Ok(None);
        }
        let mut inspect = json!({"card_id": id, "card": snapshot["columns"]["in_progress"][0].clone(),
            "queue": {"column": "in_progress", "wait": null}, "links": {}, "steers": [],
            "heads": {"heads": []},
            "rounds": [{"round": 1, "runs": [{"role": "worker", "model": "m", "status": "exited",
                "started_at": snapshot["now"].as_f64().unwrap() - 7000.0, "report": "RESULT: partial"}],
                "gate": {"passed": false, "exit_code": 1, "output": "no REPORT.md"},
                "judge": null, "events": [], "verdict": {"result": "FAIL", "by": "gate", "detail": "exit 1"}}]});
        inspect["card"]["goal"] = json!("Написать отчёт");
        Ok(Some(paseka_api::board::CardRead {
            inspect,
            report: None,
        }))
    }
}

#[allow(clippy::cast_precision_loss)] // NOW is far below 2^52
fn hive_snapshot() -> Value {
    let now = NOW as f64;
    json!({"now": now, "done_window_s": 172_800, "archive": [], "columns": {
        "in_progress": [{"id": "h_0000000b", "title": "Пишет отчёт", "state": "running",
            "card_class": "owner_task", "step": 3, "round": 1, "created_at": now - 7200.0,
            "updated_at": now - 600.0}],
        "waiting": [
            {"id": "h_0000000c", "title": "Позвонить в банк", "state": "created", "card_class": "owner_task",
             "created_at": now - 86_400.0, "badge": "external", "cause": "hold", "reason": null,
             "cards": [], "until": now + 86_400.0, "waiting_since": now - 86_400.0},
            {"id": "h_0000000d", "title": "В очереди", "state": "queued", "card_class": "owner_task",
             "created_at": now - 60.0, "badge": "slot", "cause": "queue", "reason": null,
             "cards": [], "until": null, "waiting_since": now - 60.0}],
        "done": [
            {"id": "h_0000000e", "title": "Сверил счета", "state": "done", "card_class": "owner_task",
             "created_at": now - 7200.0, "finished_at": now - 3600.0},
            {"id": "h_0000000f", "title": "Позавчера", "state": "done", "card_class": "owner_task",
             "created_at": now - 200_000.0, "finished_at": now - 172_000.0}]},
        "series": [
            {"id": "h_00000010", "title": "Питание: что вы ели?", "card_class": "series_run",
             "source": "plugin:nutrition", "created_by": "paseka-plugins", "reminder": "Что вы ели?",
             "next_start": now + 2.0 * 86_400.0, "every": null, "cron": "0 8 * * *", "tz": "Europe/Belgrade"},
            {"id": "h_00000011", "title": "Сторож", "card_class": "series_run", "source": "cron:abc",
             "created_by": "cron:abc", "reminder": null, "next_start": now + 60.0, "every": 300.0,
             "cron": null, "tz": null}]})
}

#[test]
fn the_agents_board_and_home_read_the_hive() {
    let mut bed = bed(true);
    bed.server = bed
        .server
        .with_board(Some(Box::new(FakeBoard(Ok(hive_snapshot())))));
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let session = body(&bed.server.handle(&request("GET", "/api/session", &c, "")));
    assert_eq!(session["board"], true);

    let answer = bed.server.handle(&request("GET", "/api/board", &c, ""));
    assert_eq!(answer.status, 200, "{:?}", body(&answer));
    let board = body(&answer);
    let keys: Vec<&str> = board["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["queue", "working", "waiting", "check", "done"]);
    assert_eq!(board["refreshing"], false);
    assert_eq!(board["columns"][0]["cards"][0]["id"], "h_0000000d");
    let working = &board["columns"][1]["cards"][0];
    assert_eq!(working["title"], "Пишет отчёт");
    assert_eq!(working["for_s"], 600);
    let held = &board["columns"][2]["cards"][0];
    assert_eq!(held["wait"]["cause"], "hold");
    let tomorrow = if belgrade() {
        "2027-01-16 09:00"
    } else {
        "2027-01-16 08:00"
    };
    assert_eq!(held["wait"]["until_local"], tomorrow);
    assert_eq!(board["columns"][4]["count"], 2);

    let home = body(&bed.server.handle(&request("GET", "/api/home", &c, "")));
    assert_eq!(
        home["done"],
        json!([{"id": "h_0000000e", "title": "Сверил счета", "kind": "card"}])
    );
    assert!(home["done_reason"].is_null());
    assert_eq!(home["next"][0]["title"], "Позвонить в банк");
    assert_eq!(home["next"][0]["at_local"], tomorrow);
    // A plugin's reminder series by its next start; the hive's own series stay out.
    assert_eq!(home["next"].as_array().unwrap().len(), 2);
    assert_eq!(home["next"][1]["title"], "Питание: что вы ели?");
    assert_eq!(home["next"][1]["kind"], "series");
    assert!(home["next"][1]["at_local"].as_str().unwrap() > tomorrow);
    assert!(home["next_reason"].is_null());
    // The client converts no epoch: every time the board gives is a wall time or a duration.
    assert!(!board.to_string().contains("created_at"));
}

/// A hive board whose snapshot the test changes between two requests, as the hive does when a card
/// moves.
struct MovingBoard(Arc<Mutex<Value>>);

impl paseka_api::board::Board for MovingBoard {
    fn snapshot(&self) -> Result<Value, String> {
        Ok(self.0.lock().unwrap().clone())
    }
}

#[test]
#[allow(clippy::cast_precision_loss)] // NOW is far below 2^52
fn a_card_that_left_running_leaves_the_working_column_on_the_next_request() {
    let hive = Arc::new(Mutex::new(hive_snapshot()));
    let mut bed = bed(true);
    bed.server = bed
        .server
        .with_board(Some(Box::new(MovingBoard(Arc::clone(&hive)))));
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let column = |board: &Value, key: &str| -> Vec<String> {
        let col = board["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["key"] == key)
            .unwrap();
        col["cards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|card| card["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let before = body(&bed.server.handle(&request("GET", "/api/board", &c, "")));
    assert_eq!(column(&before, "working"), ["h_0000000b"]);
    assert!(!column(&before, "done").contains(&"h_0000000b".to_owned()));

    // The card finishes: the hive moves it from `in_progress` to `done`.
    {
        let mut snapshot = hive.lock().unwrap();
        let mut card = snapshot["columns"]["in_progress"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        card["state"] = json!("done");
        card["finished_at"] = json!(NOW as f64 - 30.0);
        snapshot["columns"]["done"]
            .as_array_mut()
            .unwrap()
            .insert(0, card);
    }

    let after = bed.server.handle(&request("GET", "/api/board", &c, ""));
    assert_eq!(after.status, 200);
    // The answer is never kept by the browser or a proxy as the current board.
    assert!(
        after
            .headers
            .iter()
            .any(|(n, v)| *n == "Cache-Control" && v == "no-cache"),
        "{:?}",
        after.headers
    );
    let after = body(&after);
    assert!(column(&after, "working").is_empty(), "{after}");
    assert_eq!(column(&after, "done")[0], "h_0000000b");
    // The page says how old the snapshot is: an age, not only a clock time.
    assert_eq!(after["age_s"], 0);
    assert_eq!(after["refreshing"], false);
}

#[test]
fn a_card_of_the_agents_board_opens_read_only() {
    let mut bed = bed(true);
    bed.server = bed
        .server
        .with_board(Some(Box::new(FakeBoard(Ok(hive_snapshot())))));
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let answer = bed
        .server
        .handle(&request("GET", "/api/board/card/h_0000000b", &c, ""));
    assert_eq!(answer.status, 200, "{:?}", body(&answer));
    let card = body(&answer);
    assert_eq!(card["title"], "Пишет отчёт");
    assert_eq!(card["goal"], "Написать отчёт");
    assert_eq!(card["rounds"][0]["verdict"]["result"], "FAIL");
    assert_eq!(card["rounds"][0]["gate"]["output"], "no REPORT.md");
    assert_eq!(card["report"]["text"], "RESULT: partial");
    assert!(card["rounds"][0]["runs"][0]["started_local"].is_string());
    assert!(!card.to_string().contains("created_at"));

    let unknown = bed
        .server
        .handle(&request("GET", "/api/board/card/h_0000ffff", &c, ""));
    assert_eq!(unknown.status, 404);
    assert_eq!(body(&unknown)["refusal"]["code"], "unknown_card");
    let bad = bed
        .server
        .handle(&request("GET", "/api/board/card/..%2Fetc", &c, ""));
    assert_eq!(bad.status, 404);
    // Read only: nothing but GET reaches a card.
    let post = bed
        .server
        .handle(&request("POST", "/api/board/card/h_0000000b", &c, "{}"));
    assert_ne!(post.status, 200);
    // No session, no card.
    let none = bed
        .server
        .handle(&request("GET", "/api/board/card/h_0000000b", &[], ""));
    assert_eq!(none.status, 401);
}

#[test]
fn a_hive_that_cannot_be_read_is_unavailable_and_none_is_not_configured() {
    let mut bed = bed(true);
    bed.server = bed
        .server
        .with_board(Some(Box::new(FakeBoard(Err("locked".into())))));
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let answer = bed.server.handle(&request("GET", "/api/board", &c, ""));
    assert_eq!(answer.status, 503);
    assert_eq!(body(&answer)["refusal"]["code"], "unavailable");
    let home = body(&bed.server.handle(&request("GET", "/api/home", &c, "")));
    assert!(home["done"].is_null() && home["done_reason"] == "unavailable");
    assert!(home["next"].is_null() && home["next_reason"] == "unavailable");
    assert_eq!(home["waiting"][0]["id"], "w1");

    let plain = bed_with(true, None);
    let cookie = sign_in(&plain);
    let c = [("cookie", cookie.as_str())];
    let answer = plain.server.handle(&request("GET", "/api/board", &c, ""));
    assert_eq!(answer.status, 404);
    assert_eq!(body(&answer)["refusal"]["code"], "not_configured");
    let session = body(&plain.server.handle(&request("GET", "/api/session", &c, "")));
    assert_eq!(session["board"], false);
}

#[test]
fn the_assistants_settings_live_in_settings_with_the_warning() {
    // The owner's remark 13 (2026-12-01): the top tab "Advanced" moves into Settings as the
    // sub-tab "the assistant's settings"; its warning stays verbatim.
    let text = asset_text;
    let app = text("/app.js");
    let nav = app
        .split("function renderNav() {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the nav");
    assert!(
        !nav.contains("#/advanced"),
        "a top tab of the prompts: {nav}"
    );
    let tabs = app
        .split("function settingsTabs(main, current) {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the settings' sub-tabs");
    assert!(
        tabs.contains("tab(SECRETARY, t('adv_title'), 'secretary')"),
        "{tabs}"
    );
    assert!(app.contains("const SECRETARY = '#/settings/secretary';"));
    let page = app
        .split("function renderAdvanced() {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the prompts' page");
    assert!(page.contains("settingsTabs(main, 'secretary')"), "{page}");
    assert!(page.contains("warning()"), "the warning is gone: {page}");
    // An old link (Home's proposal, a bookmark) still opens the page.
    assert!(app.contains("case 'advanced':") && app.contains("SECRETARY + parts.slice(1)"));
    let i18n = text("/i18n.js");
    assert!(i18n.contains("adv_title: 'Настройки секретаря',"));
    assert!(!i18n.contains("nav_advanced"));
    assert!(i18n.contains("МЕНЯЙТЕ НА СВОЙ СТРАХ И РИСК КАЧЕСТВО МОЖЕТ ДЕГРАДИРОВАТЬ"));
}

#[test]
fn a_stat_never_says_unknown_twice() {
    // The owner's remark 10 (2026-12-01): an empty day's tile said «неизвестно» and, under its
    // target, «не известно» again. No value is a dash with the word only as its title, and a
    // state the plugin could not judge gets no line.
    let views = asset_text("/views.js");
    // One stat is drawn by `drawStat`, which the stat renderer calls per stat (ADR-0147).
    let stat = views
        .split("function drawStat(")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the stat renderer");
    assert!(!stat.contains("{ text: t('unknown') }"), "{stat}");
    assert!(
        stat.contains("state !== 'unknown' ? h('p.stat-state'"),
        "{stat}"
    );
}

#[test]
fn the_models_page_compares_models_not_aliases() {
    // The red line "in the server settings: ..." is for a config that names another model than the
    // one in force. `chat` and `sonnet` both run claude-sonnet-5-5, so the line is for the
    // resolved model (and effort), not for two different aliases.
    let app = asset_text("/app.js");
    let row = app
        .split("function chatRow(")
        .nth(1)
        .and_then(|rest| rest.split("\n  function windowRow(").next())
        .expect("the conversation's row");
    assert!(
        row.contains("!sameRoute(chat.default, chat.configured)"),
        "the line compares aliases: {row}"
    );
    assert!(
        !row.contains("chat.default !== chat.configured"),
        "the line compares aliases: {row}"
    );
    assert!(
        row.contains("candidateText(c)") && row.contains("resolved(a) === resolved(b)"),
        "two aliases are equal when their resolved model and effort are: {row}"
    );
}

#[test]
fn the_save_button_does_not_squeeze_the_model_list() {
    // With "Сохранить" shown the list was left ~125 px and cut the name to «claude-sonn…»: the
    // button wraps under the list instead, and the list keeps a basis for a whole model name.
    let css = asset_text("/base.css");
    let control = css
        .lines()
        .find(|l| l.starts_with(".mod-control {"))
        .expect("the control's rule");
    assert!(control.contains("flex-wrap: wrap"), "{control}");
    assert!(!control.contains("nowrap"), "{control}");
    let list = css
        .lines()
        .find(|l| l.starts_with(".mod-control select:first-child"))
        .expect("the list's rule");
    assert!(list.contains("flex: 1 1 15em"), "{list}");
}

#[test]
fn the_views_draw_a_money_tab() {
    // ADR-0144 section 9: a stat without a target shows its note (C12 0.1.2 `Stat.note`), not
    // «цель не задана»; a ledger record shows its `detail` line and, in a month's ledger, its
    // day; a list item's `share` is a bar; the columns keep the order the tool answers in
    // `metrics`; the tab's "Waiting for you" reads the `open` questions a plugin's waiting tool answers.
    let views = asset_text("/views.js");
    let part = |start: &str| {
        views
            .split(start)
            .nth(1)
            .and_then(|rest| rest.split("\n  };").next())
            .unwrap_or_else(|| panic!("no {start}"))
            .to_owned()
    };
    let stat = views
        .split("function drawStat(")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the stat renderer");
    assert!(
        stat.contains("!stat.target && stat.note ? String(stat.note)"),
        "{stat}"
    );
    let ledger = part("RENDERERS.ledger = ");
    assert!(
        ledger.contains("rec.detail ? h('span.rec-totals'"),
        "{ledger}"
    );
    assert!(ledger.contains("rec.day !== ctx.day"), "{ledger}");
    let list = part("RENDERERS.list = ");
    assert!(
        list.contains("item.share") && list.contains("li-bar-fill"),
        "{list}"
    );
    let waiting = part("RENDERERS.waiting = ");
    assert!(waiting.contains("'open'"), "{waiting}");
    assert!(views.contains("Array.isArray(result.metrics)"));
    let css = asset_text("/base.css");
    assert!(
        css.lines().any(|l| l.starts_with(".li-bar-fill {")),
        "no bar rule"
    );
}

#[test]
fn the_settings_view_passes_through() {
    // ADR-0147 section 9: the view `settings` (C12 0.1.4) of a plugin, its kinds and goals form
    // in Settings → Plugins, is asked of the host as `web` and `card` are.
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    let view = bed.server.handle(&request(
        "GET",
        "/api/plugins/activity/view/settings?lang=ru",
        &c,
        "",
    ));
    assert_eq!(view.status, 200);
    let other = bed
        .server
        .handle(&request("GET", "/api/plugins/activity/view/admin", &c, ""));
    assert_ne!(other.status, 200);
    let seen = bed.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![json!({"op": "view", "plugin": "activity", "view": "settings", "lang": "ru"})]
    );
}

#[test]
fn the_views_draw_the_owners_goals_and_a_settings_form() {
    // ADR-0147 section 9: a stat without `metric` whose answer has an array `stats` is one stat
    // per item; the catalogue takes its labels, choices and field order from the entry, lists
    // everything at once on a settings page and drops the plugin's form words before it saves;
    // the settings page draws the view `settings` under the typed settings, and the tab's gear
    // shows for it.
    let views = asset_text("/views.js");
    let part = |start: &str| {
        views
            .split(start)
            .nth(1)
            .and_then(|rest| rest.split("\n  };").next())
            .unwrap_or_else(|| panic!("no {start}"))
            .to_owned()
    };
    let stat = part("RENDERERS.stat = ");
    assert!(
        stat.contains("!comp.metric && result && Array.isArray(result.stats)"),
        "{stat}"
    );
    assert!(views.contains("function drawStats(items, comp, box, empty)"));
    let catalogue = part("RENDERERS.catalogue = ");
    for needle in [
        "entry.labels",
        "entry.choices",
        "Array.isArray(entry.order)",
        "delete changed.order",
        "ctx.listOnOpen",
        "result.hint",
    ] {
        assert!(catalogue.contains(needle), "no {needle} in {catalogue}");
    }
    let app = asset_text("/app.js");
    assert!(app.contains("'/view/settings'"));
    assert!(app.contains("function hasSettingsView(p)"));
    assert!(app.contains("if (hasSettings(p)) {"));
}

#[test]
fn goal_nudges_have_their_own_block_and_the_quiet_window_is_in_time() {
    // ADR-0143 section 4, phase 3: Settings → General shows the block "Goal nudges"
    // (switch, how often, a checkbox per enabled plugin with
    // goals, the lone message, N and M under «Подробнее»), and the quiet window sits in the block
    // Time beside the day start; the settings search has a row for each of them.
    let text = asset_text;
    let body = |src: &str, head: &str| {
        src.split(head)
            .nth(1)
            .and_then(|rest| rest.split("\n  }\n").next())
            .unwrap_or_else(|| panic!("no {head}"))
            .to_owned()
    };
    let app = text("/app.js");
    let page = body(&app, "function renderSettings() {");
    assert!(
        page.contains("block(t('set_goals'), '.blk-goals')"),
        "{page}"
    );
    assert!(page.contains("goalNudges(goals, byKey)"), "{page}");
    // The quiet window is a row of the Time block's list, right after the day start.
    let day = page.find("t('set_day_start')").expect("the day start");
    let quiet = page
        .find("h('dt', { text: t('set_quiet') })")
        .expect("the quiet window");
    let readonly = page.find("t('set_readonly')").expect("the read-only note");
    assert!(day < quiet && quiet < readonly, "{page}");
    // The Time block's generic form no longer lists the goal nudges' keys one under another.
    assert!(page.contains("OWN_KEYS.indexOf(e.key) < 0"), "{page}");

    let goals = body(&app, "function goalNudges(box, byKey) {");
    for key in [
        "byKey.goal_nudges.value",
        "byKey.goal_nudges_intensity, t('goals_often')",
        "goalExclude(byKey.goal_nudges_exclude",
        "byKey.goal_nudges_lone_message",
        "number('goal_nudges_max_per_day'",
        "number('goal_nudges_min_gap_hours'",
    ] {
        assert!(goals.contains(key), "{key}: {goals}");
    }
    assert!(
        goals.contains("h('details.gn-more'"),
        "N and M fold: {goals}"
    );
    let radios = body(&app, "function goalRadios(entry, legend, save, cls) {");
    assert!(radios.contains("type: 'radio'"), "{radios}");
    // One checkbox per plugin that is on; an excluded plugin that is off stays excluded.
    let exclude = body(&app, "function goalExclude(entry, save) {");
    assert!(exclude.contains("p.enabled"), "{exclude}");
    assert!(exclude.contains("type: 'checkbox'"), "{exclude}");
    assert!(exclude.contains("hidden.concat("), "{exclude}");
    // No tone of its own: the line speaks in the agent's usual voice (ADR-0143, amendment).
    assert!(!goals.contains("goal_nudges_tone"), "{goals}");
    assert!(
        !app.contains("goal_nudges_tone"),
        "the tone is gone from the page"
    );
}

#[test]
fn a_refused_core_setting_says_it_was_not_saved() {
    // Live on 5wce: N = 9 was refused by the host and the note under "Goal nudges" said
    // «Не показано: …», the label of a block that failed to draw. A refusal is a save that did not
    // work, said as the plugins' settings say it: «Не получилось: …».
    let app = asset_text("/app.js");
    let core_save = app
        .split("function coreSave(key, value, note) {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("coreSave");
    assert!(
        core_save.contains("t('fn_failed', { m: err.message })"),
        "{core_save}"
    );
    assert!(!core_save.contains("component_failed"), "{core_save}");
}

#[test]
fn the_settings_search_has_a_row_for_each_goal_nudge_setting() {
    // ADR-0143 section 4: every value of the block has its label and its row in the search.
    let text = asset_text;
    let app = text("/app.js");
    let index = app
        .split("function generalSettings() {")
        .nth(1)
        .and_then(|rest| rest.split("\n  }\n").next())
        .expect("the index of the general settings");
    for key in [
        "set_quiet",
        "goals_on",
        "goals_often",
        "goals_exclude",
        "goals_lone",
        "goals_n",
        "goals_m",
    ] {
        assert!(
            index.contains(&format!("title: t('{key}')")),
            "{key}: {index}"
        );
    }

    let i18n = text("/i18n.js");
    for line in [
        "set_goals: 'Подсказки по целям',",
        "set_quiet: 'Тихие часы',",
        "goals_on: 'Подмешивать в ответы, чего не хватает до целей',",
        "goals_often: 'Как часто',",
        "goals_exclude: 'Не напоминать про',",
        "goals_lone: 'Писать отдельно, если я молчал весь день',",
        "goals_more: 'Подробнее',",
        "goals_n: 'Не больше N в день',",
        "goals_m: 'Не чаще раза в M ч',",
    ] {
        assert!(i18n.contains(line), "{line}");
    }
    for key in [
        "set_goals:",
        "set_quiet:",
        "set_quiet_words:",
        "goals_on:",
        "goals_often:",
        "goals_exclude:",
        "goals_lone:",
        "goals_more:",
        "goals_n:",
        "goals_m:",
        "goals_words:",
    ] {
        assert_eq!(i18n.matches(key).count(), 2, "{key}: ru and en");
    }
    assert!(!i18n.contains("goals_tone"), "no tone row in the search");
    assert!(!i18n.contains("core_goal_nudges_tone_"), "no tone prompts");
    let css = text("/base.css");
    assert!(
        css.contains(".blk-goals {"),
        "the block's place on the page"
    );
    // Live on 5wce with a real version string the page was 915 px tall at 24 px between the
    // blocks; 16 px keeps it within one 1440×900 screen.
    let wide = css
        .lines()
        .find(|l| l.starts_with("  .main[data-page=\"settings\"] { grid-template-columns"))
        .expect("the settings' two columns");
    assert!(wide.contains("row-gap: 16px"), "{wide}");
}

#[test]
fn the_plugin_prompts_are_not_served_and_ask_the_host_nothing() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    for (method, target) in [
        ("GET", "/api/prompts"),
        ("GET", "/api/prompts?plugin=nutrition"),
        ("GET", "/api/prompts/nutrition/reply"),
        ("PUT", "/api/prompts/nutrition/reply"),
        ("POST", "/api/prompts/nutrition/reply/restore"),
    ] {
        let sent = if method == "GET" {
            ""
        } else {
            r#"{"text": "Mine."}"#
        };
        let answer = bed.server.handle(&request(method, target, &c, sent));
        assert_eq!(answer.status, 404, "{method} {target}");
    }
    assert_eq!(*bed.seen.lock().unwrap(), Vec::<Value>::new());
}

#[test]
fn a_plugin_name_with_a_dash_is_404_and_one_with_an_underscore_reaches_the_host() {
    let bed = bed(true);
    let cookie = sign_in(&bed);
    let c = [("cookie", cookie.as_str())];
    for target in ["/api/plugins/a-b/view/web", "/api/plugins/a-b/settings"] {
        let answer = bed.server.handle(&request("GET", target, &c, ""));
        assert_eq!(answer.status, 404, "{target}");
    }
    assert_eq!(*bed.seen.lock().unwrap(), Vec::<Value>::new());
    let view = bed
        .server
        .handle(&request("GET", "/api/plugins/a_b/view/web", &c, ""));
    assert_eq!(view.status, 200);
    assert_eq!(
        *bed.seen.lock().unwrap(),
        vec![json!({"op": "view", "plugin": "a_b", "view": "web", "lang": "ru"})]
    );
}
