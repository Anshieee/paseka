//! A fake of Google's token endpoint and Gmail on loopback for the tests of the broker and the
//! holder, with the synthetic grant it accepts.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::json;

/// The synthetic OAuth client's id and secret.
pub(crate) const CLIENT_ID: &str = "broker-id-0000.apps.googleusercontent.com";
pub(crate) const CLIENT_SECRET: &str = "broker-secret-0000";
/// The synthetic grant's refresh token.
pub(crate) const REFRESH_TOKEN: &str = "broker-refresh-0000";
/// The synthetic access token the fake token endpoint answers.
pub(crate) const ACCESS_TOKEN: &str = "broker-access-0000";
/// The scopes of Gmail and Calendar.
pub(crate) const GMAIL_SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";
pub(crate) const CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar";
/// The path of the owner's messages.
pub(crate) const MESSAGE: &str = "/gmail/v1/users/me/messages";

/// The stash secrets of the synthetic grant: the client, and the grant of `scope` when given.
pub(crate) fn secrets(scope: Option<&str>) -> BTreeMap<String, String> {
    let client = json!({"web": {"client_id": CLIENT_ID, "client_secret": CLIENT_SECRET}});
    let mut secrets = BTreeMap::from([("GOOGLE_OAUTH_CLIENT".to_owned(), client.to_string())]);
    if let Some(scope) = scope {
        let grant = json!({"refresh_token": REFRESH_TOKEN, "scope": scope});
        secrets.insert("GOOGLE_OAUTH_TOKEN".to_owned(), grant.to_string());
    }
    secrets
}

/// The holder's credential line of [`secrets`].
pub(crate) fn credential_line(scope: Option<&str>) -> String {
    json!({"entry": "google", "secrets": secrets(scope)}).to_string()
}

/// One request the fake read.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) authorization: Option<String>,
    pub(crate) body: String,
}

impl Seen {
    /// `METHOD path`.
    pub(crate) fn line(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

#[derive(Default)]
struct State {
    token: Option<(u16, String)>,
    oversize: Option<String>,
    /// Answers set by a test, by method and route, before the fake's own.
    routes: BTreeMap<(String, String), (u16, String)>,
    seen: Vec<Seen>,
}

/// The fake on a loopback port: `POST /token` grants Gmail and Calendar with
/// [`ACCESS_TOKEN`], the message list holds two ids, each message answers a body of its id, and a
/// draft and a sent message are answered with their new ids.
pub(crate) struct FakeGoogle {
    pub(crate) addr: SocketAddr,
    state: Arc<Mutex<State>>,
}

impl FakeGoogle {
    pub(crate) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let addr = listener.local_addr().expect("address");
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for conn in listener.incoming().flatten() {
                let state = Arc::clone(&shared);
                thread::spawn(move || serve(conn, &state));
            }
        });
        Self { addr, state }
    }

    /// The token endpoint answers `status` with `body`.
    pub(crate) fn token_answer(&self, status: u16, body: &str) {
        self.state.lock().expect("state").token = Some((status, body.to_owned()));
    }

    /// `method` on `route`, the path without its query, answers `status` with `body`, before
    /// any answer of the fake's own.
    pub(crate) fn route(&self, method: &str, route: &str, status: u16, body: &serde_json::Value) {
        let key = (method.to_owned(), route.to_owned());
        let answer = (status, body.to_string());
        self.state.lock().expect("state").routes.insert(key, answer);
    }

    /// The message `id` answers one byte over the 16 MiB cap.
    pub(crate) fn oversize(&self, id: &str) {
        self.state.lock().expect("state").oversize = Some(id.to_owned());
    }

    /// The requests read so far, and forgets them.
    pub(crate) fn take_seen(&self) -> Vec<Seen> {
        std::mem::take(&mut self.state.lock().expect("state").seen)
    }

    /// The requests read so far as `METHOD path`, and forgets them.
    pub(crate) fn take_lines(&self) -> Vec<String> {
        self.take_seen().iter().map(Seen::line).collect()
    }
}

/// The body the fake answers for the message `id`.
pub(crate) fn message_body(id: &str) -> Vec<u8> {
    json!({"id": id, "internalDate": "1765000060000", "raw": "U3ViamVjdDogUGxhbg"})
        .to_string()
        .into_bytes()
}

/// Answers the requests of one kept-alive connection until it closes.
fn serve(conn: TcpStream, state: &Mutex<State>) {
    let Ok(mut writer) = conn.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(conn);
    while let Some(seen) = read_request(&mut reader) {
        let (status, body) = answer(state, seen);
        let head = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let sent = writer
            .write_all(head.as_bytes())
            .and_then(|()| writer.write_all(&body));
        if sent.is_err() {
            return;
        }
    }
}

/// The next request on `reader`; none once the connection closed.
fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Seen> {
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut words = first.split_whitespace();
    let (method, path) = (words.next()?.to_owned(), words.next()?.to_owned());
    let (mut length, mut authorization) = (0, None);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let Some((key, value)) = line.trim_end().split_once(':') else {
            break;
        };
        if key.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok()?;
        } else if key.eq_ignore_ascii_case("authorization") {
            authorization = Some(value.trim().to_owned());
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Seen {
        method,
        path,
        authorization,
        body: String::from_utf8(body).expect("UTF-8 body"),
    })
}

/// The status and body the fake answers `seen` with.
fn answer(state: &Mutex<State>, seen: Seen) -> (u16, Vec<u8>) {
    let mut state = state.lock().expect("state");
    let route = seen
        .path
        .split_once('?')
        .map_or(seen.path.as_str(), |(route, _)| route);
    let set = state
        .routes
        .get(&(seen.method.clone(), route.to_owned()))
        .cloned();
    let own = match (seen.method.as_str(), route) {
        ("POST", "/token") => {
            let granted = json!({
                "access_token": ACCESS_TOKEN,
                "expires_in": 3599,
                "scope": format!("{GMAIL_SCOPE} {CALENDAR_SCOPE}"),
                "token_type": "Bearer",
            });
            let (status, body) = state
                .token
                .clone()
                .unwrap_or_else(|| (200, granted.to_string()));
            (status, body.into_bytes())
        }
        ("POST", "/gmail/v1/users/me/drafts") => {
            let draft = json!({"id": "r-0001", "message": {"id": "18c0000000000009"}});
            (200, draft.to_string().into_bytes())
        }
        ("POST", "/gmail/v1/users/me/messages/send") => {
            let message = json!({"id": "18c0000000000003", "labelIds": ["SENT"]});
            (200, message.to_string().into_bytes())
        }
        ("GET", MESSAGE) => {
            let list =
                json!({"messages": [{"id": "18c0000000000002"}, {"id": "18c0000000000001"}]});
            (200, list.to_string().into_bytes())
        }
        ("GET", route) => match route
            .strip_prefix(MESSAGE)
            .and_then(|r| r.strip_prefix('/'))
        {
            Some(id) if state.oversize.as_deref() == Some(id) => {
                (200, vec![b'a'; paseka_https::MAX_RESPONSE + 1])
            }
            Some(id) => (200, message_body(id)),
            None => (404, b"{}".to_vec()),
        },
        _ => (404, b"{}".to_vec()),
    };
    let answered = match set {
        Some((status, body)) => (status, body.into_bytes()),
        None => own,
    };
    state.seen.push(seen);
    answered
}
