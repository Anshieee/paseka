//! Synthetic subscriptions behind two fake sockets: a gateway that names a route's vendors and
//! sums a usage ledger, and a qbd whose state asks for [`BEARER`]. A test crate uses it with
//! `mod fake_gateway; mod fake_limits;`.

#![allow(dead_code, reason = "each test crate uses its own part of the fake")]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use paseka_engine::night::spend::Prices;
use paseka_engine::weekly_limit::{Limit, Query, weekly_limit};
use serde_json::{Value, json};

use crate::fake_gateway::{FakeGateway, Scratch, json_bytes};

/// The Unix time the subscriptions are built around.
pub(crate) const NOW: u64 = 1_800_000_000;
/// A day in seconds.
pub(crate) const DAY: u64 = 86_400;
/// The route alias every fake serves.
pub(crate) const ROUTE: &str = "gardening";
/// The bearer the fake qbd takes.
pub(crate) const BEARER: &str = "synthetic-bearer";
/// One USD per million uncached input tokens, so a [`Line`]'s `usd` is its input in millions.
pub(crate) const PRICES: Prices = Prices {
    input: 1.0,
    output: 5.0,
    cache_read: 0.5,
    cache_write: 2.0,
};

/// How the gateway serves [`ROUTE`].
pub(crate) enum Route {
    /// A ladder step with one candidate of each vendor.
    Ladder(&'static [&'static str]),
    /// A pin of the vendor.
    Pin(&'static str),
    /// A ready chain whose first step pins the vendor.
    Chain(&'static str),
}

/// One line of the usage ledger.
pub(crate) struct Line {
    pub(crate) at: u64,
    pub(crate) login: &'static str,
    /// Its cost at [`PRICES`].
    pub(crate) usd: u32,
}

/// A line of `login` that cost `usd` at `at`.
pub(crate) fn line(at: u64, login: &'static str, usd: u32) -> Line {
    Line { at, login, usd }
}

/// A C4 login whose only windows are `windows`.
pub(crate) fn login(name: &str, vendor: &str, windows: &[Value]) -> Value {
    json!({"login": name, "vendor": vendor, "status": "ok", "windows": windows})
}

/// A weekly window with the share `used`, read from the vendor and reset at `resets_at`.
pub(crate) fn weekly(used: f64, resets_at: u64) -> Value {
    json!({
        "name": "seven_day",
        "used": used,
        "reserved": 0.0,
        "resets_at": resets_at,
        "observed_at": NOW,
        "source": "stream",
        "stale": false,
    })
}

/// The running fakes and the bearer file; dropping them stops both.
pub(crate) struct Subscriptions {
    pub(crate) gateway: FakeGateway,
    pub(crate) qbd: FakeGateway,
    dir: Scratch,
}

impl Subscriptions {
    /// Fakes serving `route`, qbd's `logins` and the ledger's `lines`; without lines the gateway
    /// keeps no ledger.
    pub(crate) fn start(route: &Route, logins: &[Value], lines: Option<Vec<Line>>) -> Self {
        let dir = Scratch::new();
        fs::write(dir.path("bearer"), format!("{BEARER}\n")).expect("write the bearer file");
        let gateway = FakeGateway::start(Vec::new());
        serve_route(&gateway, route);
        gateway.respond(
            "GET /v1/model/usage",
            Box::new(move |request| match &lines {
                Some(lines) => ok(&sums(lines, &request.target())),
                None => refusal(404, "this gateway keeps no usage ledger"),
            }),
        );
        let qbd = FakeGateway::start(Vec::new());
        let state = json!({"api_version": "1", "now": NOW, "logins": logins, "leases": []});
        qbd.respond(
            "GET /v1/state",
            Box::new(move |request| {
                let head = String::from_utf8_lossy(&request.head);
                if head.contains(&format!("\r\nAuthorization: Bearer {BEARER}\r\n")) {
                    ok(&state)
                } else {
                    let error = json!({"error": "unauthorized", "message": "unknown client"});
                    json_bytes(401, error.to_string().as_bytes())
                }
            }),
        );
        Self { gateway, qbd, dir }
    }

    /// Where the bearer file is.
    pub(crate) fn bearer_file(&self) -> PathBuf {
        self.dir.path("bearer")
    }

    /// The query of [`ROUTE`] at `now` on these fakes with the state directory `state`.
    pub(crate) fn query<'a>(
        &'a self,
        bearer_file: &'a Path,
        state: &'a Path,
        now: u64,
    ) -> Query<'a> {
        Query {
            gateway: self.gateway.socket(),
            qbd: self.qbd.socket(),
            bearer_file,
            route: ROUTE,
            prices: PRICES,
            state,
            now,
        }
    }
}

/// Stores in `state` an estimate of 20 USD made at `at` for `name` of `vendor`.
pub(crate) fn store_estimate(state: &Path, at: u64, name: &'static str, vendor: &str) {
    let logins = [login(name, vendor, &[weekly(0.5, at + 3 * DAY)])];
    let lines = vec![line(at - 5 * DAY, name, 1), line(at - DAY, name, 10)];
    let route = Route::Ladder(&["vendor-a", "vendor-b"]);
    let fakes = Subscriptions::start(&route, &logins, Some(lines));
    assert_eq!(
        weekly_limit(&fakes.query(&fakes.bearer_file(), state, at)),
        Limit::Current {
            usd: 20.0,
            used: 0.5,
            left_out: 0
        }
    );
}

fn ok(body: &Value) -> Vec<u8> {
    json_bytes(200, body.to_string().as_bytes())
}

/// A C4G `Error` of `status`.
fn refusal(status: u16, message: &str) -> Vec<u8> {
    let error = json!({"class": "bad_request", "retryable": false, "message": message});
    json_bytes(status, error.to_string().as_bytes())
}

/// Answers the ladder, the config's routes and the routes as qb does for `route`.
fn serve_route(gateway: &FakeGateway, route: &Route) {
    let ladder = match route {
        Route::Ladder(vendors) => {
            let candidates: Vec<Value> = vendors
                .iter()
                .map(|v| json!({"vendor": v, "model": "model-a", "tier": 1, "state": "ready"}))
                .collect();
            let step = json!({"difficulty": 1, "routes": [ROUTE], "candidates": candidates});
            ok(&json!({"role": "gateway", "steps": [step]}))
        }
        Route::Pin(_) | Route::Chain(_) => refusal(400, "the route has no ladder step"),
    };
    let (status, config) = match route {
        Route::Ladder(_) => (
            json!({"alias": ROUTE, "state": "ready"}),
            json!({"alias": ROUTE, "role": "gateway", "difficulty": 1}),
        ),
        Route::Pin(vendor) => (
            json!({"alias": ROUTE, "state": "ready", "vendor": vendor, "model": "model-a"}),
            json!({"alias": ROUTE, "role": "gateway", "vendor": vendor, "model": "model-a"}),
        ),
        Route::Chain(vendor) => (
            json!({"alias": ROUTE, "state": "ready", "vendor": vendor, "model": "model-a"}),
            json!({
                "alias": ROUTE,
                "role": "gateway",
                "chain": [{"vendor": vendor, "model": "model-a"}],
            }),
        ),
    };
    let routes = ok(&json!({"routes": [status]}));
    let config = ok(&json!({"sha256": "0".repeat(64), "routes": [config]}));
    gateway.respond("GET /v1/model/ladder", Box::new(move |_| ladder.clone()));
    gateway.respond("GET /v1/model/routes", Box::new(move |_| routes.clone()));
    gateway.respond(
        "GET /v1/model/config/routes",
        Box::new(move |_| config.clone()),
    );
}

/// The `UsageAnswer` of `target` over `lines`: one row per login with `group_by=login`, else one
/// of them all, and none for a span that holds no line.
fn sums(lines: &[Line], target: &str) -> Value {
    let query = target.split_once('?').map_or("", |(_, query)| query);
    let value = |key: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(name, value)| (name == key).then_some(value))
    };
    let time = |key: &str| -> u64 {
        let text = value(key).unwrap_or_else(|| panic!("no `{key}` in {target}"));
        text.parse().expect("a Unix time")
    };
    let (from, to) = (time("from"), time("to"));
    let by_login = value("group_by") == Some("login");
    let mut inputs: BTreeMap<&str, u64> = BTreeMap::new();
    for line in lines.iter().filter(|l| (from..to).contains(&l.at)) {
        let group = if by_login { line.login } else { "" };
        *inputs.entry(group).or_default() += u64::from(line.usd) * 1_000_000;
    }
    let rows: Vec<Value> = inputs
        .into_iter()
        .map(|(group, input)| {
            let mut row = json!({
                "start": from, "attempts": 1, "failed": 0, "input": input, "output": 0,
                "cache_read": 0, "cache_write": 0, "usd": 0.0, "unpriced": 1, "duration_ms": 1,
            });
            if by_login {
                row["group"] = json!(group);
            }
            row
        })
        .collect();
    json!({"from": from, "to": to, "rows": rows, "skipped": 0})
}
