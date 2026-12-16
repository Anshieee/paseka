//! The catalog of the plugins the owner can turn on (ADR-0129, amendment of 2026-12-06), an
//! owner-designed addition, not a port: the installed product and connector plugins that are off
//! and that the owner did not decline, each with its title and the first sentence of its
//! summary, under the lines that tell the agent when to offer them. It is the part of a session's
//! system prompt before the garden's core profile block, read again from the plugin host at the
//! start of each top-level owner turn and stored with the session only when it changed, as that
//! block is; a plugin turned on or declined leaves it at the owner's next turn.

use paseka_contracts::generated::c12::PluginClass;
use paseka_contracts::plugin_client::PluginEntry;

/// The catalog's first line, which also marks it in a stored prompt.
const HEADER: &str = "# Plugins you can turn on";

/// The line before the plugins.
const INTRO: &str = "These plugins are installed on this host but off, so their tools are \
    not yours yet:";

/// The lines after the plugins: when to offer them and how to record the owner's answer.
const RULES: &str = "Offer them once, in a short line, while you get to know the owner (not \
    again when the conversation shows you already did), and after that only when the owner asks \
    for something one of them does. When the owner asks for something one of them does, offer \
    to turn it on first, in your reply, before anything else, and do not keep it in memory or \
    the garden instead: after the owner's yes, do it with the plugin's tools. Turn one on with \
    plugin_enable only after the owner said yes \
    in this chat; its tools reach you from the owner's next message. When the owner says no to \
    one, call plugin_disable with its name, so that it is never offered again.";

/// Most characters of a plugin's line after its title.
const MAX_SUMMARY_CHARS: usize = 300;

/// The catalog of `entries`: the header, one line per plugin that is off, not declined and not a
/// developer's, and the rules; empty when no plugin is left to offer.
pub fn catalog(entries: &[PluginEntry]) -> String {
    let lines: Vec<String> = entries
        .iter()
        .filter(|e| !e.enabled && e.declined != Some(true) && e.class != PluginClass::Developer)
        .map(|e| format!("- {} ({}): {}", e.name, e.title, first_sentence(&e.summary)))
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!("{HEADER}\n{INTRO}\n{}\n{RULES}", lines.join("\n"))
}

/// `prompt` with its catalog, the last part of the prompt without the core profile block,
/// replaced by `catalog`: removed when `catalog` is empty, appended after a blank line when the
/// prompt has none.
pub fn with_catalog(prompt: &str, catalog: &str) -> String {
    let marker = format!("\n\n{HEADER}\n");
    let base = prompt
        .rfind(&marker)
        .map_or(prompt, |at| &prompt[..at])
        .trim_end();
    match (base.is_empty(), catalog.is_empty()) {
        (_, true) => base.to_owned(),
        (true, false) => catalog.to_owned(),
        (false, false) => format!("{base}\n\n{catalog}"),
    }
}

/// The first sentence of `text` on one line, cut to [`MAX_SUMMARY_CHARS`] characters with `…`.
fn first_sentence(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let end = [". ", "! ", "? "]
        .iter()
        .filter_map(|stop| text.find(stop).map(|at| at + 1))
        .min()
        .unwrap_or(text.len());
    let sentence = &text[..end];
    match sentence.char_indices().nth(MAX_SUMMARY_CHARS) {
        Some((cut, _)) => format!("{}…", sentence[..cut].trim_end()),
        None => sentence.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, class: PluginClass, enabled: bool, declined: bool) -> PluginEntry {
        PluginEntry {
            name: name.to_owned(),
            version: "0.1.0".to_owned(),
            class,
            enabled,
            title: format!("Example {name}"),
            summary: format!("Keeps a fictional {name} journal. Shows the totals of a day."),
            has_program: true,
            tabs: Vec::new(),
            settings_count: 0,
            reads: Vec::new(),
            writes: Vec::new(),
            type_hints: None,
            declined: declined.then_some(true),
            refused: None,
        }
    }

    #[test]
    fn the_catalog_lists_only_plugins_that_are_off_and_not_declined() {
        let entries = [
            entry("ledger", PluginClass::Product, false, false),
            entry("moves", PluginClass::Product, true, false),
            entry("pantry", PluginClass::Product, false, true),
            entry("watch", PluginClass::Connector, false, false),
            entry("fake", PluginClass::Developer, false, false),
        ];
        let text = catalog(&entries);
        assert!(text.starts_with("# Plugins you can turn on\n"), "{text}");
        assert!(
            text.contains("\n- ledger (Example ledger): Keeps a fictional ledger journal.\n"),
            "one line per plugin, its summary's first sentence: {text}"
        );
        assert!(text.contains("\n- watch (Example watch): "), "{text}");
        for absent in ["moves", "pantry", "fake", "Shows the totals"] {
            assert!(!text.contains(absent), "{absent}: {text}");
        }
        assert!(text.contains("only after the owner said yes"), "{text}");
        assert!(text.contains("offer to turn it on first"), "{text}");
        assert!(text.contains("call plugin_disable"), "{text}");
        assert_eq!(catalog(&entries[1..3]), "", "nothing left to offer");
    }

    #[test]
    fn the_catalog_replaces_the_last_one_and_leaves_the_rest() {
        let one = catalog(&[entry("ledger", PluginClass::Product, false, false)]);
        let two = catalog(&[
            entry("ledger", PluginClass::Product, false, false),
            entry("watch", PluginClass::Connector, false, false),
        ]);
        let base = "You are the test assistant.\n\nConversation started: Monday";
        let first = with_catalog(base, &two);
        assert_eq!(first, format!("{base}\n\n{two}"));
        assert_eq!(with_catalog(&first, &one), format!("{base}\n\n{one}"));
        assert_eq!(with_catalog(&first, ""), base);
        assert_eq!(with_catalog(base, ""), base);
        assert_eq!(with_catalog("", &one), one);
    }

    #[test]
    fn a_summary_is_cut_to_its_first_sentence_and_the_limit() {
        assert_eq!(first_sentence("One  line.\nTwo."), "One line.");
        assert_eq!(first_sentence("No stop at all"), "No stop at all");
        assert_eq!(first_sentence("Why? Because."), "Why?");
        let long = format!("{}.", "word ".repeat(100));
        let cut = first_sentence(&long);
        assert!(cut.ends_with('…'), "{cut}");
        assert!(cut.chars().count() <= MAX_SUMMARY_CHARS + 1, "{cut}");
    }
}
