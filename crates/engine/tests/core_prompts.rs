//! The core's prompts in the store beside the journal (ADR-0138), through the built
//! `paseka-engine run` on the fake gateway: the seed in force gives the prompt the code built
//! before, an owner edit reaches the next new session only, an agent's proposal made with
//! `core_prompt_propose` stays out until the owner confirms it, a new seed keeps an owner
//! edit and flags it, the background-work flow follows `engine.language` and comes only with the
//! hive, and the memory guidance follows `engine.language`, sends facts the owner asks to remember
//! to the garden (ADR-0161) and names no tool that writes a skill.

#![allow(missing_docs, clippy::unwrap_used)]

mod c6_wire;
mod fake_gateway;
mod fake_mcp;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use fake_gateway::{Answer, FakeGateway, Scratch, call, request, text_step, tool_step, turns};
use fake_mcp::{FakeMcp, Spec};
use paseka_contracts::config::Language;
use paseka_engine::prompt::core::{BACKGROUND_WORK, Core, MEMORY_GUIDANCE, OWNER_CHANNEL, Offered};
use paseka_engine::prompt::store::{self, Seed, Store};
use paseka_engine::wire::c6::{
    CorePromptHistory, CorePromptKind, CorePrompts, PromptAuthor, PromptStatus,
};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_paseka-engine");

/// The engine in `dir` with nothing of the caller's environment but `PATH`.
fn engine(dir: &Path, config: &Path) -> Command {
    let mut command = Command::new(BIN);
    command
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("PASEKA_CONFIG", config);
    command
}

/// A config of the fake gateway `fake`, the journal `dir/journal.sqlite3`, a synthetic brain in
/// `dir/brain` and `extra` appended.
fn config(fake: &FakeGateway, dir: &Path, extra: &str) -> PathBuf {
    let brain = dir.join("brain");
    fs::create_dir_all(&brain).unwrap();
    fs::write(brain.join("SOUL.md"), "You are the test assistant.\n").unwrap();
    fs::write(brain.join("MEMORY.md"), "Notes live in the test brain.\n").unwrap();
    fs::write(brain.join("USER.md"), "The tester prefers short answers.\n").unwrap();
    let text = format!(
        "[qb]\nsocket = \"{}\"\n\n[engine]\njournal = \"{}\"\nsoul_file = \"{}\"\n\
         memory_file = \"{}\"\nuser_file = \"{}\"\nskills_dir = \"{}\"\n\
         max_steps = 8\nterminal_output = \"{}\"\n{extra}",
        fake.socket().display(),
        dir.join("journal.sqlite3").display(),
        brain.join("SOUL.md").display(),
        brain.join("MEMORY.md").display(),
        brain.join("USER.md").display(),
        brain.join("skills").display(),
        dir.join("terminal-output").display(),
    );
    let path = dir.join("paseka.toml");
    fs::write(&path, text).unwrap();
    path
}

/// One turn of session `chat`, a new session with `new`; it must end with exit 0.
fn run(dir: &Path, config: &Path, prompt: &str, new: bool) {
    let mut command = engine(dir, config);
    command.args([
        "run",
        "--session",
        "chat",
        "--route",
        "main",
        "--prompt",
        prompt,
    ]);
    if new {
        command.arg("--new");
    }
    let out = command.output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The system prompts of the turn requests `fake` got, in order.
fn systems(fake: &FakeGateway) -> Vec<String> {
    turns(fake)
        .iter()
        .map(|body| request(body).system.unwrap())
        .collect()
}

/// `prompt` up to its `Conversation started:` line, the part that does not move with the clock.
fn fixed(prompt: &str) -> &str {
    prompt
        .split("Conversation started:")
        .next()
        .unwrap_or(prompt)
}

/// The seeds the engine computes for a config without `engine.core` settings, the web tools
/// and the hive: the background-work flow is left out of the prompt.
fn shipped() -> Vec<Seed> {
    Seed::of(
        Core::defaults(None, Offered::default(), Language::En)
            .items
            .into_iter()
            .map(|item| {
                let enabled = item.id != BACKGROUND_WORK;
                (item, enabled)
            })
            .collect(),
    )
}

fn shipped_text(id: &str) -> String {
    Core::defaults(None, Offered::default(), Language::En)
        .text(id)
        .unwrap()
        .to_owned()
}

#[test]
fn an_owner_edit_in_the_store_reaches_the_prompt_of_the_next_new_session_only() {
    let fake = FakeGateway::start(vec![text_step("one"), text_step("two"), text_step("three")]);
    let dir = Scratch::new();
    let config = config(&fake, &dir.0, "");

    run(&dir.0, &config, "first", false);
    let path = store::beside(&dir.0.join("journal.sqlite3"));
    assert!(path.exists(), "the store is made beside the journal");
    let mut prompts = Store::open(&path).unwrap();
    let seeds = shipped();
    let listed = prompts.list(&seeds, 1).unwrap();
    assert_eq!(listed.len(), 12);
    assert!(
        listed
            .iter()
            .all(|p| p.author == PromptAuthor::Seed && p.version == 1)
    );
    let search = shipped_text("search");
    let first = systems(&fake).remove(0);
    for id in Core::ids() {
        // The goal nudges' texts frame an owner turn's `<goals-today>` block, never the prompt,
        // and the background-work flow comes only with the hive, which this config lacks.
        let in_prompt =
            !paseka_engine::prompt::core::TURN_ONLY.contains(&id) && id != BACKGROUND_WORK;
        assert_eq!(
            first.contains(&shipped_text(id)),
            in_prompt,
            "{id} is in the prompt: {in_prompt}"
        );
    }

    let edited = "Search and retrieval: look in the notes first, then on the web.";
    prompts.set(&seeds, "search", edited, 2).unwrap();
    run(&dir.0, &config, "second", false);
    run(&dir.0, &config, "third", true);

    let sent = systems(&fake);
    assert_eq!(sent[1], sent[0], "a running session keeps its prompt");
    assert!(!sent[1].contains(edited));
    assert_eq!(
        fixed(&sent[2]),
        fixed(&sent[0]).replacen(&search, edited, 1),
        "the edit is the one difference"
    );
}

#[test]
fn an_agent_proposal_stays_out_of_the_prompt_until_the_owner_confirms_it() {
    let proposed = "Terminal and files: read a file before you change it.";
    let fake = FakeGateway::start(vec![
        tool_step(vec![call(
            "c1",
            "core_prompt_propose",
            json!({"id": "terminal_and_files", "text": proposed, "reason": "shorter"}),
        )]),
        text_step("proposed"),
        text_step("still the old one"),
        text_step("now the new one"),
    ]);
    let dir = Scratch::new();
    let config = config(&fake, &dir.0, "");

    run(&dir.0, &config, "make the terminal rule shorter", false);
    let result = request(&turns(&fake)[1]).messages[2].content[0]
        .content
        .clone()
        .unwrap();
    assert!(result.contains("\"status\": \"pending\""), "{result}");
    assert!(result.contains("\"version\": 2"), "{result}");

    run(&dir.0, &config, "again", true);
    let sent = systems(&fake);
    assert!(
        !sent[2].contains(proposed),
        "a pending proposal is not in force"
    );
    assert_eq!(fixed(&sent[2]), fixed(&sent[0]));

    let mut prompts = Store::open(&store::beside(&dir.0.join("journal.sqlite3"))).unwrap();
    let decided = prompts
        .decide(&shipped(), "terminal_and_files", 2, true, 3)
        .unwrap();
    assert_eq!(decided.prompt.author, PromptAuthor::Agent);
    run(&dir.0, &config, "and now", true);
    let sent = systems(&fake);
    assert_eq!(
        fixed(&sent[3]),
        fixed(&sent[0]).replacen(&shipped_text("terminal_and_files"), proposed, 1)
    );
}

#[test]
fn a_new_seed_keeps_an_owner_edit_flagged_and_replaces_an_untouched_seed() {
    let fake = FakeGateway::start(vec![text_step("one"), text_step("two")]);
    let dir = Scratch::new();
    let search = dir.0.join("search.md");
    let promises = dir.0.join("promises.md");
    fs::write(&search, "Search the notes.\n").unwrap();
    fs::write(&promises, "Promise only what is filed.\n").unwrap();
    let config = config(
        &fake,
        &dir.0,
        &format!(
            "\n[engine.core.search]\nfile = \"{}\"\n\n[engine.core.no_unfiled_promises]\nfile = \"{}\"\n",
            search.display(),
            promises.display()
        ),
    );
    run(&dir.0, &config, "first", false);
    let seeds = |search: &str, promises: &str| {
        let mut seeds = shipped();
        for seed in &mut seeds {
            match seed.id {
                "search" => search.clone_into(&mut seed.text),
                "no_unfiled_promises" => promises.clone_into(&mut seed.text),
                _ => {}
            }
        }
        seeds
    };
    let mut prompts = Store::open(&store::beside(&dir.0.join("journal.sqlite3"))).unwrap();
    prompts
        .set(
            &seeds("Search the notes.", "Promise only what is filed."),
            "search",
            "Mine: search the notes and the web.",
            2,
        )
        .unwrap();

    fs::write(&search, "Search the notes, then the web.\n").unwrap();
    fs::write(&promises, "Promise nothing unfiled.\n").unwrap();
    run(&dir.0, &config, "second", true);
    let sent = systems(&fake);
    assert!(sent[1].contains("Mine: search the notes and the web."));
    assert!(!sent[1].contains("Search the notes, then the web."));
    assert!(sent[1].contains("Promise nothing unfiled."));
    assert!(!sent[1].contains("Promise only what is filed."));

    let now = seeds(
        "Search the notes, then the web.",
        "Promise nothing unfiled.",
    );
    let listed = prompts.list(&now, 3).unwrap();
    let search = listed.iter().find(|p| p.id == "search").unwrap();
    assert!(search.against_older_seed);
    assert_eq!(search.seed_text, "Search the notes, then the web.");
    let promises = listed
        .iter()
        .find(|p| p.id == "no_unfiled_promises")
        .unwrap();
    assert!(!promises.against_older_seed);
    assert_eq!(promises.author, PromptAuthor::Seed);
    assert_eq!(promises.version, 2);
}

#[test]
fn the_c6_methods_list_edit_decide_and_restore_the_core_prompts() {
    let (_fake, dir, engine) = c6_wire::setup(vec![]);
    let socket = &engine.socket;
    let history = |method: &str, body: serde_json::Value| -> CorePromptHistory {
        serde_json::from_slice(c6_wire::ok(&c6_wire::post(socket, method, &body))).unwrap()
    };
    let status =
        |method: &str, body: serde_json::Value| c6_wire::post(socket, method, &body).status;

    let list: CorePrompts = serde_json::from_slice(c6_wire::ok(&c6_wire::post(
        socket,
        "core_prompts",
        &json!({}),
    )))
    .unwrap();
    let ids: Vec<&str> = list.prompts.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, Core::ids());
    assert!(dir.path(store::FILE_NAME).exists());
    assert_eq!(list.prompts[3].text, shipped_text("search"));

    let set = history(
        "core_prompt_set",
        json!({"id": "search", "text": " Mine.\n"}),
    );
    assert_eq!((set.prompt.text.as_str(), set.prompt.version), ("Mine.", 2));
    assert_eq!(set.prompt.author, PromptAuthor::Owner);
    assert_eq!(set.versions.len(), 2);

    let proposed = Store::open(&dir.path(store::FILE_NAME))
        .unwrap()
        .propose(&shipped(), "search", "Agent's text.", "shorter", 5)
        .unwrap();
    let pending = history("core_prompt", json!({"id": "search"}));
    assert_eq!(pending.prompt.pending.len(), 1);
    assert_eq!(pending.prompt.text, "Mine.");
    let rejected = history(
        "core_prompt_decide",
        json!({"id": "search", "version": proposed, "confirm": false}),
    );
    assert_eq!(rejected.versions[0].status, PromptStatus::Rejected);
    assert_eq!(rejected.prompt.text, "Mine.");
    assert_eq!(
        status(
            "core_prompt_decide",
            json!({"id": "search", "version": proposed, "confirm": true})
        ),
        400
    );

    let back = history("core_prompt_restore", json!({"id": "search"}));
    assert_eq!(back.prompt.text, shipped_text("search"));
    assert_eq!(back.prompt.author, PromptAuthor::Seed);
    let again = history("core_prompt_restore", json!({"id": "search", "version": 2}));
    assert_eq!(again.prompt.text, "Mine.");
    assert_eq!(again.versions[0].restored_from, Some(2));

    assert_eq!(status("core_prompt", json!({"id": "no_such_prompt"})), 404);
    assert_eq!(
        status("core_prompt_set", json!({"id": "search", "text": " \n "})),
        400
    );
    assert_eq!(
        status("core_prompt_set", json!({"id": "Search", "text": "x"})),
        400
    );
    assert_eq!(
        status("core_prompt_restore", json!({"id": "search", "version": 0})),
        400
    );
    assert_eq!(status("core_prompts", json!({"id": "search"})), 400);
}

/// `serve` on a fake gateway with `script` and `engine.language` set to `language`.
fn serve_in(language: &str, script: Vec<Answer>) -> (FakeGateway, Scratch, c6_wire::Engine) {
    serve_with(language, None, script)
}

/// `serve` on a fake gateway with `script`, `engine.language` set to `language` and `hive` as its
/// MCP server `hive` when given.
fn serve_with(
    language: &str,
    hive: Option<&FakeMcp>,
    script: Vec<Answer>,
) -> (FakeGateway, Scratch, c6_wire::Engine) {
    let fake = FakeGateway::start(script);
    let dir = Scratch::new();
    let config = c6_wire::config(&dir.0, fake.socket(), &dir.path("c6.sock"));
    let mut text = fs::read_to_string(&config).unwrap();
    writeln!(text, "language = \"{language}\"").unwrap();
    if let Some(hive) = hive {
        writeln!(
            text,
            "mcp_servers = \"hive\"\n\n[engine.mcp.hive]\nurl = \"{}\"",
            hive.url()
        )
        .unwrap();
    }
    fs::write(&config, text).unwrap();
    let engine = c6_wire::start(&dir.0, &config);
    (fake, dir, engine)
}

/// A hive that lists no tools.
fn hive() -> FakeMcp {
    let mut spec = Spec::new(Vec::new());
    spec.capabilities = json!({"tools": {}});
    FakeMcp::start(spec)
}

/// The shipped background-work flow in `language`.
fn flow(language: Language) -> String {
    Core::defaults(None, Offered::default(), language)
        .text(BACKGROUND_WORK)
        .unwrap()
        .to_owned()
}

fn cyrillic(text: &str) -> bool {
    text.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c))
}

#[test]
fn an_owner_turn_carries_the_background_work_flow_in_the_install_language() {
    for (name, language, other) in [
        ("en", Language::En, Language::Ru),
        ("ru", Language::Ru, Language::En),
    ] {
        let hive = hive();
        let (fake, _dir, engine) = serve_with(name, Some(&hive), vec![text_step("Done.")]);
        let turn = c6_wire::prompt(&engine.socket, c6_wire::OWNER, "Count the stars.");
        c6_wire::ended(&engine.socket, c6_wire::OWNER, &turn);
        let system = systems(&fake).remove(0);
        assert!(system.contains(&flow(language)), "{name}: {system}");
        assert!(!system.contains(&flow(other)), "{name}: {system}");
        assert_eq!(cyrillic(&flow(language)), language == Language::Ru);
    }
}

#[test]
fn every_owner_turn_carries_the_owner_channel_rules_in_the_install_language() {
    for (name, language, other) in [
        ("en", Language::En, Language::Ru),
        ("ru", Language::Ru, Language::En),
    ] {
        let rules = |language| {
            Core::defaults(None, Offered::default(), language)
                .text(OWNER_CHANNEL)
                .unwrap()
                .to_owned()
        };
        let (fake, _dir, engine) = serve_in(name, vec![text_step("Done.")]);
        let turn = c6_wire::prompt(&engine.socket, c6_wire::OWNER, "Thanks!");
        c6_wire::ended(&engine.socket, c6_wire::OWNER, &turn);
        let system = systems(&fake).remove(0);
        assert!(system.contains(&rules(language)), "{name}: {system}");
        assert!(!system.contains(&rules(other)), "{name}: {system}");
        assert_eq!(cyrillic(&rules(language)), language == Language::Ru);
        for word in ["NO_REPLY", "/secret"] {
            assert!(rules(language).contains(word), "{name}: {word}");
        }
        assert!(
            rules(language).lines().count() <= 8,
            "{name}: a heading and at most seven lines"
        );
    }
}

#[test]
fn without_the_hive_the_prompt_names_no_hive_card_and_lists_the_flow_as_off() {
    for (name, language) in [("en", Language::En), ("ru", Language::Ru)] {
        let (fake, _dir, engine) = serve_in(name, vec![text_step("Done.")]);
        let turn = c6_wire::prompt(&engine.socket, c6_wire::OWNER, "Count the stars.");
        c6_wire::ended(&engine.socket, c6_wire::OWNER, &turn);
        let system = systems(&fake).remove(0);
        assert!(!system.contains(&flow(language)), "{name}: {system}");
        assert!(!system.contains("hive_create"), "{name}: {system}");
        let list: CorePrompts = serde_json::from_slice(c6_wire::ok(&c6_wire::post(
            &engine.socket,
            "core_prompts",
            &json!({}),
        )))
        .unwrap();
        let listed = list
            .prompts
            .iter()
            .find(|p| p.id == BACKGROUND_WORK)
            .unwrap();
        assert!(!listed.enabled, "{name}");
        assert_eq!(listed.text, flow(language), "{name}");
    }
}

#[test]
fn the_background_work_prompt_is_listed_edited_and_restored_to_the_install_language_seed() {
    let (_fake, _dir, engine) = serve_in("ru", vec![]);
    let socket = &engine.socket;
    let history = |method: &str, body: serde_json::Value| -> CorePromptHistory {
        serde_json::from_slice(c6_wire::ok(&c6_wire::post(socket, method, &body))).unwrap()
    };
    let seed = flow(Language::Ru);

    let list: CorePrompts = serde_json::from_slice(c6_wire::ok(&c6_wire::post(
        socket,
        "core_prompts",
        &json!({}),
    )))
    .unwrap();
    let listed = list
        .prompts
        .iter()
        .find(|p| p.id == BACKGROUND_WORK)
        .unwrap();
    assert_eq!(listed.kind, CorePromptKind::Guidance);
    assert_eq!((&listed.text, &listed.seed_text), (&seed, &seed));
    assert_eq!(listed.author, PromptAuthor::Seed);

    let edited = "A big task goes to a card at once.";
    let set = history(
        "core_prompt_set",
        json!({"id": BACKGROUND_WORK, "text": edited}),
    );
    assert_eq!(set.prompt.text, edited);
    assert_eq!(set.prompt.author, PromptAuthor::Owner);

    let back = history("core_prompt_restore", json!({"id": BACKGROUND_WORK}));
    assert_eq!(back.prompt.text, seed);
    assert_eq!(back.prompt.author, PromptAuthor::Seed);
}

/// The shipped memory guidance in `language`.
fn memory_guidance(language: Language) -> String {
    Core::defaults(None, Offered::default(), language)
        .text(MEMORY_GUIDANCE)
        .unwrap()
        .to_owned()
}

/// The guidance of the release before ADR-0161 opened with this line and sent durable facts,
/// personal ones included, to the memory tool.
const OLD_MEMORY_GUIDANCE: &str = "You have persistent memory across sessions. Save durable \
facts using the memory tool: user preferences, environment details, tool quirks, and stable \
conventions.";

#[test]
fn the_memory_guidance_sends_remembered_facts_to_the_garden_in_both_languages() {
    let en = memory_guidance(Language::En);
    assert!(!cyrillic(&en));
    assert!(
        en.contains("propose it at once with garden_propose"),
        "{en}"
    );
    assert!(
        en.contains("Do not put such facts into MEMORY.md or USER.md"),
        "{en}"
    );
    assert!(
        en.contains("holds only short working agreements about how you behave"),
        "{en}"
    );
    assert!(en.contains("Without the garden_propose tool"), "{en}");
    assert!(
        !en.contains("Save durable facts using the memory tool"),
        "{en}"
    );
    // The engine has no tool that writes a skill, so neither text sends the model to one.
    assert!(!en.contains("skill tool"), "{en}");
    let ru = memory_guidance(Language::Ru);
    assert!(cyrillic(&ru));
    assert!(
        ru.contains("garden_propose") && ru.contains("source_ref"),
        "{ru}"
    );
    assert!(ru.contains("MEMORY.md") && ru.contains("USER.md"), "{ru}");
    assert!(!ru.contains("skill"), "{ru}");
    // The garden comes before the memory stores, and the memory tool only after both.
    let garden = ru.find("garden_propose").unwrap();
    assert!(garden < ru.find("MEMORY.md").unwrap(), "{ru}");
    assert_ne!(en, ru);
    for (name, language, other) in [
        ("en", Language::En, Language::Ru),
        ("ru", Language::Ru, Language::En),
    ] {
        let (fake, _dir, engine) = serve_in(name, vec![text_step("Done.")]);
        let turn = c6_wire::prompt(&engine.socket, c6_wire::OWNER, "Remember my dentist.");
        c6_wire::ended(&engine.socket, c6_wire::OWNER, &turn);
        let system = systems(&fake).remove(0);
        assert!(
            system.contains(&memory_guidance(language)),
            "{name}: {system}"
        );
        assert!(
            !system.contains(&memory_guidance(other)),
            "{name}: {system}"
        );
    }
}

#[test]
fn a_host_on_the_old_memory_seed_gets_the_new_one_and_an_owner_edit_stays() {
    let old = || {
        let mut seeds = shipped();
        for seed in &mut seeds {
            if seed.id == MEMORY_GUIDANCE {
                OLD_MEMORY_GUIDANCE.clone_into(&mut seed.text);
            }
        }
        seeds
    };
    let core = Core::defaults(None, Offered::default(), Language::En);
    let dir = Scratch::new();

    let mut untouched = Store::open(&dir.path("untouched.sqlite3")).unwrap();
    untouched.sync(&old(), 1).unwrap();
    let applied = untouched.apply(&shipped(), &core, 2).unwrap();
    assert_eq!(
        applied.text(MEMORY_GUIDANCE).unwrap(),
        memory_guidance(Language::En)
    );

    let mut edited = Store::open(&dir.path("edited.sqlite3")).unwrap();
    edited
        .set(
            &old(),
            MEMORY_GUIDANCE,
            "Mine: keep everything in MEMORY.md.",
            1,
        )
        .unwrap();
    let applied = edited.apply(&shipped(), &core, 2).unwrap();
    assert_eq!(
        applied.text(MEMORY_GUIDANCE).unwrap(),
        "Mine: keep everything in MEMORY.md."
    );
}
