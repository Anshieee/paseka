//! Stage c's counts per archive source (ADR-0078 section 5): the entries it took, the entries
//! it skipped by reason, and how far the run reached the source.

use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use crate::night::render::{Part, Session};

/// How far a run walked one source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Reach {
    /// The run stopped before the source, or stage c did not run.
    #[default]
    NotReached,
    /// The run stopped inside the source.
    Stopped,
    /// The walk read the source to its end.
    Walked,
}

/// Why stage c skipped an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// Its role is not kept, or its text is blank.
    Role,
    /// Its `external_id` has no session key.
    NoSession,
    /// Its part was given up in this run.
    GivenUp,
    /// Its part failed and is tried again on a later run.
    Waiting,
    /// Its part was done by an earlier run whose window this run reads again.
    Earlier,
    /// The run stopped before its part.
    NotReached,
}

impl Skip {
    /// Every reason, in the order of the summary line.
    pub const ALL: [Self; 6] = [
        Self::Role,
        Self::NoSession,
        Self::GivenUp,
        Self::Waiting,
        Self::Earlier,
        Self::NotReached,
    ];

    /// The reason's word in the summary line and the `total` line.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Role => "role",
            Self::NoSession => "no_session",
            Self::GivenUp => "given_up",
            Self::Waiting => "waiting",
            Self::Earlier => "earlier",
            Self::NotReached => "not_reached",
        }
    }
}

/// Stage c's counts of one configured source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceCounts {
    /// The source's name.
    pub source: String,
    /// How far the run walked it.
    pub reach: Reach,
    /// Entries in a part that was sent and answered.
    pub taken: u64,
    /// Entries skipped, by reason in the order of [`Skip::ALL`].
    pub skipped: [u64; 6],
}

impl SourceCounts {
    /// No counts yet for `source`, not reached.
    #[must_use]
    pub fn new(source: &str) -> Self {
        Self {
            source: source.to_owned(),
            ..Self::default()
        }
    }

    /// The entries skipped for `why`.
    #[must_use]
    pub fn count(&self, why: Skip) -> u64 {
        self.skipped[why as usize]
    }

    /// Every skipped entry.
    #[must_use]
    pub fn skipped_total(&self) -> u64 {
        self.skipped.iter().sum()
    }

    /// Counts `n` entries skipped for `why`.
    pub fn skip(&mut self, why: Skip, n: u64) {
        self.skipped[why as usize] += n;
    }

    /// Counts a listed window of `entries` entries grouped into `sessions` and split into
    /// `parts`: the entries left out by role or blank text, the rest no session holds, the
    /// messages of a part in `done` as earlier and of the others as pending.
    pub fn window(
        &mut self,
        entries: usize,
        sessions: &[Session],
        parts: &[Part],
        done: &[String],
    ) {
        let left_out: usize = sessions.iter().map(|s| s.left_out).sum();
        let held: usize = sessions.iter().map(|s| s.messages.len()).sum();
        self.skip(Skip::Role, left_out as u64);
        self.skip(
            Skip::NoSession,
            entries.saturating_sub(left_out + held) as u64,
        );
        for part in parts {
            if done.contains(&part.key) {
                self.skip(Skip::Earlier, part.messages.len() as u64);
            } else {
                self.pending(part);
            }
        }
    }

    /// Counts the messages of `part` as not reached until [`Self::settle`] moves them.
    pub fn pending(&mut self, part: &Part) {
        self.skip(Skip::NotReached, part.messages.len() as u64);
    }

    /// Moves the messages of `part`, counted as pending, to taken (`None`) or to `why`.
    pub fn settle(&mut self, part: &Part, why: Option<Skip>) {
        let n = part.messages.len() as u64;
        let pending = &mut self.skipped[Skip::NotReached as usize];
        *pending = pending.saturating_sub(n);
        match why {
            Some(why) => self.skip(why, n),
            None => self.taken += n,
        }
    }

    /// The source's state word: `not_reached`, `stopped`, `empty` when the walk read it to its
    /// end and listed nothing to count, else `walked`.
    #[must_use]
    pub fn state(&self) -> &'static str {
        match self.reach {
            Reach::NotReached => "not_reached",
            Reach::Stopped => "stopped",
            Reach::Walked if self.taken + self.skipped_total() == 0 => "empty",
            Reach::Walked => "walked",
        }
    }

    /// The source's segment of the summary line, from `; ` on.
    #[must_use]
    pub fn segment(&self) -> String {
        let state = self.state();
        if matches!(state, "not_reached" | "empty") {
            return format!("; {} {state}", self.source);
        }
        let mut segment = format!("; {} taken {}", self.source, self.taken);
        let skipped = self.skipped_total();
        if skipped > 0 {
            let _ = write!(segment, " skipped {skipped} (");
            let mut comma = "";
            for why in Skip::ALL.into_iter().filter(|why| self.count(*why) > 0) {
                let _ = write!(segment, "{comma}{} {}", why.word(), self.count(why));
                comma = ", ";
            }
            segment.push(')');
        }
        if self.reach == Reach::Stopped {
            segment.push_str(" stopped");
        }
        segment
    }

    /// The source's item of the `total` line's `sources`.
    #[must_use]
    pub fn json(&self) -> Value {
        let mut reasons = Map::new();
        for why in Skip::ALL {
            reasons.insert(why.word().to_owned(), self.count(why).into());
        }
        json!({
            "source": self.source,
            "state": self.state(),
            "taken": self.taken,
            "skipped": self.skipped_total(),
            "reasons": reasons,
        })
    }
}
