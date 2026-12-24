//! The owner's texts of a batch in the install language (ADR-0127 section 7.2): one summary a
//! non-technical owner reads in five seconds, with the commands of the answer, and the whole
//! answer of `digest`.

use std::collections::BTreeMap;

use paseka_contracts::generated::c13;

use crate::config::{Language, Settings, Share};
use crate::locale::russian;
use crate::store::Store;
use crate::{batch, collect, report, unit};

/// The Russian of the owner's texts, a locale file.
const RU: &str = include_str!("text.ru.txt");

/// The start of the line that stands for the unit failures' reports when the inbox cannot be read.
pub const UNIT_UNREAD: &str = "unit failures could not be read: ";

/// Counts of a batch for its summary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Answers.
    pub turns: u64,
    /// Slow turns.
    pub slow: u64,
    /// Errors per class.
    pub errors: BTreeMap<&'static str, u64>,
    /// Turns per signal.
    pub signals: BTreeMap<&'static str, u64>,
}

/// The counts of `batch`.
pub fn counts(batch: &c13::Batch) -> Counts {
    let mut c = Counts::default();
    for day in &batch.days {
        c.turns += day.turns;
        c.slow += day.slow;
        for e in &day.errors {
            *c.errors.entry(e.class.as_str()).or_default() += e.count;
        }
        for s in &day.cases {
            *c.signals.entry(s.signal.as_str()).or_default() += s.count;
        }
    }
    c
}

/// The summary of `batch` with sha256 `sha256` and the commands of the answer; `to` is the
/// intake's host when `feedback.endpoint` is on (ADR-0137).
pub fn summary(batch: &c13::Batch, sha256: &str, language: Language, to: Option<&str>) -> String {
    let c = counts(batch);
    let n = |k: &str| c.signals.get(k).copied().unwrap_or(0);
    let errors: u64 = c.errors.values().sum();
    let top = c
        .errors
        .iter()
        .max_by_key(|(_, n)| **n)
        .map_or("", |(k, _)| *k);
    let h = &batch.header;
    let period = if h.period_from == h.period_to {
        h.period_from.clone()
    } else {
        format!("{} – {}", h.period_from, h.period_to)
    };
    let short = &sha256[..8.min(sha256.len())];
    let say = |key, english| words(language, key, english);
    let count = |key, english, n: u64| say(key, english).replace("{n}", &n.to_string());
    let mut parts = vec![
        count("turns", "{n} answers", c.turns),
        count("slow", "{n} slow", c.slow),
    ];
    if errors > 0 {
        parts.push(count("errors", "{n} errors (mostly {top})", errors).replace("{top}", top));
    }
    if n("stopped") > 0 {
        parts.push(count(
            "stopped",
            "you stopped a reply {n} times",
            n("stopped"),
        ));
    }
    if n("reaction_negative") > 0 {
        parts.push(format!("👎 {}", n("reaction_negative")));
    }
    if n("bug") > 0 {
        parts.push(format!("/bug {}", n("bug")));
    }
    let ask = match to {
        Some(host) => say(
            "to_host",
            "Send this to the Paseka developers' server ({host})? Only the developers read it; nothing is public.",
        )
        .replace("{host}", host),
        None => say("to_developers", "Send this to the developers?").to_owned(),
    };
    let cases = batch.cases.len() as u64 + batch.cases_dropped;
    let first = say("period", "For {period} (UTC): {counts}. Cases: {cases}.")
        .replace("{period}", &period)
        .replace("{cases}", &cases.to_string())
        .replace("{counts}", &parts.join(", "));
    let privacy = say(
        "privacy",
        "No texts, names or links are in it; install id {id}.",
    )
    .replace("{id}", &h.install_id.to_string());
    let send = say("send", "Send: /feedback send {hash}").replace("{hash}", short);
    let no = say("no", "Don't send: /feedback no {hash}").replace("{hash}", short);
    let inside = say("inside", "What is inside: paseka feedback preview --json");
    format!("{first}\n{ask} {privacy}\n{send}\n{no}\n{inside}\n")
}

/// The answer of `digest`, the owner's `/feedback`: the pending batch's summary and the reports
/// of new unit failures under build `paseka` (ADR-0127 section 8.10); an inbox that cannot be read
/// is one [`UNIT_UNREAD`] line beside the summary, never the end of it.
pub fn digest(
    store: &mut Store,
    settings: &Settings,
    paseka: &str,
    now_ms: i64,
) -> Result<String, String> {
    if settings.share == Share::Off {
        collect::collect(store, settings, now_ms)?;
        return Ok("feedback.share is off: nothing is offered\n".to_owned());
    }
    let to = settings.intake_host();
    let mut parts = Vec::new();
    if let Some(b) = batch::digest(store, settings, now_ms)? {
        parts.push(summary(&b.batch, &b.sha256, settings.language, to));
    }
    match unit::offer(store, settings, paseka, now_ms) {
        Ok(offered) => parts.extend(
            offered
                .iter()
                .map(|(doc, r)| report::render(r, &doc.sha256, settings.language, to)),
        ),
        Err(e) => parts.push(format!("{UNIT_UNREAD}{}\n", e.replace('\n', " "))),
    }
    Ok(if parts.is_empty() {
        "nothing new to offer\n".to_owned()
    } else {
        parts.join("\n")
    })
}

/// The owner's line for a document the intake took as `id` (ADR-0137).
pub fn delivered(id: &str, language: Language) -> String {
    let line = words(
        language,
        "delivered",
        "Sent to the Paseka developers, number {id}. Thank you!",
    );
    format!("{}\n", line.replace("{id}", id))
}

/// The owner's line with the link that opens a public issue from a report.
pub fn issue_link(url: &str, language: Language) -> String {
    let line = words(
        language,
        "issue",
        "To also open a PUBLIC GitHub issue (anyone can read it), open this link:",
    );
    format!("{line}\n{url}\n")
}

/// The text of `key` in `language`, whose English is `english`.
fn words(language: Language, key: &str, english: &'static str) -> &'static str {
    match language {
        Language::Ru => russian(RU, key, english),
        Language::En => english,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_lines_are_in_the_install_language() {
        for language in [Language::En, Language::Ru] {
            let sent = delivered("n-7", language);
            assert!(sent.contains("n-7") && sent.ends_with('\n'), "{sent}");
            let link = issue_link("https://example.org/x", language);
            assert!(link.ends_with(":\nhttps://example.org/x\n"), "{link}");
        }
        assert_ne!(delivered("1", Language::En), delivered("1", Language::Ru));
        assert_ne!(issue_link("u", Language::En), issue_link("u", Language::Ru));
    }
}
