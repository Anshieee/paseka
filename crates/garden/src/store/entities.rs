//! Domains and entities: names and aliases, the hierarchy and the attributes' JSON.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use super::lexical::reindex_entity;
use super::rows::exists;
use super::unit::Unit;
use super::{Store, StoreError, invalid};
use crate::model::{
    Attrs, Domain, Entity, EntityId, EntityKind, Hardness, PlaceAttrs, Polarity, PreferenceAttrs,
    VisitAttrs, WikidataQid,
};

impl Store {
    /// Inserts or replaces a domain; its parent must already exist and must not descend from it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a bad slug, an empty label, an unknown parent or a parent
    /// that would close a cycle in the hierarchy.
    pub fn upsert_domain(&mut self, d: &Domain) -> Result<(), StoreError> {
        d.validate()?;
        let tx = Unit::begin(&self.conn)?;
        if let Some(p) = &d.parent {
            if !exists(&tx, "SELECT 1 FROM domains WHERE slug = ?1", p)? {
                return invalid(format!("domain {}: unknown parent {p}", d.slug));
            }
            let mut chain = vec![d.slug.clone(), p.clone()];
            while let Some(last) = chain.last().filter(|s| **s != d.slug) {
                if chain.len() > MAX_DOMAIN_DEPTH {
                    return Err(StoreError::Corrupt(format!(
                        "domain {}: ancestors do not end",
                        d.slug
                    )));
                }
                let up: Option<String> = tx
                    .query_row("SELECT parent FROM domains WHERE slug = ?1", [last], |r| {
                        r.get(0)
                    })
                    .optional()?
                    .flatten();
                let Some(up) = up else { break };
                chain.push(up);
            }
            if chain.last() == Some(&d.slug) {
                return invalid(format!(
                    "domain {}: parent {p} closes the cycle {}",
                    d.slug,
                    chain.join(" -> ")
                ));
            }
        }
        tx.execute(
            "INSERT INTO domains (slug, label, qid, parent) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(slug) DO UPDATE SET label = ?2, qid = ?3, parent = ?4",
            params![
                d.slug,
                d.label,
                d.wikidata.as_ref().map(WikidataQid::as_str),
                d.parent
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The domain with `slug`, if any.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn domain(&self, slug: &str) -> Result<Option<Domain>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT slug, label, qid, parent FROM domains WHERE slug = ?1",
                [slug],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get(3)?,
                    ))
                },
            )
            .optional()?;
        row.map(|(slug, label, qid, parent)| {
            let wikidata = qid
                .map(|q| WikidataQid::parse(&q).map_err(|e| StoreError::Corrupt(e.to_string())))
                .transpose()?;
            Ok(Domain {
                slug,
                label,
                wikidata,
                parent,
            })
        })
        .transpose()
    }

    /// Inserts the domains of `ds` that are not stored yet, in order, in one transaction;
    /// stored ones are left as they are, whatever `ds` says about them. Returns how many were
    /// inserted.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a cycle among the parents `ds` names, and as
    /// [`Store::upsert_domain`]; nothing is inserted then.
    pub fn seed_domains(&mut self, ds: &[Domain]) -> Result<usize, StoreError> {
        check_hierarchy(ds)?;
        let tx = Unit::begin(&self.conn)?;
        let mut n = 0;
        for d in ds {
            d.validate()?;
            if let Some(p) = &d.parent
                && !exists(&tx, "SELECT 1 FROM domains WHERE slug = ?1", p)?
            {
                return invalid(format!("domain {}: unknown parent {p}", d.slug));
            }
            n += tx.execute(
                "INSERT OR IGNORE INTO domains (slug, label, qid, parent) VALUES (?1, ?2, ?3, ?4)",
                params![
                    d.slug,
                    d.label,
                    d.wikidata.as_ref().map(WikidataQid::as_str),
                    d.parent
                ],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Every domain, by slug.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn domains(&self) -> Result<Vec<Domain>, StoreError> {
        let slugs: Vec<String> = self
            .conn
            .prepare("SELECT slug FROM domains ORDER BY slug")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        slugs
            .iter()
            .filter_map(|s| self.domain(s).transpose())
            .collect()
    }

    /// Inserts or replaces an entity with its aliases and re-indexes its facts under the new
    /// names; returns the id it stored or resolved to. For a kind a name identifies
    /// ([`EntityKind::is_identity`]), a new id whose name or an alias equals (`norm`) the name
    /// or an alias of exactly one other entity of its kind writes nothing and resolves to it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] if [`Entity::validate`] fails, the domain is unknown, an entity
    /// the attributes name is missing, merged or of the wrong kind (a preference's holder and
    /// a visit's `with` are people, a visit's place is a place), the entity was merged, or, for
    /// a kind a name identifies, its names match two or more other entities of its kind (a new
    /// id) or any (a stored id).
    pub fn upsert_entity(&mut self, e: &Entity) -> Result<EntityId, StoreError> {
        self.write_entity(e, e.kind.is_identity())
    }

    /// [`Store::upsert_entity`] that never resolves names: the entity is written under its own
    /// id even when another one bears its name, as documents of a corpus do.
    ///
    /// # Errors
    ///
    /// As [`Store::upsert_entity`], name matches aside.
    pub fn upsert_entity_unresolved(&mut self, e: &Entity) -> Result<(), StoreError> {
        self.write_entity(e, false).map(drop)
    }

    fn write_entity(&mut self, e: &Entity, resolve: bool) -> Result<EntityId, StoreError> {
        e.validate()?;
        let tx = Unit::begin(&self.conn)?;
        let id = &e.id.0;
        let standing = standing(&tx, &e.id)?;
        if let Standing::Merged(into) = &standing {
            return invalid(format!("entity {id}: merged into {into}"));
        }
        if let Some(d) = &e.domain
            && !exists(&tx, "SELECT 1 FROM domains WHERE slug = ?1", d)?
        {
            return invalid(format!("entity {id}: unknown domain {d}"));
        }
        check_refs(&tx, e)?;
        let namesakes = if resolve {
            namesakes(&tx, e)?
        } else {
            Vec::new()
        };
        match (standing == Standing::Live, namesakes.as_slice()) {
            (_, []) => {}
            (false, [one]) => return Ok(EntityId(one.clone())),
            (false, _) => {
                return invalid(format!(
                    "entity {id}: its names match {} entities of kind {}: {}",
                    namesakes.len(),
                    e.kind,
                    namesakes.join(", ")
                ));
            }
            (true, _) => {
                return invalid(format!(
                    "entity {id}: its names already name {} of kind {}; merge instead",
                    namesakes.join(", "),
                    e.kind
                ));
            }
        }
        let attrs = encode_attrs(&e.attrs);
        tx.execute(
            "INSERT INTO entities (id, kind, name, name_norm, domain, attrs)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET kind = ?2, name = ?3, name_norm = ?4, domain = ?5,
                 attrs = ?6",
            params![id, e.kind.as_str(), e.name, norm(&e.name), e.domain, attrs],
        )?;
        write_aliases(&tx, &e.id, &e.aliases)?;
        reindex_entity(&tx, &e.id)?;
        tx.commit()?;
        Ok(e.id.clone())
    }

    /// The entity with `id` as stored, a merged one included.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn entity(&self, id: &EntityId) -> Result<Option<Entity>, StoreError> {
        load_entity(&self.conn, id)
    }

    /// The entity `id` stands for now: itself, or the entity it was merged into.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn survivor(&self, id: &EntityId) -> Result<Option<Entity>, StoreError> {
        match standing(&self.conn, id)? {
            Standing::Unknown => Ok(None),
            Standing::Live => load_entity(&self.conn, id),
            Standing::Merged(into) => load_entity(&self.conn, &EntityId(into)),
        }
    }

    /// Entities not merged away whose name or an alias equals `name_or_alias` after `norm`,
    /// by id.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable row.
    pub fn find_entities(&self, name_or_alias: &str) -> Result<Vec<Entity>, StoreError> {
        let ids: Vec<String> = self
            .conn
            .prepare(
                "SELECT id FROM entities WHERE merged_into IS NULL
                   AND (name_norm = ?1
                     OR id IN (SELECT entity FROM entity_aliases WHERE alias_norm = ?1))
                 ORDER BY id",
            )?
            .query_map([norm(name_or_alias)], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        ids.into_iter()
            .filter_map(|id| load_entity(&self.conn, &EntityId(id)).transpose())
            .collect()
    }

    /// Every name and alias of the entities not merged away, with the entity's id and kind, by
    /// id.
    ///
    /// # Errors
    ///
    /// SQLite errors or an undecodable kind.
    pub fn entity_names(&self) -> Result<Vec<(EntityId, EntityKind, String)>, StoreError> {
        let rows: Vec<(String, String, String)> = self
            .conn
            .prepare(
                "SELECT id, kind, name FROM entities WHERE merged_into IS NULL
                 UNION ALL
                 SELECT e.id, e.kind, a.alias FROM entity_aliases a
                 JOIN entities e ON e.id = a.entity WHERE e.merged_into IS NULL
                 ORDER BY 1",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(id, kind, name)| {
                let kind = EntityKind::parse(&kind)
                    .ok_or_else(|| StoreError::Corrupt(format!("entity {id}: kind {kind}")))?;
                Ok((EntityId(id), kind, name))
            })
            .collect()
    }
}

/// Parses domains from a JSON array of `{"slug", "label", "qid"?, "parent"?}` objects.
///
/// # Errors
///
/// [`StoreError::Corrupt`] for malformed JSON, a missing slug or label, or a bad QID.
pub fn parse_domains(json: &str) -> Result<Vec<Domain>, StoreError> {
    let bad = |what: String| StoreError::Corrupt(format!("domains: {what}"));
    let v: Value = serde_json::from_slice(json.as_bytes()).map_err(|e| bad(e.to_string()))?;
    let rows = v.as_array().ok_or_else(|| bad("not an array".into()))?;
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let field = |k: &str| r.get(k).and_then(Value::as_str).map(str::to_owned);
            let slug = field("slug").ok_or_else(|| bad(format!("row {i}: no slug")))?;
            let label = field("label").ok_or_else(|| bad(format!("row {i}: no label")))?;
            let wikidata = field("qid")
                .map(|q| WikidataQid::parse(&q).map_err(|e| bad(e.to_string())))
                .transpose()?;
            Ok(Domain {
                slug,
                label,
                wikidata,
                parent: field("parent"),
            })
        })
        .collect()
}

/// Most levels of the stored domain hierarchy walked before the chain is taken as corrupt.
const MAX_DOMAIN_DEPTH: usize = 1000;

/// Refuses a cycle among the parents of `ds`, a domain that is its own parent included.
fn check_hierarchy(ds: &[Domain]) -> Result<(), StoreError> {
    let parent = |slug: &str| {
        ds.iter()
            .find(|d| d.slug == slug)
            .and_then(|d| d.parent.as_deref())
    };
    for d in ds {
        let mut chain = vec![d.slug.as_str()];
        while let Some(p) = chain.last().and_then(|s| parent(s)) {
            let looped = chain.contains(&p);
            chain.push(p);
            if looped {
                return invalid(format!("domains: cycle {}", chain.join(" -> ")));
            }
        }
    }
    Ok(())
}

/// A name as matched: lowercase, with runs of whitespace as one space and none at the ends.
pub(crate) fn norm(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Replaces the aliases of `e` with `aliases`, in order.
pub(super) fn write_aliases(
    tx: &Connection,
    e: &EntityId,
    aliases: &[String],
) -> Result<(), StoreError> {
    tx.execute("DELETE FROM entity_aliases WHERE entity = ?1", [&e.0])?;
    for (i, a) in aliases.iter().enumerate() {
        tx.execute(
            "INSERT INTO entity_aliases (entity, ord, alias, alias_norm) VALUES (?1, ?2, ?3, ?4)",
            params![e.0, i64::try_from(i).unwrap_or(i64::MAX), a, norm(a)],
        )?;
    }
    Ok(())
}

/// Whether an entity id is stored, and whether it was merged away.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Standing {
    Unknown,
    Live,
    Merged(String),
}

pub(super) fn standing(c: &Connection, id: &EntityId) -> Result<Standing, StoreError> {
    let row: Option<Option<String>> = c
        .query_row(
            "SELECT merged_into FROM entities WHERE id = ?1",
            [&id.0],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match row {
        None => Standing::Unknown,
        Some(None) => Standing::Live,
        Some(Some(into)) => Standing::Merged(into),
    })
}

/// The stored entity `id` that was not merged away.
pub(super) fn live_entity(c: &Connection, id: &EntityId) -> Result<Entity, StoreError> {
    match standing(c, id)? {
        Standing::Unknown => return Err(StoreError::NotFound(format!("entity {}", id.0))),
        Standing::Merged(into) => return invalid(format!("entity {}: merged into {into}", id.0)),
        Standing::Live => {}
    }
    load_entity(c, id)?.ok_or_else(|| StoreError::NotFound(format!("entity {}", id.0)))
}

/// Ids of the other entities of the kind of `e`, not merged away, that one of its names names.
fn namesakes(c: &Connection, e: &Entity) -> Result<Vec<String>, StoreError> {
    let mut st = c.prepare(
        "SELECT id FROM entities WHERE kind = ?1 AND id != ?2 AND merged_into IS NULL
           AND (name_norm = ?3 OR id IN (SELECT entity FROM entity_aliases WHERE alias_norm = ?3))",
    )?;
    let mut ids: Vec<String> = Vec::new();
    for n in std::iter::once(&e.name).chain(&e.aliases) {
        let found = st
            .query_map(params![e.kind.as_str(), e.id.0, norm(n)], |r| r.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        ids.extend(found);
    }
    crate::sort::sort(&mut ids);
    ids.dedup();
    Ok(ids)
}

/// The entities `attrs` names: the field, the id and the kind the field takes, any without one.
pub(super) fn refs(attrs: &Attrs) -> Vec<(&'static str, &EntityId, Option<EntityKind>)> {
    match attrs {
        Attrs::None | Attrs::Place(_) => Vec::new(),
        Attrs::Preference(p) => vec![
            ("holder", &p.holder, Some(EntityKind::Person)),
            ("object", &p.object, None),
        ],
        Attrs::Visit(v) => std::iter::once(("place", &v.place, Some(EntityKind::Place)))
            .chain(v.with.iter().map(|w| ("with", w, Some(EntityKind::Person))))
            .collect(),
    }
}

/// Refuses attributes of `e` that name a missing or merged entity or one of the wrong kind.
fn check_refs(c: &Connection, e: &Entity) -> Result<(), StoreError> {
    for (field, target, want) in refs(&e.attrs) {
        let row: Option<(String, Option<String>)> = c
            .query_row(
                "SELECT kind, merged_into FROM entities WHERE id = ?1",
                [&target.0],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let at = format!("entity {}: {field} {}", e.id.0, target.0);
        let Some((kind, merged)) = row else {
            return invalid(format!("{at} does not exist"));
        };
        if let Some(into) = merged {
            return invalid(format!("{at} was merged into {into}"));
        }
        let kind = EntityKind::parse(&kind)
            .ok_or_else(|| StoreError::Corrupt(format!("entity {}: kind", target.0)))?;
        if let Some(want) = want.filter(|w| *w != kind) {
            return invalid(format!("{at} is a {kind}, not a {want}"));
        }
    }
    Ok(())
}

pub(crate) fn load_entity(c: &Connection, id: &EntityId) -> Result<Option<Entity>, StoreError> {
    let row: Option<(String, String, Option<String>, Option<String>)> = c
        .query_row(
            "SELECT kind, name, domain, attrs FROM entities WHERE id = ?1",
            [&id.0],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((kind, name, domain, attrs)) = row else {
        return Ok(None);
    };
    let bad = |what: &str| StoreError::Corrupt(format!("entity {}: {what}", id.0));
    let kind = EntityKind::parse(&kind).ok_or_else(|| bad("kind"))?;
    let attrs = match attrs {
        None => Attrs::None,
        Some(s) => decode_attrs(&s).ok_or_else(|| bad("attrs"))?,
    };
    let aliases = c
        .prepare("SELECT alias FROM entity_aliases WHERE entity = ?1 ORDER BY ord")?
        .query_map([&id.0], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(Some(Entity {
        id: id.clone(),
        kind,
        name,
        aliases,
        domain,
        attrs,
    }))
}

pub(super) fn encode_attrs(a: &Attrs) -> Option<String> {
    let v = match a {
        Attrs::None => return None,
        Attrs::Place(p) => json!({
            "type": "place",
            "osm_id": p.osm_id,
            "lat_lon": p.lat_lon.map(|(a, b)| [a, b]),
        }),
        Attrs::Preference(p) => json!({
            "type": "preference",
            "holder": p.holder.0,
            "object": p.object.0,
            "polarity": match p.polarity { Polarity::Like => "like", Polarity::Dislike => "dislike" },
            "weight": p.weight,
            "hardness": match p.hardness { Hardness::Hard => "hard", Hardness::Soft => "soft" },
        }),
        Attrs::Visit(v) => json!({
            "type": "visit",
            "place": v.place.0,
            "at": v.at,
            "rating": v.rating,
            "with": v.with.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
        }),
    };
    Some(v.to_string())
}

pub(super) fn decode_attrs(s: &str) -> Option<Attrs> {
    let v: Value = serde_json::from_slice(s.as_bytes()).ok()?;
    let str_of = |k: &str| v.get(k)?.as_str().map(str::to_owned);
    match v.get("type")?.as_str()? {
        "place" => {
            let lat_lon = match v.get("lat_lon")? {
                Value::Null => None,
                Value::Array(a) if a.len() == 2 => Some((a[0].as_f64()?, a[1].as_f64()?)),
                _ => return None,
            };
            Some(Attrs::Place(PlaceAttrs {
                osm_id: str_of("osm_id"),
                lat_lon,
            }))
        }
        "preference" => {
            #[allow(clippy::cast_possible_truncation)]
            let weight = v.get("weight")?.as_f64()? as f32;
            Some(Attrs::Preference(PreferenceAttrs {
                holder: EntityId(str_of("holder")?),
                object: EntityId(str_of("object")?),
                polarity: match v.get("polarity")?.as_str()? {
                    "like" => Polarity::Like,
                    "dislike" => Polarity::Dislike,
                    _ => return None,
                },
                weight,
                hardness: match v.get("hardness")?.as_str()? {
                    "hard" => Hardness::Hard,
                    "soft" => Hardness::Soft,
                    _ => return None,
                },
            }))
        }
        "visit" => {
            let rating = match v.get("rating")? {
                Value::Null => None,
                r => Some(u8::try_from(r.as_u64()?).ok()?),
            };
            let with = v
                .get("with")?
                .as_array()?
                .iter()
                .map(|e| e.as_str().map(|s| EntityId(s.to_owned())))
                .collect::<Option<_>>()?;
            Some(Attrs::Visit(VisitAttrs {
                place: EntityId(str_of("place")?),
                at: v.get("at")?.as_i64()?,
                rating,
                with,
            }))
        }
        _ => None,
    }
}
