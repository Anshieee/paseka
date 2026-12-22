//! `paseka-feedback`: feedback and anonymous statistics (ADR-0127, ADR-0131).

#![allow(
    clippy::too_many_lines,
    clippy::cast_possible_wrap,
    clippy::redundant_closure,
    clippy::format_push_string,
    clippy::similar_names,
    clippy::type_complexity,
    reason = "one dispatch of the commands; day counts are small"
)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use paseka_feedback::batch::{self, Answer};
use paseka_feedback::config::{Settings, bare_emoji};
use paseka_feedback::spool::{self, Mark};
use paseka_feedback::store::Store;
use paseka_feedback::{collect, insights, report, text, time, upload};
use rusqlite::params;

const HELP: &str = "\
paseka-feedback: feedback and anonymous statistics; nothing leaves without your yes.

  collect                 read the engine's event journal and the marks into cases
  mark --kind K [--turn ID] [--comment TEXT] [--at MS] | mark --reaction EMOJI [--turn ID]
                          one mark for the channel: bug, reaction_negative,
                          reaction_positive, edited_after_reply, stopped
  digest                  build the pending batch and print its summary, and the
                          anonymous reports of new failures of paseka's units
  preview [--json] [SHA]  the pending batch (or the document SHA): summary or exact bytes
  approve SHA | reject SHA
                          your answer for the batch or report with exactly this hash
                          (8 or more hex digits)
  upload [SHA]            send the approved document (or every approved one) to the
                          developers' intake, feedback.endpoint; a failed one stays approved
  export [--out FILE] [SHA]
                          write the approved document to a file to forward; for a bug
                          report with feedback.issue_link or no endpoint also print the
                          link of a new public GitHub issue
  sent                    what left this host
  forget [--all]          delete cases and pending batches; --all also the aggregates,
                          the sent log and the install id
  insights [DAYS]         your own use of the last DAYS days (default 30)
  cases [DAYS]            the local cases with their numbers (default 7)
  draft CASE [--words TEXT] [--story FILE] [--exact FILE] [--window FILE] [--no-error-texts]
                          a bug report of CASE (a number of `cases`, mark:<id>, latest)

Every command takes --config PATH. Exit 1: an error, one stderr line; exit 2: usage.
";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut config: Option<PathBuf> = None;
    if let Some(i) = args.iter().position(|a| a == "--config") {
        if i + 1 >= args.len() {
            return usage();
        }
        config = Some(PathBuf::from(args.remove(i + 1)));
        args.remove(i);
    }
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["-h" | "--help" | "help"] => {
            let _ = std::io::stdout().write_all(HELP.as_bytes());
            return ExitCode::SUCCESS;
        }
        ["-V" | "--version"] => {
            let _ = writeln!(
                std::io::stdout(),
                "paseka-feedback {}",
                paseka_contracts::BUILD_VERSION
            );
            return ExitCode::SUCCESS;
        }
        [] => return usage(),
        _ => {}
    }
    let settings = match Settings::load(config.as_deref(), |n| std::env::var_os(n)) {
        Ok(s) => s,
        Err(e) => return fail(&format!("config: {e}")),
    };
    match run(&settings, &words) {
        Ok(Some(text)) => {
            let _ = std::io::stdout().write_all(text.as_bytes());
            ExitCode::SUCCESS
        }
        Ok(None) => usage(),
        Err(e) => fail(&e),
    }
}

fn usage() -> ExitCode {
    let _ = std::io::stderr().write_all(HELP.as_bytes());
    ExitCode::from(2)
}

fn fail(line: &str) -> ExitCode {
    let _ = writeln!(
        std::io::stderr(),
        "paseka-feedback: {}",
        line.replace('\n', " ")
    );
    ExitCode::from(1)
}

/// The value after `flag` in `rest`, and `rest` without both.
fn take(rest: &mut Vec<&str>, flag: &str) -> Result<Option<String>, ()> {
    match rest.iter().position(|a| *a == flag) {
        Some(i) if i + 1 < rest.len() => {
            let v = rest.remove(i + 1).to_owned();
            rest.remove(i);
            Ok(Some(v))
        }
        Some(_) => Err(()),
        None => Ok(None),
    }
}

fn switch(rest: &mut Vec<&str>, flag: &str) -> bool {
    match rest.iter().position(|a| *a == flag) {
        Some(i) => {
            rest.remove(i);
            true
        }
        None => false,
    }
}

fn read_json(path: &str) -> Result<serde_json::Value, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{path}: {e}"))
}

fn run(settings: &Settings, words: &[&str]) -> Result<Option<String>, String> {
    let now = time::now_ms();
    let (command, rest) = words.split_first().ok_or("no command")?;
    let mut rest: Vec<&str> = rest.to_vec();
    let out = match *command {
        "mark" => {
            let (Ok(kind), Ok(turn), Ok(comment), Ok(at), Ok(reaction)) = (
                take(&mut rest, "--kind"),
                take(&mut rest, "--turn"),
                take(&mut rest, "--comment"),
                take(&mut rest, "--at"),
                take(&mut rest, "--reaction"),
            ) else {
                return Ok(None);
            };
            if !rest.is_empty() {
                return Ok(None);
            }
            let kind = match (kind, reaction) {
                (Some(k), None) => k,
                (None, Some(emoji)) => {
                    let e = bare_emoji(&emoji);
                    if settings.negative.contains(&e) {
                        "reaction_negative".to_owned()
                    } else if settings.positive.contains(&e) {
                        "reaction_positive".to_owned()
                    } else {
                        return Ok(Some("ignored: the reaction is in neither set\n".to_owned()));
                    }
                }
                _ => return Ok(None),
            };
            if !spool::KINDS.contains(&kind.as_str()) {
                return Err(format!("--kind must be one of {}", spool::KINDS.join(", ")));
            }
            if turn.as_deref().is_some_and(|t| !spool::is_turn_id(t)) {
                return Err("--turn must be a C6 turn identity".to_owned());
            }
            let at_ms = match at {
                Some(a) => a
                    .parse()
                    .map_err(|_| "--at must be milliseconds since 1970")?,
                None => now,
            };
            let id = format!("{at_ms}-{}", &paseka_feedback::random_id()?[..8]);
            let mark = Mark {
                id: id.clone(),
                at_ms,
                kind,
                turn,
                comment: comment.map(|c| paseka_feedback::cut(&c, spool::COMMENT_CHARS)),
            };
            spool::write(&settings.spool(), &mark)?;
            format!("{id}\n")
        }
        "collect" if rest.is_empty() => {
            let mut store = Store::open(&settings.dir)?;
            let o = collect::collect(&mut store, settings, now)?;
            format!(
                "collected: {} journal lines, {} marks, {} new cases\n",
                o.lines, o.marks, o.cases
            )
        }
        "digest" if rest.is_empty() => {
            let mut store = Store::open(&settings.dir)?;
            text::digest(&mut store, settings, paseka_contracts::BUILD_VERSION, now)?
        }
        "preview" => {
            let json = switch(&mut rest, "--json");
            if rest.len() > 1 {
                return Ok(None);
            }
            let store = Store::open(&settings.dir)?;
            let doc = match rest.first() {
                Some(sha) => batch::find(&store.conn, sha)?.ok_or("no document has that hash")?,
                None => batch::pending_batch(&store.conn)?
                    .ok_or("no pending batch: run `paseka feedback digest` first")?,
            };
            if json {
                let mut b = doc.bytes.clone();
                b.push(b'\n');
                String::from_utf8(b).map_err(|e| e.to_string())?
            } else if doc.kind == "report" {
                let r = serde_json::from_slice(&doc.bytes).map_err(|e| e.to_string())?;
                format!(
                    "state {}\n{}",
                    doc.state,
                    report::render(&r, &doc.sha256, settings.language, settings.intake_host())
                )
            } else {
                let b = serde_json::from_slice(&doc.bytes).map_err(|e| e.to_string())?;
                format!(
                    "state {}\n{}",
                    doc.state,
                    text::summary(&b, &doc.sha256, settings.language, settings.intake_host())
                )
            }
        }
        "approve" | "reject" if rest.len() == 1 => {
            let mut store = Store::open(&settings.dir)?;
            let answer = if *command == "approve" {
                Answer::Approve
            } else {
                Answer::Reject
            };
            let doc = batch::answer(&mut store, rest[0], answer, now)?;
            let next = match (answer, settings.intake_host()) {
                (Answer::Approve, Some(host)) => format!(
                    "run `paseka feedback upload {}` to send it to {host}",
                    &doc.sha256[..8]
                ),
                (Answer::Approve, None) => {
                    "run `paseka feedback export` to write it to a file".to_owned()
                }
                (Answer::Reject, _) => "it will not be offered again".to_owned(),
            };
            format!("{} {} {}: {next}\n", doc.state, doc.kind, doc.sha256)
        }
        "export" => {
            let Ok(out) = take(&mut rest, "--out") else {
                return Ok(None);
            };
            if rest.len() > 1 {
                return Ok(None);
            }
            let mut store = Store::open(&settings.dir)?;
            let (doc, path) = batch::export(
                &mut store,
                settings,
                rest.first().copied(),
                out.as_deref().map(Path::new),
                now,
            )?;
            let mut text = format!("{}\n", path.display());
            let link = if doc.kind == "report" && settings.gives_issue_link() {
                report::issue_url(&doc.bytes)?
            } else {
                None
            };
            if let Some(url) = link {
                text.push_str(&format!(
                    "open this link to file the PUBLIC issue, then attach the file above:\n{url}\n"
                ));
            } else {
                text.push_str("forward this file to the developers\n");
            }
            text
        }
        "upload" if rest.len() <= 1 => {
            let mut store = Store::open(&settings.dir)?;
            let (done, failed) = upload::upload(
                &mut store,
                settings,
                rest.first().copied(),
                now,
                &upload::helper()?,
            )?;
            let mut out = String::new();
            for u in &done {
                out.push_str(&text::delivered(&u.id, settings.language));
                if u.doc.kind == "report"
                    && settings.issue_link
                    && let Some(url) = report::issue_url(&u.doc.bytes)?
                {
                    out.push_str(&text::issue_link(&url, settings.language));
                }
            }
            if let Some(e) = failed {
                let _ = std::io::stdout().write_all(out.as_bytes());
                return Err(e);
            }
            if done.is_empty() {
                out.push_str("nothing is approved and unsent\n");
            }
            out
        }
        "sent" if rest.is_empty() => {
            let store = Store::open(&settings.dir)?;
            let lines = batch::sent(&store.conn)?;
            if lines.is_empty() {
                "nothing has left this host\n".to_owned()
            } else {
                lines.join("\n") + "\n"
            }
        }
        "forget" => {
            let all = switch(&mut rest, "--all");
            if !rest.is_empty() {
                return Ok(None);
            }
            let mut store = Store::open(&settings.dir)?;
            batch::forget(&mut store, all)?;
            "forgotten\n".to_owned()
        }
        "insights" | "cases" if rest.len() <= 1 => {
            let default = if *command == "insights" { 30 } else { 7 };
            let days: u64 = match rest.first() {
                Some(d) => d.parse().map_err(|_| "DAYS must be a number")?,
                None => default,
            };
            let mut store = Store::open(&settings.dir)?;
            collect::collect(&mut store, settings, now)?;
            if *command == "insights" {
                insights::insights(&store.conn, days, now)?
            } else {
                cases(&store, days, now)?
            }
        }
        "draft" => {
            let (Ok(words_flag), Ok(story), Ok(exact), Ok(window)) = (
                take(&mut rest, "--words"),
                take(&mut rest, "--story"),
                take(&mut rest, "--exact"),
                take(&mut rest, "--window"),
            ) else {
                return Ok(None);
            };
            let no_error_texts = switch(&mut rest, "--no-error-texts");
            let [case] = rest.as_slice() else {
                return Ok(None);
            };
            let input = report::Input {
                words: words_flag,
                story: story.as_deref().map(read_json).transpose()?,
                exact: exact
                    .as_deref()
                    .map(|p| report::read_exact(Path::new(p)))
                    .transpose()?
                    .unwrap_or_default(),
                window: window
                    .as_deref()
                    .map(read_json)
                    .transpose()?
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default(),
                no_error_texts,
            };
            let mut store = Store::open(&settings.dir)?;
            let (doc, r) = report::draft(&mut store, settings, case, &input, now)?;
            report::render(&r, &doc.sha256, settings.language, settings.intake_host())
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

fn cases(store: &Store, days: u64, now: i64) -> Result<String, String> {
    let from = now - (days.clamp(1, 90) as i64) * time::DAY_MS;
    let mut stmt = store
        .conn
        .prepare(
            "SELECT c.turn, t.at_ms, c.comment, c.offered, c.report FROM \"case\" c
             JOIN turn t ON t.id = c.turn WHERE t.at_ms >= ?1 ORDER BY t.at_ms",
        )
        .map_err(|e| e.to_string())?;
    let rows: Vec<(i64, i64, Option<String>, Option<i64>, Option<String>)> = stmt
        .query_map(params![from], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut out = String::new();
    for (turn, at, comment, offered, rep) in rows {
        let t = collect::load_turn(&store.conn, turn)?;
        let signals = paseka_feedback::outward::effective(
            &collect::signals_of(&store.conn, turn)?,
            t.positive,
        );
        out.push_str(&format!(
            "{turn}  {}  {}{}{}{}\n",
            time::stamp(at),
            signals.join(","),
            comment
                .map(|c| format!("  \"{}\"", paseka_feedback::cut(&c, 60)))
                .unwrap_or_default(),
            if offered.is_some() { "  (offered)" } else { "" },
            rep.map(|r| format!("  report {r}")).unwrap_or_default(),
        ));
    }
    if out.is_empty() {
        out.push_str("no cases\n");
    }
    Ok(out)
}
