//! The owner's namesakes: live people, events, visits and preferences other than the owner's
//! entity whose name or an alias is alike one of its names, and their merge into it
//! (`paseka-garden owner namesakes`).

use std::collections::BTreeSet;

use crate::decisions;
use crate::edge::names_alike;
use crate::model::{EntityId, EntityKind, FactId, UnixTime};
use crate::store::{self, MergeOrigin, Store, StoreError};

/// Current facts a namesake may have for [`merge`] to take it by default; one with more may be
/// another person.
pub const MAX_FACTS: usize = 1;

/// The reason the merge journal keeps for a merge of [`merge`].
const REASON: &str = "owner namesake";

/// What a run of [`merge`] did with one namesake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    /// Within the bound, left by a dry run.
    Mergeable,
    /// Over the bound, left.
    OverBound,
    /// Merged into the owner's entity by this row of the merge journal.
    Merged(i64),
    /// The store refused the merge, for this reason; left.
    Refused(String),
}

/// Two current facts that set one attribute over overlapping validity with the same visibility,
/// so the store refuses the merge while both are current.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clash {
    /// The namesake's fact.
    pub fact: FactId,
    /// The owner's fact.
    pub owner_fact: FactId,
    /// The attribute both set.
    pub attribute: String,
}

/// One namesake of the owner and what a run did with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Namesake {
    /// The namesake's entity.
    pub id: EntityId,
    /// Its current facts before the run ([`Store::current_count`]).
    pub facts: usize,
    /// Every clash with the owner's facts after the run; none for a merged one.
    pub clashes: Vec<Clash>,
    /// What the run did with it.
    pub fate: Fate,
}

/// The owner's namesakes by id: the live entities other than [`store::OWNER`], of kind person
/// or of a kind a name does not identify ([`EntityKind::is_identity`]), with a name or an alias
/// alike the name or an alias of [`store::OWNER`] on a level of the edge's name resolution:
/// equal, an equal transliteration, or one edit apart.
///
/// # Errors
///
/// [`StoreError::NotFound`] when the store has no entity [`store::OWNER`];
/// [`StoreError::Invalid`] when it is not a person; SQLite errors.
pub fn find(store: &Store) -> Result<Vec<EntityId>, StoreError> {
    let owner_id = EntityId(store::OWNER.to_owned());
    let owner = store
        .entity(&owner_id)?
        .ok_or_else(|| StoreError::NotFound(format!("entity {}", store::OWNER)))?;
    if owner.kind != EntityKind::Person {
        return Err(StoreError::Invalid(format!(
            "entity {} is a {}, not a person: set [garden.owner] and restart the daemon once, \
             which keeps it as a person",
            store::OWNER,
            owner.kind
        )));
    }
    let mut ids = BTreeSet::new();
    for (id, kind, name) in store.entity_names()? {
        if (kind == EntityKind::Person || !kind.is_identity())
            && id != owner_id
            && names_alike(&owner, &name)
        {
            ids.insert(id);
        }
    }
    Ok(ids.into_iter().collect())
}

/// Every namesake of [`find`] and, with `apply`, the merge at `at` of each with at most
/// `max_facts` current facts into [`store::OWNER`] by [`Store::merge_across_kinds`], asked by
/// the owner. A refused merge is reported and the run goes on; without `apply` nothing changes.
/// Each namesake left comes with its clashes ([`Store::merge_clashes`]).
///
/// # Errors
///
/// As [`find`]; a failure of the store other than a refused merge, which stops the run after
/// the merges before it.
pub fn merge(
    store: &mut Store,
    max_facts: usize,
    apply: bool,
    at: UnixTime,
) -> Result<Vec<Namesake>, StoreError> {
    let origin = MergeOrigin {
        by: decisions::OWNER.to_owned(),
        judge: None,
        reason: Some(REASON.to_owned()),
    };
    let owner = EntityId(store::OWNER.to_owned());
    let mut out = Vec::new();
    for id in find(store)? {
        let facts = store.current_count(&id)?;
        let fate = if facts > max_facts {
            Fate::OverBound
        } else if apply {
            match store.merge_across_kinds(&id, &owner, &origin, at) {
                Ok(merged) => Fate::Merged(merged.id),
                Err(StoreError::Invalid(why)) => Fate::Refused(why),
                Err(e) => return Err(e),
            }
        } else {
            Fate::Mergeable
        };
        out.push(Namesake {
            id,
            facts,
            clashes: Vec::new(),
            fate,
        });
    }
    // A merge of this run gives the owner facts that an earlier namesake may clash with.
    for left in &mut out {
        if !matches!(left.fate, Fate::Merged(_)) {
            left.clashes = clashes(store, &left.id, &owner)?;
        }
    }
    Ok(out)
}

/// The clashes that keep `namesake` out of `owner`, in the order the store reports them.
fn clashes(store: &Store, namesake: &EntityId, owner: &EntityId) -> Result<Vec<Clash>, StoreError> {
    store
        .merge_clashes(namesake, owner)?
        .into_iter()
        .map(|(fact, kept)| {
            let attribute = fact.attribute.ok_or_else(|| {
                StoreError::Corrupt(format!("fact {}: a clash without an attribute", fact.id.0))
            })?;
            Ok(Clash {
                fact: fact.id,
                owner_fact: kept.id,
                attribute,
            })
        })
        .collect()
}

/// The report of a run: the line `namesakes <n> mergeable <n> merged <n> refused <n>
/// over_bound <n>`, then per namesake the line `<id> facts <n> clashes <n>` with its fate and one
/// line `<id> clash <its fact> <the owner's fact> <attribute>` per clash.
pub fn lines(run: &[Namesake]) -> Vec<String> {
    let count = |want: fn(&Fate) -> bool| run.iter().filter(|n| want(&n.fate)).count();
    let mut out = vec![format!(
        "namesakes {} mergeable {} merged {} refused {} over_bound {}",
        run.len(),
        count(|f| *f == Fate::Mergeable),
        count(|f| matches!(f, Fate::Merged(_))),
        count(|f| matches!(f, Fate::Refused(_))),
        count(|f| *f == Fate::OverBound),
    )];
    for n in run {
        let fate = match &n.fate {
            Fate::Mergeable => "mergeable".to_owned(),
            Fate::OverBound => "over_bound".to_owned(),
            Fate::Merged(id) => format!("merged {id}"),
            Fate::Refused(why) => format!("refused {why}"),
        };
        out.push(format!(
            "{} facts {} clashes {} {fate}",
            n.id.0,
            n.facts,
            n.clashes.len()
        ));
        out.extend(n.clashes.iter().map(|c| {
            format!(
                "{} clash {} {} {}",
                n.id.0, c.fact.0, c.owner_fact.0, c.attribute
            )
        }));
    }
    out
}
