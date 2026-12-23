//! The system prompt: the whole render of a synthetic brain, skills directory and repository
//! against its golden file, the core tier with its overrides and its token ceiling, the texts
//! about an optional tool only with that tool, the skills index switched on, without a directory
//! and over files of any encoding, line break and length, the bot name line, the memory blocks
//! over their limits, the cut of a long SOUL.md, the zone of the `Conversation started` line and
//! the reuse of a stored prompt.

#![allow(missing_docs, clippy::unwrap_used)]

mod fake_gateway;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use fake_gateway::{Scratch, copy_tree};
use paseka_civil::Zone;
use paseka_contracts::config::Language;
use paseka_engine::compress::estimate_tokens_rough;
use paseka_engine::config::Config;
use paseka_engine::prompt::core::{BACKGROUND_WORK, Core, Kind, Offered};
use paseka_engine::prompt::{self, Brain, CONTEXT_FILE_MAX_CHARS, Error, Host};
use paseka_engine::skills::Skills;

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/prompt");
const SKILLS_FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/skills");
/// Thursday, 2026-01-01 12:00:00 UTC.
const WINTER: i64 = 1_767_268_800;
/// Wednesday, 2026-07-01 12:00:00 UTC.
const SUMMER: i64 = 1_782_907_200;
/// Every optional tool the prompt can name: the web tools, the hive and `skill_manage`.
const ALL: Offered = Offered {
    web: true,
    hive: true,
    skills: true,
};

/// A `TZif` file of zone `name` under `dir` without transitions: one local time type of
/// `offset` and `abbrev`, then the POSIX rule `footer`.
fn zone_file(dir: &Path, name: &str, offset: i32, abbrev: &str, footer: &str) {
    let header = |out: &mut Vec<u8>| {
        out.extend_from_slice(b"TZif2");
        out.extend_from_slice(&[0; 15]);
        let chars = u32::try_from(abbrev.len() + 1).unwrap();
        for count in [0u32, 0, 0, 0, 1, chars] {
            out.extend_from_slice(&count.to_be_bytes());
        }
    };
    let data = |out: &mut Vec<u8>| {
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(abbrev.as_bytes());
        out.push(0);
    };
    let mut bytes = Vec::new();
    header(&mut bytes);
    data(&mut bytes);
    header(&mut bytes);
    data(&mut bytes);
    bytes.extend_from_slice(format!("\n{footer}\n").as_bytes());
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// UTC+1, UTC+2 from the last Sunday of March to the last of October.
fn central_european_zone(dir: &Path, name: &str) {
    zone_file(dir, name, 3600, "CET", "CET-1CEST,M3.5.0,M10.5.0/3");
}

/// The fixture brain, skills and repository copied into a scratch root with a git repository
/// at `repo`, the skill `pruning` disabled, the skills index off, every optional tool offered, the
/// shipped core without a task board, and the zone `Fixture/Capital`.
struct Setup {
    root: Scratch,
    brain: Brain,
    host: Host,
    zone: Zone,
}

fn setup() -> Setup {
    let root = Scratch::new();
    copy_tree(
        Path::new(FIXTURE).join("brain").as_path(),
        &root.path("brain"),
    );
    copy_tree(
        Path::new(FIXTURE).join("repo").as_path(),
        &root.path("repo"),
    );
    fs::create_dir(root.path("repo").join(".git")).unwrap();
    copy_tree(Path::new(SKILLS_FIXTURE), &root.path("skills"));
    let zoneinfo = root.path("zoneinfo");
    central_european_zone(&zoneinfo, "Fixture/Capital");
    let brain = Brain {
        soul: root.path("brain").join("SOUL.md"),
        name: None,
        memory: root.path("brain").join("memories").join("MEMORY.md"),
        user: root.path("brain").join("memories").join("USER.md"),
        memory_char_limit: prompt::DEFAULT_MEMORY_CHAR_LIMIT,
        user_char_limit: prompt::DEFAULT_USER_CHAR_LIMIT,
        skills: Skills {
            dir: root.path("skills"),
            disabled: vec!["pruning".to_owned()],
        },
        skills_index: false,
        web: true,
        skill_manage: true,
        core: Core::defaults(None, ALL, Language::En),
    };
    let host = Host {
        system: "Linux (6.1.0-fixture)".to_owned(),
        home: "/var/lib/fixture".to_owned(),
        cwd: root.path("repo").join("work"),
    };
    let zone = Zone::named("Fixture/Capital", &[zoneinfo.as_path()]).unwrap();
    Setup {
        root,
        brain,
        host,
        zone,
    }
}

#[test]
fn the_prompt_of_the_fixture_brain_matches_its_golden_file() {
    let s = setup();
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let golden = fs::read_to_string(Path::new(FIXTURE).join("golden.txt")).unwrap();
    let want = golden.replace("<ROOT>", &s.root.0.display().to_string());
    assert_eq!(built, want.strip_suffix('\n').unwrap());
    assert_eq!(
        prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap(),
        built
    );
}

#[test]
fn a_set_bot_name_adds_one_line_after_the_soul_and_nothing_else() {
    let mut s = setup();
    let without = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    s.brain.name = Some("Buzz".to_owned());
    let with = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let line = "\n\nYour name is Buzz.\n\n# Safeguards\n";
    assert_eq!(with.matches(line).count(), 1, "{with}");
    assert_eq!(
        with.replacen(line, "\n\n# Safeguards\n", 1),
        without,
        "the name line is the only difference"
    );
}

#[test]
fn a_store_over_its_limit_renders_in_full_at_100_percent() {
    let mut s = setup();
    s.brain.memory_char_limit = 40;
    s.brain.user_char_limit = 0;
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let memory = "The household calendar lives in calendar/2026.md.\n§\nGarden notes are kept per \
                  season.\n§\nBackups run on the first day of each month.";
    assert!(built.contains(&format!(
        "MEMORY (your personal notes) [100% — 131/40 chars]\n{}\n{memory}\n\n",
        "═".repeat(46)
    )));
    assert!(built.contains(
        "USER PROFILE (who the user is) [0% — 69/0 chars]\n══════════════════════════════════════════════\nThe user is called Robin.\n§\nRobin prefers answers without small talk.\n\nConversation started:"
    ));
}

#[test]
fn absent_or_blank_memory_files_leave_their_blocks_out() {
    let s = setup();
    fs::remove_file(&s.brain.memory).unwrap();
    fs::write(&s.brain.user, "\n§\n  \n").unwrap();
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    assert!(!built.contains("MEMORY (your personal notes)"));
    assert!(!built.contains("USER PROFILE"));
    assert!(built.contains("Keep drafts in drafts/.\n\nConversation started:"));
}

#[test]
fn a_missing_blank_or_unreadable_brain_file_is_an_error_naming_it() {
    let s = setup();
    fs::write(&s.brain.memory, [0xff, 0xfe, b'x']).unwrap();
    let err = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap_err();
    assert!(
        matches!(&err, Error::Read(path, _) if *path == s.brain.memory),
        "{err}"
    );

    fs::write(&s.brain.soul, " \n\t\n").unwrap();
    let err = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("SOUL.md {} is missing or blank", s.brain.soul.display())
    );
    fs::remove_file(&s.brain.soul).unwrap();
    assert!(matches!(
        prompt::build(&s.brain, &s.host, &s.zone, WINTER),
        Err(Error::NoSoul(_))
    ));
}

#[test]
fn a_long_soul_keeps_its_head_and_tail_around_a_marker_naming_the_file() {
    let s = setup();
    let soul: String = (0..CONTEXT_FILE_MAX_CHARS + 5_000)
        .map(|i| char::from(b'a' + u8::try_from(i % 26).unwrap()))
        .collect();
    fs::write(&s.brain.soul, &soul).unwrap();
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let head: String = soul.chars().take(14_000).collect();
    let tail: String = soul.chars().skip(soul.len() - 4_000).collect();
    let want = format!(
        "{head}\n\n[...truncated SOUL.md: kept 14000+4000 of 25000 chars. The middle is omitted — \
         if you need the full instructions, read the complete file with the read_file tool: \
         {}]\n\n{tail}\n\n# Safeguards\n",
        s.brain.soul.display()
    );
    assert!(built.starts_with(&want));
}

#[test]
fn the_start_line_follows_the_zone_rule_and_an_unnamed_zone_shows_no_name() {
    let s = setup();
    let summer = prompt::build(&s.brain, &s.host, &s.zone, SUMMER).unwrap();
    assert!(summer.ends_with(
        "Conversation started: Wednesday, July 01, 2026 (Fixture/Capital, CEST, UTC+02:00)"
    ));
    let late = prompt::build(&s.brain, &s.host, &s.zone, WINTER + 11 * 3600 + 30 * 60).unwrap();
    assert!(late.ends_with(
        "Conversation started: Friday, January 02, 2026 (Fixture/Capital, CET, UTC+01:00)"
    ));
    let utc = prompt::build(&s.brain, &s.host, &Zone::utc(), WINTER).unwrap();
    assert!(utc.ends_with("Conversation started: Thursday, January 01, 2026 (UTC, UTC+00:00)"));
}

#[test]
fn a_stored_prompt_is_reused_while_it_has_history_and_names_this_working_directory() {
    let s = setup();
    let stored = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let cwd = s.host.cwd.as_path();
    assert_eq!(
        prompt::restore(Some(&stored), true, cwd),
        Some(stored.as_str())
    );
    assert_eq!(prompt::restore(Some(&stored), false, cwd), None);
    assert_eq!(prompt::restore(Some(""), true, cwd), None);
    assert_eq!(prompt::restore(None, true, cwd), None);
    assert_eq!(
        prompt::restore(Some(&stored), true, &PathBuf::from("/srv/elsewhere")),
        None
    );
    let without_host = "Identity only.";
    assert_eq!(
        prompt::restore(Some(without_host), true, Path::new("/srv/elsewhere")),
        Some(without_host)
    );
}

#[test]
fn a_missing_skills_directory_or_one_without_skills_leaves_the_index_out() {
    let mut s = setup();
    s.brain.skills_index = true;
    s.brain.skills.dir = s.root.path("no-skills");
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    assert!(!built.contains("## Skills (mandatory)"));
    assert!(built.contains("Keep drafts in drafts/.\n\n══"));
    fs::create_dir_all(s.root.path("no-skills").join("empty")).unwrap();
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    assert!(!built.contains("<available_skills>"));
}

/// The skills index over `files`, each a path below the skills directory and its bytes, and
/// over `links`, each a path below it and the file it links to.
fn index_over(files: &[(String, Vec<u8>)], links: &[(&str, &str)]) -> String {
    let mut s = setup();
    s.brain.skills_index = true;
    s.brain.skills.dir = s.root.path("odd");
    let at = |rel: &str| {
        let path = s.root.path("odd").join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    };
    for (rel, bytes) in files {
        fs::write(at(rel), bytes).unwrap();
    }
    for (rel, target) in links {
        symlink(target, at(rel)).unwrap();
    }
    prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap()
}

/// Longer than any part of a skill file the engine reads at a time.
fn long_body() -> Vec<u8> {
    "A line of the body.\n".repeat(2000).into_bytes()
}

#[test]
fn the_skills_index_reads_the_frontmatter_of_a_long_file_in_any_encoding_and_line_break() {
    let shown: &[u8] = b"---\nname: shown\ndescription: Kept.\n---\n";
    let crlf: &[u8] = b"---\r\nname: shown\r\ndescription: Kept.\r\n---\r\n";
    let cr: &[u8] = b"---\rname: shown\rdescription: Kept.\r---\r";
    let spaced: &[u8] = b"---\nname: shown\ndescription: Kept.\n--- \t\xc2\xa0\n";
    let unclosed: &[u8] = b"---\nname: shown\ndescription: Kept.\n--- x\n";
    let bom: &[u8] = b"\xef\xbb\xbf";
    let long = long_body();
    let body = long.as_slice();
    let kept = "    - shown: Kept.";
    let bare = "    - odd";
    let cases: [(&str, &[&[u8]], &str); 12] = [
        ("LF", &[shown, body], kept),
        ("CRLF", &[crlf, body], kept),
        ("CR", &[cr, body], kept),
        ("spaces after the closing dashes", &[spaced, body], kept),
        ("a byte order mark", &[bom, shown, body], kept),
        ("two byte order marks", &[bom, bom, shown, body], bare),
        ("a line before the dashes", &[b"\n", shown, body], bare),
        ("no closing line", &[unclosed, body], bare),
        ("a closing line cut short", &[unclosed, body, b"---"], bare),
        (
            "invalid frontmatter",
            &[b"---\nowner: \xff\n", &shown[4..], body],
            bare,
        ),
        ("invalid body", &[shown, body, b"\xff", body], bare),
        (
            "a last character cut short",
            &[shown, body, b"\xe2\x82"],
            bare,
        ),
    ];
    for (what, parts, line) in cases {
        let built = index_over(&[("odd/SKILL.md".to_owned(), parts.concat())], &[]);
        assert!(built.contains(&format!("\n{line}\n")), "{what}: {built}");
    }
}

#[test]
fn the_skills_index_reads_a_closing_line_and_a_character_at_any_offset() {
    // The engine reads 8 KiB at a time, and these closing lines lie on every side of that.
    let mut files = Vec::new();
    for length in 8150..8230 {
        let head = format!("---\nname: skill-{length}\ndescription: Kept.\n# ");
        let fill = "#".repeat(length - head.len());
        let text = format!("{head}{fill}\r\n---\r\n{}", "\u{20ac}".repeat(9000));
        files.push((format!("cut/{length}/SKILL.md"), text.into_bytes()));
    }
    let built = index_over(&files, &[]);
    for length in 8150..8230 {
        let line = format!("\n    - skill-{length}: Kept.\n");
        assert!(built.contains(&line), "{length}: {built}");
    }
}

#[test]
fn the_skills_index_names_a_file_it_cannot_read_and_a_category_without_its_description() {
    let described: &[u8] = b"---\ndescription: Kept.\n---\n";
    let good = [described, long_body().as_slice()].concat();
    let mut bad = good.clone();
    bad.push(0xff);
    let files = [
        ("good/DESCRIPTION.md", good),
        ("bad/DESCRIPTION.md", bad),
        ("bad/plain/SKILL.md", Vec::new()),
    ]
    .map(|(rel, bytes)| (rel.to_owned(), bytes));
    let links = [
        ("good/device/SKILL.md", "/dev/zero"),
        ("good/failing/SKILL.md", "/proc/self/mem"),
    ];
    let built = index_over(&files, &links);
    let want = "\n  bad:\n    - plain\n  good: Kept.\n    - device\n    - failing\n";
    assert!(built.contains(want), "{built}");
}

#[test]
fn the_working_directory_is_read_past_a_home_line_without_one_after_it() {
    let s = setup();
    let soul = fs::read_to_string(&s.brain.soul).unwrap();
    fs::write(
        &s.brain.soul,
        format!("{soul}\nUser home directory: noted in a letter\n\nSigned, the household.\n"),
    )
    .unwrap();
    let stored = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    assert_eq!(
        prompt::restore(Some(&stored), true, &s.host.cwd),
        Some(stored.as_str())
    );
    assert_eq!(
        prompt::restore(Some(&stored), true, Path::new("/srv/elsewhere")),
        None
    );
}

/// Tokens the shipped core may take by the engine's rough estimate: 1,536 ASCII characters,
/// 384 tokens at four characters a token before ADR-0168.
const CORE_TOKEN_CEILING: usize = 615;

/// The core under the config file `text` in a scratch directory, with `env` for its variables.
fn core_of(
    dir: &Scratch,
    text: &str,
    env: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<Core, String> {
    let path = dir.path("paseka.toml");
    fs::write(&path, text).unwrap();
    let config = Config::read(Some(&path), env).map_err(|e| e.to_string())?;
    Core::from_settings(&config, env)
        .map_err(|e| e.to_string().replace(&dir.0.display().to_string(), "<DIR>"))
}

#[test]
fn the_skills_index_switched_on_sits_between_the_context_and_the_memory_block() {
    let mut s = setup();
    s.brain.skills_index = true;
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let golden = fs::read_to_string(Path::new(FIXTURE).join("golden.txt")).unwrap();
    let index = fs::read_to_string(Path::new(FIXTURE).join("skills-index.txt")).unwrap();
    let want = golden
        .replace("<ROOT>", &s.root.0.display().to_string())
        .replace(
            "Keep drafts in drafts/.\n\n══",
            &format!("Keep drafts in drafts/.\n\n{index}\n══"),
        );
    assert_eq!(built, want.strip_suffix('\n').unwrap());
}

#[test]
fn the_shipped_core_holds_three_safeguards_and_three_meta_skills_by_id() {
    let dir = Scratch::new();
    let core = core_of(&dir, "", &|_| None).unwrap();
    let mut shipped = Core::defaults(None, Offered::default(), Language::En);
    shipped.items.retain(|item| item.id != BACKGROUND_WORK);
    assert_eq!(core, shipped);
    let ids = |kind: Kind| -> Vec<&str> {
        core.items
            .iter()
            .filter(|i| i.kind == kind)
            .map(|i| i.id)
            .collect()
    };
    assert_eq!(
        ids(Kind::Safeguard),
        [
            "no_unasked_messages",
            "no_unfiled_promises",
            "no_irreversible_deletion"
        ]
    );
    assert_eq!(
        ids(Kind::MetaSkill),
        ["search", "terminal_and_files", "task_delegation"]
    );
}

#[test]
fn a_core_item_is_replaced_from_its_file_or_disabled_by_its_id_and_the_task_board_is_named() {
    let dir = Scratch::new();
    let promise = dir.path("promise.md");
    fs::write(&promise, "\n  Promise only what the board holds.\n\n").unwrap();
    let text = format!(
        "[engine]\ntask_board_file = \"/srv/fixture/board.md\"\n\n\
         [engine.core.no_unfiled_promises]\nfile = \"{}\"\n\n\
         [engine.core.search]\nenabled = false\n",
        promise.display()
    );
    let core = core_of(&dir, &text, &|_| None).unwrap();
    let rendered = core.render();
    let safeguards = Core::defaults(None, Offered::default(), Language::En).items;
    assert_eq!(
        rendered,
        format!(
            "# Safeguards\n{}\nPromise only what the board holds.\n{}\n\n# Meta-skills\n{}\n\
             Task delegation: to file a task or hand one out, read /srv/fixture/board.md with \
             read_file. It gives the address of the task board and the commands to use.",
            safeguards[0].text, safeguards[2].text, safeguards[4].text
        )
    );

    let mut s = setup();
    s.brain.core = core;
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let soul = fs::read_to_string(&s.brain.soul).unwrap();
    assert!(built.starts_with(&format!(
        "{}\n\n{rendered}\n\n# Talking to the owner\n",
        soul.trim()
    )));

    let off =
        |name: &str| (name == "PASEKA_ENGINE_CORE_TERMINAL_AND_FILES_ENABLED").then(|| "0".into());
    let core = core_of(&dir, &text, &off).unwrap();
    let ids: Vec<&str> = core.items.iter().map(|i| i.id).collect();
    assert_eq!(
        ids,
        [
            "no_unasked_messages",
            "no_unfiled_promises",
            "no_irreversible_deletion",
            "task_delegation",
            "owner_channel",
            "task_completion",
            "parallel_tool_calls",
            "memory_guidance",
            "goal_nudges"
        ]
    );
}

#[test]
fn a_kind_with_every_item_disabled_leaves_its_heading_out() {
    let dir = Scratch::new();
    let text = "[engine.core.search]\nenabled = false\n[engine.core.terminal_and_files]\n\
                enabled = false\n[engine.core.task_delegation]\nenabled = \"no\"\n";
    let core = core_of(&dir, text, &|_| None).unwrap();
    assert!(core.render().starts_with("# Safeguards\n"));
    assert_eq!(core.render().matches('#').count(), 1);
    let mut s = setup();
    s.brain.core = Core { items: Vec::new() };
    let built = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    let soul = fs::read_to_string(&s.brain.soul).unwrap();
    assert!(built.starts_with(&format!("{}\n\nHost: ", soul.trim())));
}

#[test]
fn an_unknown_core_id_or_a_bad_override_file_is_an_error_naming_its_key() {
    let dir = Scratch::new();
    let known = "known: no_unasked_messages, no_unfiled_promises, no_irreversible_deletion, \
                 search, terminal_and_files, task_delegation";
    assert_eq!(
        core_of(
            &dir,
            "[engine.core.search]\nenabled = true\n[engine.core.no_money]\nenabled = false\n",
            &|_| None
        )
        .unwrap_err(),
        format!(
            "config <DIR>/paseka.toml line 3: engine.core.no_money names an unknown id; {known}"
        )
    );
    assert_eq!(
        core_of(&dir, "[engine.core.no-unasked-messages]\n", &|_| None).unwrap_err(),
        format!(
            "config <DIR>/paseka.toml line 1: engine.core.no-unasked-messages names an unknown id; {known}"
        )
    );
    assert_eq!(
        core_of(
            &dir,
            "[engine.core.search]\nfile = \"<DIR>/absent.md\"\n"
                .replace("<DIR>", &dir.0.display().to_string())
                .as_str(),
            &|_| None
        )
        .unwrap_err(),
        "engine.core.search.file (PASEKA_ENGINE_CORE_SEARCH_FILE) <DIR>/absent.md: No such file or directory (os error 2)"
    );
    fs::write(dir.path("blank.md"), " \n\t\n").unwrap();
    let blank = |name: &str| {
        (name == "PASEKA_ENGINE_CORE_SEARCH_FILE").then(|| dir.path("blank.md").into_os_string())
    };
    assert_eq!(
        core_of(&dir, "", &blank).unwrap_err(),
        "engine.core.search.file (PASEKA_ENGINE_CORE_SEARCH_FILE) names a blank file"
    );
}

#[test]
fn the_core_tier_fits_its_token_ceiling() {
    let shipped = estimate_tokens_rough(&Core::defaults(None, ALL, Language::En).render());
    let soul = fs::read_to_string(Path::new(FIXTURE).join("brain/SOUL.md")).unwrap();
    let full = format!(
        "{}\n\n{}",
        soul.trim(),
        Core::defaults(
            Some(Path::new("/srv/fixture/brain/task-board.md")),
            ALL,
            Language::En
        )
        .render()
    );
    let full = estimate_tokens_rough(&full);
    println!(
        "::notice title=core tier budget::shipped core {shipped} tokens (ceiling \
         {CORE_TOKEN_CEILING}); synthetic SOUL.md with the shipped core and a task board {full} \
         tokens"
    );
    assert!(
        shipped <= CORE_TOKEN_CEILING,
        "{shipped} > {CORE_TOKEN_CEILING}"
    );
}

/// The settings that offer the web tools, the hive and `skill_manage`: `engine.web_helper`, an
/// MCP server named `hive`, and the plugin host's server `plugins` with `engine.skills_dir`.
const OFFERING: &str = "[engine]\nweb_helper = \"/srv/fixture/bin/paseka-web\"\n\
                        skills_dir = \"/srv/fixture/skills\"\n\
                        mcp_servers = \"hive,plugins\"\n\n[engine.mcp.hive]\n\
                        url = \"http://127.0.0.1:9/mcp\"\n\n[engine.mcp.plugins]\n\
                        url = \"http://127.0.0.1:8741/mcp\"\n";

#[test]
fn a_text_about_an_optional_tool_comes_only_with_the_tool() {
    let dir = Scratch::new();
    let bare = core_of(&dir, "", &|_| None).unwrap();
    let offering = core_of(&dir, OFFERING, &|_| None).unwrap();
    assert_eq!(
        offering,
        Core::defaults(None, ALL, Language::En),
        "the settings offer every optional tool"
    );
    assert!(
        bare.text("search")
            .unwrap()
            .contains(" skill_view before you start. Use the retrieval tools of your MCP servers ")
    );
    assert!(offering.text("search").unwrap().contains(
        "Use web_search and the retrieval tools of your MCP servers when you have them."
    ));
    assert_eq!(bare.text(BACKGROUND_WORK), None);
    let ru = core_of(&dir, "[engine]\nlanguage = \"ru\"\n", &|_| None).unwrap();
    assert_eq!(ru.text(BACKGROUND_WORK), None);

    let mut s = setup();
    s.brain.skills_index = true;
    s.brain.core = bare;
    s.brain.web = false;
    s.brain.skill_manage = false;
    let without = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    for absent in [
        "web_search",
        "hive_create",
        "# Long and background work",
        "Knowledge base index",
        "skill tool",
        "skill_manage",
    ] {
        assert!(!without.contains(absent), "{absent}: {without}");
    }
    assert!(without.contains("handle the task with basic tools like terminal. Skills also"));

    s.brain.core = offering;
    s.brain.web = true;
    s.brain.skill_manage = true;
    let with = prompt::build(&s.brain, &s.host, &s.zone, WINTER).unwrap();
    for present in [
        "Use web_search and the retrieval tools of your MCP servers",
        "basic tools like web_search or terminal.",
        "# Long and background work\nA clearly big task: create a hive card for it at once with \
         hive_create",
        "Procedures and workflows belong in skills, not memory.\nIf you've discovered a new way \
         to do something, solved a problem that could be necessary later, save it as a skill \
         with the skill tool. When you work out a non-trivial workflow, record it with \
         skill_manage for future reuse.\n",
        "If a skill has issues, fix it with skill_manage(action='patch').\nAfter difficult",
    ] {
        assert!(with.contains(present), "{present}: {with}");
    }
    // No configuration has a file the prompt points to as an index.
    assert!(!with.contains("Knowledge base index"), "{with}");
}

#[test]
fn with_the_hive_and_no_task_board_file_task_delegation_points_to_the_hive_tools() {
    let dir = Scratch::new();
    let core = core_of(&dir, OFFERING, &|_| None).unwrap();
    let text = core.text("task_delegation").unwrap();
    assert!(!text.contains("no task board is configured"), "{text}");
    assert!(text.contains("the hive is your task board"), "{text}");
    assert!(text.contains("hive_create"), "{text}");
}

#[test]
fn without_the_hive_or_a_task_board_file_task_delegation_says_no_task_board_is_configured() {
    let dir = Scratch::new();
    let web_only = "[engine]\nweb_helper = \"/srv/fixture/bin/paseka-web\"\n";
    let core = core_of(&dir, web_only, &|_| None).unwrap();
    assert_eq!(
        core.text("task_delegation"),
        Some(
            "Task delegation: no task board is configured, so you cannot file a task or hand one \
             out. Say so instead."
        )
    );
}

#[test]
fn a_task_board_file_names_the_task_board_even_with_the_hive() {
    let dir = Scratch::new();
    let text = OFFERING.replace(
        "[engine]\n",
        "[engine]\ntask_board_file = \"/srv/fixture/board.md\"\n",
    );
    let core = core_of(&dir, &text, &|_| None).unwrap();
    assert_eq!(
        core.text("task_delegation"),
        Some(
            "Task delegation: to file a task or hand one out, read /srv/fixture/board.md with \
             read_file. It gives the address of the task board and the commands to use."
        )
    );
}
