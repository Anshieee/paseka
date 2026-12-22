//! Stage c's counts per archive source (ADR-0078 section 5): the entries it took, the entries
//! it skipped by reason, and how far the run reached the source.

use std::fmt::Write as _;

use serde_json::{Map, Value, json};

/// How far a run got in one source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Reach {
    /// The run stopped before the source, or stage c did not run.
    #[default]
    NotReached,
    /// The run left entries of the source for a later one.
    Stopped,
    /// The run left no entry of the source for a later one.
    Walked,
}

/// Why stage c skipped an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    /// The screen left it out, or its text is blank.
    Role,
    /// An earlier run did its unit.
    Earlier,
    /// Its unit failed, or the run stopped before it; a later run sends it.
    NotReached,
}

impl Skip {
    /// Every reason, in the order of the summary line.
    pub const ALL: [Self; 3] = [Self::Role, Self::Earlier, Self::NotReached];

    /// The reason's word in the summary line and the `total` line.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Role => "role",
            Self::Earlier => "earlier",
            Self::NotReached => "not_reached",
        }
    }
}

/// Stage c's counts of one source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceCounts {
    /// The source's name.
    pub source: String,
    /// How far the run got in it.
    pub reach: Reach,
    /// Entries in a unit that was sent and answered.
    pub taken: u64,
    /// Entries skipped, by reason in the order of [`Skip::ALL`].
    pub skipped: [u64; 3],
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

    /// The source's state word: `not_reached`, `stopped`, `empty` when the source holds no
    /// entry, else `walked`.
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
