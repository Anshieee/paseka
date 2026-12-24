//! The engine's C6 `draft_bug_report` (ADR-0134): one `POST /v1/draft_bug_report` over the
//! engine's Unix socket `engine.c6_socket`, on this host only. The engine drafts the story with
//! one tool-less request and hands back the window it read and the names for the guard.

use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use paseka_contracts::generated::c6::{
    DraftBugReport, DraftBugReportRequest, DraftBugReportRequestLanguage,
};
use rustix::net::sockopt::socket_peercred;

use crate::config::{Language, Settings};

/// Longest wait for the drafter: two attempts of two minutes and some slack.
const TIMEOUT: Duration = Duration::from_secs(270);
/// Largest answer read.
const MAX_ANSWER: u64 = 1 << 20;

/// Asks the engine at `socket`, which must run as `uid`, for the story of journal session
/// `session` with the owner's `words`. Nothing is sent to a server of another uid.
pub fn draft(
    socket: &Path,
    uid: u32,
    session: u64,
    words: &str,
    settings: &Settings,
) -> Result<DraftBugReport, String> {
    let request = DraftBugReportRequest {
        session,
        description: crate::cut(words, 2000),
        window: Some(settings.bug_window),
        route: Some(settings.bug_route.clone()),
        language: Some(match settings.language {
            Language::Ru => DraftBugReportRequestLanguage::Ru,
            Language::En => DraftBugReportRequestLanguage::En,
        }),
    };
    let body = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
    let failed = |e: std::io::Error| format!("{}: {e}", socket.display());
    let mut stream = UnixStream::connect(socket).map_err(failed)?;
    let actual = socket_peercred(&stream)
        .map_err(|e| failed(e.into()))?
        .uid
        .as_raw();
    if actual != uid {
        return Err(format!(
            "{}: the engine runs as uid {actual}, expected {uid}",
            socket.display()
        ));
    }
    stream.set_read_timeout(Some(TIMEOUT)).map_err(failed)?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(failed)?;
    let head = format!(
        "POST /v1/draft_bug_report HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).map_err(failed)?;
    stream.write_all(&body).map_err(failed)?;
    let mut answer = Vec::new();
    stream
        .take(MAX_ANSWER)
        .read_to_end(&mut answer)
        .map_err(failed)?;
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("the engine's answer has no head")?;
    let head = String::from_utf8_lossy(&answer[..split]);
    let status = head.split_whitespace().nth(1).unwrap_or("");
    let body = &answer[split + 4..];
    if status != "200" {
        return Err(format!(
            "the engine answered {status}: {}",
            crate::cut(&String::from_utf8_lossy(body), 200)
        ));
    }
    serde_json::from_slice(body).map_err(|e| format!("the engine's answer: {e}"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::thread::{self, JoinHandle};

    use super::*;

    /// A fake engine that takes one connection, answers it with a story-less draft and returns the
    /// bytes it was sent.
    fn engine(name: &str) -> (PathBuf, JoinHandle<Vec<u8>>) {
        let socket = std::env::temp_dir().join(format!(
            "paseka-feedback-engine-{name}-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let served = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut sent = Vec::new();
            let mut chunk = [0; 4096];
            while !sent.ends_with(b"}") {
                let n = stream.read(&mut chunk).unwrap();
                if n == 0 {
                    return sent;
                }
                sent.extend_from_slice(&chunk[..n]);
            }
            let body = r#"{"window":[],"exact":[]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            sent
        });
        (socket, served)
    }

    fn ask(socket: &Path, uid: u32) -> Result<DraftBugReport, String> {
        let settings = Settings::defaults(PathBuf::from("unused"));
        draft(socket, uid, 7, "the words", &settings)
    }

    #[test]
    fn an_engine_of_this_uid_is_asked() {
        let (socket, served) = engine("own");
        let drafted = ask(&socket, rustix::process::geteuid().as_raw()).unwrap();
        assert!(drafted.story.is_none());
        let sent = String::from_utf8(served.join().unwrap()).unwrap();
        assert!(sent.starts_with("POST /v1/draft_bug_report "), "{sent}");
        assert!(sent.contains("the words"), "{sent}");
        std::fs::remove_file(socket).unwrap();
    }

    #[test]
    fn an_engine_of_another_uid_is_refused_before_any_byte() {
        let (socket, served) = engine("other");
        let own = rustix::process::geteuid().as_raw();
        let other = own.wrapping_add(1);
        let refused = ask(&socket, other).unwrap_err();
        assert!(
            refused.ends_with(&format!("the engine runs as uid {own}, expected {other}")),
            "{refused}"
        );
        assert_eq!(served.join().unwrap(), b"");
        std::fs::remove_file(socket).unwrap();
    }
}
