//! `paseka-inbox doctor`: the version checks, the units and sockets checks, the update check with
//! its semver order, the rollout warning on a fake process tree and the connector lines through
//! their public functions, the user runtime directory of `systemctl --user`, and the binary on a
//! fake `systemctl` with an unusable config.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;

use common::Scratch;
use common::checks::{CALENDAR, Checks, GMAIL, SECRETS, put, put_google, put_keys, tg_beside};
use paseka_contracts::config::Config;
use paseka_contracts::generated::c4g::{Health, RoutesAnswer};
use paseka_core::doctor::{self, Channel, Checked, Enabled, Line, Newest};
use paseka_stash::connectors;

const INBOX: &str = env!("CARGO_BIN_EXE_paseka-inbox");

fn ok(text: &str) -> Line {
    Line {
        ok: true,
        text: text.to_owned(),
    }
}

fn fail(text: &str) -> Line {
    Line {
        ok: false,
        text: text.to_owned(),
    }
}

#[test]
fn a_kernel_older_than_the_minimum_fails_and_the_minimum_passes() {
    assert_eq!(
        doctor::kernel("6.1.0-x\n"),
        fail("FAIL kernel: 6.1.0-x is older than 6.2, boot a kernel 6.2 or later")
    );
    assert_eq!(doctor::kernel("6.2.0\n"), ok("ok kernel: 6.2.0"));
    assert_eq!(
        doctor::kernel("6.10.3-arch1-1"),
        ok("ok kernel: 6.10.3-arch1-1")
    );
}

#[test]
fn an_unparsable_kernel_release_fails() {
    for release in ["", "garbage", "6", "v6.8.0", "6.x"] {
        let line = doctor::kernel(release);
        assert!(!line.ok, "{release:?} passed: {}", line.text);
        assert!(
            line.text.starts_with("FAIL kernel: no version in "),
            "{}",
            line.text
        );
    }
}

#[test]
fn a_systemd_older_than_the_minimum_fails_and_the_minimum_passes() {
    assert_eq!(
        doctor::systemd("252"),
        fail("FAIL systemd: 252 is older than 253, upgrade systemd to 253 or later")
    );
    assert_eq!(
        doctor::systemd("253 (253.5-1)"),
        ok("ok systemd: 253 (253.5-1)")
    );
    assert_eq!(
        doctor::systemd("systemd 255 (255.4-1ubuntu8)\n+PAM +AUDIT -APPARMOR\n"),
        ok("ok systemd: systemd 255 (255.4-1ubuntu8)")
    );
}

#[test]
fn an_unparsable_systemd_version_fails() {
    for version in ["", "systemd", "systemd 25x (25x)", "two hundred"] {
        let line = doctor::systemd(version);
        assert!(!line.ok, "{version:?} passed: {}", line.text);
        assert!(
            line.text.starts_with("FAIL systemd: no version in "),
            "{}",
            line.text
        );
    }
}

#[test]
fn the_units_check_names_each_enabled_unit_that_is_not_active() {
    let listing = "paseka-inbox.service enabled enabled\n\
                   paseka-night.service static -\n\
                   paseka-night.timer enabled enabled\n\
                   paseka-garden.service disabled enabled\n\
                   other.service enabled enabled\n";
    let enabled = doctor::enabled_units(listing);
    assert_eq!(enabled, ["paseka-inbox.service", "paseka-night.timer"]);
    assert_eq!(
        doctor::units(&enabled, "active\nactive\n"),
        ok("ok units: 2 enabled, all active: paseka-inbox.service, paseka-night.timer")
    );
    assert_eq!(
        doctor::units(&enabled, "failed\nactive\n"),
        fail(
            "FAIL units: enabled but not active: paseka-inbox.service (failed), \
             see systemctl --user status UNIT and journalctl --user -u UNIT"
        )
    );
    assert!(!doctor::units(&enabled, "active\n").ok);
    assert_eq!(
        doctor::units(&[], ""),
        ok("ok units: no paseka user unit is enabled")
    );
}

#[test]
fn without_xdg_runtime_dir_the_user_manager_is_reached_through_the_accounts_runtime_directory() {
    let dir = Scratch::new();
    let uid = fs::metadata(&dir.0).expect("scratch").uid();
    let set = Path::new("/run/user/7").as_os_str();
    assert_eq!(
        doctor::user_runtime(Some(set), &dir.0, uid),
        Ok(Path::new("/run/user/7").to_path_buf())
    );

    let missing = dir.0.join(uid.to_string());
    let stopped = fail(&format!(
        "FAIL units: XDG_RUNTIME_DIR is not set and the user runtime directory {} does not \
         exist: the user manager of uid {uid} is not running, start this account's user \
         manager: as root run loginctl enable-linger {uid} && systemctl start \
         user@{uid}.service, or log in as this account over ssh",
        missing.display()
    ));
    assert_eq!(
        doctor::user_runtime(None, &dir.0, uid),
        Err(stopped.clone())
    );

    fs::create_dir(&missing).expect("runtime dir");
    for unset in [None, Some(Path::new("").as_os_str())] {
        assert_eq!(
            doctor::user_runtime(unset, &dir.0, uid),
            Ok(missing.clone())
        );
    }

    let other = uid + 1;
    fs::create_dir(dir.0.join(other.to_string())).expect("another uid's dir");
    let foreign = doctor::user_runtime(None, &dir.0, other).expect_err("owned by another uid");
    assert!(
        foreign.text.starts_with(&format!(
            "FAIL units: XDG_RUNTIME_DIR is not set and the user runtime directory {} is not a \
             directory of uid {other}, start this account's user manager",
            dir.0.join(other.to_string()).display()
        )),
        "{}",
        foreign.text
    );
}

fn config(dir: &Path, text: &str) -> Config {
    let path = dir.join("paseka.toml");
    fs::write(&path, text).expect("config");
    Config::load(&path).expect("valid config")
}

#[test]
fn the_sockets_check_passes_only_when_every_named_path_is_a_socket() {
    let dir = Scratch::new();
    let sock = |name: &str| dir.0.join(name);
    let _held: Vec<UnixListener> = ["c1", "c6", "qb", "mem"]
        .iter()
        .map(|name| UnixListener::bind(sock(name)).expect("bind"))
        .collect();
    let all = config(
        &dir.0,
        &format!(
            "[inbox]\nsocket = \"{}\"\n\n[engine]\nc6_socket = \"{}\"\n\n\
             [qb]\nsocket = \"{}\"\n\n[memory]\nsocket = \"{}\"\n",
            sock("c1").display(),
            sock("c6").display(),
            sock("qb").display(),
            sock("mem").display()
        ),
    );
    assert_eq!(
        doctor::sockets(&all),
        ok(
            "ok sockets: inbox.socket, engine.c6_socket, qb.socket, memory.socket are sockets \
            with a listener"
        )
    );

    fs::write(sock("file"), "").expect("file");
    let broken = config(
        &dir.0,
        &format!(
            "[inbox]\nsocket = \"{}\"\n\n[engine]\nc6_socket = \"{}\"\n",
            sock("c1").display(),
            sock("file").display(),
        ),
    );
    let line = doctor::sockets(&broken);
    assert_eq!(
        line,
        fail(&format!(
            "FAIL sockets: engine.c6_socket {} is not a socket; missing qb.socket, \
             start the daemon that binds each or fix the key in {}",
            sock("file").display(),
            dir.0.join("paseka.toml").display()
        ))
    );

    let gone = config(
        &dir.0,
        &format!(
            "[inbox]\nsocket = \"{}\"\n\n[engine]\nc6_socket = \"{}\"\n\n[qb]\nsocket = \"{}\"\n",
            sock("c1").display(),
            sock("c6").display(),
            sock("absent").display()
        ),
    );
    let line = doctor::sockets(&gone);
    assert!(!line.ok);
    assert!(
        line.text.starts_with(&format!(
            "FAIL sockets: qb.socket {}: No such file or directory, ",
            sock("absent").display()
        )),
        "{}",
        line.text
    );
}

/// `paseka-inbox doctor --config config` under `dir` with a fake `systemctl` as the only command
/// on `PATH` and the connectors' checks sent to `checks`: its exit status and stdout.
fn doctor_on(dir: &Path, config: &Path, checks: Option<&Checks>) -> (Option<i32>, String) {
    doctor_with(dir, config, checks, &[])
}

/// [`doctor_on`] with the environment variables `env` set, the engine's web settings of the
/// environment unset otherwise.
fn doctor_with(
    dir: &Path,
    config: &Path,
    checks: Option<&Checks>,
    env: &[(&str, &Path)],
) -> (Option<i32>, String) {
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).expect("bin");
    let systemctl = bin.join("systemctl");
    fs::write(
        &systemctl,
        "#!/bin/sh\n\
         case \"$*\" in\n\
         --version) echo 'systemd 255 (255.4-1)'; echo '+PAM' ;;\n\
         '--user list-unit-files --no-legend --no-pager')\n\
           echo 'paseka-inbox.service enabled enabled'; echo 'paseka-tg.service enabled enabled' ;;\n\
         '--user is-active paseka-inbox.service paseka-tg.service')\n\
           echo active; echo failed; exit 3 ;;\n\
         'list-unit-files --no-legend --no-pager') echo 'other.service enabled enabled' ;;\n\
         *) echo \"unexpected: $*\" >&2; exit 64 ;;\n\
         esac\n",
    )
    .expect("fake systemctl");
    fs::set_permissions(&systemctl, fs::Permissions::from_mode(0o755)).expect("chmod");
    let mut command = Command::new(INBOX);
    if let Some(checks) = checks {
        command.env("PASEKA_CONNECTOR_TEST_URL", &checks.url);
    }
    for var in WEB_ENV {
        command.env_remove(var);
    }
    command.envs(env.iter().copied());
    let output = command
        .args(["doctor", "--config"])
        .arg(config)
        .env("PATH", &bin)
        .env("XDG_RUNTIME_DIR", dir)
        .env("HOME", dir)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("run doctor");
    (
        output.status.code(),
        String::from_utf8(output.stdout).expect("UTF-8"),
    )
}

#[test]
fn the_binary_prints_every_check_and_exits_1_when_one_cannot_run() {
    let dir = Scratch::new();
    let missing = dir.0.join("missing.toml");

    let (code, stdout) = doctor_on(&dir.0, &missing, None);

    assert_eq!(code, Some(1));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 14, "{stdout}");
    assert!(
        lines[0].starts_with("FAIL kernel: uname -r: uname: No such file or directory, "),
        "{}",
        lines[0]
    );
    assert_eq!(lines[1], "ok systemd: systemd 255 (255.4-1)");
    assert_eq!(
        lines[2],
        "FAIL units: enabled but not active: paseka-tg.service (failed), \
         see systemctl --user status UNIT and journalctl --user -u UNIT"
    );
    let missing = missing.display().to_string();
    for (line, check) in lines[3..5].iter().zip(["sockets", "qb"]) {
        assert!(line.starts_with(&format!("FAIL {check}: ")), "{line}");
        assert!(line.contains(&missing), "{line}");
    }
    assert_eq!(lines[5], "ok hive: not installed, no hive.toml");
    assert!(lines[6].starts_with("FAIL bot: "), "{}", lines[6]);
    // No curl on this PATH: the update check cannot ask and still passes.
    assert!(
        lines[7].starts_with("ok update: not checked: curl: "),
        "{}",
        lines[7]
    );
    for (line, name) in
        lines[8..]
            .iter()
            .zip(["garmin", "exa", "groq", "github", "cloudflare", "google"])
    {
        assert!(line.starts_with(&format!("FAIL {name}: ")), "{line}");
    }
}

#[test]
fn the_binary_gives_each_keyed_connector_its_line_by_its_live_check_and_never_a_key() {
    tg_beside(Path::new(INBOX));
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let config = dir.0.join("paseka.toml");
    fs::write(&config, format!("[stash]\ndir = \"{}\"\n", stash.display())).expect("config");
    let checks = Checks::start();
    let google = format!(
        "ok google: not connected: no GOOGLE_OAUTH_CLIENT in the stash, send the bot /secret \
         GOOGLE_OAUTH_CLIENT with the JSON of a Web application OAuth client from Google Cloud \
         Console; {GOOGLE_ADDS}"
    );
    let last = |checks: &Checks| {
        let (_, stdout) = doctor_on(&dir.0, &config, Some(checks));
        for secret in SECRETS {
            assert!(
                !stdout.contains(secret),
                "a secret is in the output: {stdout}"
            );
        }
        let lines: Vec<String> = stdout.lines().map(str::to_owned).collect();
        assert_eq!(lines[lines.len() - 1], google);
        lines[lines.len() - 5..lines.len() - 1].to_vec()
    };
    let exa = "the contents call of one page at api.exa.ai";
    let groq = "the model list at api.groq.com";
    let github = "the signed-in user at api.github.com";
    let cloudflare = "the token verification at api.cloudflare.com";

    assert_eq!(
        last(&checks),
        [
            "ok exa: not connected: no EXA_API_KEY in the stash; adds web search and page \
             reading for the agent (web_search, web_extract): send the bot /secret with the name \
             EXA_API_KEY and a key from https://exa.ai",
            "ok groq: not connected: no GROQ_API_KEY in the stash; adds speech to text of voice \
             messages: send the bot /secret with the name GROQ_API_KEY and a Groq API key",
            "ok github: not connected: no GITHUB_TOKEN in the stash; adds GitHub for the agent, \
             within the token's rights: send the bot /secret with the name GITHUB_TOKEN and a \
             personal access token (the steps are on the dashboard's Settings -> Connectors)",
            "ok cloudflare: not connected: no CLOUDFLARE_API_TOKEN in the stash; adds Cloudflare \
             for the agent, within the token's rights, and R2 backups: send the bot /secret with \
             the name CLOUDFLARE_API_TOKEN and an API token (the steps are on the dashboard's \
             Settings -> Connectors)"
        ]
    );
    assert!(checks.requests.try_recv().is_err());

    put_keys(
        &stash,
        &[
            "EXA_API_KEY",
            "GROQ_API_KEY",
            "GITHUB_TOKEN",
            "CLOUDFLARE_API_TOKEN",
        ],
    );
    assert_eq!(
        last(&checks),
        [
            format!("ok exa: connected: {exa} answered HTTP 200"),
            format!("ok groq: connected: {groq} answered HTTP 200"),
            format!("ok github: connected: {github} answered HTTP 200"),
            format!("ok cloudflare: connected: {cloudflare} answered HTTP 200")
        ]
    );
    checks.answer("401 Unauthorized");
    assert_eq!(
        last(&checks),
        [
            format!(
                "FAIL exa: paseka-tg connector: {exa} answered HTTP 401, send the bot /secret \
                 with the name EXA_API_KEY and a key that works"
            ),
            format!(
                "FAIL groq: paseka-tg connector: {groq} answered HTTP 401, send the bot /secret \
                 with the name GROQ_API_KEY and a key that works"
            ),
            format!(
                "FAIL github: paseka-tg connector: {github} answered HTTP 401, send the bot \
                 /secret with the name GITHUB_TOKEN and a key that works"
            ),
            format!(
                "FAIL cloudflare: paseka-tg connector: {cloudflare} answered HTTP 401, send the \
                 bot /secret with the name CLOUDFLARE_API_TOKEN and a key that works"
            )
        ]
    );
    let requests: Vec<String> = checks.requests.try_iter().collect();
    assert_eq!(
        requests,
        [
            "POST /contents HTTP/1.1",
            "GET /openai/v1/models HTTP/1.1",
            "GET /user HTTP/1.1",
            "GET /client/v4/user/tokens/verify HTTP/1.1",
            "POST /contents HTTP/1.1",
            "GET /openai/v1/models HTTP/1.1",
            "GET /user HTTP/1.1",
            "GET /client/v4/user/tokens/verify HTTP/1.1"
        ]
    );
}

#[test]
fn the_binary_gives_google_its_line_by_its_refresh_in_each_state_and_never_a_secret() {
    tg_beside(Path::new(INBOX));
    let dir = Scratch::new();
    let stash = dir.0.join("stash");
    let config = dir.0.join("paseka.toml");
    fs::write(&config, format!("[stash]\ndir = \"{}\"\n", stash.display())).expect("config");
    let checks = Checks::start();
    let google = |checks: &Checks| {
        let (_, stdout) = doctor_on(&dir.0, &config, Some(checks));
        for secret in SECRETS {
            assert!(
                !stdout.contains(secret),
                "a secret is in the output: {stdout}"
            );
        }
        stdout.lines().last().expect("a line").to_owned()
    };
    let refresh = "the token refresh at oauth2.googleapis.com";

    put_google(&stash, None);
    assert_eq!(
        google(&checks),
        format!(
            "ok google: not connected: no GOOGLE_OAUTH_TOKEN in the stash, tick a service on \
             Settings -> Connectors and allow it on Google's screen; {GOOGLE_ADDS}"
        )
    );
    put_google(&stash, Some(&format!("{GMAIL} {CALENDAR}")));
    checks.answer_with(
        "200 OK",
        &format!(r#"{{"access_token": "access-0000", "scope": "{GMAIL}"}}"#),
    );
    assert_eq!(
        google(&checks),
        format!("ok google: connected: {refresh} answered HTTP 200")
    );
    checks.answer_with("400 Bad Request", r#"{"error": "invalid_grant"}"#);
    assert_eq!(
        google(&checks),
        format!(
            "FAIL google: paseka-tg connector: {refresh} answered HTTP 400 invalid_grant, \
             consent again: tick its services on Settings -> Connectors and allow them on \
             Google's screen"
        )
    );
    put(
        &stash,
        "GOOGLE_OAUTH_CLIENT",
        r#"{"web": {"client_id": "a"}}"#,
    );
    assert_eq!(
        google(&checks),
        "FAIL google: paseka-tg connector: GOOGLE_OAUTH_CLIENT is not the JSON of a Web \
         application OAuth client from Google Cloud Console, send the bot /secret with the name GOOGLE_OAUTH_CLIENT and the JSON of a Web application \
         OAuth client from Google Cloud Console"
    );
    let requests: Vec<String> = checks.requests.try_iter().collect();
    assert_eq!(requests, ["POST /token HTTP/1.1", "POST /token HTTP/1.1"]);
}

/// What google adds, after the line of its check while it is not connected.
const GOOGLE_ADDS: &str = "adds Gmail, Calendar, Drive, Sheets, Docs, Contacts and Tasks for the \
                           agent (the steps are on the dashboard's Settings -> Connectors)";

#[test]
fn a_connector_is_ok_when_not_connected_or_passing_and_fails_with_the_secret_todo() {
    let garmin = connectors::find("garmin").expect("garmin is in the registry");
    let none = "not connected: no GARMIN_API_KEY in the stash";
    assert_eq!(
        doctor::connector(garmin, &Checked::NotConnected(none.to_owned())),
        ok(&format!(
            "ok garmin: {none}; adds steps, workouts, weigh-ins and nights from Garmin Connect: \
             turn the plugin on with paseka plugin enable garmin and send the bot /secret with \
             the name GARMIN_API_KEY and a Personal API key from Garmin Connect (Settings -> \
             Personal API)"
        ))
    );
    let passed = "connected: the key-for-token exchange at personal.connectapi.garmin.com \
                  answered HTTP 200";
    assert_eq!(
        doctor::connector(garmin, &Checked::Passed(passed.to_owned())),
        ok(&format!("ok garmin: {passed}"))
    );
    let refused = "paseka-tg connector: the key-for-token exchange at \
                   personal.connectapi.garmin.com answered HTTP 401";
    assert_eq!(
        doctor::connector(garmin, &Checked::Failed(refused.to_owned())),
        fail(&format!(
            "FAIL garmin: {refused}, send the bot /secret with the name GARMIN_API_KEY and a key \
             that works"
        ))
    );
}

#[test]
fn every_connector_not_connected_says_what_it_adds_and_how_to_connect_it() {
    // The messages name only the connector: its line holds stash names, which a scanner reads as
    // secrets.
    for connector in connectors::CONNECTORS {
        let name = connector.name;
        let none = format!("not connected: no {} in the stash", connector.secret());
        let line = doctor::connector(connector, &Checked::NotConnected(none.clone()));
        assert!(line.ok, "{name}");
        let offer = line
            .text
            .strip_prefix(&format!("ok {name}: {none}; adds "))
            .expect(name);
        // A header connector without its own offer would add only its title and take its key.
        assert!(
            !offer.starts_with(&format!("{}: ", connector.title_en)),
            "{name}"
        );
        if let connectors::Check::Header(_) = connector.check {
            let send = format!("send the bot /secret with the name {}", connector.secret());
            assert!(offer.contains(&send), "{name}");
        }
        assert_eq!(
            offer.ends_with("(the steps are on the dashboard's Settings -> Connectors)"),
            connector.guide.is_some(),
            "{name}"
        );
    }
}

#[test]
fn a_connector_that_is_unavailable_or_cannot_run_fails_with_its_own_todo() {
    let garmin = connectors::find("garmin").expect("garmin is in the registry");
    for (status, checked) in [
        ("503", Checked::Unavailable as fn(String) -> Checked),
        ("429", Checked::Unavailable),
    ] {
        let line = format!(
            "paseka-tg connector: the key-for-token exchange at \
             personal.connectapi.garmin.com answered HTTP {status}"
        );
        assert_eq!(
            doctor::connector(garmin, &checked(line.clone())),
            fail(&format!(
                "FAIL garmin: {line}, check again later: the service is limiting calls, failing \
                 or unreachable"
            ))
        );
    }
    let missing = "/srv/example/bin/paseka-tg: No such file or directory";
    assert_eq!(
        doctor::connector(garmin, &Checked::Unrunnable(missing.to_owned())),
        fail(&format!(
            "FAIL garmin: {missing}, install the release with deploy/install.sh, which puts \
             paseka-tg beside paseka"
        ))
    );
    let config = "paseka-tg connector: stash.dir must be an absolute path";
    assert_eq!(
        doctor::connector(garmin, &Checked::Config(config.to_owned())),
        fail(&format!(
            "FAIL garmin: {config}, fix the stash settings in paseka.toml"
        ))
    );
}

#[test]
fn the_hive_passes_absent_or_of_the_binaries_release_and_fails_otherwise() {
    let own = "v1.2.3-0-gabcdef0";
    let config = Path::new("/srv/example/config/paseka/hive.toml");
    assert_eq!(
        doctor::hive(Ok(None), own, None, None),
        ok("ok hive: not installed, no hive.toml")
    );
    assert_eq!(
        doctor::hive(Ok(Some(own)), own, Some(config), None),
        ok("ok hive: v1.2.3-0-gabcdef0, the release of these binaries")
    );
    assert_eq!(
        doctor::hive(Ok(Some("v1.2.2-0-g1234567")), own, Some(config), None),
        fail(
            "FAIL hive: v1.2.2-0-g1234567, but these binaries are v1.2.3-0-gabcdef0, \
             install one release with deploy/bootstrap.sh or deploy/install.sh"
        )
    );
    assert_eq!(
        doctor::hive(Ok(None), own, Some(config), None),
        fail(
            "FAIL hive: not installed, but /srv/example/config/paseka/hive.toml exists, \
             install the release with deploy/bootstrap.sh or deploy/install.sh, which need \
             python3 3.12 or newer for the hive"
        )
    );
    assert_eq!(
        doctor::hive(Err("/x/VERSION: Permission denied"), own, None, None),
        fail(
            "FAIL hive: /x/VERSION: Permission denied, run deploy/install.sh of the release again"
        )
    );
}

/// The tail of the hive line when no hive takes the engine's detached owner turns.
const NO_DETACH: &str = "so a long owner turn never moves to the background though \
                         engine.detach_after is on; set the hive up with profile full of \
                         deploy/bootstrap.sh, or set engine.detach_after = 0 in paseka.toml";

#[test]
fn while_the_engine_detaches_the_hive_line_warns_without_a_hive_and_fails_without_its_table() {
    let own = "v1.2.3-0-gabcdef0";
    let config = Path::new("/srv/example/config/paseka/hive.toml");
    let engine = Path::new("/srv/example/bin/paseka-engine");
    let paseka_toml = Path::new("/srv/example/config/paseka/paseka.toml");
    let detaching = |executor| {
        Some(doctor::Detaching {
            executor,
            engine,
            paseka_toml,
        })
    };
    assert_eq!(
        doctor::hive(Ok(None), own, None, detaching(false)),
        ok(&format!(
            "ok hive: not installed, no hive.toml, {NO_DETACH}"
        ))
    );
    assert_eq!(
        doctor::hive(Ok(Some(own)), own, None, detaching(false)),
        ok(&format!(
            "ok hive: v1.2.3-0-gabcdef0, the release of these binaries, no hive.toml, {NO_DETACH}"
        ))
    );
    assert_eq!(
        doctor::hive(Ok(Some(own)), own, Some(config), detaching(false)),
        fail(
            "FAIL hive: /srv/example/config/paseka/hive.toml has no [executors.engine], so the \
             hive takes no detached owner turn and a long one never moves to the background \
             (ADR-0140), add the table of deploy/hive.toml.in to it, one key a line: \
             [executors.engine], command = [\"/srv/example/bin/paseka-engine\", \"turn\", \
             \"--config\", \"/srv/example/config/paseka/paseka.toml\"], poll_s = 15, \
             call_timeout_s = 30, timeout_s = 86400, cooldown_s = 300; then systemctl --user \
             restart paseka-hive.service"
        )
    );
    assert_eq!(
        doctor::hive(Ok(Some(own)), own, Some(config), detaching(true)),
        ok("ok hive: v1.2.3-0-gabcdef0, the release of these binaries")
    );
    // The release check comes first.
    assert!(
        !doctor::hive(
            Ok(Some("v1.2.2-0-g1234567")),
            own,
            Some(config),
            detaching(true)
        )
        .ok
    );
}

#[test]
fn detach_after_is_on_unless_it_is_0_or_less() {
    let dir = Scratch::new();
    for (text, on) in [
        ("[engine]\ndefault_route = \"main\"\n", true),
        ("[engine]\ndetach_after = 40\n", true),
        ("[engine]\ndetach_after = \"1.5\"\n", true),
        ("[engine]\ndetach_after = 0\n", false),
        ("[engine]\ndetach_after = -1\n", false),
        ("[engine]\ndetach_after = \"0\"\n", false),
    ] {
        assert_eq!(doctor::detaches(&config(&dir.0, text)), on, "{text}");
    }
}

#[test]
fn the_engine_executor_is_a_header_line_of_the_hive_config() {
    assert!(doctor::engine_executor(
        "db = \"/x/hive.db\"\n\n[executors.engine]\ncommand = [\"x\"]\n"
    ));
    assert!(doctor::engine_executor(
        "  [ executors.engine ]  # the engine's turns\n"
    ));
    assert!(!doctor::engine_executor(
        "[executors.dots]\ncommand = [\"x\"]\n# [executors.engine]\n"
    ));
    assert!(!doctor::engine_executor("[executors.engine.extra]\n"));
}

/// The hive line of `paseka doctor` on the `paseka.toml` `text` under the scratch `HOME` `dir`.
fn hive_line_on(dir: &Path, text: &str) -> String {
    let path = dir.join("paseka.toml");
    fs::write(&path, text).expect("config");
    let (_, stdout) = doctor_on(dir, &path, None);
    let hive: Vec<&str> = stdout
        .lines()
        .filter(|l| l.starts_with("ok hive:") || l.starts_with("FAIL hive:"))
        .collect();
    assert_eq!(hive.len(), 1, "{stdout}");
    hive[0].to_owned()
}

#[test]
fn the_binary_names_a_long_owner_turn_that_cannot_detach_for_want_of_the_hive() {
    let dir = Scratch::new();
    let on = "[engine]\ndefault_route = \"main\"\n";
    let off = "[engine]\ndefault_route = \"main\"\ndetach_after = 0\n";
    // No hive, no hive.toml.
    assert_eq!(
        hive_line_on(&dir.0, on),
        format!("ok hive: not installed, no hive.toml, {NO_DETACH}")
    );
    assert_eq!(
        hive_line_on(&dir.0, off),
        "ok hive: not installed, no hive.toml"
    );
    // The hive of these binaries with a hive.toml of an install before [executors.engine].
    let release = dir.0.join(".local/share/paseka/hive/current");
    fs::create_dir_all(&release).expect("hive release");
    fs::write(
        release.join("VERSION"),
        format!("{}\n", paseka_contracts::BUILD_VERSION),
    )
    .expect("VERSION");
    let hive_toml = dir.0.join(".config/paseka/hive.toml");
    fs::create_dir_all(hive_toml.parent().expect("config dir")).expect("config dir");
    fs::write(&hive_toml, "[executors.dots]\ncommand = [\"x\"]\n").expect("hive.toml");
    let line = hive_line_on(&dir.0, on);
    assert!(
        line.starts_with(&format!(
            "FAIL hive: {} has no [executors.engine], ",
            hive_toml.display()
        )),
        "{line}"
    );
    assert!(
        line.contains(&format!(
            "\"turn\", \"--config\", \"{}\"]",
            dir.0.join("paseka.toml").display()
        )),
        "{line}"
    );
    assert!(hive_line_on(&dir.0, off).starts_with("ok hive: "));
    fs::write(
        &hive_toml,
        "[executors.engine]\ncommand = [\"x\", \"turn\"]\n",
    )
    .expect("hive.toml");
    assert_eq!(
        hive_line_on(&dir.0, on),
        format!(
            "ok hive: {}, the release of these binaries",
            paseka_contracts::BUILD_VERSION
        )
    );
}

/// The warning of a config without `engine.web_helper`.
const WEB_WARNING: &str = "ok web: engine.web_helper is unset, so the agent has no web_search and \
                           web_extract; run deploy/bootstrap.sh again, which sets it, or set \
                           engine.web_helper to the installed paseka-web";

#[test]
fn a_config_without_the_web_helper_gets_a_warning_naming_it_and_the_same_exit_code() {
    let dir = Scratch::new();
    let without = "[engine]\ndefault_route = \"main\"\n";
    let with = format!(
        "[engine]\ndefault_route = \"main\"\nweb_helper = \"{}\"\n{WEB_REST}",
        helper(&dir.0).display()
    );
    assert_eq!(
        doctor::web(&config(&dir.0, without), &no_env),
        Some(ok(WEB_WARNING))
    );
    assert_eq!(doctor::web(&config(&dir.0, &with), &no_env), None);

    let path = dir.0.join("paseka.toml");
    fs::write(&path, without).expect("config");
    let (code_without, stdout) = doctor_on(&dir.0, &path, None);
    assert_eq!(
        stdout
            .lines()
            .filter(|l| l.starts_with("ok web:"))
            .collect::<Vec<_>>(),
        [WEB_WARNING],
        "{stdout}"
    );
    fs::write(&path, &with).expect("config");
    let (code_with, stdout) = doctor_on(&dir.0, &path, None);
    assert_eq!(
        stdout.lines().filter(|l| l.starts_with("ok web:")).count(),
        0,
        "{stdout}"
    );
    assert_eq!(code_without, code_with);
}

/// The engine's environment variables of its web settings.
const WEB_ENV: [&str; 3] = [
    "PASEKA_ENGINE_WEB_HELPER",
    "PASEKA_ENGINE_WEB_BASE_URL",
    "PASEKA_ENGINE_WEB_STORE",
];

/// An executable stand-in for `paseka-web` under `dir`.
fn helper(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("paseka-web");
    fs::write(&path, "#!/bin/sh\nexit 0\n").expect("helper");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

/// The settings the engine requires together with the web helper.
const WEB_REST: &str =
    "web_base_url = \"https://api.example.com\"\nweb_store = \"/var/example/web\"\n";

/// An environment without any variable.
fn no_env(_: &str) -> Option<std::ffi::OsString> {
    None
}

#[test]
fn a_web_helper_set_only_in_the_engines_environment_gets_no_warning() {
    let dir = Scratch::new();
    let helper = helper(&dir.0);
    let text = format!("[engine]\ndefault_route = \"main\"\n{WEB_REST}");
    let env =
        |name: &str| (name == "PASEKA_ENGINE_WEB_HELPER").then(|| helper.clone().into_os_string());
    assert_eq!(doctor::web(&config(&dir.0, &text), &env), None);

    let path = dir.0.join("paseka.toml");
    fs::write(&path, &text).expect("config");
    let (_, stdout) = doctor_with(
        &dir.0,
        &path,
        None,
        &[("PASEKA_ENGINE_WEB_HELPER", helper.as_path())],
    );
    assert_eq!(
        stdout
            .lines()
            .filter(|l| l.starts_with("ok web:"))
            .collect::<Vec<_>>(),
        Vec::<&str>::new(),
        "{stdout}"
    );
}

#[test]
fn a_missing_or_unexecutable_web_helper_or_an_unset_web_store_gets_a_warning_naming_it() {
    let dir = Scratch::new();
    let helper = helper(&dir.0);
    let missing = dir.0.join("gone/paseka-web");
    let text = format!(
        "[engine]\ndefault_route = \"main\"\nweb_helper = \"{}\"\n{WEB_REST}",
        missing.display()
    );
    assert_eq!(
        doctor::web(&config(&dir.0, &text), &no_env),
        Some(ok(&format!(
            "ok web: the web helper {} cannot be read: No such file or directory, so the engine \
             fails at start or at the first web call; run deploy/bootstrap.sh again, which sets \
             them, or fix them in paseka.toml",
            missing.display()
        )))
    );

    let plain = dir.0.join("plain");
    fs::write(&plain, "#!/bin/sh\n").expect("plain");
    fs::set_permissions(&plain, fs::Permissions::from_mode(0o644)).expect("chmod");
    let text = format!(
        "[engine]\ndefault_route = \"main\"\nweb_helper = \"{}\"\n{WEB_REST}",
        plain.display()
    );
    let line = doctor::web(&config(&dir.0, &text), &no_env).expect("a warning");
    assert!(line.ok, "{line:?}");
    assert!(
        line.text.starts_with(&format!(
            "ok web: the web helper {} is not executable, ",
            plain.display()
        )),
        "{line:?}"
    );

    let text = format!(
        "[engine]\ndefault_route = \"main\"\nweb_helper = \"{}\"\n\
         web_base_url = \"https://api.example.com\"\n",
        helper.display()
    );
    assert_eq!(
        doctor::web(&config(&dir.0, &text), &no_env),
        Some(ok(
            "ok web: engine.web_store is unset, so the engine fails at start or at the first web \
             call; run deploy/bootstrap.sh again, which sets them, or fix them in paseka.toml"
        ))
    );
    let store = |name: &str| {
        (name == "PASEKA_ENGINE_WEB_STORE").then(|| std::ffi::OsString::from("/var/example/web"))
    };
    assert_eq!(doctor::web(&config(&dir.0, &text), &store), None);
}

/// The process `pid` in the cgroup of `unit` under the fake process tree `proc`: its executable
/// link to `exe` and its command line `args`.
fn process(proc: &Path, pid: u32, unit: &str, exe: &str, args: &[&str]) {
    let dir = proc.join(pid.to_string());
    fs::create_dir_all(&dir).expect("process dir");
    fs::write(
        dir.join("cgroup"),
        format!("0::/user.slice/user-1000.slice/user@1000.service/paseka.slice/{unit}\n"),
    )
    .expect("cgroup");
    fs::write(dir.join("cmdline"), args.join("\0") + "\0").expect("cmdline");
    std::os::unix::fs::symlink(exe, dir.join("exe")).expect("exe link");
}

/// The hive's units at `dispatcher` (a release under `hive/releases`) and with `tools` as the
/// executable of `paseka-hive-mcp`, `hive/current` at release `v2`; an engine process naming
/// release `v1` beside them. Returns the rollout lines.
fn rollout_on(dir: &Path, dispatcher: &str, tools: &str) -> Vec<Line> {
    rollout_with_gate(dir, dispatcher, tools, None)
}

/// [`rollout_on`] with, when `gate` names a release, a gate of the hive started from that
/// release still running in `paseka-hive.service` as pid 40.
fn rollout_with_gate(dir: &Path, dispatcher: &str, tools: &str, gate: Option<&str>) -> Vec<Line> {
    let hive = dir.join("hive");
    for release in ["v1", "v2"] {
        fs::create_dir_all(hive.join("releases").join(release)).expect("release dir");
    }
    std::os::unix::fs::symlink("releases/v2", hive.join("current")).expect("current");
    let proc = dir.join("proc");
    fs::create_dir_all(proc.join("sys")).expect("proc");
    let root = hive.join("releases").join(dispatcher);
    let python = root.join("venv/bin/python").display().to_string();
    let script = root.join("scripts/hive.py").display().to_string();
    process(
        &proc,
        41,
        "paseka-hive.service",
        "/usr/bin/python3.12",
        &[&python, &script, "daemon", "--interval", "10"],
    );
    process(
        &proc,
        42,
        "paseka-hive-mcp.service",
        tools,
        &["paseka-hive-mcp", "serve"],
    );
    let old = hive
        .join("releases/v1/venv/bin/python")
        .display()
        .to_string();
    process(&proc, 43, "paseka-engine.service", &old, &[&old]);
    if let Some(gate) = gate {
        let python = hive
            .join("releases")
            .join(gate)
            .join("venv/bin/python")
            .display()
            .to_string();
        process(
            &proc,
            40,
            "paseka-hive.service",
            "/usr/bin/python3.12",
            &[
                &python,
                "-m",
                "hive.gate",
                "hive.toml",
                "hive.db",
                "c-1",
                "3",
                "run",
            ],
        );
    }
    let uid = fs::metadata(dir).expect("scratch").uid();
    doctor::rollout(&proc, uid, &hive, "v2")
}

#[test]
fn a_hive_unit_still_running_another_release_gets_a_warning_naming_its_restart() {
    let dir = Scratch::new();
    let tools = dir.0.join("bin/paseka-hive-mcp (deleted)");
    let tools = tools.display().to_string();

    let lines = rollout_on(&dir.0, "v1", &tools);

    assert_eq!(
        lines,
        [
            ok(
                "ok rollout: paseka-hive.service runs the hive release v1 (pid 41), but current \
                 is v2; restart it: systemctl --user restart paseka-hive.service"
            ),
            ok(&format!(
                "ok rollout: paseka-hive-mcp.service runs {tools} (pid 42), a binary no longer \
                 installed, but the installed release is v2; restart it: systemctl --user \
                 restart paseka-hive-mcp.service"
            )),
        ]
    );
}

#[test]
fn hive_units_running_the_current_release_get_no_warning() {
    let dir = Scratch::new();
    let tools = dir.0.join("bin/paseka-hive-mcp").display().to_string();

    assert_eq!(rollout_on(&dir.0, "v2", &tools), []);
}

#[test]
fn a_gate_left_on_an_old_release_by_a_correct_restart_gets_no_warning() {
    let dir = Scratch::new();
    let tools = dir.0.join("bin/paseka-hive-mcp").display().to_string();

    assert_eq!(rollout_with_gate(&dir.0, "v2", &tools, Some("v1")), []);
}

#[test]
fn a_dispatcher_on_an_old_release_beside_a_gate_gets_the_warning_naming_the_dispatcher() {
    let dir = Scratch::new();
    let tools = dir.0.join("bin/paseka-hive-mcp").display().to_string();

    assert_eq!(
        rollout_with_gate(&dir.0, "v1", &tools, Some("v1")),
        [ok(
            "ok rollout: paseka-hive.service runs the hive release v1 (pid 41), but current is \
             v2; restart it: systemctl --user restart paseka-hive.service"
        )]
    );
}

#[test]
fn a_stale_socket_nobody_listens_on_fails_the_sockets_check() {
    let dir = Scratch::new();
    let sock = |name: &str| dir.0.join(name);
    let _held: Vec<UnixListener> = ["c1", "qb"]
        .iter()
        .map(|name| UnixListener::bind(sock(name)).expect("bind"))
        .collect();
    // A dead engine's socket file: bound, then its listener gone, the file left.
    drop(UnixListener::bind(sock("c6")).expect("bind"));
    assert!(sock("c6").exists());
    let stale = config(
        &dir.0,
        &format!(
            "[inbox]\nsocket = \"{}\"\n\n[engine]\nc6_socket = \"{}\"\n\n[qb]\nsocket = \"{}\"\n",
            sock("c1").display(),
            sock("c6").display(),
            sock("qb").display()
        ),
    );
    assert_eq!(
        doctor::sockets(&stale),
        fail(&format!(
            "FAIL sockets: engine.c6_socket {}: connect: Connection refused, \
             start the daemon that binds each or fix the key in {}",
            sock("c6").display(),
            dir.0.join("paseka.toml").display()
        ))
    );
}

const SHOWN: &str = "Id=paseka-engine.service\n\
                     User=owner\n\
                     SocketUser=\n\
                     Environment=PASEKA_CONFIG=/srv/owner/.config/paseka/paseka.toml \
                     XDG_RUNTIME_DIR=/run/user/1000\n\
                     \n\
                     Id=paseka-priv.service\n\
                     User=\n\
                     SocketUser=\n\
                     Environment=\n\
                     \n\
                     Id=paseka-qb-proxy.socket\n\
                     User=\n\
                     SocketUser=owner\n\
                     Environment=\n\
                     \n\
                     Id=paseka-qb-proxy.service\n\
                     User=other\n\
                     SocketUser=\n\
                     Environment=\n";

#[test]
fn the_system_units_of_this_install_are_its_engines_account_and_the_root_units() {
    let ours = Path::new("/srv/owner/.config/paseka/paseka.toml");
    assert_eq!(
        doctor::system_units(SHOWN, Some(ours)),
        [
            "paseka-engine.service",
            "paseka-priv.service",
            "paseka-qb-proxy.socket"
        ]
    );
    let theirs = Path::new("/srv/someone/.config/paseka/paseka.toml");
    assert_eq!(
        doctor::system_units(SHOWN, Some(theirs)),
        ["paseka-priv.service"]
    );
    assert_eq!(doctor::system_units(SHOWN, None), ["paseka-priv.service"]);
    assert_eq!(doctor::system_units("", Some(ours)), Vec::<&str>::new());
}

#[test]
fn a_dead_system_engine_fails_the_units_check_naming_its_system_commands() {
    let user = ["paseka-inbox.service", "paseka-tg.service"];
    let system = ["paseka-engine.service", "paseka-qb-proxy.socket"];
    let of = |system_states: &'static str| {
        doctor::units_of(&[
            Enabled {
                system: false,
                units: &user,
                states: "active\nactive\n",
            },
            Enabled {
                system: true,
                units: &system,
                states: system_states,
            },
        ])
    };
    assert_eq!(
        of("active\nactive\n"),
        ok(
            "ok units: 4 enabled, all active: paseka-inbox.service, paseka-tg.service, \
            system paseka-engine.service, system paseka-qb-proxy.socket"
        )
    );
    assert_eq!(
        of("inactive\nactive\n"),
        fail(
            "FAIL units: enabled but not active: system paseka-engine.service (inactive), \
             see systemctl status paseka-engine.service and journalctl -u paseka-engine.service"
        )
    );
    assert!(!of("active\n").ok);
    assert_eq!(
        doctor::units_of(&[
            Enabled {
                system: false,
                units: &[],
                states: "",
            },
            Enabled {
                system: true,
                units: &[],
                states: "",
            },
        ]),
        ok("ok units: no paseka user or system unit of this install is enabled")
    );
}

fn health() -> Health {
    serde_json::from_str(r#"{"status":"ok","api_version":"v1","version":"0.2.0","uptime_s":3}"#)
        .expect("health")
}

fn routes(body: &str) -> RoutesAnswer {
    serde_json::from_str(body).expect("routes")
}

/// The `qb login` todo of the login `deploy/bootstrap.sh` sets up.
fn claude_login() -> String {
    doctor::qb_login("anthropic-1", Some("oauth_anthropic"))
}

#[test]
fn qb_fails_with_the_qb_login_todo_when_no_login_can_serve_the_turn_route() {
    let main = ["main".to_owned()];
    let sock = "/run/user/1000/qb-gateway/gateway.sock";
    let line = doctor::qb_routes(
        sock,
        &health(),
        &main,
        &routes(
            r#"{"routes":[{"alias":"main","state":"unavailable","vendor":"anthropic","model":"m"}]}"#,
        ),
        &claude_login(),
    );
    assert_eq!(
        line,
        fail(&format!(
            "FAIL qb: health ok at {sock} (0.2.0), but route main is unavailable: no login of the \
             gateway can serve it (not signed in, credential missing or rejected, or qbd down), \
             check the route names in gateway.toml and systemctl status qbd.socket; {}",
            claude_login()
        ))
    );
    assert!(line.text.contains(QB_CODE_FILE), "{}", line.text);
    assert!(
        line.text
            .ends_with(&format!("run as this account: {QB_TERMINAL}")),
        "{}",
        line.text
    );

    let unknown = doctor::qb_routes(
        sock,
        &health(),
        &main,
        &routes(r#"{"routes":[{"alias":"small","state":"ready"}]}"#),
        &claude_login(),
    );
    assert!(!unknown.ok);
    assert!(
        unknown
            .text
            .contains("route main is not a route of the gateway")
            && unknown.text.contains("qb login"),
        "{}",
        unknown.text
    );
    assert!(
        !doctor::qb_routes(
            sock,
            &health(),
            &main,
            &routes(r#"{"routes":[]}"#),
            &claude_login()
        )
        .ok
    );

    let waits = doctor::qb_routes(
        sock,
        &health(),
        &main,
        &routes(r#"{"routes":[{"alias":"main","state":"exhausted","resets_at":86400}]}"#),
        &claude_login(),
    );
    assert_eq!(
        waits,
        fail(&format!(
            "FAIL qb: health ok at {sock} (0.2.0), but route main is exhausted until \
             1970-01-02T00:00:00Z: every login of it waits, wait for the reset or add a login \
             to the gateway"
        ))
    );
}

/// The root command that hands the sign-in page's code#state to the waiting `qb login`.
const QB_CODE_FILE: &str =
    "sudo sh /var/lib/paseka/bootstrap.<account>.sh --user <account> --qb-code-file -";
/// The command for a shell of the account at a terminal.
const QB_TERMINAL: &str = "stty -echo; qb login --config $HOME/.config/qb/gateway.toml \
                           anthropic-1 && XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user \
                           reload qb-gateway.service; stty echo";

#[test]
fn the_qb_login_todo_gives_the_url_and_code_first_and_ends_with_the_terminal_command() {
    let todo = &claude_login();
    let rerun = todo
        .find(
            "sign the gateway in by URL and code: run the install again as root, sudo sh \
             /var/lib/paseka/bootstrap.<account>.sh --user <account>, <account> being this \
             account",
        )
        .expect("the install run again");
    let url = todo
        .find(
            "without a terminal it prints a URL: open it in a browser on any device, sign in \
             with the Claude account of the subscription and within 30 minutes pipe the \
             code#state the page shows into this command as root: ",
        )
        .expect("the URL");
    let code = todo.find(QB_CODE_FILE).expect("the code");
    let terminal = todo.find("; or, at a terminal").expect("the terminal");
    assert!(rerun < url && url < code && code < terminal, "{todo}");
    // The text after its one `run as this account: ` pastes into a shell of the account.
    assert_eq!(todo.matches("run as this account: ").count(), 1, "{todo}");
    assert_eq!(
        todo.split_once("run as this account: ")
            .map(|(_, command)| command),
        Some(QB_TERMINAL)
    );
}

#[test]
fn qb_passes_when_every_turn_route_is_ready() {
    let sock = "/run/user/1000/qb-gateway/gateway.sock";
    let both = ["main".to_owned(), "compact".to_owned()];
    let answer = routes(
        r#"{"routes":[{"alias":"compact","state":"ready"},
                      {"alias":"main","state":"ready","vendor":"anthropic","model":"m"}]}"#,
    );
    assert_eq!(
        doctor::qb_routes(sock, &health(), &both, &answer, &claude_login()),
        ok(&format!(
            "ok qb: health ok at {sock} (0.2.0), route main ready anthropic/m, route compact ready"
        ))
    );
    let one_down = routes(
        r#"{"routes":[{"alias":"compact","state":"unavailable"},
                      {"alias":"main","state":"ready"}]}"#,
    );
    assert!(!doctor::qb_routes(sock, &health(), &both, &one_down, &claude_login()).ok);
}

#[test]
fn the_turn_routes_are_the_default_route_and_the_ones_the_config_sets() {
    let dir = Scratch::new();
    let routes = doctor::turn_routes(&config(
        &dir.0,
        "[engine]\ndefault_route = \"main\"\n\n[engine.compression]\nroute = \"main\"\n\n\
         [engine.no_ask_guard]\nroute = \"guard\"\n",
    ))
    .expect("routes");
    assert_eq!(routes, ["main", "guard"]);
    let missing = doctor::turn_routes(&config(&dir.0, "[engine]\nbot_name = \"Buzz\"\n"));
    assert_eq!(missing, Err("missing engine.default_route".to_owned()));
}

/// A gateway config in `dir` of the form `deploy/qb/gateway.toml.in` fills: the one login `name`
/// of kind `kind` with its credential under `dir/credentials` and the route `main` open to every
/// login.
fn gateway(dir: &Path, name: &str, kind: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let path = dir.join("gateway.toml");
    let credential = dir.join(format!("credentials/{name}.json"));
    fs::write(
        &path,
        format!(
            "socket = \"{0}/gateway.sock\"\nqbd_socket = \"/run/qb/qb.sock\"\n\
             qbd_bearer_file = \"{0}/credentials/qbd-bearer\"\n\n[[logins]]\n\
             name = \"{name}\"\nkind = \"{kind}\"\ncredentials = \"{1}\"\n\n\
             [[routes]]\nalias = \"main\"\nrole = \"paseka\"\ndifficulty = 1\n",
            dir.display(),
            credential.display()
        ),
    )
    .expect("gateway.toml");
    (path, credential)
}

fn ready_main() -> Line {
    doctor::qb_routes(
        "/run/user/1000/qb-gateway/gateway.sock",
        &health(),
        &["main".to_owned()],
        &routes(r#"{"routes":[{"alias":"main","state":"ready"}]}"#),
        &claude_login(),
    )
}

#[test]
fn qb_fails_on_a_ready_route_when_the_gateway_login_has_no_credential() {
    let dir = Scratch::new();
    let (path, credential) = gateway(&dir.0, "anthropic-1", "oauth_anthropic");
    let main = ["main".to_owned()];
    let routes = ready_main();
    assert!(routes.ok, "{}", routes.text);
    let line = doctor::qb_signed_in(routes, &path, &main);
    assert_eq!(
        line,
        fail(&format!(
            "FAIL qb: health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), route main \
             ready, but the model is not connected: login anthropic-1 has no credential at {} \
             (qb login not done), {}",
            credential.display(),
            claude_login()
        ))
    );
    assert!(line.text.contains(QB_CODE_FILE), "{}", line.text);
    assert!(
        line.text
            .ends_with(&format!("run as this account: {QB_TERMINAL}")),
        "{}",
        line.text
    );

    fs::create_dir(dir.0.join("credentials")).expect("credentials dir");
    fs::write(&credential, "{}").expect("credential");
    assert_eq!(
        doctor::qb_signed_in(ready_main(), &path, &main),
        ok(
            "ok qb: health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), route main \
            ready, credential of login anthropic-1 present"
        )
    );
}

/// The command for a shell of the account that signs in login `chatgpt-1` at a terminal.
const CHATGPT_TERMINAL: &str = "stty -echo; qb login --config $HOME/.config/qb/gateway.toml \
                                chatgpt-1 && XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl \
                                --user reload qb-gateway.service; stty echo";

/// `line` fails naming login `chatgpt-1` without `credential` and its sign-in steps once, and no
/// step of the `oauth_anthropic` sign-in.
fn asks_for_the_chatgpt_sign_in(line: &Line, credential: &Path) {
    assert!(!line.ok, "{}", line.text);
    for part in [
        format!(
            "login chatgpt-1 has no credential at {} (qb login not done)",
            credential.display()
        ),
        "sign in with the ChatGPT account and within 30 minutes pipe the full address of the \
         localhost page the browser then fails to load \
         (http://localhost:1455/auth/callback?code=...) into this command as root: "
            .to_owned(),
        QB_CODE_FILE.to_owned(),
    ] {
        assert!(line.text.contains(&part), "{part}: {}", line.text);
    }
    assert!(
        line.text
            .ends_with(&format!("run as this account: {CHATGPT_TERMINAL}")),
        "{}",
        line.text
    );
    assert_eq!(
        line.text.matches("sign the gateway in").count(),
        1,
        "{}",
        line.text
    );
    for claude in ["anthropic-1", "Claude", "code#state"] {
        assert!(!line.text.contains(claude), "{claude}: {}", line.text);
    }
}

#[test]
fn qb_asks_a_chatgpt_install_to_sign_in_its_chatgpt_login() {
    let dir = Scratch::new();
    let (path, credential) = gateway(&dir.0, "chatgpt-1", "chatgpt_oauth");
    let main = ["main".to_owned()];
    asks_for_the_chatgpt_sign_in(
        &doctor::qb_signed_in(ready_main(), &path, &main),
        &credential,
    );

    let doctor::Credentials::Missing(missing) = doctor::gateway_credentials(&path, &main) else {
        panic!("chatgpt-1 has no credential");
    };
    let down = doctor::qb_routes(
        "/run/user/1000/qb-gateway/gateway.sock",
        &health(),
        &main,
        &routes(r#"{"routes":[{"alias":"main","state":"unavailable"}]}"#),
        &doctor::sign_in(&missing),
    );
    asks_for_the_chatgpt_sign_in(&doctor::qb_signed_in(down, &path, &main), &credential);

    fs::create_dir(dir.0.join("credentials")).expect("credentials dir");
    fs::write(&credential, "{}").expect("credential");
    assert_eq!(
        doctor::qb_signed_in(ready_main(), &path, &main),
        ok(
            "ok qb: health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), route main \
            ready, credential of login chatgpt-1 present"
        )
    );
}

#[test]
fn a_login_of_another_kind_gets_the_claude_sign_in_under_its_own_name() {
    let dir = Scratch::new();
    let (path, credential) = gateway(&dir.0, "key-1", "api_key");
    let line = doctor::qb_signed_in(ready_main(), &path, &["main".to_owned()]);
    assert_eq!(
        line,
        fail(&format!(
            "FAIL qb: health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), route main \
             ready, but the model is not connected: login key-1 has no credential at {} \
             (qb login not done), {}",
            credential.display(),
            claude_login().replace("anthropic-1", "key-1")
        ))
    );
}

#[test]
fn qb_passes_with_a_gateway_config_holding_a_float_spend_cap_and_prices() {
    let dir = Scratch::new();
    let path = dir.0.join("gateway.toml");
    let credential = dir.0.join("anthropic-1.json");
    fs::write(&credential, "{}").expect("credential");
    fs::write(
        &path,
        "socket = \"/run/q.sock\"\n\n[[logins]]\nname = \"anthropic-1\"\n\
         kind = \"oauth_anthropic\"\ncredentials = \"anthropic-1.json\"\nspend_cap = 10.0\n\n\
         [[models]]\nname = \"m\"\ninput = 4.0\noutput = 2e1\ncache_read = 0.2\n\n\
         [[routes]]\nalias = \"main\"\nrole = \"paseka\"\ndifficulty = 1\n",
    )
    .expect("gateway.toml");
    let main = ["main".to_owned()];
    assert_eq!(
        doctor::gateway_credentials(&path, &main),
        doctor::Credentials::Present(vec!["anthropic-1".to_owned()])
    );
    assert_eq!(
        doctor::qb_signed_in(ready_main(), &path, &main),
        ok(
            "ok qb: health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), route main \
            ready, credential of login anthropic-1 present"
        )
    );
}

/// The skeleton of a live qb gateway config that qb serves with: quoted keys in table names,
/// dotted tables, dotted arrays of tables and an inline table, besides floats (ADR-0136).
const QB_LIVE_GATEWAY: &str = r#"
socket = "/run/user/1000/qb-gateway/gateway.sock"
qbd_socket = "/run/qb/qb.sock"
qbd_bearer_file = "credentials/qbd-bearer"
max_attempts = 3

spend_file = "state/spend.json"

audit_file = "state/audit.jsonl"

[[logins]]
name = "login-a"
kind = "oauth_anthropic"
api = "messages"
credentials = "credentials/login-a.json"
spend_cap = 25.5

[[logins]]
name = "login-b"
kind = "oauth_anthropic"
api = "messages"
credentials = "credentials/login-b.json"
spend_cap = 10.0

[[logins]]
name = "login-c"
kind = "api_key"
api = "messages"
credentials = "credentials/login-c.json"
spend_cap = 0.5

[[routes]]
alias = "main"
role = "paseka"
vendor = "vendor-a"
model = "model-large"
difficulty = 2
expected_minutes = 5
logins = ["login-a", "login-c"]

[[routes]]
alias = "compact"
role = "paseka"
vendor = "vendor-a"
model = "model-small"
difficulty = 1
expected_minutes = 1
logins = ["login-b"]

[prices."model-huge"]
input = 15.0
output = 75.0
cache_read = 1.5
cache_write = 18.75

[prices."model-large"]
input = 3.0
output = 15.0
cache_read = 0.3
cache_write = 3.75

[prices."model-small"]
input = 1.0
output = 5.0
cache_read = 0.1
cache_write = 1.25

[usage]
file = "state/usage.jsonl"
keep_days = 30

[fronts]
models = { "model-large-2026" = "main", "model-small-2026" = "compact" }
listen = "127.0.0.1:18080"
ping_interval_s = 15
rotate_grace_s = 300
grace_file = "state/grace.json"

[[fronts.clients]]
name = "client-a"
token_file = "credentials/client-a.token"
routes = ["main"]

[[fronts.clients]]
name = "client-b"
token_file = "credentials/client-b.token"
routes = ["main", "compact"]

[fronts.messages]
vendor = "vendor-a"

[fronts.openai]
vendor = "vendor-a"
max_tokens = 8192
"#;

#[test]
fn qb_reads_a_live_gateway_config_with_quoted_dotted_and_inline_tables() {
    let dir = Scratch::new();
    let path = dir.0.join("gateway.toml");
    fs::write(&path, QB_LIVE_GATEWAY).expect("gateway.toml");
    fs::create_dir(dir.0.join("credentials")).expect("credentials dir");
    let credential = dir.0.join("credentials/login-a.json");
    fs::write(&credential, "{}").expect("credential");
    let main = ["main".to_owned()];
    assert_eq!(
        doctor::gateway_credentials(&path, &main),
        doctor::Credentials::Present(vec!["login-a".to_owned()])
    );
    assert_eq!(
        doctor::qb_signed_in(ready_main(), &path, &main),
        ok(
            "ok qb: health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), route main \
            ready, credential of login login-a present"
        )
    );
    // Route compact runs only on login-b, which has no credential file.
    assert_eq!(
        doctor::gateway_credentials(&path, &["main".to_owned(), "compact".to_owned()]),
        doctor::Credentials::Missing(vec![doctor::Login {
            name: "login-b".to_owned(),
            kind: Some("oauth_anthropic".to_owned()),
            credential: dir.0.join("credentials/login-b.json"),
        }])
    );

    // Without login-a's credential the ready route main fails as before.
    fs::remove_file(&credential).expect("remove credential");
    let line = doctor::qb_signed_in(ready_main(), &path, &main);
    assert!(!line.ok, "{}", line.text);
    assert!(
        line.text.contains(&format!(
            "but the model is not connected: login login-a has no credential at {}, login \
             login-c has no credential at {} (qb login not done)",
            credential.display(),
            dir.0.join("credentials/login-c.json").display()
        )) && !line.text.contains("gateway config"),
        "{}",
        line.text
    );

    // A malformed [[logins]] in the same file is still reported with its line.
    let broken = QB_LIVE_GATEWAY.replace(
        "credentials = \"credentials/login-b.json\"",
        "credentials = \"credentials/login-b.json",
    );
    fs::write(&path, broken).expect("gateway.toml");
    let line = doctor::qb_signed_in(ready_main(), &path, &main);
    assert!(
        !line.ok
            && line.text.contains(&format!(
                "but gateway config {}: line 22: unterminated string",
                path.display()
            )),
        "{}",
        line.text
    );
}

#[test]
fn qb_keeps_the_routes_verdict_without_a_gateway_config() {
    let dir = Scratch::new();
    let path = dir.0.join("absent/gateway.toml");
    assert_eq!(
        doctor::qb_signed_in(ready_main(), &path, &["main".to_owned()]),
        ok(&format!(
            "ok qb: health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), route main \
             ready; credential not checked: no gateway config at {}",
            path.display()
        ))
    );
    let down = doctor::qb_routes(
        "/run/user/1000/qb-gateway/gateway.sock",
        &health(),
        &["main".to_owned()],
        &routes(r#"{"routes":[{"alias":"main","state":"unavailable"}]}"#),
        &claude_login(),
    );
    assert_eq!(
        doctor::qb_signed_in(down.clone(), &path, &["main".to_owned()]),
        down
    );
}

/// The routes line of the gateway the tests' `ready_main` asks, with the route `main` in `state`.
fn main_in(state: &str) -> Line {
    doctor::qb_routes(
        "/run/user/1000/qb-gateway/gateway.sock",
        &health(),
        &["main".to_owned()],
        &routes(&format!(
            r#"{{"routes":[{{"alias":"main","state":"{state}","resets_at":86400}}]}}"#
        )),
        &claude_login(),
    )
}

#[test]
fn a_failing_routes_line_names_the_missing_credential_and_keeps_the_qb_login_todo() {
    let dir = Scratch::new();
    let (path, credential) = gateway(&dir.0, "anthropic-1", "oauth_anthropic");
    let main = ["main".to_owned()];
    let down = main_in("unavailable");
    assert!(!down.ok, "{}", down.text);
    let line = doctor::qb_signed_in(down.clone(), &path, &main);
    assert_eq!(
        line,
        fail(&format!(
            "FAIL qb: the model is not connected: login anthropic-1 has no credential at {} \
             (qb login not done); health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), \
             but route main is unavailable: no login of the gateway can serve it (not signed in, \
             credential missing or rejected, or qbd down), check the route names in \
             gateway.toml and systemctl status qbd.socket; {}",
            credential.display(),
            claude_login()
        ))
    );

    let waits = doctor::qb_signed_in(main_in("exhausted"), &path, &main);
    assert_eq!(
        waits,
        fail(&format!(
            "FAIL qb: the model is not connected: login anthropic-1 has no credential at {} \
             (qb login not done); health ok at /run/user/1000/qb-gateway/gateway.sock (0.2.0), \
             but route main is exhausted until 1970-01-02T00:00:00Z: every login of it waits, \
             wait for the reset or add a login to the gateway; {}",
            credential.display(),
            claude_login()
        ))
    );
    assert!(
        waits
            .text
            .ends_with(&format!("run as this account: {QB_TERMINAL}")),
        "{}",
        waits.text
    );

    fs::create_dir(dir.0.join("credentials")).expect("credentials dir");
    fs::write(&credential, "{}").expect("credential");
    assert_eq!(doctor::qb_signed_in(down.clone(), &path, &main), down);
}

#[test]
fn only_the_logins_a_turn_route_lists_count_and_a_bad_gateway_config_fails() {
    let dir = Scratch::new();
    let path = dir.0.join("gateway.toml");
    let signed = dir.0.join("b.json");
    fs::write(&signed, "{}").expect("credential");
    let main = ["main".to_owned()];
    fs::write(
        &path,
        "socket = \"/run/q.sock\"\n\n[[logins]]\nname = \"a\"\ncredentials = \"a.json\"\n\n\
         [[logins]]\nname = \"b\"\ncredentials = \"b.json\"\n\n[[routes]]\nalias = \"main\"\n\
         logins = [\"a\"]\n\n[[routes]]\nalias = \"other\"\nlogins = [\"b\"]\n",
    )
    .expect("gateway.toml");
    let line = doctor::qb_signed_in(ready_main(), &path, &main);
    assert!(!line.ok, "{}", line.text);
    assert!(
        line.text.contains(&format!(
            "login a has no credential at {} (qb login not done)",
            dir.0.join("a.json").display()
        )) && !line.text.contains("login b "),
        "{}",
        line.text
    );
    assert_eq!(
        doctor::gateway_credentials(&path, &["other".to_owned()]),
        doctor::Credentials::Present(vec!["b".to_owned()])
    );

    for (text, reason) in [
        ("socket = \"/run/q.sock\"\n", "it names no [[logins]]"),
        (
            "[[logins]]\nname = \"a\"\n",
            "login a (line 1) has no credentials path",
        ),
        (
            "[[logins]]\nname = \"a\"\ncredentials = \"a.json\n",
            "line 3: unterminated string",
        ),
        ("a = 1\nb = { c = 1\n", "line 2: unterminated inline table"),
    ] {
        fs::write(&path, text).expect("gateway.toml");
        let line = doctor::qb_signed_in(ready_main(), &path, &main);
        assert!(
            !line.ok
                && line
                    .text
                    .contains(&format!("but gateway config {}: {reason}", path.display())),
            "{text:?}: {}",
            line.text
        );
    }
}

fn newest(tag: &str, fallback: bool) -> impl FnOnce(Channel) -> Result<Newest, String> {
    let tag = tag.to_owned();
    move |_| Ok(Newest { tag, fallback })
}

#[test]
fn nightly_takes_the_highest_release_not_the_first_listed() {
    let list = |tags: &[&str]| -> Vec<serde_json::Value> {
        tags.iter()
            .map(|tag| serde_json::json!({ "tag_name": tag }))
            .collect()
    };
    // Saturday: the day's release is created after the night's nightly and listed first.
    assert_eq!(
        doctor::highest_release(&list(&[
            "v0.4.0",
            "v0.4.1-nightly.20261212",
            "v0.3.9-nightly.20261211",
        ]))
        .as_deref(),
        Some("v0.4.1-nightly.20261212")
    );
    // A release is above its own pre-releases; a numeric identifier is compared as a number.
    assert_eq!(
        doctor::highest_release(&list(&[
            "v0.4.1-nightly.20261212",
            "v0.4.1",
            "v0.4.1-nightly.9",
        ]))
        .as_deref(),
        Some("v0.4.1")
    );
    // Tags of another shape are passed over; with none of the shape, the first listed.
    assert_eq!(
        doctor::highest_release(&list(&["latest", "v0.1.0", "nightly"])).as_deref(),
        Some("v0.1.0")
    );
    assert_eq!(
        doctor::highest_release(&list(&["latest", "nightly"])).as_deref(),
        Some("latest")
    );
    assert_eq!(doctor::highest_release(&[]), None);
}

#[test]
fn release_tags_sort_in_semver_order() {
    for (newer, older) in [
        ("v0.1.1", "v0.1.0"),
        ("v0.2.0", "v0.1.9"),
        ("v0.1.10", "v0.1.9"),
        ("v1.0.0", "v0.99.99"),
        ("v0.1.0", "v0.1.0-alpha.12"),
        ("v0.1.0-alpha.12", "v0.1.0-alpha.9"),
        ("v0.1.0-alpha.10", "v0.1.0-alpha"),
        ("v0.1.0-beta", "v0.1.0-alpha.99"),
        ("v0.1.0-alpha.beta", "v0.1.0-alpha.1"),
        ("v0.1.1-nightly.20261209", "v0.1.0"),
        ("v0.1.1-nightly.20261210", "v0.1.1-nightly.20261209"),
    ] {
        assert_eq!(
            doctor::semver_newer(newer, older),
            Some(true),
            "{newer} > {older}"
        );
        assert_eq!(
            doctor::semver_newer(older, newer),
            Some(false),
            "{older} < {newer}"
        );
    }
    assert_eq!(doctor::semver_newer("v0.1.0", "v0.1.0"), Some(false));
    assert_eq!(
        doctor::semver_newer("v0.1.0+build.2", "v0.1.0"),
        Some(false)
    );
    for wrong in [
        "nightly",
        "v0.1",
        "v0.1.0.1",
        "v0.x.0",
        "v0.1.0-",
        "v0.1.0-a..b",
    ] {
        assert_eq!(doctor::semver_newer(wrong, "v0.1.0"), None, "{wrong}");
    }
}

#[test]
fn the_release_tag_of_a_build_identity_is_its_describe_tag() {
    assert_eq!(
        doctor::installed_tag("v0.1.0-alpha.12-0-g1a2b3c4"),
        Some("v0.1.0-alpha.12")
    );
    assert_eq!(
        doctor::installed_tag("v0.1.0-5-gabcdef0-dirty"),
        Some("v0.1.0")
    );
    for other in [
        "unreleased",
        "untagged-42-g1a2b3c4",
        "v0.1.0",
        "v0.1.0-x-g12",
        "main-0-g1a2b",
    ] {
        assert_eq!(doctor::installed_tag(other), None, "{other}");
    }
}

#[test]
fn the_channel_is_the_recorded_one_else_stable() {
    assert_eq!(Channel::of_record(Some("nightly\n")), Channel::Nightly);
    assert_eq!(Channel::of_record(Some("stable\n")), Channel::Stable);
    assert_eq!(Channel::of_record(Some("alpha\n")), Channel::Stable);
    assert_eq!(Channel::of_record(None), Channel::Stable);
}

#[test]
fn the_update_check_says_when_a_newer_release_of_the_channel_is_out() {
    assert_eq!(
        doctor::update(
            "v0.1.0-0-g1a2b3c4",
            Channel::Stable,
            newest("v0.1.1", false)
        ),
        ok(
            "ok update: v0.1.1 is out on channel stable, newer than the installed v0.1.0; rerun \
            the install command to upgrade (docs/install.md, Upgrade)"
        )
    );
    assert_eq!(
        doctor::update(
            "v0.1.0-alpha.12-3-g1a2b3c4",
            Channel::Stable,
            newest("v0.1.0-alpha.13", true)
        ),
        ok(
            "ok update: v0.1.0-alpha.13 is out on channel stable (no stable release yet, so the \
            newest release of any channel), newer than the installed v0.1.0-alpha.12-3-g1a2b3c4; \
            rerun the install command to upgrade (docs/install.md, Upgrade)"
        )
    );
    assert_eq!(
        doctor::update(
            "v0.1.1-0-g1a2b3c4",
            Channel::Nightly,
            newest("v0.1.2-nightly.20261209", false)
        ),
        ok(
            "ok update: v0.1.2-nightly.20261209 is out on channel nightly, newer than the \
            installed v0.1.1; rerun the install command to upgrade (docs/install.md, Upgrade)"
        )
    );
}

#[test]
fn the_update_check_passes_without_a_newer_release_and_when_it_cannot_ask() {
    assert_eq!(
        doctor::update(
            "v0.1.0-0-g1a2b3c4",
            Channel::Stable,
            newest("v0.1.0", false)
        ),
        ok("ok update: v0.1.0 on channel stable, the newest release")
    );
    assert_eq!(
        doctor::update(
            "v0.1.0-4-g1a2b3c4-dirty",
            Channel::Stable,
            newest("v0.1.0", false)
        ),
        ok("ok update: v0.1.0-4-g1a2b3c4-dirty on channel stable, the newest release")
    );
    assert_eq!(
        doctor::update(
            "v0.1.2-nightly.20261209-0-g1a2b3c4",
            Channel::Stable,
            newest("v0.1.1", false)
        ),
        ok(
            "ok update: v0.1.2-nightly.20261209 on channel stable, newer than its newest release \
            v0.1.1"
        )
    );
    assert_eq!(
        doctor::update("unreleased", Channel::Nightly, newest("v0.1.1", false)),
        ok(
            "ok update: this build unreleased is not a release; the newest release on channel \
            nightly is v0.1.1"
        )
    );
    assert_eq!(
        doctor::update(
            "v0.1.0-0-g1a2b3c4",
            Channel::Stable,
            newest("latest", false)
        ),
        ok(
            "ok update: not checked: the newest release latest on channel stable is not a semver \
            tag"
        )
    );
    assert_eq!(
        doctor::update("v0.1.0-0-g1a2b3c4", Channel::Stable, |_| Err(
            "curl: (6) Could not resolve host: api.github.com".to_owned()
        )),
        ok("ok update: not checked: curl: (6) Could not resolve host: api.github.com")
    );
}
