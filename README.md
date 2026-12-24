# paseka

> **If you are an AI agent installing Paseka for your user, read [docs/install-agent.md](docs/install-agent.md).**

[![CI](https://github.com/pasekahq/paseka/actions/workflows/ci.yml/badge.svg)](https://github.com/pasekahq/paseka/actions/workflows/ci.yml)
[![OpenSSF Scorecard](https://api.scorecard.dev/projects/github.com/pasekahq/paseka/badge)](https://scorecard.dev/viewer/?uri=github.com/pasekahq/paseka)
[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue)](LICENSE)

A personal AI assistant that runs on your own server and talks to you in Telegram. It remembers
your life, keeps your secrets out of the chat and the model's context, and can be managed from a
web dashboard. Written in Rust: small static binaries, tiny memory use, no daemon wakes up when idle.

**Status: alpha.** Pre-releases are for testers who can follow a runbook and read a failing
check, not for general use.

## Install

**Step 0, recommended: harden the server.** Before installing, run the Ansible playbook
[`deploy/ansible/hardening.yml`](deploy/ansible/README.md) from your computer: ssh keys only
(post-quantum, OpenSSH 10.6+ on your side), no root or password logins, a firewall, fail2ban and
automatic security updates. Root logins are off afterwards, so run the install below with `sudo`
from the account the playbook let in.

**Step 1, install.** On a fresh Ubuntu 24.04 host, as root, for the account that will own the assistant:

```sh
curl -fsSL https://raw.githubusercontent.com/pasekahq/paseka/main/deploy/bootstrap.sh | sh -s -- --user <account>
```

It installs the newest stable [release](https://github.com/pasekahq/paseka/releases), the weekly
Saturday one (`--channel nightly` takes the newest build of `main` instead), which holds the
binaries, the task hive with its own Python venv and the systemd user units. It asks for your
Telegram bot token and id, and starts the services: the bot, the memory archive, the garden of
facts with its vector search and night gardener, backups, the dashboard, the task hive, and the
plugins, which stay off until you say yes when the bot offers one (`--profile minimal` leaves out
the memory, the garden, the backups and the hive). For a ChatGPT subscription instead of Claude,
add `--provider chatgpt`: the hive then stays out, and the sign-in and OpenAI's terms are in
[install](docs/install.md).

- **Upgrade:** run the same command again and press Enter at each question to keep the answer.
  It stays on the install's channel and runs the newest release's own `bootstrap.sh`, which
  upgrades an install of v0.1.0-alpha.9 or later in place: it migrates the stores, keeps your config, credentials and data, and
  restarts what changed. `--tag <tag>` installs a given release instead. Upgrades only go
  forward: an older release may refuse the stores a newer one wrote, so there is no downgrade (a
  nightly install switched to stable waits for the next stable release). `paseka doctor` says when
  a newer release of your channel is out. An
  install older than v0.1.0-alpha.9 is not upgraded: remove it with `--uninstall` and install
  again.
- **Config:** `~/.config/paseka/paseka.toml` and the bot token beside it, both written by the
  installer. It also writes the hive's config `~/.config/paseka/hive.toml`, once: edit it in
  place. With `--profile minimal` the hive is off; running the command again with
  `--profile full` sets it up with the rest of that profile, or
  [write the file by hand](docs/install.md#hive).
- **Check:** as the account, `~/.local/bin/paseka doctor` prints one `ok` or `FAIL` line per
  check, with what to do for each `FAIL`; exit 0 means everything is up.
- **Install through an agent:** an agent can run both steps over ssh for you, without a terminal.
  It passes the answers as flags (`--token-file <file> --owner-id <id>`, optionally `--lang` and
  `--bot-name`). The install then prints a sign-in URL for the model: open it, sign in with your
  Claude subscription and give the agent the `code#state` the page shows, which it pipes into
  `sudo sh /var/lib/paseka/bootstrap.<account>.sh --user <account> --qb-code-file -` within 30
  minutes. You never need a shell on the server. Nobody can open the URL in a browser? Sign
  in with a Claude Code token instead: [headless sign-in](docs/install.md#headless-sign-in).
  The agent's guide, from renting a server to the bot's first answer:
  [docs/install-agent.md](docs/install-agent.md).

Without root, verifying downloads and the other options: [docs/install.md](docs/install.md).

These pages follow `main` and may be ahead of the stable release the command installs. When a flag
or a command they name is missing, read them at the installed tag, the start of what
`paseka --version` prints: `https://github.com/pasekahq/paseka/tree/<tag>`.

## What next

1. Write to the bot. To open the dashboard, send it `/dashboard`, or run `paseka-api login` on the
   server ([dashboard](docs/dashboard.md)).
2. `/secret`: save a password or a key so that the assistant can use it without seeing it. Open the
   form on a phone or in Telegram Desktop, not in Telegram Web ([secrets](docs/secrets.md), with
   the limits: a transformed value is not masked).
3. Plugins: the food journal with calories and protein, finances, sport and movement, Garmin. The
   bot offers them itself and turns one on when you agree; or run `paseka plugin enable nutrition`
   ([plugins](docs/plugins.md)).
4. `/bug`: report a fault. Only what you approve leaves the server ([feedback](docs/feedback.md)).

## What is inside

A cargo workspace of independent modules that talk only over language-neutral contracts: the
agent loop, the Telegram channel, the owner inbox, the memory archive and the garden of facts
about your life, source connectors, the web dashboard. Standalone products such as the
[quota balancer](https://github.com/pasekahq/quota-balancer) live in their own repositories.

## Documentation

- [Installing through an AI agent](docs/install-agent.md)
- [Server hardening](deploy/ansible/README.md), [install, upgrade and release](docs/install.md), [systemd units](docs/systemd.md),
  [example config](docs/paseka.example.toml), [resource budgets](docs/budgets.md)
- [Command line](docs/cli.md), [web dashboard](docs/dashboard.md), [secrets](docs/secrets.md),
  [plugins and nutrition](docs/plugins.md), [skills](docs/skills.md), [feedback](docs/feedback.md),
  [source connectors](docs/connectors.md)
- [Backup and restore](docs/runbooks/backup-restore.md),
  [moving to a fresh host](docs/runbooks/fresh-host-restore.md),
  [nightly updates with a rollback](docs/runbooks/canary.md),
  [IO and CPU classes](docs/runbooks/io-classes.md),
  [importing a places list](docs/runbooks/places-import.md)
- [README in Russian](README.ru.md)

For developers: [docs/dev/](docs/dev/) (architecture and ADRs, contracts, development, testing,
modules, roadmap, internal runbooks).

## Contribute

The project is built by AI agents with human review; if you have spare tokens, help us finish it.
Pick an issue labelled
[`help wanted`](https://github.com/pasekahq/paseka/issues?q=is%3Aissue+is%3Aopen+label%3A%22help+wanted%22)
or [`good first issue`](https://github.com/pasekahq/paseka/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22),
claim it with a comment, and send one pull request per issue. Rules, checks and the license of
contributions: [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0-only](LICENSE). If you run a modified `paseka` for users over a network, section 13
asks you to offer them its source. Third-party notices: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
