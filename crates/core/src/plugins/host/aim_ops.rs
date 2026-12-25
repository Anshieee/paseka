//! The client socket's ops of the core's goals (ADR-0189 section 3): each op is one call of the
//! store [`crate::plugins::aims`], whose one writer is this host; the host stamps the time, and a
//! request field or a store error that refuses is a typed `Refusal` that writes nothing.

use paseka_contracts::generated::c12::{Day, Refusal, RefusalCode};
use paseka_contracts::plugin_client::{
    AimActor, AimAppended, AimCause, AimChange, AimEdit, AimEntry, AimGoal, AimNew, AimNewEntry,
    AimNextStep, AimRevision, AimState, AimStepOwner, AimsList,
};

use serde::Serialize;

use super::aim_feed::link_of;
use super::{Host, lock, refusal};
use crate::plugins::aims::{
    self, Actor, Aim, By, Cause, Change, Edit, Entry, Error, NewAim, NewEntry, Revision, State,
    Step, Who,
};
use crate::plugins::client::MAX_BYTES;

/// The most goals `aims_list`, `aims_heads` and `aims_people_pending` answer, the newest ones.
pub const MAX_LISTED: usize = 200;

/// The most bytes of the goals of an `aims_list` answer: the client socket's 1 MiB less room
/// for the answer's envelope.
pub const MAX_LISTED_BYTES: usize = MAX_BYTES - 64;

/// The most bytes of the goals of an `aims_heads` or `aims_people_pending` answer.
pub const MAX_HEADS_BYTES: usize = 256 * 1024;

/// The most entity ids `aims_heads` takes; one person may have many merged ones.
pub const MAX_PEOPLE_ASKED: usize = 200;

/// A primary source of a goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AimLink {
    /// The source `<writer>:<what>:<native id>`.
    pub source: String,
    /// The address it opens at, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// A journal entry with the address of its source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AimLinkedEntry {
    /// The entry, its fields beside `link`.
    #[serde(flatten)]
    pub entry: AimEntry,
    /// The address its source opens at, when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
}

/// The answer of `aim_get` and `aim_people`: the fields of an [`AimGoal`], each source with its
/// address, and the goal's people. The largest goal the store keeps fits in the client socket's
/// answer.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AimWhole {
    /// Its id in the store.
    pub id: i64,
    /// The state of the world to reach.
    pub gist: String,
    /// The closing condition.
    pub done_when: String,
    /// The next step and who owns it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<AimNextStep>,
    /// The due day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<Day>,
    /// The primary sources.
    pub links: Vec<AimLink>,
    /// Its state.
    pub state: AimState,
    /// The current revision, `1` for a goal never changed.
    pub revision: i64,
    /// When it was created, Unix seconds.
    pub created_at: i64,
    /// The entity ids of its people as they were set, left out when never looked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub people: Option<Vec<String>>,
    /// Its journal, oldest first.
    pub journal: Vec<AimLinkedEntry>,
}

/// One goal of `aims_heads` and `aims_people_pending`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AimHead {
    /// Its id in the store.
    pub id: i64,
    /// Its state.
    pub state: AimState,
    /// The state of the world to reach.
    pub gist: String,
    /// The closing condition.
    pub done_when: String,
    /// The next step and who owns it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<AimNextStep>,
    /// The due day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<Day>,
    /// When it was created, Unix seconds.
    pub created_at: i64,
    /// The entity ids of its people as they were set, left out when never looked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub people: Option<Vec<String>>,
    /// The journal's newest entry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<AimLinkedEntry>,
}

/// The answer of `aims_heads` and `aims_people_pending`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AimsHeads {
    /// The goals, newest first.
    pub aims: Vec<AimHead>,
    /// True when older goals were left out to keep the count or the byte bound.
    pub cut: bool,
}

/// The leading `items` whose JSON, a comma each, fits in `budget` bytes, and whether any was
/// left out.
///
/// # Errors
/// `internal` when an item does not encode.
pub fn fitting<T: Serialize>(
    items: impl IntoIterator<Item = T>,
    budget: usize,
) -> Result<(Vec<T>, bool), Refusal> {
    let mut kept = Vec::new();
    let mut used = 0;
    for item in items {
        let size = serde_json::to_vec(&item)
            .map_err(|e| refusal(RefusalCode::Internal, format!("encode: {e}")))?
            .len()
            + 1;
        if used + size > budget {
            return Ok((kept, true));
        }
        used += size;
        kept.push(item);
    }
    Ok((kept, false))
}

/// The wire form of a goal's next step.
pub fn next_step(step: &Step) -> AimNextStep {
    AimNextStep {
        text: step.text.clone(),
        owner: match step.who {
            Who::Owner => AimStepOwner::Owner,
            Who::Agent => AimStepOwner::Agent,
            Who::ThirdParty => AimStepOwner::ThirdParty,
        },
    }
}

fn step_of(step: &AimNextStep) -> Step {
    Step {
        text: step.text.clone(),
        who: match step.owner {
            AimStepOwner::Owner => Who::Owner,
            AimStepOwner::Agent => Who::Agent,
            AimStepOwner::ThirdParty => Who::ThirdParty,
        },
    }
}

fn invalid(message: impl Into<String>) -> Refusal {
    refusal(RefusalCode::Invalid, message)
}

/// The refusal of store error `e`, in the store's words for a source error.
fn store_refusal(e: Error) -> Refusal {
    match e {
        Error::NotFound(id) => refusal(RefusalCode::NotFound, format!("no goal {id}")),
        Error::Store(message) => refusal(RefusalCode::Internal, message),
        Error::Invalid(message) => invalid(message),
        Error::NoSource | Error::EmptySource | Error::MalformedSource => invalid(e.to_string()),
    }
}

/// The refusal of store error `e` of a call whose source errors are about the request field
/// `field`.
fn source_refusal(e: Error, field: &str) -> Refusal {
    match e {
        Error::NoSource => invalid(format!("`{field}` is missing")),
        Error::EmptySource => invalid(format!("`{field}` is empty")),
        Error::MalformedSource => {
            invalid(format!("`{field}` is not `<writer>:<what>:<native id>`"))
        }
        other => store_refusal(other),
    }
}

fn state_of(text: &str) -> Result<State, Refusal> {
    State::parse(text)
        .ok_or_else(|| invalid("`state` is one of open, draft, looks_done, done and rejected"))
}

fn wire_state(state: State) -> AimState {
    match state {
        State::Open => AimState::Open,
        State::Draft => AimState::Draft,
        State::LooksDone => AimState::LooksDone,
        State::Done => AimState::Done,
        State::Rejected => AimState::Rejected,
    }
}

/// The wire form of journal entry `entry`.
pub fn wire_entry(entry: Entry) -> AimEntry {
    AimEntry {
        id: entry.id,
        aim: entry.aim,
        at: entry.at,
        text: entry.text,
        source: entry.source,
    }
}

fn wire_goal(aim: Aim) -> AimGoal {
    AimGoal {
        id: aim.id,
        next_step: aim.next_step.as_ref().map(next_step),
        gist: aim.gist,
        done_when: aim.done_when,
        due: aim.due,
        links: aim.links,
        state: wire_state(aim.state),
        revision: aim.revision,
        created_at: aim.created_at,
        journal: aim.journal.into_iter().map(wire_entry).collect(),
    }
}

fn linked_entry(entry: Entry) -> AimLinkedEntry {
    AimLinkedEntry {
        link: link_of(&entry.source),
        entry: wire_entry(entry),
    }
}

fn whole(aim: Aim) -> AimWhole {
    let links = aim.links.into_iter().map(|source| AimLink {
        link: link_of(&source),
        source,
    });
    AimWhole {
        id: aim.id,
        next_step: aim.next_step.as_ref().map(next_step),
        gist: aim.gist,
        done_when: aim.done_when,
        due: aim.due,
        links: links.collect(),
        state: wire_state(aim.state),
        revision: aim.revision,
        created_at: aim.created_at,
        people: aim.people,
        journal: aim.journal.into_iter().map(linked_entry).collect(),
    }
}

/// The head of `aim`, whose journal's last entry is its newest.
fn head(mut aim: Aim) -> AimHead {
    AimHead {
        id: aim.id,
        state: wire_state(aim.state),
        next_step: aim.next_step.as_ref().map(next_step),
        gist: aim.gist,
        done_when: aim.done_when,
        due: aim.due,
        created_at: aim.created_at,
        last: aim.journal.pop().map(linked_entry),
        people: aim.people,
    }
}

/// The heads of the leading goals of `found` within [`MAX_LISTED`] and [`MAX_HEADS_BYTES`];
/// `found` holds one goal past the count when there is one, which tells whether it cuts.
fn cut_heads(found: Vec<Aim>) -> Result<AimsHeads, Refusal> {
    let counted = found.len() > MAX_LISTED;
    let newest = found.into_iter().take(MAX_LISTED).map(head);
    let (aims, sized) = fitting(newest, MAX_HEADS_BYTES)?;
    Ok(AimsHeads {
        aims,
        cut: counted || sized,
    })
}

/// Refuses a list of more than [`MAX_PEOPLE_ASKED`] entity ids or with a malformed one.
fn check_asked(people: &[String]) -> Result<(), Refusal> {
    if people.len() > MAX_PEOPLE_ASKED {
        return Err(invalid(format!(
            "`people` are at most {MAX_PEOPLE_ASKED} ids"
        )));
    }
    for id in people {
        aims::check_entity(id).map_err(store_refusal)?;
    }
    Ok(())
}

fn wire_revision(revision: Revision) -> AimRevision {
    AimRevision {
        revision: revision.revision,
        at: revision.at,
        change: match revision.change {
            Change::Created => AimChange::Created,
            Change::Gist => AimChange::Gist,
            Change::DoneWhen => AimChange::DoneWhen,
            Change::NextStep => AimChange::NextStep,
            Change::Due => AimChange::Due,
            Change::Links => AimChange::Links,
            Change::State => AimChange::State,
        },
        previous: revision.previous,
        reason: revision.reason,
        source: revision.source,
        actor: revision.actor.map(|actor| match actor {
            Actor::Owner => AimActor::Owner,
            Actor::Agent => AimActor::Agent,
        }),
    }
}

/// The store's cause of `cause` at `at`, checked before the store is touched.
fn checked_cause(cause: &AimCause, at: i64) -> Result<Cause<'_>, Refusal> {
    let by = match (cause.actor, cause.source.as_deref()) {
        (Some(AimActor::Owner), None) => By::Actor(Actor::Owner),
        (Some(AimActor::Agent), None) => By::Actor(Actor::Agent),
        (None, Some(source)) => By::Source(
            aims::checked_source(Some(source)).map_err(|e| source_refusal(e, "cause.source"))?,
        ),
        _ => return Err(invalid("`cause` names one of `actor` and `source`")),
    };
    aims::check_text("cause.reason", &cause.reason).map_err(store_refusal)?;
    Ok(Cause {
        by,
        reason: &cause.reason,
        at,
    })
}

impl Host {
    /// The answer of `aims_list`: the newest goals in `state`, or of every state, at most
    /// [`MAX_LISTED`] and [`MAX_LISTED_BYTES`] of whole goals, in id order with their journals,
    /// and whether older ones were left out.
    ///
    /// # Errors
    /// `invalid` for an unknown state, `internal` when the store fails.
    pub fn aims_list(&self, state: Option<&str>) -> Result<AimsList, Refusal> {
        let state = state.map(state_of).transpose()?;
        let found = lock(&self.aims).list(state).map_err(store_refusal)?;
        let counted = found.len() > MAX_LISTED;
        let newest = found.into_iter().rev().take(MAX_LISTED).map(wire_goal);
        let (mut aims, sized) = fitting(newest, MAX_LISTED_BYTES)?;
        aims.reverse();
        Ok(AimsList {
            aims,
            cut: counted || sized,
        })
    }

    /// The answer of `aim_get`: goal `id` in any state with its journal, each source with its
    /// address.
    ///
    /// # Errors
    /// `not_found` for no such goal, `internal` when the store fails.
    pub fn aim_get(&self, id: i64) -> Result<AimWhole, Refusal> {
        let found = lock(&self.aims).get(id).map_err(store_refusal)?;
        Ok(whole(found))
    }

    /// The answer of `aims_heads`: the newest goals in `state`, or of every state, and linked to
    /// at least one of the entity ids `people` when given, newest first, at most [`MAX_LISTED`]
    /// and [`MAX_HEADS_BYTES`] of whole heads, and whether older ones were left out.
    ///
    /// # Errors
    /// `invalid` for an unknown state, a malformed id or more than [`MAX_PEOPLE_ASKED`] ids,
    /// `internal` when the store fails.
    pub fn aims_heads(
        &self,
        state: Option<&str>,
        people: Option<&[String]>,
    ) -> Result<AimsHeads, Refusal> {
        let state = state.map(state_of).transpose()?;
        people.map_or(Ok(()), check_asked)?;
        let found = lock(&self.aims)
            .heads(state, people, Some(MAX_LISTED + 1))
            .map_err(store_refusal)?;
        cut_heads(found)
    }

    /// The answer of `aims_people_pending`: the newest goals of every state whose people were
    /// never looked for, only those older than goal `before` when given, bounded as `aims_heads`
    /// bounds them; when it is cut, the next page is the one before its last goal.
    ///
    /// # Errors
    /// `internal` when the store fails.
    pub fn aims_people_pending(&self, before: Option<i64>) -> Result<AimsHeads, Refusal> {
        let found = lock(&self.aims)
            .people_pending(before, MAX_LISTED + 1)
            .map_err(store_refusal)?;
        cut_heads(found)
    }

    /// The answer of `aim_people`: goal `id`, in any state, whole with its people set to the
    /// entity ids `people`, none of them when empty.
    ///
    /// # Errors
    /// `invalid` for too many ids or a malformed or repeated one, `not_found` for no such goal,
    /// `internal` when the store fails; each writes nothing.
    pub fn aim_people(&self, id: i64, people: &[String]) -> Result<AimWhole, Refusal> {
        let set = lock(&self.aims)
            .set_people(id, people)
            .map_err(store_refusal)?;
        Ok(whole(set))
    }

    /// The answer of `aim_history`: the revisions of goal `id`, oldest first.
    ///
    /// # Errors
    /// `not_found` for no such goal, `internal` when the store fails.
    pub fn aim_history(&self, id: i64) -> Result<Vec<AimRevision>, Refusal> {
        let revisions = lock(&self.aims).history(id).map_err(store_refusal)?;
        Ok(revisions.into_iter().map(wire_revision).collect())
    }

    /// The answer of `aim_create`: goal `new` created in `state` for `cause` at `at`, with its
    /// first journal entry `entry` in the same transaction.
    ///
    /// # Errors
    /// `invalid` for a malformed field, cause, state or entry, `internal` when the store fails;
    /// each writes nothing.
    pub fn aim_create(
        &self,
        new: &AimNew,
        state: &str,
        cause: &AimCause,
        entry: Option<&AimNewEntry>,
        at: i64,
    ) -> Result<AimGoal, Refusal> {
        let state = state_of(state)?;
        let cause = checked_cause(cause, at)?;
        if let Some(entry) = entry {
            aims::checked_source(entry.source.as_deref())
                .map_err(|e| source_refusal(e, "entry.source"))?;
        }
        let first = entry.map(|entry| NewEntry {
            text: &entry.text,
            source: entry.source.as_deref(),
            at,
        });
        let step = new.next_step.as_ref().map(step_of);
        let new = NewAim {
            gist: &new.gist,
            done_when: &new.done_when,
            next_step: step.as_ref(),
            due: new.due.as_deref(),
            links: &new.links,
            state,
        };
        let created = lock(&self.aims)
            .create(&new, &cause, first.as_ref())
            .map_err(|e| source_refusal(e, "goal.links"))?;
        Ok(wire_goal(created))
    }

    /// The answer of `aim_edit`: goal `id` after `edit` for `cause` at `at`.
    ///
    /// # Errors
    /// `invalid` for a malformed value or cause or an edit that changes nothing, `not_found` for
    /// no such goal, `internal` when the store fails.
    pub fn aim_edit(
        &self,
        id: i64,
        edit: &AimEdit,
        cause: &AimCause,
        at: i64,
    ) -> Result<AimGoal, Refusal> {
        let cause = checked_cause(cause, at)?;
        let step = if let AimEdit::NextStep(Some(step)) = edit {
            Some(step_of(step))
        } else {
            None
        };
        let edit = match edit {
            AimEdit::Gist(text) => Edit::Gist(text),
            AimEdit::DoneWhen(text) => Edit::DoneWhen(text),
            AimEdit::NextStep(_) => Edit::NextStep(step.as_ref()),
            AimEdit::Due(due) => Edit::Due(due.as_deref()),
            AimEdit::Links(links) => Edit::Links(links),
        };
        let edited = lock(&self.aims)
            .edit(id, edit, &cause)
            .map_err(|e| source_refusal(e, "edit.links"))?;
        Ok(wire_goal(edited))
    }

    /// The answer of `aim_state`: goal `id` set to `state` for `cause` at `at`.
    ///
    /// # Errors
    /// `invalid` for an unknown state, a malformed cause or the state the goal has, `not_found`
    /// for no such goal, `internal` when the store fails.
    pub fn aim_state(
        &self,
        id: i64,
        state: &str,
        cause: &AimCause,
        at: i64,
    ) -> Result<AimGoal, Refusal> {
        let state = state_of(state)?;
        let cause = checked_cause(cause, at)?;
        let set = lock(&self.aims)
            .set_state(id, state, &cause)
            .map_err(store_refusal)?;
        Ok(wire_goal(set))
    }

    /// The answer of `aim_append`: `entry` appended at `at` to the journal of goal `id`, with the
    /// oldest entries it removed.
    ///
    /// # Errors
    /// `invalid` for a missing, empty or malformed source or a malformed text, `not_found` for
    /// no such goal, `internal` when the store fails.
    pub fn aim_append(
        &self,
        id: i64,
        entry: &AimNewEntry,
        at: i64,
    ) -> Result<AimAppended, Refusal> {
        let new = NewEntry {
            text: &entry.text,
            source: entry.source.as_deref(),
            at,
        };
        let appended = lock(&self.aims)
            .append(id, &new)
            .map_err(|e| source_refusal(e, "entry.source"))?;
        Ok(AimAppended {
            entry: wire_entry(appended.entry),
            removed: appended.removed.into_iter().map(wire_entry).collect(),
        })
    }

    /// The answer of `aims_cleanup`: the entries removed to trim every journal to the store's
    /// limit, in id order.
    ///
    /// # Errors
    /// `internal` when the store fails.
    pub fn aims_cleanup(&self) -> Result<Vec<AimEntry>, Refusal> {
        let removed = lock(&self.aims).cleanup().map_err(store_refusal)?;
        Ok(removed.into_iter().map(wire_entry).collect())
    }
}
