//! The weekly limit estimate on synthetic subscriptions: a fake gateway and a fake qbd.

mod fake_gateway;
mod fake_limits;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use fake_gateway::Scratch;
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
            Limit::Current { usd, used: share }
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
            Limit::Current { usd, used: share }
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
    };
    assert_eq!(limit_at_share(&state.0, NOW, 0.05), valid);
    let stored = Limit::Stored {
        usd: 200.0,
        oldest: NOW,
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
            oldest: NOW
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
            oldest: NOW
        }
    );
    assert_eq!(
        limit_of(&state.0, now, &VENDOR_A, &logins[1..], lines()),
        Limit::Current {
            usd: 60.0,
            used: 0.5
        }
    );
    // Without a ledger both logins still count by what the runs before stored.
    assert_eq!(
        limit_of(&state.0, now, &VENDOR_A, &logins, None),
        Limit::Stored {
            usd: 80.0,
            oldest: NOW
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
fn an_unreachable_side_or_a_refused_bearer_is_a_reason_without_the_bearer() {
    let state = Scratch::new();
    let fakes = Subscriptions::start(&VENDOR_A, &[], Some(Vec::new()));
    let bearer_file = fakes.bearer_file();
    let query = fakes.query(&bearer_file, &state.0, NOW);
    let missing = state.path("missing");
    let wrong = state.path("wrong");
    fs::write(&wrong, format!("not-{BEARER}")).expect("write a wrong bearer");
    let split = state.path("split");
    fs::write(&split, format!("{BEARER}\r\nX-Other: {BEARER}")).expect("write two lines");
    let cases = [
        (
            "gateway socket",
            Query {
                gateway: &missing,
                ..query
            },
        ),
        (
            "qbd cannot be reached",
            Query {
                qbd: &missing,
                ..query
            },
        ),
        (
            "bearer file cannot be read",
            Query {
                bearer_file: &missing,
                ..query
            },
        ),
        (
            "holds no bearer",
            Query {
                bearer_file: &split,
                ..query
            },
        ),
        (
            "401 unauthorized",
            Query {
                bearer_file: &wrong,
                ..query
            },
        ),
        ("no login", query),
    ];
    for (want, query) in cases {
        let why = reason(weekly_limit(&query));
        assert!(why.contains(want), "{want}: {why}");
    }
}

#[test]
fn the_store_is_private_and_only_a_valid_estimate_replaces_another_file() {
    let state = Scratch::new();
    let file = state.path(FILE);
    fs::write(&file, "not estimates").expect("write a foreign file");
    let why = reason(limit_at_share(&state.0, NOW, 0.04));
    assert!(why.contains(FILE), "{why}");
    assert_eq!(fs::read(&file).expect("the foreign file"), b"not estimates");

    let valid = Limit::Current {
        usd: 20.0,
        used: 0.5,
    };
    assert_eq!(limit_at_share(&state.0, NOW, 0.5), valid);
    let mode = fs::metadata(&file).expect("the store").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        limit_at_share(&state.0, NOW + DAY, 0.04),
        Limit::Stored {
            usd: 20.0,
            oldest: NOW
        }
    );
}
