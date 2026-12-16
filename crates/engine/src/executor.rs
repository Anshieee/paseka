//! The client of the hive's executor `engine` (ADR-0140 section 4): `paseka-engine turn VERB JOB
//! [--json]` reaches the detached turn JOB of `paseka-engine serve` over C6 by its id alone, and
//! `steer JOB` any running turn; `answer JOB` runs an ended one once more on the owner's answer
//! (section 11).

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use paseka_contracts::generated::c6::{
    Ack, AnswerDetachedRequest, DetachedTurn, DetachedTurnRequest, DetachedTurnState,
    Error as WireError, InterruptRequest, InterruptResponse, SteerTurnRequest, TurnOutcome,
};
use serde_json::{Value, json};

use crate::gateway::{self, MAX_BODY};

/// Exit status of `get` while the turn runs.
pub const RUNNING: u8 = 2;
/// Exit status of a refusal, an unknown verb and a failed call.
pub const FAILED: u8 = 1;
/// How long one C6 call may take.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The text of the result of a turn an `interrupt` stopped.
pub const STOPPED: &str = "The task was stopped before it finished.";

/// What the client prints and its exit status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The exit status.
    pub code: u8,
    /// The text for stdout, none for an empty one.
    pub stdout: Option<String>,
    /// The one line for stderr, none for an empty one.
    pub stderr: Option<String>,
}

impl Answer {
    fn ok(stdout: String) -> Self {
        Self {
            code: 0,
            stdout: Some(stdout),
            stderr: None,
        }
    }

    fn failed(line: &str) -> Self {
        Self {
            code: FAILED,
            stdout: None,
            stderr: Some(format!("paseka-engine turn: {line}")),
        }
    }
}

/// Runs `verb` on detached turn `job` of the engine at `socket`: `get` answers [`RUNNING`] while
/// the turn runs and, once it ended, `{"text", "files": [], "failed"}`, its answer, or a fixed
/// line of its outcome with `failed` true when it ended without one; `status` its state, step,
/// elapsed seconds, last tool, card and session; `cancel` interrupts it; `rerun` runs a stopped
/// one again; `steer` queues the text read from `stdin` for the running turn's next model
/// request, 0 once queued or held already; `answer` runs an ended one once more with the owner's
/// answer read from `stdin` as its input, 0 once it started. Any other verb is refused.
pub fn run(socket: &Path, verb: &str, job: &str, stdin: &mut dyn Read) -> Answer {
    let client = Client(gateway::Client::new(socket, TIMEOUT, TIMEOUT));
    let outcome = match verb {
        "get" => client.status(job).map(|turn| get(&turn)),
        "status" => client.status(job).map(|turn| Answer::ok(status(&turn))),
        "cancel" => client.cancel(job),
        "rerun" => client.rerun(job).map(|()| Answer::ok(String::new())),
        "steer" => stdin_text(verb, stdin)
            .and_then(|text| client.steer(job, text))
            .map(|()| Answer::ok(String::new())),
        "answer" => stdin_text(verb, stdin)
            .and_then(|text| client.answer(job, text))
            .map(|()| Answer::ok(String::new())),
        other => Err(format!("unsupported verb {other:?}")),
    };
    outcome.unwrap_or_else(|line| Answer::failed(&line))
}

/// The text of `verb` on `stdin`, which must not be empty.
fn stdin_text(verb: &str, stdin: &mut dyn Read) -> Result<String, String> {
    let mut text = String::new();
    stdin
        .read_to_string(&mut text)
        .map_err(|e| format!("{verb}: stdin: {e}"))?;
    if text.is_empty() {
        return Err(format!("{verb}: no text on stdin"));
    }
    Ok(text)
}

/// The `get` answer of `turn`.
fn get(turn: &DetachedTurn) -> Answer {
    if turn.state == DetachedTurnState::Running {
        return Answer {
            code: RUNNING,
            stdout: Some("(turn running)".to_owned()),
            stderr: None,
        };
    }
    let failed = turn.answer.is_none();
    let text = match (&turn.answer, turn.outcome) {
        (Some(answer), _) => answer.clone(),
        (None, Some(TurnOutcome::Interrupted)) => STOPPED.to_owned(),
        (None, outcome) => {
            let outcome = outcome.map_or("unknown", TurnOutcome::as_str);
            match &turn.line {
                Some(line) => format!("The task ended without an answer ({outcome}): {line}"),
                None => format!("The task ended without an answer ({outcome})."),
            }
        }
    };
    Answer::ok(json!({"text": text, "files": [], "failed": failed}).to_string())
}

/// The `status` answer of `turn`: `last_tool` is null before its first call.
fn status(turn: &DetachedTurn) -> String {
    json!({
        "state": turn.state.as_str(),
        "step": turn.step,
        "elapsed_s": turn.elapsed_s,
        "last_tool": turn.last_tool,
        "card": turn.card,
        "session": turn.session,
        "outcome": turn.outcome.map(TurnOutcome::as_str),
    })
    .to_string()
}

/// A C6 client of the engine; every call opens its own connection.
struct Client(gateway::Client);

impl Client {
    /// C6 `detached_turn` of `job`.
    fn status(&self, job: &str) -> Result<DetachedTurn, String> {
        let request = json!(DetachedTurnRequest { turn: job.into() });
        let answer = self.call("detached_turn", &request)?;
        serde_json::from_value(answer).map_err(|_| "detached_turn: answer off the contract".into())
    }

    /// C6 `rerun_detached` of `job`.
    fn rerun(&self, job: &str) -> Result<(), String> {
        let request = json!(DetachedTurnRequest { turn: job.into() });
        let answer = self.call("rerun_detached", &request)?;
        serde_json::from_value::<DetachedTurn>(answer)
            .map(|_| ())
            .map_err(|_| "rerun_detached: answer off the contract".into())
    }

    /// C6 `answer_detached` of `job` with the owner's answer `text`.
    fn answer(&self, job: &str, text: String) -> Result<(), String> {
        let request = json!(AnswerDetachedRequest {
            turn: job.into(),
            text,
        });
        let answer = self.call("answer_detached", &request)?;
        serde_json::from_value::<DetachedTurn>(answer)
            .map(|_| ())
            .map_err(|_| "answer_detached: answer off the contract".into())
    }

    /// C6 `steer_turn` of `job` with `text`.
    fn steer(&self, job: &str, text: String) -> Result<(), String> {
        let request = json!(SteerTurnRequest {
            turn: job.into(),
            text,
        });
        let answer = self.call("steer_turn", &request)?;
        match serde_json::from_value::<Ack>(answer) {
            Ok(Ack { ok: true, .. }) => Ok(()),
            Ok(Ack { message, .. }) => Err(format!(
                "steer_turn: not queued: {}",
                message.as_deref().unwrap_or("no reason given")
            )),
            Err(_) => Err("steer_turn: answer off the contract".into()),
        }
    }

    /// Interrupts `job` in its session; a turn an `interrupt` already stopped is stopped too.
    fn cancel(&self, job: &str) -> Result<Answer, String> {
        let turn = self.status(job)?;
        let request = InterruptRequest {
            session: turn.session,
            turn: Some(job.into()),
        };
        let answer: InterruptResponse =
            serde_json::from_value(self.call("interrupt", &json!(request))?)
                .map_err(|_| "interrupt: answer off the contract".to_owned())?;
        if answer.interrupted {
            return Ok(Answer::ok(String::new()));
        }
        let turn = self.status(job)?;
        if turn.outcome == Some(TurnOutcome::Interrupted) {
            return Ok(Answer::ok(String::new()));
        }
        Err(format!(
            "turn {job} is not stopped: {}",
            match turn.outcome {
                Some(outcome) => format!("it ended {}", outcome.as_str()),
                None => "an earlier interrupt is still stopping it".to_owned(),
            }
        ))
    }

    /// The `200` answer of C6 `method` with `input`, or the error it was refused with.
    fn call(&self, method: &str, input: &Value) -> Result<Value, String> {
        let body = serde_json::to_vec(input).map_err(|e| format!("{method}: {e}"))?;
        let (status, answer) = self
            .0
            .exchange(&format!("POST /v1/{method}"), Some(&body), None, MAX_BODY)
            .map_err(|e| format!("{method}: {e}"))?;
        if status == 200 {
            return serde_json::from_slice(&answer)
                .map_err(|_| format!("{method}: answer off the contract"));
        }
        match serde_json::from_slice::<WireError>(&answer) {
            Ok(error) => Err(format!(
                "{method}: {} {}: {}",
                status,
                error.code.as_str(),
                error.message
            )),
            Err(_) => Err(format!("{method}: status {status} without a C6 error")),
        }
    }
}
