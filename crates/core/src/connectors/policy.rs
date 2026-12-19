//! Rights per caller (ADR-0191): the one table that tells the broker whether a caller may make
//! an operation of a grant, by the operation's tag.

use std::fmt;

use paseka_stash::connectors::Tag;

/// Who asks the broker for a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// A run nobody watches: a scheduled source pull, the goals run, the night gardener.
    Background,
    /// The assistant in a conversation with the owner.
    Assistant,
    /// A plugin, with the operations of its manifest the owner approved when enabling it.
    Plugin(Vec<String>),
}

impl fmt::Display for Caller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Background => "a background caller",
            Self::Assistant => "the assistant",
            Self::Plugin(_) => "a plugin",
        })
    }
}

/// The policy's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The broker sends the call.
    Allow,
    /// The broker refuses the call.
    Refuse,
    /// Only the owner's confirmation at the gate lets the call through.
    Gate,
}

/// What `caller` may do with the operation `name` of `tag`: a background caller reads only; the
/// assistant reads and writes the owner's own data, and acts outside only through the gate; a
/// plugin makes only the operations the owner approved for it.
pub fn decide(caller: &Caller, name: &str, tag: Tag) -> Decision {
    match (caller, tag) {
        (Caller::Plugin(approved), _) if approved.iter().any(|n| n == name) => Decision::Allow,
        (Caller::Plugin(_), _) | (Caller::Background, Tag::WriteSelf | Tag::ActExternal) => {
            Decision::Refuse
        }
        (Caller::Background | Caller::Assistant, Tag::Read)
        | (Caller::Assistant, Tag::WriteSelf) => Decision::Allow,
        (Caller::Assistant, Tag::ActExternal) => Decision::Gate,
    }
}

#[cfg(test)]
mod tests {
    use paseka_stash::connectors::{CONNECTORS, Check, Operation};

    use super::*;

    use Decision::{Allow, Gate, Refuse};

    /// Every operation the registry declares, the api sources' aside, and what each caller gets
    /// for it: background, assistant, a plugin that was approved it, a plugin that was not. The
    /// table is written out, not derived, so that a new or retagged operation fails here until
    /// its row is reviewed (ADR-0191 section 2, ADR-0194).
    const TABLE: &[(&str, Tag, [Decision; 4])] = &[
        (
            "gmail.messages.list",
            Tag::Read,
            [Allow, Allow, Allow, Refuse],
        ),
        (
            "gmail.messages.get",
            Tag::Read,
            [Allow, Allow, Allow, Refuse],
        ),
        (
            "gmail.labels.list",
            Tag::Read,
            [Allow, Allow, Allow, Refuse],
        ),
        (
            "gmail.messages.modify",
            Tag::WriteSelf,
            [Refuse, Allow, Allow, Refuse],
        ),
        (
            "gmail.drafts.create",
            Tag::WriteSelf,
            [Refuse, Allow, Allow, Refuse],
        ),
        (
            "gmail.labels.create",
            Tag::WriteSelf,
            [Refuse, Allow, Allow, Refuse],
        ),
        (
            "gmail.messages.send",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "gmail.drafts.send",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "gmail.messages.trash",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "gmail.messages.delete",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "gmail.labels.delete",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "calendar.calendarList.list",
            Tag::Read,
            [Allow, Allow, Allow, Refuse],
        ),
        (
            "calendar.events.list",
            Tag::Read,
            [Allow, Allow, Allow, Refuse],
        ),
        (
            "calendar.events.get",
            Tag::Read,
            [Allow, Allow, Allow, Refuse],
        ),
        (
            "calendar.events.insert",
            Tag::WriteSelf,
            [Refuse, Allow, Allow, Refuse],
        ),
        (
            "calendar.events.patch",
            Tag::WriteSelf,
            [Refuse, Allow, Allow, Refuse],
        ),
        (
            "calendar.events.invite",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "calendar.events.notify",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "calendar.events.move",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
        (
            "calendar.events.delete",
            Tag::ActExternal,
            [Refuse, Gate, Allow, Refuse],
        ),
    ];

    /// Every operation of every OAuth entry of the registry.
    fn registry() -> Vec<&'static Operation> {
        CONNECTORS
            .iter()
            .filter_map(|c| match &c.check {
                Check::OAuth(oauth) => Some(oauth.services),
                Check::Header(_) => None,
            })
            .flatten()
            .flat_map(|s| s.operations)
            .collect()
    }

    #[test]
    fn the_table_covers_every_declared_operation_with_its_tag() {
        let declared: Vec<(&str, Tag)> = registry().iter().map(|op| (op.name, op.tag)).collect();
        let written: Vec<(&str, Tag)> = TABLE.iter().map(|(name, tag, _)| (*name, *tag)).collect();
        for row in &declared {
            assert!(written.contains(row), "no row for {row:?}");
        }
        for row in &written {
            assert!(declared.contains(row), "the registry declares no {row:?}");
        }
    }

    #[test]
    fn each_caller_gets_its_answer_for_every_operation() {
        let others: Vec<String> = TABLE.iter().map(|(name, ..)| (*name).to_owned()).collect();
        for (name, tag, [background, assistant, approved, unapproved]) in TABLE {
            let mut not_it = others.clone();
            not_it.retain(|n| n.as_str() != *name);
            let cases = [
                (Caller::Background, *background),
                (Caller::Assistant, *assistant),
                (Caller::Plugin(vec![(*name).to_owned()]), *approved),
                (Caller::Plugin(not_it), *unapproved),
                (Caller::Plugin(Vec::new()), Refuse),
            ];
            for (caller, want) in cases {
                assert_eq!(decide(&caller, name, *tag), want, "{caller} {name}");
            }
        }
    }

    #[test]
    fn a_plugin_verdict_follows_the_name_not_the_tag() {
        let plugin = Caller::Plugin(vec!["gmail.messages.send".to_owned()]);
        assert_eq!(
            decide(&plugin, "gmail.messages.send", Tag::ActExternal),
            Allow
        );
        assert_eq!(decide(&plugin, "gmail.messages.list", Tag::Read), Refuse);
        assert_eq!(
            decide(&plugin, "gmail.messages.sen", Tag::ActExternal),
            Refuse
        );
    }

    #[test]
    fn the_gate_is_never_an_allow() {
        for (name, tag, _) in TABLE {
            if *tag == Tag::ActExternal {
                assert_ne!(decide(&Caller::Assistant, name, *tag), Allow, "{name}");
                assert_eq!(decide(&Caller::Background, name, *tag), Refuse, "{name}");
            }
        }
    }
}
