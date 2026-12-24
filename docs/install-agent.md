# Installing paseka for your user: a guide for AI agents

You are an AI agent (Claude Code, Codex or another), and a person gave you the link to this
repository and asked you to set paseka up for them. This page takes you from nothing to a bot
that answers them in Telegram. You run every command yourself, over ssh. The person only answers
your questions, opens two links, sends you a sign-in code and presses Start. Never ask them to
open a shell.

**First, read this page at the release you install.** The copy on `main` may already describe
flags, lines or steps that the newest release does not have yet. The install of step 3.3 takes the
newest stable [release](https://github.com/pasekahq/paseka/releases), the one GitHub marks
"Latest", not a nightly pre-release, and runs that release's own `bootstrap.sh`. Print its tag the
way the install finds it:

```sh
curl -fsSL https://raw.githubusercontent.com/pasekahq/paseka/main/deploy/bootstrap.sh | sh -s -- --print-tag
```

Then follow `https://github.com/pasekahq/paseka/blob/<tag>/docs/install-agent.md`, whose links
stay at that tag; if this page's address already holds `/blob/<tag>/` with that tag, go on here.
The install's first line, `running bootstrap.sh of <tag>`, names the release it runs: if it is
another tag, switch to that tag's page. The page at v0.1.0 prints the tag with `--channel nightly`,
which names a nightly build the install does not take: keep the tag the command above prints. The
page at v0.1.0-alpha.9 still says it follows `main`; it is the right page for that release all the
same.

Rules for the whole run:

- Talk to the person in their language. The texts below that are meant for them are in English:
  translate them.
- The person's secrets (the bot token, a provider's API token, the sign-in code) go into files
  of mode 0600 or into pipes. Never put them into git, a log, a public place or a message back to
  the person. Keys for services (web search, voice and so on) never pass through you at all: the
  person sends them to the bot with `/secret` (section 5).
- Tell the person what costs money before you spend it (a server), and get their yes.
- `--tag <tag>` installs another release than the newest stable one; read the page at that tag
  then. When a line you see differs from the page you follow, check that it is the page of the tag the
  install named.

## 1. What to ask the person

1. **A server, or a way to rent one.** Either ssh access to a server they have (its address, an
   account and its password or key; a fresh VPS usually gives root and a password), or, with no
   server, an API token of a VPS provider (section 2). The server must be x86_64 with Ubuntu
   24.04 and at least 4 GB of RAM: the release is built for x86_64 only, so ARM servers do not
   work.
2. **A Telegram bot token.** Pass these steps on:
   1. In Telegram, open @BotFather (the official one has a blue check mark).
   2. Send it `/newbot`.
   3. Send a display name for the bot, for example "My assistant".
   4. Send a username for it: Latin letters, digits or `_`, ending in `bot`, such as
      `anna_helper_bot`. If it is taken, try another.
   5. BotFather answers with a token after "Use this token to access the HTTP API": digits, a
      colon, then letters, digits, `_` and `-`. Copy it and send it to me, with the bot's
      username. Keep the token secret: whoever has it controls the bot.

   Check the token before you go on: `https://api.telegram.org/bot<token>/getMe` answers
   `"ok":true` with the bot's username.
3. **Their Telegram user id**: digits, not the @username. The bot answers only this id. Two ways:
   - Ask them to open their new bot (`https://t.me/<bot username>`), press Start and send any
     message. Then read the id yourself: `https://api.telegram.org/bot<token>/getUpdates`
     answers with `message.from.id` in each update. Do this before the install: once paseka's
     channel runs, it takes the updates itself.
   - Or ask them to send any message to @userinfobot, which answers with their id.
4. **Which subscription they have**: Claude (Pro or Max) or ChatGPT. The install signs
   the model in with that subscription: the person opens a link and signs in with its account
   (step 3.4). With Claude the bot's turns run on Claude Opus and its background work
   (compaction, the night gardener) on Claude Sonnet, within that subscription's limits. For
   ChatGPT pass `--provider chatgpt` to the install of step 3.3: the bot's turns then run on
   gpt-6-sol (effort low) and its background work on gpt-6-luna (effort medium), and profile
   `full` leaves the hive out, since its agents need a Claude account. Before you rent anything,
   tell a ChatGPT owner this: qb, the model gateway, signs in as OpenAI's own CLI client (the
   Codex CLI), which OpenAI's terms may not allow for other software; OpenAI's documented route
   for self-hosted machines is Sign in with ChatGPT, which qb does not offer. Whether to sign in
   this way is their decision; the install prints the same warning before the sign-in.
5. **The bot's language** (`ru` or `en`) and, optionally, its name. Pass both as flags; without
   `--lang` the install guesses from `LANG`, and without `--bot-name` it takes a default name of
   the language.

## 2. No server yet

What each size runs (paseka itself is small: each of its daemons stays within a few MiB, see
[budgets](budgets.md); the rest of the memory is for the tools the agent runs, the hive's agents
and the system):

| RAM | Runs | Does not run |
|---|---|---|
| 4 GB, 2 vCPU | the bot, the memory archive, the garden of facts with its vector search and the night gardener that fills it, Gmail, Calendar and Drive through Google, the plugins (nutrition, finances, sport and movement), the Garmin connector, backups, the dashboard | several hive agents at once, an Android emulator |
| 8 GB or more, 4 vCPU | all of the above, plus the hive (the task queue) running several agents in parallel, and room for an Android emulator for apps such as food delivery or taxi (not part of paseka yet) | |
| any size without a GPU | | local models: every model call goes to the subscription |

20 GB of disk is enough to start; the backups and the hive's work trees grow with use. Most
providers resize a server up later, and paseka keeps working after a resize.

Providers, with rough monthly prices of December 2026 (check the provider's page before you
quote one):

| Provider | 4 GB | 8 GB | Notes |
|---|---|---|---|
| [Hetzner Cloud](https://www.hetzner.com/cloud) | about €4–8 | about €7–15 | cheapest; regions in Europe and the US; API and the `hcloud` CLI; take an x86 type (CX, CPX), not ARM (CAX) |
| [DigitalOcean](https://www.digitalocean.com) | about $24 | about $48 | many regions; API and the `doctl` CLI |
| [Time4VPS](https://www.time4vps.com/linux-vps/) | about €9 | about €14 | monthly billing, cheaper with a long prepay and a first-period discount; KVM, x86; data centre in Vilnius (EU); API |

You may rent the server yourself through the provider's API with the person's token: x86_64,
Ubuntu 24.04, the size they agreed to, a region near them, and your ssh public key (a classic
ed25519 key is fine here; step 3.2 adds a post-quantum one). Before you create it, tell the person
the size, the price and what that size will not run (the table above). Afterwards suggest that
they revoke the token, unless they want you to keep managing the server.

## 3. Install

The commands use `admin` for the account you log in as, `paseka` for the account the assistant
runs under (the install creates it) and `<host>` for the server's address.

### 3.1 An admin account

A fresh VPS usually has only root and a password. Copy your classic public key to root once
(`ssh-copy-id root@<host>` asks for the password; without a terminal, `SSH_ASKPASS` supplies it).
Then, as root, make an account that logs in with that key and may use sudo without a password
([deploy/ansible/README.md](../deploy/ansible/README.md#run-it)):

```sh
adduser --disabled-password --gecos "" admin
usermod -aG sudo admin
echo 'admin ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/90-admin && chmod 0440 /etc/sudoers.d/90-admin
install -d -m 0700 -o admin -g admin /home/admin/.ssh
install -m 0600 -o admin -g admin /root/.ssh/authorized_keys /home/admin/.ssh/authorized_keys
```

Check that `ssh admin@<host> sudo true` works before you go on.

### 3.2 Harden the server

Run the Ansible playbook from the machine you work on, as
[deploy/ansible/README.md](../deploy/ansible/README.md) describes: ssh with post-quantum keys
only, no root or password logins, a firewall, fail2ban and automatic security updates. In short:

1. Your ssh client must be OpenSSH 10.6 or newer (`ssh -V`; on macOS `brew install openssh`).
   Make the key: `ssh-keygen -t mldsa44-ed25519 -f ~/.ssh/id_mldsa44_ed25519`.
2. In a checkout of this repository, in `deploy/ansible`, install ansible-core from the lock
   into a venv and activate it, copy `inventory.example.ini` to `inventory.ini` and fill in the
   address, with `ansible_user=admin`.
3. Run `ansible-playbook -i inventory.ini hardening.yml -e paseka_hardening_dashboard_public=true`.
   The first run connects as `admin` with your classic key and authorizes the post-quantum one. It
   installs the pending upgrades and reboots the server once on the way; that is expected. The
   option gives the dashboard its public address (section 4.1); the run ends by naming it, so
   note `The dashboard's public address is https://<address>`.

From then on you log in only as `admin` with `~/.ssh/id_mldsa44_ed25519` (later runs of the
playbook add `-e ansible_ssh_private_key_file=~/.ssh/id_mldsa44_ed25519`). Do not skip this step
silently: a fresh server that takes root passwords sees password guessing within minutes. If you
cannot get OpenSSH 10.6 where you run, say so to the person before you go on without it.

### 3.3 Install paseka

Run the install over a plain `ssh <host> '<command>'`, never `ssh -t`: without a terminal it asks
nothing, takes every answer from its flags and fails naming the flag it lacks. Put the token into
a file only `admin` reads, install, then remove the file (the install keeps its own copy):

```sh
ssh admin@<host> 'umask 077 && cat > paseka-bot.token' < <local file with the token>
ssh admin@<host> 'curl -fsSL https://raw.githubusercontent.com/pasekahq/paseka/main/deploy/bootstrap.sh | sudo sh -s -- --user paseka --token-file "$HOME/paseka-bot.token" --owner-id <id> --lang <ru|en> --bot-name <name>'
ssh admin@<host> 'rm paseka-bot.token'
```

For a ChatGPT subscription add `--provider chatgpt` after `--user paseka`.

It takes a few minutes. It creates the account `paseka`, installs the release, the model gateway
qb at its pinned version, the garden's search model (about 121 MiB, downloaded once) and the
packages the backup needs, and starts the services of profile `full`: the bot, the memory
archive, the garden, the night gardener, the backup, the plugins' host with every plugin off, the
dashboard and the hive, the task queue ([install](install.md) has the details and
`--profile minimal`, the five units without memory, garden, backups and the hive). These lines are
expected, not errors:

- `first install into ...`;
- `the garden searches by meaning and words: its model ... verified, ...`: vector search is on;
- one `info:` line about IOPS caps and the engine's sandbox;
- one `left out until what each lacks is there, then rerun bootstrap.sh: ...` line naming the
  units of the backup replication, which need settings the person may never want;
- with `--provider chatgpt`, `left the hive out: its heads need a Claude account, ...` and,
  before the sign-in, one `warning: qb signs in as the vendor's own CLI client (the Codex CLI)
  ...` line, the warning of step 1.

Near the end it prints `no terminal for qb login: the model is not signed in ...` with the
command that finishes the sign-in, and the sign-in URL on a line of its own. With `--lang ru` this
line, the last line and those of step 3.4 are in Russian.

### 3.4 Sign the model in

Send the URL to the person with this text: "Open this link, sign in with the Claude account that
has your subscription, and send me the whole code the page shows." The code looks like
`<code>#<state>`. For ChatGPT the text is: "Open this link and sign in with the ChatGPT account
that has your subscription. The browser then opens a page on localhost that fails to load: copy
its whole address from the address bar and send it to me." The address looks like
`http://localhost:1455/auth/callback?code=...&state=...`. Within 30 minutes of the install, pipe
the code or the address into the install's copy:

```sh
printf '%s\n' '<code#state or address>' | ssh admin@<host> 'sudo sh /var/lib/paseka/bootstrap.paseka.sh --user paseka --qb-code-file -'
```

It ends with `signed the qb gateway of paseka in; reloaded qb-gateway.service of paseka`. A wrong
or late code ends with a `warning:` line with qb's reason and exit 0. For a new URL, run the
install again, as that line says:
`ssh admin@<host> 'sudo sh /var/lib/paseka/bootstrap.paseka.sh --user paseka'` keeps every answer
and starts a new sign-in. When the person cannot open the URL in a browser, use the
[headless sign-in](install.md#headless-sign-in) instead, for ChatGPT the
[headless sign-in with ChatGPT](install.md#headless-sign-in-with-chatgpt).

### 3.5 Check

```sh
ssh admin@<host> "sudo su - paseka -c '~/.local/bin/paseka doctor'"
```

It prints one `ok` or `FAIL` line per check and exits 0 only when every line is `ok`. A `FAIL`
line says what to do; section 6 has the usual ones. On a fresh install, `ok hive: <identity>, the
release of these binaries` says the hive is installed (on ChatGPT the line says `no hive.toml`:
the hive is not set up), and one `ok <name>: not connected: ...;
adds ...` line per connector is expected: they are offers, not faults (section 5).

### 3.6 Hand it over

Tell the person: "Open your bot in Telegram (`https://t.me/<bot username>`), press Start and write
to it." The bot answers only them. While they get acquainted it offers its plugins once
(nutrition, finances, sport and movement) and turns one on when they say yes. Then tell them about
the dashboard (section 4) and the keys (section 5).

## 4. The dashboard

The dashboard ([dashboard](dashboard.md)) is the assistant's web page: its settings, the plugins'
tabs and the board of its agents. paseka serves it only inside the server (`127.0.0.1:8760`), so
give it a public HTTPS address. The person then needs nothing but their browser: they send
`/dashboard` to the bot and tap the link it answers with.

### 4.1 A public address (the default)

The hardening playbook sets it up with `paseka_hardening_dashboard_public=true` (step 3.2, or a
rerun now, which is safe): Caddy, an open-source web server, in front of the dashboard, with a
certificate it gets and renews by itself. The address is `<the server's IPv4 with
dashes>.sslip.io`: sslip.io is a public DNS service that answers such a name with the address in
it, with no account and no setup. If the person has a domain of their own and points a name of it
(an `A` record) at the server, add `-e paseka_hardening_dashboard_domain=<that name>`. The run
opens ports 80 and 443 in the firewall for Caddy only, and ends with
`The dashboard's public address is https://<address>`. A provider's own firewall in its panel, if
the server has one, must let 80 and 443 in too.

After the install (step 3.3), set that address as `api.url` and restart the dashboard:

```sh
ssh admin@<host> 'sudo -iu paseka sh -s https://<address>' <<'EOF'
set -e
umask 077
toml=~/.config/paseka/paseka.toml
awk -v url="$1" '
  /^\[/ { if (api && !done) { print "url = \"" url "\""; done = 1 } api = ($0 == "[api]") }
  api && /^url[ \t]*=/ { if (!done) { print "url = \"" url "\""; done = 1 } next }
  { print }
  END { if (!done) { if (!api) print "\n[api]"; print "url = \"" url "\"" } }
' "$toml" > "$toml.new"
mv "$toml.new" "$toml"
XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user restart paseka-api.service
EOF
curl -sS -o /dev/null -w '%{http_code}\n' https://<address>/
```

`curl` prints `200` once Caddy has its certificate, within a minute or two. Do not make and open a
sign-in link yourself: it works once, and the person's own `/dashboard` makes theirs. Reruns of
the install keep `api.url`.

Then tell the person, in these words or close to them: "Your assistant also has a web page with
its settings. To open it, send /dashboard to your bot and tap the link it answers. The link works
once and only for ten minutes; after that this browser stays signed in for a month. When the page
asks you to sign in again, send /dashboard again. Do not forward the link: whoever opens it first
gets in."

What keeps it safe, for you and for the person if they ask:

- Without a session the address shows only the sign-in page; every request of the dashboard's API
  without one is refused, and the dashboard answers only for its own address.
- A sign-in link holds a token of 32 random bytes. It works once, for ten minutes, and the bot
  gives it only in the owner's private chat. The token is after the `#` of the link, a part
  browsers never send to a server, so no log holds it.
- The session cookie is HttpOnly (the page's scripts cannot read it), Secure (sent over HTTPS
  only) and SameSite=Strict (other sites cannot use it), and lasts 30 days.
- The traffic is encrypted with a certificate Caddy renews itself; ports 80 and 443 are open only
  while the option is on.

If they ask whether the page is on the internet: "Yes, but without the one-time link from your
bot it shows only a sign-in screen. The link is long and random, works once for ten minutes, and
only your bot, in your private chat, gives it out."

### 4.2 The person already uses Tailscale

Tailscale Funnel can give the address instead of Caddy: run the playbook without the option and
follow [dashboard](dashboard.md#tailscale-funnel), then set `api.url` as in 4.1.

### 4.3 A technical owner who wants no public address

Only for a person who asks for it: run the playbook without the option, leave `api.url` unset, and
have them keep `ssh -N -L 8760:127.0.0.1:8760 admin@<host>` running on their computer. The link
from `/dashboard` (`http://127.0.0.1:8760/#/login/<token>`) then opens in that computer's
browser. Their ssh needs OpenSSH 10.6 and a post-quantum key the server accepts; authorize it with
the playbook's `paseka_hardening_admin_pubkeys`.

Most things work from Telegram alone. The dashboard is needed to confirm a change the assistant
proposes to its own core prompts (`core_prompt_propose` keeps it pending until the owner confirms
it in Settings → Assistant settings), to give Google its consent, for the plugins' settings and
goals, and to see the models and the subscription's limits.

## 5. Keys

The bot works without any key; each one adds something. The person adds a key, not you: they send
`/secret` to the bot, press the button it answers with, and in the form type the name exactly as
below and paste the value ([secrets](secrets.md)). The form works in Telegram on a phone or in
Telegram Desktop, not in Telegram Web; the link works once, for 15 minutes. The value is encrypted
on the phone and never reaches the chat, the model or you. There is no shell command that stores
a key.

| Name | Adds | Where the person gets it |
|---|---|---|
| `EXA_API_KEY` | web search and page reading for the agent (`web_search`, `web_extract`) | an API key from https://exa.ai |
| `GROQ_API_KEY` | speech to text of voice messages | a Groq API key from https://console.groq.com |
| `GARMIN_API_KEY` | steps, workouts, weigh-ins and nights from Garmin Connect | Garmin Connect, Settings → Personal API; turn the connector on first (below) |
| `GITHUB_TOKEN` | GitHub for the agent, within the token's rights | a GitHub personal access token; the steps are on the dashboard's Settings → Connectors |
| `CLOUDFLARE_API_TOKEN` | Cloudflare for the agent, within the token's rights, and backups to R2 (the bot makes the bucket) | a Cloudflare API token; the steps are on Settings → Connectors |
| `GOOGLE_OAUTH_CLIENT` | Gmail, Calendar, Drive, Sheets, Docs, Contacts and Tasks for the agent | the JSON of a Web application OAuth client of the person's own Google Cloud project; then the consent on Settings → Connectors, whose guide walks them through the project ([connectors](connectors.md#the-connector-registry)) |

Garmin is a connector that is off by default, so turn it on before its key is sent (or the person turns it on in
Settings → Connectors → Garmin):

```sh
ssh admin@<host> "sudo su - paseka -c '~/.local/bin/paseka plugin enable garmin'"
```

`paseka doctor` then prints `ok <name>: connected: ...` for each key that passes its live check,
or a `FAIL` line with what to do. In the chat, `/secrets` lists the names and
`/secret_delete NAME` deletes one. The other plugins need no key: `paseka plugin list` shows
them, and the bot turns them on itself when the person agrees ([plugins](plugins.md)).

The hive (the task queue whose agents work on longer tasks) is on after an install on Claude:
profile `full` writes its config `~/.config/paseka/hive.toml` once and starts it, and `--profile minimal` leaves it
off; it needs 8 GB or more. Its config, and turning it on by hand: [install](install.md#hive).

## 6. Common failures

| What you see | What to do |
|---|---|
| After hardening, ssh refuses the server's host key or your key, or the playbook stops with `STOPPED, NOTHING CHANGED IN SSHD` | Your ssh client is older than 10.6, or the key has a passphrase and is not in `ssh-agent`. Install OpenSSH 10.6 (`brew install openssh`, then `$(brew --prefix)/bin/ssh`) and run again. |
| ssh warns that the host key changed | After a reinstall at the provider the server has a new key, and after hardening a `ssh-mldsa44-ed25519` one (the playbook prints its fingerprint). Remove the old one with `ssh-keygen -R <host>`. |
| The server stops answering during the playbook's sshd switch | systemd crashed; the playbook makes the server reboot on such a crash, so wait a few minutes. If it stays down, reset it through the provider's API or console and run the playbook again: a rerun is safe. |
| The playbook reboots the server on its first run | Expected: the pending upgrades asked for it. The run goes on by itself. |
| `bootstrap.sh: answers: no terminal to ask for the bot token: pass --token-file FILE` (or `--owner-id ID`) | Pass the flag it names. |
| `cannot fetch https://api.github.com/...: HTTP 403` | GitHub's limit of 60 anonymous API requests an hour for the server's address is used up. Wait an hour, or pass `--tag <tag>` with the release's tag, which needs no API request. |
| `paseka-garden-embed verify refused ...: Permission denied` | `/tmp` is mounted `noexec`. Run the install with another directory: `... \| sudo TMPDIR=/var/tmp sh -s -- --user paseka ...`. The rerun finishes what the first run began. |
| `the bot token is not of the form <digits>:<letters, digits, _ or ->` | The token file's first line holds quotes, spaces or something else besides the token. |
| `paseka: command not found` | A shell without `~/.local/bin` on `PATH`: run `~/.local/bin/paseka`, as the install's last lines say. |
| The install prints `no terminal for qb login: ... run as root: stty -echo; runuser ...` and no URL | The waiting sign-in could not start. Run the install again (step 3.4); if it still prints no URL, run that command in `ssh -t admin@<host> 'sudo ...'`, pass the URL it prints to the person and type the code they send back. |
| `the garden searches by words only: ...` | The run had no model to install (a `--release-dir` run without `--model`) or the installed one failed the release's check: the garden works, by words only. The command of step 3.3, which downloads the release by tag, installs the model and turns the vector search on. |
| `FAIL qb: ... the model is not connected: login anthropic-1 has no credential at ... (qb login not done)`, `chatgpt-1` on ChatGPT | The model is not signed in: step 3.4. |
| `FAIL qb: ... route main is unavailable: no login of the gateway can serve it ...` | The credential is missing or the subscription refused it: move the credential file named under `~/.config/qb/credentials/` away and sign in again (step 3.4). |
| `FAIL qb: ... route main is exhausted until <time>` | The subscription's limit is used up until that time; wait. |
| `FAIL units: XDG_RUNTIME_DIR is not set and the user runtime directory ... does not exist` | The account's user manager is not running: as root, run what the line says (`loginctl enable-linger <uid> && systemctl start user@<uid>.service`). |
| `FAIL units: ...` naming a unit that is not active | `sudo su - paseka -c 'journalctl --user -u <unit> -n 50'` shows why. Once that is fixed, `sudo su - paseka -c 'XDG_RUNTIME_DIR=/run/user/$(id -u) systemctl --user restart <unit>'`. |
| The bot is silent | Check `paseka doctor`. The bot answers only the id given as `--owner-id`: a wrong id needs the install run again with the right one. The person may be writing to another bot. |
| `getUpdates` answers `409 Conflict`, or shows no message | paseka's channel already reads the updates: ask the person to use @userinfobot. No message: they have not written to the bot yet. |
| During a rerun or an upgrade the bot answers that the engine is restarting | The install restarts the engine, which first lets a running turn end (up to two minutes) and takes no new message meanwhile; the bot holds a message for up to three minutes, then answers this. Send the message again once the engine is back; run upgrades while the bot is idle. |
| The `/secret` form does not open or does nothing | It is Telegram Web, or the link is older than 15 minutes or used. Send `/secret` again and open it on a phone or in Telegram Desktop. |
| The dashboard link does not load | A link that starts with `http://127.0.0.1` means `api.url` is not set: section 4.1. No answer at `https://<address>/`: the playbook ran without `paseka_hardening_dashboard_public=true`, or the provider's firewall blocks 80 or 443. A certificate error: Caddy has not got the certificate yet (`ssh admin@<host> 'sudo journalctl -u caddy -n 50'` says why). The page says the link is used or old: send `/dashboard` again. |

To change an answer later, run `sudo sh /var/lib/paseka/bootstrap.paseka.sh --user paseka` with
only the flag that changes (`--owner-id`, `--bot-name`, `--lang` or `--token-file`); it keeps the
other answers. To upgrade, run the `curl ... | sudo sh -s -- --user paseka` command of step 3.3
with no other flag: it installs the newest release of the install's channel (stable, unless it was
installed with `--channel nightly`) and keeps every answer, the config and the data. Upgrades only go forward: never pass `--tag` with an older tag, since an older release may
refuse the stores a newer one wrote. This works on an install of v0.1.0-alpha.9 or later. An
install of an earlier pre-release is not supported: remove it with
`sudo sh /var/lib/paseka/bootstrap.paseka.sh --user paseka --uninstall` and run step 3.3 again.
