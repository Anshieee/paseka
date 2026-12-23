//! The records of detached turns (C8 `Detached`, ADR-0140 section 3): a row per detached turn from
//! its detach on, with the end of its last run; a row without an outcome runs, and one the engine
//! finds so at its start was stopped with the engine and ends `lost`. Column `unanswered_rerun`,
//! beside the C8 fields, marks the turn's one run again after a run without an answer.

use paseka_contracts::generated::c4g::{BlockType, Message, Role};
use paseka_contracts::generated::c6::TurnOutcome;
use paseka_contracts::generated::c8::{Detached, MessageOrigin};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::{Error, Journal, Turn, insert_messages, next_turn};
use crate::agent::{Outcome, text_message};
use crate::compress;

/// The table, created with the schema.
pub(super) const SCHEMA: &str = "CREATE TABLE detached (
  turn TEXT PRIMARY KEY, session INTEGER NOT NULL UNIQUE REFERENCES sessions (id),
  parent_turn INTEGER NOT NULL, card TEXT NOT NULL, since REAL NOT NULL, ended REAL,
  outcome TEXT CHECK (outcome IN ('completed', 'max_steps', 'halted', 'interrupted',
    'context_exhausted', 'quota_exhausted', 'failed', 'lost')),
  answer TEXT, line TEXT, step INTEGER, last_tool TEXT) WITHOUT ROWID;";

/// The column of [`Journal::rerun_unanswered`], added to a table created without it; an engine
/// that does not know it reads and writes the table as before.
const UNANSWERED_RERUN: &str =
    "ALTER TABLE detached ADD COLUMN unanswered_rerun INTEGER NOT NULL DEFAULT 0";

const COLUMNS: &str = "SELECT turn, session, parent_turn, card, since, ended, outcome, answer, \
    line, step, last_tool FROM detached";
/// The assignments that clear the end of a run.
const CLEARED: &str = "ended=NULL, outcome=NULL, answer=NULL, line=NULL, step=NULL, last_tool=NULL";

/// A turn being detached: its id, its hive card and the Unix time it started.
#[derive(Debug, Clone, Copy)]
pub struct Start<'a> {
    /// The C6 `TurnId`.
    pub turn: &'a str,
    /// Its hive card.
    pub card: &'a str,
    /// Unix time it started.
    pub since: f64,
}

/// How the last run of a detached turn ended, as its C6 `DetachedTurn` says.
#[derive(Debug, Clone, Copy)]
pub struct End<'a> {
    /// Unix time it ended.
    pub at: f64,
    /// Its outcome.
    pub outcome: TurnOutcome,
    /// Its answer.
    pub answer: Option<&'a str>,
    /// Its line.
    pub line: Option<&'a str>,
    /// Model steps it sent.
    pub step: u64,
    /// The tool it called last.
    pub last_tool: Option<&'a str>,
}

/// Ends with `outcome` at Unix time `at` the record of the detached turn whose background
/// session is `session`, when it is one: the run that appended `outcome` there.
#[allow(clippy::cast_precision_loss, reason = "seconds of a clock reading")]
pub(super) fn end_run(
    conn: &Connection,
    session: u64,
    outcome: &Outcome,
    at: i64,
) -> Result<(), Error> {
    let turn_outcome = outcome.turn_outcome();
    let line = (turn_outcome != TurnOutcome::Interrupted)
        .then(|| outcome.line())
        .flatten()
        .map(|line| line.replace('\n', " "));
    let last_tool = outcome
        .messages
        .iter()
        .flat_map(|m| &m.content)
        .filter(|b| b.r#type == BlockType::ToolUse)
        .filter_map(|b| b.name.as_deref())
        .next_back();
    conn.execute(
        "UPDATE detached SET ended=?2, outcome=?3, answer=?4, line=?5, step=?6, last_tool=?7 \
         WHERE session=?1",
        params![
            session.cast_signed(),
            at as f64,
            turn_outcome.as_str(),
            outcome.answer().filter(|answer| !answer.is_empty()),
            line,
            (outcome.steps.len() as u64).cast_signed(),
            last_tool
        ],
    )?;
    Ok(())
}

/// Adds column `unanswered_rerun` to the table when it lacks it.
pub(super) fn add_unanswered_rerun(conn: &Connection) -> Result<(), Error> {
    let present: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('detached') \
         WHERE name='unanswered_rerun')",
        [],
        |r| r.get(0),
    )?;
    if !present {
        conn.execute_batch(UNANSWERED_RERUN)?;
    }
    Ok(())
}

/// Inserts the record of `start`, held by background session `session` whose parent holds its
/// request and hand-off as turn `parent_turn`.
pub(super) fn insert(
    conn: &Connection,
    start: Start<'_>,
    session: u64,
    parent_turn: u64,
) -> Result<(), Error> {
    conn.execute(
        "INSERT INTO detached (turn, session, parent_turn, card, since) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            start.turn,
            session.cast_signed(),
            parent_turn.cast_signed(),
            start.card,
            start.since
        ],
    )?;
    Ok(())
}

impl Journal {
    /// The record of detached turn `turn`, if the journal holds one.
    ///
    /// # Errors
    /// [`Error::Json`] for a stored outcome that is not a C8 one, or [`Error::Sqlite`].
    pub fn detached(&self, turn: &str) -> Result<Option<Detached>, Error> {
        self.conn
            .query_row(&format!("{COLUMNS} WHERE turn=?1"), [turn], read)
            .optional()?
            .map(|(record, outcome)| {
                Ok(Detached {
                    outcome: outcome
                        .map(|text| serde_json::from_value(text.into()))
                        .transpose()?,
                    ..record
                })
            })
            .transpose()
    }

    /// Stores `end` as the end of the last run of detached turn `turn`; false when the journal
    /// holds no record of it.
    ///
    /// # Errors
    /// [`Error::Sqlite`].
    pub fn end_detached(&mut self, turn: &str, end: &End<'_>) -> Result<bool, Error> {
        let updated = self.conn.execute(
            "UPDATE detached SET ended=?2, outcome=?3, answer=?4, line=?5, step=?6, last_tool=?7 \
             WHERE turn=?1",
            params![
                turn,
                end.at,
                end.outcome.as_str(),
                end.answer,
                end.line,
                end.step.cast_signed(),
                end.last_tool
            ],
        )?;
        Ok(updated == 1)
    }

    /// Clears the end of the last run of detached turn `turn`, which runs again; false when the
    /// journal holds no record of it.
    ///
    /// # Errors
    /// [`Error::Sqlite`].
    pub fn rerun_detached(&mut self, turn: &str) -> Result<bool, Error> {
        let updated = self.conn.execute(
            &format!("UPDATE detached SET {CLEARED} WHERE turn=?1"),
            [turn],
        )?;
        Ok(updated == 1)
    }

    /// Clears the end of the last run of detached turn `turn`, which gave no answer, for its one
    /// run again on that account, and marks that run taken; false when the journal holds no
    /// record of it or the turn had that run already.
    ///
    /// # Errors
    /// [`Error::Sqlite`].
    pub fn rerun_unanswered(&mut self, turn: &str) -> Result<bool, Error> {
        let updated = self.conn.execute(
            &format!(
                "UPDATE detached SET {CLEARED}, unanswered_rerun=1 \
                 WHERE turn=?1 AND unanswered_rerun=0"
            ),
            [turn],
        )?;
        Ok(updated == 1)
    }

    /// Ends every detached turn without an outcome `lost` at `ended`, in one transaction: none
    /// runs once the engine starts. Its background session gets the turn's request, as its parent
    /// holds it, and the assistant message `text` as its next turn at Unix time `at`, and its
    /// record `text` as its answer. The ids ended, oldest record first.
    ///
    /// # Errors
    /// [`Error::Json`] for a stored message that is not a C4G `Message`, or [`Error::Sqlite`].
    pub fn lose_detached(&mut self, text: &str, ended: f64, at: i64) -> Result<Vec<String>, Error> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let running: Vec<(String, u64, u64, u64)> = {
            let mut statement = tx.prepare(
                "SELECT d.turn, d.session, s.parent, d.parent_turn FROM detached d \
                 JOIN sessions s ON s.id=d.session WHERE d.outcome IS NULL ORDER BY d.since",
            )?;
            let rows = statement.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.cast_unsigned(),
                    r.get::<_, i64>(2)?.cast_unsigned(),
                    r.get::<_, i64>(3)?.cast_unsigned(),
                ))
            })?;
            rows.collect::<Result<_, _>>()?
        };
        let lost = text_message(Role::Assistant, text);
        for (turn, session, parent, parent_turn) in &running {
            let mut input = request(&tx, *parent, *parent_turn)?;
            input.push(lost.clone());
            let names = compress::tool_names(&input);
            let next = Turn {
                session: *session,
                number: next_turn(&tx, *session)?,
            };
            insert_messages(&tx, next, at, true, MessageOrigin::Turn, &input, &names)?;
            tx.execute(
                "UPDATE detached SET ended=?2, outcome='lost', answer=?3, line=NULL, step=0, \
                 last_tool=NULL WHERE turn=?1",
                params![turn, ended, text],
            )?;
        }
        tx.commit()?;
        Ok(running.into_iter().map(|(turn, ..)| turn).collect())
    }
}

/// The request of the detached turn that session `parent` holds as turn `parent_turn`: the
/// messages the detach appended there but the last, its hand-off.
fn request(conn: &Connection, parent: u64, parent_turn: u64) -> Result<Vec<Message>, Error> {
    let mut statement = conn.prepare(
        "SELECT message FROM messages WHERE session=?1 AND turn=?2 AND origin='turn' ORDER BY seq",
    )?;
    let rows = statement.query_map(
        params![parent.cast_signed(), parent_turn.cast_signed()],
        |r| r.get::<_, String>(0),
    )?;
    let mut messages = rows
        .map(|text| Ok(serde_json::from_slice(text?.as_bytes())?))
        .collect::<Result<Vec<Message>, Error>>()?;
    messages.pop();
    Ok(messages)
}

/// The record of a row of [`COLUMNS`] without its outcome, and the outcome's stored text.
fn read(r: &Row<'_>) -> rusqlite::Result<(Detached, Option<String>)> {
    Ok((
        Detached {
            turn: r.get(0)?,
            session: r.get::<_, i64>(1)?.cast_unsigned(),
            parent_turn: r.get::<_, i64>(2)?.cast_unsigned(),
            card: r.get(3)?,
            since: r.get(4)?,
            ended: r.get(5)?,
            outcome: None,
            answer: r.get(7)?,
            line: r.get(8)?,
            step: r.get::<_, Option<i64>>(9)?.map(i64::cast_unsigned),
            last_tool: r.get(10)?,
        },
        r.get(6)?,
    ))
}
