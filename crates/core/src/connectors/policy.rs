//! Rights per caller (ADR-0191): the one table that tells the broker whether a caller may make
//! an operation of a grant, by the operation's tag.

use std::fmt;

use paseka_stash::connectors::{Operation, Tag};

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

/// What `caller` may do with `operation`: a background caller reads only; the assistant reads and
/// writes the owner's own data, and acts outside only through the gate; a plugin makes only the
/// operations the owner approved for it.
pub fn decide(caller: &Caller, operation: &Operation) -> Decision {
    match (caller, operation.tag) {
        (Caller::Plugin(approved), _) if approved.iter().any(|name| name == operation.name) => {
            Decision::Allow
        }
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
    use paseka_stash::connectors::{Check, find};

    use super::*;

    /// Every operation of the registry's `google` grant.
    fn google() -> Vec<&'static Operation> {
        let Check::OAuth(oauth) = &find("google").expect("google").check else {
            panic!("google is a grant");
        };
        oauth.services.iter().flat_map(|s| s.operations).collect()
    }

    fn by(tag: Tag) -> &'static Operation {
        google()
            .into_iter()
            .find(|op| op.tag == tag)
            .expect("an operation of the tag")
    }

    fn named(name: &str) -> &'static Operation {
        google()
            .into_iter()
            .find(|op| op.name == name)
            .expect("an operation of the name")
    }

    #[test]
    fn each_caller_gets_its_answer_for_each_tag() {
        let (list, send) = (named("gmail.messages.list"), named("gmail.messages.send"));
        let plugin = Caller::Plugin(vec![list.name.to_owned(), send.name.to_owned()]);
        let cases = [
            (Caller::Background, by(Tag::Read), Decision::Allow),
            (Caller::Background, by(Tag::WriteSelf), Decision::Refuse),
            (Caller::Background, by(Tag::ActExternal), Decision::Refuse),
            (Caller::Assistant, by(Tag::Read), Decision::Allow),
            (Caller::Assistant, by(Tag::WriteSelf), Decision::Allow),
            (Caller::Assistant, by(Tag::ActExternal), Decision::Gate),
            (plugin.clone(), list, Decision::Allow),
            (plugin.clone(), send, Decision::Allow),
            (plugin, by(Tag::WriteSelf), Decision::Refuse),
            (Caller::Plugin(Vec::new()), by(Tag::Read), Decision::Refuse),
        ];
        for (caller, operation, want) in cases {
            assert_eq!(
                decide(&caller, operation),
                want,
                "{caller} {}",
                operation.name
            );
        }
    }
}
