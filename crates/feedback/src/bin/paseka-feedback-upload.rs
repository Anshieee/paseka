//! `paseka-feedback-upload URL report|batch SHA256 < BYTES`: the one network code of
//! `paseka-feedback` (ADR-0137), a binary of its own so that the store's binary links no TLS and
//! this one touches no store (the split of ADR-0127 section 9.2). It posts exactly the bytes on
//! its standard input (at most 64 KiB) to `URL/v1/<kind>` with `X-Paseka-Sha256: SHA256` and
//! prints the answer of a 200 or 201 on standard output; any other outcome is one line on
//! standard error and exit 1 (2 for a refused command line). It reads no config, opens no store
//! and writes no file; `paseka-feedback upload` runs it from its own directory and checks the
//! answer.

use std::io::{Read as _, Write as _};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use paseka_feedback::upload::quote;
use ureq::Agent;

/// Most bytes of a document and of an answer.
const MAX_BYTES: u64 = 64 * 1024;

/// TLS of an agent: rustls with the `ring` provider of ADR-0015, set explicitly because ureq 3.6
/// falls back to aws-lc-rs. rustls 0.23.48 deprecates ring for its lack of post-quantum key
/// exchange; the move to aws-lc-rs is pasekahq/paseka#826.
#[allow(deprecated)]
fn tls() -> ureq::tls::TlsConfig {
    ureq::tls::TlsConfig::builder()
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build()
}

/// Whether `url` may be posted to: `https://`, or `http://` on loopback for tests; no user
/// information, query or fragment.
fn allowed(url: &str) -> bool {
    let rest = if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else if let Some(rest) = url
        .strip_prefix("http://127.0.0.1")
        .or_else(|| url.strip_prefix("http://localhost"))
    {
        if !(rest.is_empty() || rest.starts_with([':', '/'])) {
            return false;
        }
        rest
    } else {
        return false;
    };
    !rest.is_empty()
        && !url.contains(['?', '#', '@'])
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn fail(line: &str) -> ExitCode {
    let _ = writeln!(std::io::stderr(), "{}", line.replace('\n', " "));
    ExitCode::from(1)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (url, kind, sha) = match words.as_slice() {
        ["-V" | "--version"] => {
            let _ = writeln!(
                std::io::stdout(),
                "paseka-feedback-upload {}",
                paseka_contracts::BUILD_VERSION
            );
            return ExitCode::SUCCESS;
        }
        [url, kind @ ("report" | "batch"), sha]
            if allowed(url)
                && sha.len() == 64
                && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            (url.trim_end_matches('/'), *kind, *sha)
        }
        _ => {
            let _ = writeln!(
                std::io::stderr(),
                "usage: paseka-feedback-upload https://INTAKE report|batch SHA256 < BYTES"
            );
            return ExitCode::from(2);
        }
    };
    let mut body = Vec::new();
    if let Err(e) = std::io::stdin()
        .lock()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut body)
    {
        return fail(&format!("cannot read the document: {e}"));
    }
    if body.len() as u64 > MAX_BYTES {
        return fail("the document is over 64 KiB");
    }
    let agent = Agent::config_builder()
        .tls_config(tls())
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .new_agent();
    let sent = agent
        .post(&format!("{url}/v1/{kind}"))
        .header(
            "User-Agent",
            &format!("paseka-feedback/{}", paseka_contracts::BUILD_VERSION),
        )
        .header("X-Paseka-Sha256", sha)
        .content_type("application/json")
        .send(&body[..]);
    let mut response = match sent {
        Ok(r) => r,
        Err(e) => {
            return fail(&format!(
                "could not connect: {}",
                quote(e.to_string().as_bytes())
            ));
        }
    };
    let status = response.status().as_u16();
    let answer = response
        .body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .read_to_vec()
        .unwrap_or_default();
    if status != 200 && status != 201 {
        return fail(&format!("answered {status}: {}", quote(&answer)));
    }
    let mut out = std::io::stdout().lock();
    if out.write_all(&answer).and_then(|()| out.flush()).is_err() {
        return fail("cannot write the answer");
    }
    ExitCode::SUCCESS
}
