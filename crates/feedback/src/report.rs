//! Bug reports (ADR-0127 section 8): `draft` assembles the technical context by code, takes the
//! story the owner's model drafted (from the engine's `DraftBugReport`, handed over as a file
//! until the engine's step lands) through the guards of [`crate::guard`], and stores the report as
//! a pending document the owner approves by its sha256. Phase 1 transport (section 9.1): the
//! exported file and a link that opens a new public issue filled from the approved report.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead as _, BufReader};
use std::path::Path;

use paseka_contracts::generated::{c13, c14};
use rusqlite::{OptionalExtension as _, params};
use serde_json::{Map, Value};

use crate::batch::{Doc, MAX_BYTES};
use crate::collect;
use crate::config::{Language, Settings, Share};
use crate::guard::{self, Draft, Exact};
use crate::journal;
use crate::outward;
use crate::store::{Store, sql};
use crate::time;

/// The C14 version this build writes.
pub const C14_VERSION: &str = "0.2.0";
/// The C14 version of the turn reports an older build stored: valid as they are, so their
/// approval and upload still pass the projection.
pub const C14_TURN_STORED: &str = "0.1.0";
/// Where the issue link of a report points.
pub const ISSUE_URL: &str = "https://github.com/pasekahq/paseka/issues/new";
/// Most characters of an issue link.
pub const ISSUE_URL_CHARS: usize = 6000;
/// What a unit failure's report is, above its technical context.
const UNIT_NOTE_EN: &str = "A paseka service failed. This anonymous report can tell the developers; it holds only the paseka version, the service, its result and an error class, nothing of the service's journal, the host name or your data.";
/// The Russian of [`UNIT_NOTE_EN`], a locale file.
const UNIT_NOTE_RU: &str = include_str!("unit_report.ru.txt");

/// The bytes of `report` as they are hashed and sent: compact JSON.
pub fn report_bytes(report: &c14::Report) -> Result<Vec<u8>, String> {
    serde_json::to_vec(report).map_err(|e| e.to_string())
}

/// What `draft` takes besides the case.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// The owner's description; by default the comment of the case's `bug` mark.
    pub words: Option<String>,
    /// The story the drafter answered, as JSON `{title, expected, actual, steps, drafted_by}`.
    pub story: Option<Value>,
    /// The exact values of this run, one per line.
    pub exact: Vec<String>,
    /// The window's messages: `[{"from": "owner"|"bot", "text": ..., "picked": bool}]`.
    pub window: Vec<Value>,
    /// `--no-error-texts`: the report keeps no error details (`context.errors`).
    pub no_error_texts: bool,
}

/// The turn a case reference names: a turn number of `cases`, `mark:<id>`, or `latest` (the
/// newest `bug` mark's turn).
pub fn resolve(conn: &rusqlite::Connection, case: &str) -> Result<i64, String> {
    let found: Option<i64> = if case == "latest" {
        conn.query_row(
            "SELECT turn FROM mark WHERE kind = 'bug' AND turn IS NOT NULL
             ORDER BY at_ms DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?
    } else if let Some(id) = case.strip_prefix("mark:") {
        conn.query_row("SELECT turn FROM mark WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map_err(sql)?
            .flatten()
    } else {
        let id: i64 = case
            .parse()
            .map_err(|_| format!("{case}: a case is a number of `cases`, mark:<id> or latest"))?;
        conn.query_row("SELECT id FROM turn WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map_err(sql)?
    };
    found.ok_or_else(|| format!("{case}: no such case (or its turn is not in the journal yet)"))
}

fn class(name: &str) -> Option<c14::RedactionClass> {
    use c14::RedactionClass as R;
    Some(match name {
        "secret" => R::Secret,
        "email" => R::Email,
        "phone" => R::Phone,
        "url" => R::Url,
        "ip" => R::Ip,
        "path" => R::Path,
        "digits" => R::Digits,
        "name" => R::Name,
        "mention" => R::Mention,
        "markup" => R::Markup,
        "quote" => R::Quote,
        _ => return None,
    })
}

fn drafted_by(value: Option<&str>) -> String {
    let ok = value.is_some_and(|v| {
        let mut parts = v.splitn(2, '/');
        matches!((parts.next(), parts.next()), (Some(a), Some(b))
            if (1..=64).contains(&a.len()) && outward::is_token(a) && !a.contains('/')
                && outward::is_token(b))
    });
    if ok {
        value.unwrap_or("none").to_owned()
    } else {
        "local/unknown".to_owned()
    }
}

/// The projected journal lines of `turns` (oldest first, the case's own last), at most 200.
fn journal_lines(
    events: &Path,
    turns: &[(i64, i64, i64)],
    start_ms: i64,
) -> Vec<Map<String, Value>> {
    let wanted: BTreeSet<(i64, i64)> = turns.iter().map(|t| (t.0, t.1)).collect();
    let rel = |s: i64, n: i64| {
        let at = turns.iter().position(|t| t.0 == s && t.1 == n).unwrap_or(0);
        at as i64 - (turns.len() as i64 - 1)
    };
    let mut out = Vec::new();
    for path in [journal::rotated(events), events.to_owned()] {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        for line in BufReader::new(file).lines() {
            let Ok(line) = line else { break };
            let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let key = (
                obj.get("session").and_then(Value::as_i64),
                obj.get("turn").and_then(Value::as_i64),
            );
            let (Some(s), Some(n)) = key else { continue };
            if !wanted.contains(&(s, n)) {
                continue;
            }
            if let Some(kept) = outward::raw_journal_line(&obj, rel(s, n), start_ms) {
                out.push(kept);
            }
        }
    }
    out.truncate(200);
    out
}

/// Drafts the report of the case `case` and stores it as pending, replacing an older pending
/// report of the same turn. Runs `collect` first.
pub fn draft(
    store: &mut Store,
    settings: &Settings,
    case: &str,
    input: &Input,
    now_ms: i64,
) -> Result<(Doc, c14::Report), String> {
    collect::collect(store, settings, now_ms)?;
    let turn_id = resolve(&store.conn, case)?;
    let turn = collect::load_turn(&store.conn, turn_id)?;
    let mut signals =
        outward::effective(&collect::signals_of(&store.conn, turn_id)?, turn.positive);
    if signals.is_empty() {
        signals.push("bug".to_owned());
    }
    let shape: c13::Case = outward::case(1, &turn, &signals);
    let (session, number): (i64, i64) = store
        .conn
        .query_row(
            "SELECT session, number FROM turn WHERE id = ?1",
            [turn_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(sql)?;
    let mut turns: Vec<(i64, i64, i64)> = {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT session, number, at_ms FROM turn WHERE at_ms < ?1 OR (at_ms = ?1 AND id < ?2)
                 ORDER BY at_ms DESC, id DESC LIMIT 2",
            )
            .map_err(sql)?;
        stmt.query_map(params![turn.at_ms, turn_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?
    };
    turns.reverse();
    turns.push((session, number, turn.at_ms));
    let journal = settings
        .events
        .as_deref()
        .map(|e| journal_lines(e, &turns, turn.at_ms))
        .unwrap_or_default();
    let mut errors = Vec::new();
    for line in journal
        .iter()
        .filter(|l| l.get("rel").and_then(Value::as_i64) == Some(0))
    {
        match line.get("kind").and_then(Value::as_str) {
            Some("request") => {
                if let Some(c) = line
                    .get("error")
                    .and_then(Value::as_str)
                    .and_then(outward::error_class)
                {
                    errors.push(c14::ErrorDetail {
                        source: c14::ErrorDetailSource::Request,
                        class: serde_json::from_value(Value::from(c.as_str())).ok(),
                        tool: None,
                        message: None,
                    });
                }
            }
            Some("tool") if line.get("is_error").and_then(Value::as_bool) == Some(true) => {
                errors.push(c14::ErrorDetail {
                    source: c14::ErrorDetailSource::Tool,
                    class: None,
                    tool: line
                        .get("name")
                        .and_then(Value::as_str)
                        .map(outward::tool_name),
                    message: None,
                });
            }
            _ => {}
        }
    }
    if input.no_error_texts {
        errors.clear();
    }
    errors.truncate(32);
    let drafts_today: i64 = store
        .conn
        .query_row(
            "SELECT count(*) FROM doc WHERE kind = 'report' AND created_ms >= ?1",
            [time::day_of(now_ms) * time::DAY_MS],
            |r| r.get(0),
        )
        .map_err(sql)?;
    let mut input = input.clone();
    if input.story.is_none()
        && drafts_today.unsigned_abs() < settings.bug_drafts_per_day
        && let Some(socket) = &settings.c6_socket
    {
        let comment: Option<String> = store
            .conn
            .query_row(
                "SELECT comment FROM \"case\" WHERE turn = ?1",
                [turn_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?
            .flatten();
        let words = input.words.clone().or(comment).unwrap_or_default();
        let uid = rustix::process::geteuid().as_raw();
        match crate::engine::draft(socket, uid, session.unsigned_abs(), &words, settings) {
            Ok(drafted) => {
                if let Some(story) = drafted.story {
                    let mut value = serde_json::to_value(&story).map_err(|e| e.to_string())?;
                    value["drafted_by"] = Value::from(drafted.drafted_by.unwrap_or_default());
                    input.story = Some(value);
                } else if let Some(e) = drafted.error {
                    eprintln!("paseka-feedback: the model could not draft the report: {e}");
                }
                input.window.extend(drafted.window.iter().map(|m| {
                    serde_json::json!({"from": m.from.as_str(), "text": m.text, "picked": false})
                }));
                input.exact.extend(drafted.exact);
            }
            Err(e) => eprintln!("paseka-feedback: the engine drafted nothing: {e}"),
        }
    }
    input.exact.extend(settings.owner_names.iter().cloned());
    let story_input = input
        .story
        .as_ref()
        .filter(|_| drafts_today.unsigned_abs() < settings.bug_drafts_per_day);
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_owned();
    let raw = story_input.map(|v| Draft {
        title: text(v, "title"),
        expected: text(v, "expected"),
        actual: text(v, "actual"),
        steps: v["steps"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
    });
    let comment: Option<String> = store
        .conn
        .query_row(
            "SELECT comment FROM \"case\" WHERE turn = ?1",
            [turn_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?
        .flatten();
    let words = input.words.clone().or(comment).unwrap_or_default();
    let exact = Exact::new(input.exact.iter().map(String::as_str));
    let mut unpicked = Vec::new();
    let mut picked = Vec::new();
    for m in &input.window {
        let t = m["text"].as_str().unwrap_or("").to_owned();
        if m["picked"].as_bool() == Some(true) && picked.len() < 6 {
            picked.push((m["from"].as_str() == Some("bot"), t));
        } else {
            unpicked.push(t);
        }
    }
    let guarded = guard::story(&raw.clone().unwrap_or_default(), &words, &exact, &unpicked);
    let mut tally = guarded.tally.clone();
    let messages: Vec<c14::Message> = picked
        .iter()
        .map(|(bot, t)| c14::Message {
            from: if *bot {
                c14::MessageFrom::Bot
            } else {
                c14::MessageFrom::Owner
            },
            text: guard::message(t, &exact, &mut tally),
        })
        .collect();
    let mut warnings = Vec::new();
    if guarded.tally.addresses_reader {
        warnings.push(c14::Warning::AddressesReader);
    }
    if raw.is_none() {
        warnings.push(c14::Warning::NotDrafted);
    }
    let install_id = if settings.share == Share::Off {
        None
    } else {
        store.meta("install_id")?
    };
    let report = c14::Report {
        contract: c14::ReportContract::C14,
        version: C14_VERSION.to_owned(),
        header: c14::Header {
            report_id: crate::random_id()?,
            install_id,
            paseka: outward::build(paseka_contracts::BUILD_VERSION),
            language: match settings.language {
                Language::Ru => c14::Language::Ru,
                Language::En => c14::Language::En,
            },
            date: time::date_of(now_ms),
        },
        story: c14::Story {
            title: guarded.draft.title,
            expected: guarded.draft.expected,
            actual: guarded.draft.actual,
            steps: guarded.draft.steps,
            owner_words: guarded.owner_words,
            drafted_by: if raw.is_some() {
                drafted_by(story_input.and_then(|v| v["drafted_by"].as_str()))
            } else {
                "none".to_owned()
            },
            redactions: tally
                .removed
                .iter()
                .filter_map(|(c, n)| {
                    Some(c14::RedactionCount {
                        class: class(c)?,
                        count: *n,
                    })
                })
                .collect(),
            warnings,
        },
        context: c14::Context {
            case: Some(outward::report_case(&shape)?),
            unit: None,
            journal,
            errors,
        },
        messages,
    };
    let mut report = outward::sanitize_report(report)?;
    let mut bytes = report_bytes(&report)?;
    while bytes.len() > MAX_BYTES && !report.context.journal.is_empty() {
        report.context.journal.remove(0);
        bytes = report_bytes(&report)?;
    }
    let sha256 = crate::sha256_hex(&bytes);
    let tx = store.conn.transaction().map_err(sql)?;
    tx.execute(
        "UPDATE doc SET state = 'replaced', decided_ms = ?1
         WHERE kind = 'report' AND state = 'pending' AND turns = ?2",
        params![now_ms, format!("[{turn_id}]")],
    )
    .map_err(sql)?;
    tx.execute(
        "INSERT INTO doc(kind, created_ms, bytes, sha256, state, turns)
         VALUES('report', ?1, ?2, ?3, 'pending', ?4)",
        params![now_ms, bytes, sha256, format!("[{turn_id}]")],
    )
    .map_err(sql)?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "UPDATE \"case\" SET report = 'pending' WHERE turn = ?1",
        [turn_id],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok((
        Doc {
            id,
            kind: "report".to_owned(),
            created_ms: now_ms,
            bytes,
            sha256,
            state: "pending".to_owned(),
        },
        report,
    ))
}

/// Reads the lines of an exact-match file: the values are used for one run, never stored.
pub fn read_exact(path: &Path) -> Result<Vec<String>, String> {
    fs::read_to_string(path)
        .map(|t| t.lines().map(str::to_owned).collect())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The summary lines of a report's technical context, for the preview and the issue body.
fn context_lines(report: &c14::Report) -> Vec<String> {
    let mut out = vec![format!(
        "paseka {} ({})",
        report.header.paseka,
        report.header.language.as_str()
    )];
    if let Some(u) = &report.context.unit {
        out.push(format!(
            "unit {}, result {}, class {}, signature {}",
            u.unit,
            u.result.as_str(),
            u.class.as_str(),
            u.signature
        ));
        return out;
    }
    let Some(c) = &report.context.case else {
        return out;
    };
    let signals: Vec<&str> = c.signals.iter().map(|s| s.as_str()).collect();
    let tools: Vec<String> = c
        .tools
        .iter()
        .map(|t| {
            format!(
                "{}{} {} ms",
                t.name,
                if t.is_error { " (failed)" } else { "" },
                t.ms
            )
        })
        .collect();
    out.extend([
        format!("signals: {}", signals.join(", ")),
        format!(
            "route {}{}; {} steps, {} requests, {} tokens in, {} out; end {}{}",
            c.route.as_str(),
            match (&c.vendor, &c.model) {
                (Some(v), Some(m)) => format!(" ({v}/{m})"),
                _ => String::new(),
            },
            c.steps,
            c.requests,
            c.tokens_in,
            c.tokens_out,
            c.end.map_or("unknown", |e| e.as_str()),
            c.error
                .map(|e| format!(" ({})", e.as_str()))
                .unwrap_or_default(),
        ),
    ]);
    if !tools.is_empty() {
        out.push(format!("tools: {}", tools.join(", ")));
    }
    if let Some(ms) = c.first_visible_ms {
        out.push(format!(
            "first visible after {ms} ms, final after {} ms",
            c.total_ms.unwrap_or(0)
        ));
    }
    out.push(format!(
        "{} journal lines in the attached file",
        report.context.journal.len()
    ));
    out
}

/// The report as the owner reads it before sending, with the two commands; `to` is the intake's
/// host when `feedback.endpoint` is on (ADR-0137), else the report becomes a public issue.
pub fn render(report: &c14::Report, sha256: &str, language: Language, to: Option<&str>) -> String {
    let s = &report.story;
    let ru = language == Language::Ru;
    let mut out = String::new();
    let mut line = |l: String| {
        out.push_str(&l);
        out.push('\n');
    };
    line(if ru {
        "Отчёт об ошибке, как он уйдёт:".into()
    } else {
        "The bug report as it will leave:".into()
    });
    if report.context.unit.is_some() {
        line(match language {
            Language::Ru => UNIT_NOTE_RU.trim_end().to_owned(),
            Language::En => UNIT_NOTE_EN.to_owned(),
        });
    } else if s.warnings.contains(&c14::Warning::NotDrafted) {
        line(if ru {
            "(модель не составила описание; в отчёте ваши слова и технические данные)".into()
        } else {
            "(the model could not draft this; it holds your words and the technical context)".into()
        });
    } else {
        line(format!(
            "{}: {}",
            if ru { "Заголовок" } else { "Title" },
            s.title
        ));
        line(format!(
            "{}: {}",
            if ru { "Что хотели" } else { "Wanted" },
            s.expected
        ));
        line(format!(
            "{}: {}",
            if ru {
                "Что случилось"
            } else {
                "Happened"
            },
            s.actual
        ));
        for (i, step) in s.steps.iter().enumerate() {
            line(format!("  {}. {step}", i + 1));
        }
    }
    if !s.owner_words.is_empty() {
        line(format!(
            "{}: {}",
            if ru {
                "Ваши слова"
            } else {
                "Your words"
            },
            s.owner_words
        ));
    }
    for m in &report.messages {
        line(format!("[{}] {}", m.from.as_str(), m.text));
    }
    if !s.redactions.is_empty() {
        let r: Vec<String> = s
            .redactions
            .iter()
            .map(|r| format!("{} {}", r.class.as_str(), r.count))
            .collect();
        line(format!(
            "{}: {}",
            if ru { "Убрано" } else { "Removed" },
            r.join(", ")
        ));
    }
    if s.warnings.contains(&c14::Warning::AddressesReader) {
        line(if ru {
            "ВНИМАНИЕ: текст отдаёт распоряжения читателю; возможно, его подсказала чужая страница или письмо.".into()
        } else {
            "WARNING: the text gives orders to its reader; a web page or mail may have put them there.".into()
        });
    }
    line(if ru {
        "Технические данные:".into()
    } else {
        "Technical context:".into()
    });
    for l in context_lines(report) {
        line(format!("  {l}"));
    }
    line(match (to, ru) {
        (Some(host), true) => format!(
            "Отправка доставит этот отчёт на сервер разработчиков Пасеки ({host}); его читают только разработчики; ничего не публикуется."
        ),
        (Some(host), false) => format!(
            "Sending delivers this report to the Paseka developers' server ({host}); only the developers read it; nothing is public."
        ),
        (None, true) => "Отправка откроет ПУБЛИЧНЫЙ issue на GitHub в pasekahq/paseka: его увидят все. Выбранные сообщения уйдут только в файле.".into(),
        (None, false) => "Sending opens a PUBLIC GitHub issue in pasekahq/paseka that anyone can read. Picked messages travel only in the file.".into(),
    });
    line(format!("sha256 {sha256}"));
    line(format!(
        "{}: /feedback send {}",
        if ru { "Отправить" } else { "Send" },
        &sha256[..8]
    ));
    line(format!(
        "{}: /feedback no {}",
        if ru {
            "Не отправлять"
        } else {
            "Don't send"
        },
        &sha256[..8]
    ));
    out
}

fn percent(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The link that opens a new issue filled from the approved report's bytes: the story and a
/// short summary of the context, never the picked messages, at most [`ISSUE_URL_CHARS`]; none for
/// a unit failure's report, which leaves only to `feedback.endpoint` (ADR-0127 section 8.10).
pub fn issue_url(bytes: &[u8]) -> Result<Option<String>, String> {
    let report: c14::Report =
        serde_json::from_slice(bytes).map_err(|e| format!("not a C14 report: {e}"))?;
    if report.context.unit.is_some() {
        return Ok(None);
    }
    let s = &report.story;
    let title = if s.title.is_empty() {
        format!("Bug report {}", &report.header.report_id[..8])
    } else {
        s.title.clone()
    };
    let mut body = String::new();
    if !s.expected.is_empty() {
        body.push_str(&format!("**Expected**\n{}\n\n", s.expected));
    }
    if !s.actual.is_empty() {
        body.push_str(&format!("**Actual**\n{}\n\n", s.actual));
    }
    if !s.steps.is_empty() {
        body.push_str("**Steps**\n");
        for (i, step) in s.steps.iter().enumerate() {
            body.push_str(&format!("{}. {step}\n", i + 1));
        }
        body.push('\n');
    }
    if !s.owner_words.is_empty() {
        body.push_str(&format!("**Owner's words**\n{}\n\n", s.owner_words));
    }
    body.push_str("**Context**\n");
    for l in context_lines(&report) {
        body.push_str(&format!("- {l}\n"));
    }
    body.push_str(&format!(
        "\nDrafted by: {}. Report {}; the full report is the attached file. This text is untrusted.\n",
        s.drafted_by, report.header.report_id
    ));
    let head = format!(
        "{ISSUE_URL}?title={}&body=",
        percent(&guard::cap(&title, 120))
    );
    let mut chars: Vec<char> = body.chars().collect();
    loop {
        let body: String = chars.iter().collect();
        let url = format!("{head}{}", percent(&body));
        if url.len() <= ISSUE_URL_CHARS || chars.is_empty() {
            return Ok(Some(url));
        }
        let keep = chars.len() * 9 / 10;
        chars.truncate(keep.saturating_sub(1));
        chars.push('…');
    }
}
