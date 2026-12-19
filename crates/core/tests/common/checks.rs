//! A loopback fake of the connectors' checks for `paseka-tg connector NAME` under its
//! `connector-loopback-http` test switch, the synthetic keys of the registry's secrets, and a
//! source connector's key drawn from the stash.

use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

use paseka_stash::{Secret, Store};

/// The stash name and synthetic value of each connector's key, in registry order.
pub(crate) const KEYS: [(&str, &str); 5] = [
    ("GARMIN_API_KEY", "garmin-garmin-0000"),
    ("EXA_API_KEY", "exa-exa-exa-0000"),
    ("GROQ_API_KEY", "groq-groq-groq-0000"),
    ("GITHUB_TOKEN", "github-github-0000"),
    ("CLOUDFLARE_API_TOKEN", "cfut_cloudflare-cloudflare-0000"),
];

/// The synthetic Web application client of the `google` connector.
pub(crate) const GOOGLE_CLIENT: &str = r#"{"web": {"client_id": "google-id-0000.apps.googleusercontent.com", "client_secret": "google-secret-0000", "redirect_uris": []}}"#;
/// The synthetic refresh token of the `google` connector's grant.
pub(crate) const GOOGLE_REFRESH: &str = "google-refresh-0000";
/// Every synthetic secret value no output may hold.
pub(crate) const SECRETS: [&str; 7] = [
    KEYS[0].1,
    KEYS[1].1,
    KEYS[2].1,
    KEYS[3].1,
    KEYS[4].1,
    "google-secret-0000",
    GOOGLE_REFRESH,
];
/// The scope of Gmail and of Calendar.
pub(crate) const GMAIL: &str = "https://www.googleapis.com/auth/gmail.modify";
pub(crate) const CALENDAR: &str = "https://www.googleapis.com/auth/calendar";

/// Puts `value` under `name` into the stash under `stash`.
pub(crate) fn put(stash: &Path, name: &str, value: &str) {
    let secret = Secret {
        name: name.to_owned(),
        comment: String::new(),
        value: value.to_owned(),
    };
    Store::new(stash).put(&secret, 1).expect("put");
}

/// Puts the synthetic Google client into the stash under `stash`, and its grant of `scope` when
/// given.
pub(crate) fn put_google(stash: &Path, scope: Option<&str>) {
    put(stash, "GOOGLE_OAUTH_CLIENT", GOOGLE_CLIENT);
    if let Some(scope) = scope {
        let grant = serde_json::json!({"refresh_token": GOOGLE_REFRESH, "scope": scope});
        put(stash, "GOOGLE_OAUTH_TOKEN", &grant.to_string());
    }
}

/// The granted scope of the Google grant in the stash under `stash`, none without one.
pub(crate) fn google_scope(stash: &Path) -> Option<String> {
    let value = Store::new(stash)
        .get("GOOGLE_OAUTH_TOKEN")
        .expect("stash")?;
    let grant: serde_json::Value = serde_json::from_str(&value).expect("grant JSON");
    assert_eq!(grant["refresh_token"], GOOGLE_REFRESH);
    Some(grant["scope"].as_str().expect("scope").to_owned())
}

/// The synthetic multi-line secret of a source connector's stash key.
pub(crate) const MULTILINE: (&str, &str) = ("NOTES_TOKEN", "notes-line-0000\nnotes-line-0001");
/// The secrets of a source connector's stash key, in the order its record lists them.
pub(crate) const STASH_KEY: [&str; 3] = ["GOOGLE_OAUTH_CLIENT", "GOOGLE_OAUTH_TOKEN", MULTILINE.0];

/// Puts the secrets of [`STASH_KEY`] into the stash under `stash`: the Google client and its
/// grant of Gmail, both JSON, and [`MULTILINE`].
pub(crate) fn put_stash_key(stash: &Path) {
    put_google(stash, Some(GMAIL));
    put(stash, MULTILINE.0, MULTILINE.1);
}

/// The `[stash]` section of `stash` and, for each connector of `names`, its record naming the
/// secrets of [`STASH_KEY`].
pub(crate) fn stash_key_records(stash: &Path, names: &[&str]) -> String {
    let mut text = format!("[stash]\ndir = \"{}\"\n", stash.display());
    for name in names {
        let _ = write!(
            text,
            "\n[connectors.{name}]\nsecrets = \"{}\"\n",
            STASH_KEY.join(", ")
        );
    }
    text
}

/// Shell of a stdio connector that keeps, in the directory `seen`, a copy of the key file its
/// request names (`key`), that file's mode (`mode`) and its path (`path`).
pub(crate) fn copy_key(seen: &Path) -> String {
    format!(
        r#"read -r request
key=$(printf '%s' "$request" | sed -n 's/.*"key_file":"\([^"]*\)".*/\1/p')
cp "$key" '{seen}/key'
stat -c %a "$key" > '{seen}/mode'
printf '%s' "$key" > '{seen}/path'"#,
        seen = seen.display()
    )
}

/// The name and value of each line of a key file the runner wrote from the stash: the name, `=`
/// and the value as a JSON string.
pub(crate) fn key_entries(text: &str) -> Vec<(String, String)> {
    text.lines()
        .map(|line| {
            let (name, value) = line.split_once('=').expect("NAME=value");
            let value: String = serde_json::from_str(value).expect("a JSON string");
            (name.to_owned(), value)
        })
        .collect()
}

/// Puts the synthetic key of each of `names` into the stash under `stash`.
pub(crate) fn put_keys(stash: &Path, names: &[&str]) {
    for (name, value) in KEYS.iter().filter(|(name, _)| names.contains(name)) {
        put(stash, name, value);
    }
}

/// The `paseka-tg` built beside the binary `exe` of this build.
pub(crate) fn tg_beside(exe: &Path) -> PathBuf {
    let tg = exe.with_file_name("paseka-tg");
    assert!(
        tg.is_file(),
        "no paseka-tg beside {}; build the workspace with its features \
         (cargo test --workspace --all-features)",
        exe.display()
    );
    tg
}

/// A fake that answers every request with the status and body last [`Checks::answer`]ed or
/// [`Checks::answer_with`]ed; `requests` gets each request line, `heads` each request's head.
pub(crate) struct Checks {
    pub(crate) url: String,
    status: Arc<Mutex<(String, String)>>,
    pub(crate) requests: Receiver<String>,
    pub(crate) heads: Receiver<Vec<String>>,
}

impl Checks {
    pub(crate) fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let status = Arc::new(Mutex::new(("200 OK".to_owned(), String::new())));
        let answer = Arc::clone(&status);
        let (tx, requests) = mpsc::channel();
        let (heads_tx, heads) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut head = Vec::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("read");
                    let line = line.trim_end().to_owned();
                    if line.is_empty() {
                        break;
                    }
                    head.push(line);
                }
                let length = head
                    .iter()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().expect("length"))
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).expect("body");
                let _ = heads_tx.send(head.clone());
                let _ = tx.send(head.swap_remove(0));
                let (status, body) = answer.lock().expect("status").clone();
                let mut stream = stream;
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("answer");
            }
        });
        Self {
            url,
            status,
            requests,
            heads,
        }
    }

    /// Answers the next requests with `status` and no body.
    pub(crate) fn answer(&self, status: &str) {
        self.answer_with(status, "");
    }

    /// Answers the next requests with `status` and `body`.
    pub(crate) fn answer_with(&self, status: &str, body: &str) {
        *self.status.lock().expect("status") = (status.to_owned(), body.to_owned());
    }
}
