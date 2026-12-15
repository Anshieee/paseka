//! `/dashboard` (ADR-0130 section 12): `paseka-tg` answers it by running `paseka-api login` from
//! its own directory, never from `PATH`, on a thread of its own, and replies with the one-time
//! link it printed. The ingress lets only the owner's private chat through, so the link reaches
//! no one the account's own `paseka-api login` would not. The model takes no part: no turn starts.
//! The words are in the locale files `dashboard.en.txt` and `dashboard.ru.txt`.

use std::io::ErrorKind;
use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::thread;

use paseka_contracts::config::Language;

use super::locale;
use super::outbound::Outbox;

const EN: &str = include_str!("dashboard.en.txt");
const RU: &str = include_str!("dashboard.ru.txt");

/// The line of `key` in `language`, else in English, else the key itself.
fn words(language: Language, key: &'static str) -> &'static str {
    locale::words(EN, RU, language, key)
}

/// How `paseka-api login` went.
#[derive(Debug, PartialEq, Eq)]
enum Login {
    /// The link it printed.
    Link(String),
    /// No `paseka-api` beside this binary: the dashboard is not installed.
    Missing,
    /// It failed: its stderr line, or why it could not run.
    Failed(String),
}

/// Runs the `paseka-api login` beside this binary.
fn login() -> Login {
    let Some(bin) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("paseka-api"))
    else {
        return Login::Failed("own executable path unknown".to_owned());
    };
    let out = match Command::new(&bin)
        .arg("login")
        .stdin(Stdio::null())
        .output()
    {
        Ok(out) => out,
        Err(e) if e.kind() == ErrorKind::NotFound => return Login::Missing,
        Err(e) => return Login::Failed(format!("cannot run {}: {e}", bin.display())),
    };
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_owned();
    if !out.status.success() {
        let why = text(&out.stderr);
        return Login::Failed(why.strip_prefix("paseka-api: ").unwrap_or(&why).to_owned());
    }
    match text(&out.stdout) {
        link if link.is_empty() => Login::Failed("paseka-api login printed no link".to_owned()),
        link => Login::Link(link),
    }
}

/// The port of `link` when its host is this machine's own (a loopback address, `localhost` or
/// the unspecified address of a default `api.url` on `0.0.0.0`): a link no other device opens.
fn local_port(link: &str) -> Option<u16> {
    let (rest, default) = match link.strip_prefix("https://") {
        Some(rest) => (rest, 443),
        None => (link.strip_prefix("http://")?, 80),
    };
    let authority = rest.split(['/', '#', '?']).next()?;
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':'))
        }
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let local = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
    if !local {
        return None;
    }
    match port {
        Some(port) => port.parse().ok(),
        None => Some(default),
    }
}

/// The owner's reply to `login` in `language`.
fn reply(login: &Login, language: Language) -> String {
    match login {
        Login::Link(link) => {
            let mut text = format!("{}\n{link}", words(language, "link"));
            if let Some(port) = local_port(link) {
                text.push_str("\n\n");
                text.push_str(&words(language, "local").replace("{port}", &port.to_string()));
            }
            text
        }
        Login::Missing => words(language, "missing").to_owned(),
        Login::Failed(why) => words(language, "failed").replace("{reason}", why),
    }
}

/// Answers `/dashboard` on a thread of its own, in `language`, in reply to `message_id`.
pub(super) fn spawn(outbox: &Outbox, chat_id: i64, message_id: i64, language: Language) {
    let outbox = outbox.clone();
    let spawned = thread::Builder::new()
        .name("dashboard".to_owned())
        .spawn(move || {
            let text = reply(&login(), language);
            if let Err(e) = outbox.plain(chat_id, Some(message_id), text, None) {
                eprintln!("paseka-tg: dashboard reply to chat {chat_id} dropped: {e}");
            }
        });
    if let Err(e) = spawned {
        eprintln!("paseka-tg: dashboard thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_on_this_machine_is_told_apart_from_a_public_one() {
        assert_eq!(local_port("http://127.0.0.1:8760/#/login/abc"), Some(8760));
        assert_eq!(local_port("http://[::1]:9000/#/login/abc"), Some(9000));
        assert_eq!(local_port("http://localhost/#/login/abc"), Some(80));
        assert_eq!(local_port("http://0.0.0.0:8760/#/login/abc"), Some(8760));
        assert_eq!(
            local_port("https://dash.example.org:8443/#/login/abc"),
            None
        );
        assert_eq!(local_port("https://192.0.2.7/#/login/abc"), None);
        assert_eq!(local_port("ftp://127.0.0.1/"), None);
    }

    #[test]
    fn the_reply_carries_the_link_and_the_tunnel_hint_only_for_a_local_link() {
        let local = reply(
            &Login::Link("http://127.0.0.1:8760/#/login/abc".to_owned()),
            Language::En,
        );
        assert!(
            local.starts_with(&format!(
                "{}\nhttp://127.0.0.1:8760/#/login/abc\n\n",
                words(Language::En, "link")
            )),
            "{local}"
        );
        assert!(local.contains("ssh -L 8760:127.0.0.1:8760"), "{local}");
        let public = reply(
            &Login::Link("https://dash.example.org:8443/#/login/abc".to_owned()),
            Language::En,
        );
        assert!(
            public.ends_with("\nhttps://dash.example.org:8443/#/login/abc"),
            "{public}"
        );
        assert!(!public.contains("ssh"), "{public}");
        let failed = reply(
            &Login::Failed("login: permission denied".to_owned()),
            Language::En,
        );
        assert!(failed.ends_with(": login: permission denied"), "{failed}");
        assert_eq!(
            reply(&Login::Missing, Language::En),
            words(Language::En, "missing")
        );
    }

    #[test]
    fn every_key_has_both_languages() {
        let keys = |text: &str| {
            text.lines()
                .filter_map(|line| line.split_once(" = ").map(|(key, _)| key.to_owned()))
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(EN), ["link", "local", "missing", "failed"]);
        assert_eq!(keys(RU), keys(EN));
        for key in ["link", "local", "missing", "failed"] {
            assert_ne!(words(Language::Ru, key), words(Language::En, key), "{key}");
        }
        assert!(words(Language::Ru, "local").contains("{port}"));
        assert!(words(Language::Ru, "failed").contains("{reason}"));
    }
}
