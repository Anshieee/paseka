//! The weekly limit estimate on synthetic subscriptions: a fake gateway and a fake qbd.

mod fake_gateway;
mod fake_limits;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::thread;

use fake_gateway::{FakeGateway, Scratch, full_listener, json_bytes};
use fake_limits::{BEARER, DAY, Line, NOW, Route, Subscriptions, line, login, weekly};
use paseka_engine::weekly_limit::{FILE, Limit, Query, weekly_limit};
use serde_json::{Value, json};

const VENDOR_A: Route = Route::Ladder(&["vendor-a"]);

/// The limit at `now` of `route` over `logins` and `lines`, stored in `state`.
fn limit_of(
    state: &Path,
    now: u64,
    route: &Route,
    logins: &[Value],
    lines: Option<Vec<Line>>,
) -> Limit {
    let fakes = Subscriptions::start(route, logins, lines);
    let bearer_file = fakes.bearer_file();
    weekly_limit(&fakes.query(&bearer_file, state, now))
}

/// The limit at `now` of the one login `login-1` with the share `used` of a window that opened
/// four days before, of which it spent 10 USD.
fn limit_at_share(state: &Path, now: u64, used: f64) -> Limit {
    let logins = [login("login-1", "vendor-a", &[weekly(used, now + 3 * DAY)])];
    let lines = vec![
        line(now - 5 * DAY, "login-1", 90),
        line(now - DAY, "login-1", 10),
    ];
    limit_of(state, now, &VENDOR_A, &logins, Some(lines))
}

/// Stores in `state` an estimate of 20 USD made at `at` for `name` of `vendor`.
fn store_estimate(state: &Path, at: u64, name: &'static str, vendor: &str) {
    let logins = [login(name, vendor, &[weekly(0.5, at + 3 * DAY)])];
    let lines = vec![line(at - 5 * DAY, name, 1), line(at - DAY, name, 10)];
    let route = Route::Ladder(&["vendor-a", "vendor-b"]);
    assert_eq!(
        limit_of(state, at, &route, &logins, Some(lines)),
        Limit::Current {
            usd: 20.0,
            used: 0.5,
            left_out: 0
        }
    );
}

fn reason(limit: Limit) -> String {
    match limit {
        Limit::Unknown(reason) => {
            assert!(!reason.contains(BEARER), "{reason}");
            reason
        }
        other => panic!("not unknown: {other:?}"),
    }
}

#[test]
fn three_subscription_sizes_give_three_limits() {
    let state = Scratch::new();
    for (share, usd) in [(0.5, 20.0), (0.25, 40.0), (0.05, 200.0)] {
        assert_eq!(
            limit_at_share(&state.0, NOW, share),
            Limit::Current {
                usd,
                used: share,
                left_out: 0
            }
        );
    }
}

#[test]
fn the_limit_sums_the_logins_of_the_routes_vendors_each_over_its_own_window() {
    let logins = [
        login("login-1", "vendor-a", &[weekly(0.5, NOW + 3 * DAY)]),
        login("login-2", "vendor-a", &[weekly(0.25, NOW + 6 * DAY)]),
        login("login-3", "vendor-b", &[weekly(0.5, NOW + 3 * DAY)]),
    ];
    let lines = || {
        Some(vec![
            line(NOW - 8 * DAY, "login-1", 70),
            line(NOW - 2 * DAY, "login-1", 10),
            line(NOW - 2 * DAY, "login-2", 50),
            line(NOW - DAY / 2, "login-2", 15),
            line(NOW - DAY, "login-3", 40),
        ])
    };
    let cases = [
        (VENDOR_A, 80.0, 25.0 / 80.0),
        (Route::Pin("vendor-b"), 80.0, 0.5),
        (
            Route::Ladder(&["vendor-a", "vendor-b", "vendor-a"]),
            160.0,
            65.0 / 160.0,
        ),
    ];
    for (route, usd, share) in cases {
        let state = Scratch::new();
        assert_eq!(
            limit_of(&state.0, NOW, &route, &logins, lines()),
            Limit::Current {
                usd,
                used: share,
                left_out: 0
            }
        );
    }
}

#[test]
fn a_chain_of_pins_has_no_limit() {
    let state = Scratch::new();
    let logins = [login("login-1", "vendor-a", &[weekly(0.5, NOW + 3 * DAY)])];
    let lines = vec![
        line(NOW - 5 * DAY, "login-1", 1),
        line(NOW - DAY, "login-1", 10),
    ];
    let route = Route::Chain("vendor-a");
    let why = reason(limit_of(&state.0, NOW, &route, &logins, Some(lines)));
    assert!(why.contains("chain"), "{why}");
}

#[test]
fn a_share_under_a_twentieth_counts_by_the_stored_estimate_only() {
    let state = Scratch::new();
    let why = reason(limit_at_share(&state.0, NOW, 0.04));
    assert!(why.contains("0.04"), "{why}");
    assert!(!state.path(FILE).exists());

    let valid = Limit::Current {
        usd: 200.0,
        used: 0.05,
        left_out: 0,
    };
    assert_eq!(limit_at_share(&state.0, NOW, 0.05), valid);
    let stored = Limit::Stored {
        usd: 200.0,
        oldest: NOW,
        left_out: 0,
    };
    for later in [NOW + DAY, NOW + 2 * DAY] {
        assert_eq!(limit_at_share(&state.0, later, 0.04), stored);
    }
}

#[test]
fn a_stored_estimate_counts_for_fourteen_days() {
    let state = Scratch::new();
    limit_at_share(&state.0, NOW, 0.5);
    assert_eq!(
        limit_at_share(&state.0, NOW + 14 * DAY, 0.04),
        Limit::Stored {
            usd: 20.0,
            oldest: NOW,
            left_out: 0
        }
    );
    let why = reason(limit_at_share(&state.0, NOW + 15 * DAY, 0.04));
    assert!(why.contains("over 14 days old"), "{why}");
}

#[test]
fn a_login_without_an_estimate_counts_by_its_stored_one_or_is_left_out() {
    let state = Scratch::new();
    limit_at_share(&state.0, NOW, 0.5);
    let now = NOW + DAY;
    let lines = || {
        Some(vec![
            line(now - 5 * DAY, "login-2", 1),
            line(now - DAY, "login-2", 30),
        ])
    };
    let logins = [
        login("login-1", "vendor-a", &[]),
        login("login-2", "vendor-a", &[weekly(0.5, now + 3 * DAY)]),
        login("login-3", "vendor-a", &[]),
    ];
    assert_eq!(
        limit_of(&state.0, now, &VENDOR_A, &logins, lines()),
        Limit::Stored {
            usd: 80.0,
            oldest: NOW,
            left_out: 1
        }
    );
    assert_eq!(
        limit_of(&state.0, now, &VENDOR_A, &logins[1..], lines()),
        Limit::Current {
            usd: 60.0,
            used: 0.5,
            left_out: 1
        }
    );
    // Without a ledger both logins still count by what the runs before stored.
    assert_eq!(
        limit_of(&state.0, now, &VENDOR_A, &logins, None),
        Limit::Stored {
            usd: 80.0,
            oldest: NOW,
            left_out: 1
        }
    );
}

#[test]
fn a_window_or_ledger_that_gives_no_estimate_is_a_reason_and_stores_nothing() {
    let reset = NOW + 3 * DAY;
    let with = |field: &str, value: Value| {
        let mut window = weekly(0.5, reset);
        window[field] = value;
        vec![window]
    };
    let ledger = || {
        Some(vec![
            line(NOW - 5 * DAY, "login-1", 1),
            line(NOW - DAY, "login-1", 10),
        ])
    };
    let cases = [
        ("stale", with("stale", json!(true)), ledger()),
        ("assumed", with("source", json!("assumed")), ledger()),
        ("no reset ahead", with("resets_at", json!(NOW)), ledger()),
        ("no reset ahead", with("resets_at", Value::Null), ledger()),
        (
            "no weekly window",
            with("name", json!("five_hour")),
            ledger(),
        ),
        ("404", with("stale", json!(false)), None),
        (
            "begins inside",
            with("stale", json!(false)),
            Some(vec![line(NOW - DAY, "login-1", 10)]),
        ),
        (
            "spent nothing",
            with("stale", json!(false)),
            Some(vec![
                line(NOW - 5 * DAY, "login-1", 10),
                line(NOW - DAY, "login-2", 10),
            ]),
        ),
    ];
    for (want, windows, lines) in cases {
        let state = Scratch::new();
        let logins = [login("login-1", "vendor-a", &windows)];
        let why = reason(limit_of(&state.0, NOW, &VENDOR_A, &logins, lines));
        assert!(why.contains(want), "{want}: {why}");
        assert!(!state.path(FILE).exists(), "{want}");
    }
}

#[test]
fn without_qbds_state_the_stored_estimates_of_the_routes_vendors_count() {
    let dir = Scratch::new();
    let fakes = Subscriptions::start(&VENDOR_A, &[], Some(Vec::new()));
    let bearer = fakes.bearer_file();
    let missing = dir.path("missing");
    let written = |name: &str, text: String| {
        let file = dir.path(name);
        fs::write(&file, text).expect("write a bearer file");
        file
    };
    let empty = written("empty", "\n".to_owned());
    let split = written("split", format!("{BEARER}\r\nX-Other: {BEARER}"));
    let wrong = written("wrong", format!("not-{BEARER}"));
    let full = dir.path("full.sock");
    let _full = full_listener(&full);
    let malformed = FakeGateway::start(Vec::new());
    malformed.respond(
        "GET /v1/state",
        Box::new(|_| json_bytes(200, json!({"logins": BEARER}).to_string().as_bytes())),
    );
    let qbd = fakes.qbd.socket();
    let ways = [
        ("bearer file cannot be read", qbd, &missing),
        ("holds no bearer", qbd, &empty),
        ("holds no bearer", qbd, &split),
        ("401 unauthorized", qbd, &wrong),
        ("qbd cannot be reached", missing.as_path(), &bearer),
        ("qbd timed out", full.as_path(), &bearer),
        ("qbd's state is malformed", malformed.socket(), &bearer),
    ];

    let [nothing, of_route, of_other, too_old] = [(); 4].map(|()| Scratch::new());
    store_estimate(&of_route.0, NOW - 14 * DAY, "login-1", "vendor-a");
    store_estimate(&of_other.0, NOW - DAY, "login-1", "vendor-b");
    store_estimate(&too_old.0, NOW - 15 * DAY, "login-1", "vendor-a");
    let counted = Limit::Stored {
        usd: 20.0,
        oldest: NOW - 14 * DAY,
        left_out: 0,
    };
    for (want, qbd, bearer_file) in ways {
        let limit = |state: &Scratch| {
            weekly_limit(&Query {
                qbd,
                ..fakes.query(bearer_file, &state.0, NOW)
            })
        };
        // At once: the connect to the full listener waits out its whole deadline.
        thread::scope(|scope| {
            scope.spawn(|| assert_eq!(limit(&of_route), counted, "{want}"));
            for state in [&nothing, &of_other, &too_old] {
                scope.spawn(move || {
                    let why = reason(limit(state));
                    assert!(why.contains(want), "{want}: {why}");
                });
            }
        });
    }
}

#[test]
fn a_stored_estimate_counts_neither_without_the_gateway_nor_for_a_login_qbd_no_longer_names() {
    let state = Scratch::new();
    store_estimate(&state.0, NOW - DAY, "login-1", "vendor-a");
    let fakes = Subscriptions::start(&VENDOR_A, &[], Some(Vec::new()));
    let bearer_file = fakes.bearer_file();
    let query = fakes.query(&bearer_file, &state.0, NOW);
    let missing = state.path("missing");
    let no_gateway = Query {
        gateway: &missing,
        ..query
    };
    for (want, query) in [("gateway socket", no_gateway), ("no login", query)] {
        let why = reason(weekly_limit(&query));
        assert!(why.contains(want), "{want}: {why}");
    }
}

#[test]
fn a_login_whose_stored_estimate_is_too_old_or_of_another_vendor_is_left_out() {
    let state = Scratch::new();
    store_estimate(&state.0, NOW - 15 * DAY, "login-1", "vendor-a");
    store_estimate(&state.0, NOW - 15 * DAY, "login-2", "vendor-b");
    store_estimate(&state.0, NOW - 2 * DAY, "login-3", "vendor-a");
    store_estimate(&state.0, NOW - DAY, "login-4", "vendor-a");
    store_estimate(&state.0, NOW - DAY, "login-5", "vendor-b");
    let stored = |left_out| Limit::Stored {
        usd: 40.0,
        oldest: NOW - 2 * DAY,
        left_out,
    };

    let fakes = Subscriptions::start(&VENDOR_A, &[], Some(Vec::new()));
    let bearer_file = fakes.bearer_file();
    let missing = state.path("missing");
    let query = Query {
        qbd: &missing,
        ..fakes.query(&bearer_file, &state.0, NOW)
    };
    assert_eq!(weekly_limit(&query), stored(1));

    let mut logins =
        ["login-1", "login-3", "login-4", "login-5"].map(|name| login(name, "vendor-a", &[]));
    assert_eq!(
        limit_of(&state.0, NOW, &VENDOR_A, &logins, Some(Vec::new())),
        stored(2)
    );

    logins[1] = login("login-6", "vendor-a", &[weekly(0.5, NOW + 3 * DAY)]);
    logins[2] = login("login-7", "vendor-a", &[]);
    let lines = vec![
        line(NOW - 5 * DAY, "login-6", 1),
        line(NOW - DAY, "login-6", 10),
    ];
    assert_eq!(
        limit_of(&state.0, NOW, &VENDOR_A, &logins, Some(lines)),
        Limit::Current {
            usd: 20.0,
            used: 0.5,
            left_out: 3
        }
    );
}

#[test]
fn the_store_is_private_and_only_a_valid_estimate_replaces_another_file() {
    let state = Scratch::new();
    let file = state.path(FILE);
    let fakes = Subscriptions::start(&VENDOR_A, &[], None);
    let bearer_file = fakes.bearer_file();
    let missing = state.path("missing");
    let without_qbd = Query {
        qbd: &missing,
        ..fakes.query(&bearer_file, &state.0, NOW)
    };
    let no_vendor = json!({"version": 1, "logins": {"login-1": {"usd": 20.0, "at": NOW}}});
    for foreign in ["not estimates".to_owned(), no_vendor.to_string()] {
        fs::write(&file, &foreign).expect("write a foreign file");
        for limit in [
            limit_at_share(&state.0, NOW, 0.04),
            weekly_limit(&without_qbd),
        ] {
            let why = reason(limit);
            assert!(why.contains(FILE), "{why}");
        }
        let kept = fs::read_to_string(&file).expect("the foreign file");
        assert_eq!(kept, foreign);
    }

    let valid = Limit::Current {
        usd: 20.0,
        used: 0.5,
        left_out: 0,
    };
    assert_eq!(limit_at_share(&state.0, NOW, 0.5), valid);
    let mode = fs::metadata(&file).expect("the store").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        limit_at_share(&state.0, NOW + DAY, 0.04),
        Limit::Stored {
            usd: 20.0,
            oldest: NOW,
            left_out: 0
        }
    );
}
