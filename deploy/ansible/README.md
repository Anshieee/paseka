# Host hardening (Ansible)

`hardening.yml` gives a fresh server base protection before paseka is installed (ADR-0162):

- **ssh with post-quantum hybrid algorithms only**: key exchange `mlkem768x25519-sha256`
  (ML-KEM-768 with X25519), host and user keys `ssh-mldsa44-ed25519` (ML-DSA-44 with Ed25519).
  A break needs both halves broken; nothing classical alone is accepted. `WarnWeakCrypto` on.
- **ssh keys only, no root, no passwords.**
- **A firewall** (nftables): inbound dropped except ssh and the ports you list.
- **fail2ban** on sshd.
- **Automatic security updates** (unattended-upgrades).
- **Optionally, the dashboard's public HTTPS address**: Caddy in front of paseka's dashboard,
  ports 80 and 443 open for it only.

Supported: Ubuntu 24.04 LTS, Ubuntu 26.04 LTS, Debian 13, and Debian testing, on x86_64 and
arm64. CI runs the playbook on each of them (workflow `hardening.yml`); Debian testing runs on
x86_64 only, and its failure does not fail the workflow.

## OpenSSH 10.6

`ssh-mldsa44-ed25519` keys need OpenSSH 10.6 or newer on both ends. In December 2026 the
supported distributions ship older versions:

| Distribution | OpenSSH in its repositories | What the playbook does |
|---|---|---|
| Ubuntu 24.04 LTS | 9.6p1 | builds the pinned upstream release |
| Ubuntu 26.04 LTS | 10.2p1 | builds the pinned upstream release |
| Debian 13 | 10.0p1 (backports 10.3p1) | builds the pinned upstream release |
| Debian testing (forky) | 10.6p2 | uses the distribution's package |

The build is upstream portable OpenSSH (`paseka_hardening_openssh_version`, checked by its pinned
SHA-256), compiled on the server into `/opt/paseka-openssh/<version>` in about two minutes.
`ssh.service` runs it through a drop-in, and the distribution's `openssh-server` package stays
installed. apt does not update this build: a newer pin in the role and a rerun does. Once your
distribution ships 10.6 or newer, the next run switches to its package. To refuse the build,
set `paseka_hardening_openssh_source=distro`; the run then stops on a distribution older than
10.6.

The compiler and the `-dev` packages the build needs come from apt. Once the build is done, the
run removes those of them that were not on the server before, with what they pulled in, and
nothing else (no `apt autoremove`). Until then their names are in
`/usr/local/src/paseka-openssh/build-packages`, so the packages of a build that failed go with
the run that finishes it; a newer pin installs them again for its build and removes them after.
`paseka_hardening_openssh_build_cleanup=false` keeps them.

## Your computer

You need OpenSSH 10.6 or newer on the computer you connect from (`ssh -V`):

- Debian testing/unstable: `apt install openssh-client`.
- macOS with Homebrew: `brew install openssh` (check `ssh -V`; use `$(brew --prefix)/bin/ssh`).
- Anywhere else, until your system has it: build the same release,
  `./configure && make ssh ssh-keygen`, from the tarball in the role's defaults.

PuTTY, most mobile ssh apps and older OpenSSH cannot connect to a hardened server yet.

Make the key and copy its public half to the server's account (any way that works now, for
example `ssh-copy-id -i ~/.ssh/id_mldsa44_ed25519.pub admin@SERVER`, or let the playbook add it):

```sh
ssh-keygen -t mldsa44-ed25519 -f ~/.ssh/id_mldsa44_ed25519
```

Then connect as usual: `ssh admin@SERVER`. OpenSSH 10.6 tries `~/.ssh/id_mldsa44_ed25519` by
default. The server gets a new host key, so ssh asks once about `ssh-mldsa44-ed25519`; the run
prints its fingerprint.

## Run it

You need an account on the server that may use sudo (the playbook turns root logins off), and
ansible-core 2.17 or newer on your computer. The version CI uses, from the lock beside this file,
into a venv (the commands here run in `deploy/ansible`; Debian and Ubuntu need the package
`python3-venv` first):

```sh
python3 -m venv ~/.venvs/paseka-ansible
~/.venvs/paseka-ansible/bin/pip install --require-hashes --no-deps -r requirements.lock
. ~/.venvs/paseka-ansible/bin/activate   # puts ansible-playbook on PATH in this shell
```

A fresh VPS usually has only root. Make the admin account as root first; it logs in with the key
only, so give it sudo without a password (or set a password and run the playbook with `-K`):

```sh
adduser --disabled-password --gecos "" admin
usermod -aG sudo admin
echo 'admin ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/90-admin && chmod 0440 /etc/sudoers.d/90-admin
```

The first run may then connect as root and name the admin account; every later run connects as
the admin account:

```sh
cp inventory.example.ini inventory.ini   # fill in the address and account
ansible-playbook -i inventory.ini hardening.yml
# first run as root on a fresh VPS:
ansible-playbook -i inventory.ini hardening.yml -e ansible_user=root -e paseka_hardening_admin_user=admin
```

### apt during the run

A fresh host's own apt jobs restart services, `ssh.service` among them, at their first chance:
`apt-daily` and unattended-upgrades fire soon after the first boot, and needrestart restarts what
an upgrade touched. So right after the preflight (and the crash setting below) the run stops apt's
timers (they start again at its end, also after a failure), waits for a job already running
(`paseka_hardening_apt_wait`), installs the pending upgrades itself and holds needrestart for the
whole run. When the upgrade asks for a reboot and sshd does not run the role's settings yet, as on
the first run on a fresh host, the run reboots the host once and goes on; later runs only say that
a reboot is pending.

The first run may connect with your current (classic) key; it authorizes the post-quantum key's
`.pub`. Every later run connects with the post-quantum key:
`-e ansible_ssh_private_key_file=~/.ssh/id_mldsa44_ed25519`.

### It does not lock you out

Before sshd changes, the playbook starts a temporary sshd with exactly the new settings on port
22022 and logs in to it with your post-quantum key, through your current ssh connection (no port
is opened). Only when that login works does the real sshd switch; after the switch it checks the
real port again and rolls back if that fails. If the probe fails the run stops with
`STOPPED, NOTHING CHANGED IN SSHD` and the reason. Common reasons: the client is older than
10.6, the key is passphrase-protected and not in `ssh-agent`, the `.pub` is not the key's.

Running on the server itself (no key of yours there)? Use the manual probe: the run prints a
command, and you run it from your computer while it waits.

```sh
ansible-playbook -i inventory.ini hardening.yml \
  -e paseka_hardening_probe=manual \
  -e '{"paseka_hardening_admin_pubkeys": ["ssh-mldsa44-ed25519 AAAA... you@laptop"]}'
```

### When systemd itself crashes

By default systemd (PID 1) freezes when it crashes: what runs keeps running, but nothing starts
or restarts any more, and a server whose sshd went down with it stays unreachable until a reset
from the provider's console. systemd 255 on Ubuntu 24.04 once did that in the middle of an sshd
switch: `systemctl enable ssh.service` made `sshd.service`, a name cloud-init's units had already
loaded, an alias of the running `ssh.service` and reloaded, and when sshd's main process then
exited, systemd crashed (systemd issues 14141 and 38817, fixed in 261). The run writes
`/etc/systemd/system.conf.d/50-paseka-crash-reboot.conf`, with `CrashReboot=yes` on systemd older
than 256 and `CrashAction=reboot` on 256 and newer, so the server reboots instead. systemd reads
it at boot and at every `systemctl daemon-reload`. The run never reloads systemd for it, because
it runs no reload at all while `ssh.service` has a main process, a margin around that trigger, so
it is live from the next boot or reload: on a first run usually at once, by the reboot after the
upgrade or by the sshd switch's own reload, which runs while `ssh.service` is stopped; on a later
run, with the next package upgrade that reloads systemd or the next reboot.
`paseka_hardening_crash_reboot=false` removes the file.

The run itself reloads systemd only in the sshd switch, after `ssh.service` has stopped. It turns
units on with `systemctl enable --no-reload` (the links are what starts them at boot), and it
starts the new firewall unit without a reload too: systemd looks up a unit it does not know on
disk again. What still reloads systemd while sshd runs are the maintainer scripts of the
packages the run installs or upgrades (a package with a service reloads it when it is set up),
and later each `openssh-server` upgrade. The crash setting is their backstop. CI traces every
`systemctl` call on each supported image and fails when the role reloads systemd while
`ssh.service` has a main process.

## The dashboard's public address

paseka's dashboard (`paseka-api`, [docs/dashboard.md](../../docs/dashboard.md)) listens on
`127.0.0.1:8760` only. With `paseka_hardening_dashboard_public=true` the run gives it a public
HTTPS address:

- Caddy from the distribution's packages (`caddy`, kept up to date by the automatic updates),
  with `/etc/caddy/Caddyfile` written by the role: a reverse proxy for the address to
  `paseka_hardening_dashboard_upstream`, HTTP redirected to HTTPS, the certificate got and renewed
  by Caddy itself (Let's Encrypt, else ZeroSSL; `paseka_hardening_dashboard_acme_email` gets
  their expiry notices).
- The address is `paseka_hardening_dashboard_domain`, a name the owner points at the host, or,
  empty, `<the host's default IPv4 with dashes>.sslip.io`: sslip.io answers such a name with the
  IPv4 in it, with no account. The run stops before any change when that IPv4 is a private one
  (a host behind NAT); give a name then.
- The firewall opens TCP 80 (the certificate's HTTP check and the redirect) and 443.

The run ends with `The dashboard's public address is https://<address>`. Set `api.url` to it in
paseka.toml and restart `paseka-api.service`
([docs/install-agent.md](../../docs/install-agent.md#41-a-public-address-the-default)); until
then paseka-api refuses requests for that address. Without a session it shows only the sign-in
page; a session comes only from a one-time link of `/dashboard` or `paseka-api login`.

```sh
ansible-playbook -i inventory.ini hardening.yml -e paseka_hardening_dashboard_public=true
# with a name of your own pointed at the host:
ansible-playbook -i inventory.ini hardening.yml -e paseka_hardening_dashboard_public=true \
  -e paseka_hardening_dashboard_domain=dashboard.example.org
```

A later run without the option stops and disables a Caddy that serves the role's Caddyfile and
closes 80 and 443; the package and the file stay. `paseka_hardening_dashboard_tls=internal` makes
Caddy use its own CA instead of a public one: for tests (CI) only, browsers do not trust it.

## Variables

All are in `roles/paseka_hardening/defaults/main.yml`. The ones you are likely to set:

| Variable | Default | Meaning |
|---|---|---|
| `paseka_hardening_admin_user` | the account Ansible connects as | the account that logs in after hardening; not root, may use sudo |
| `paseka_hardening_admin_pubkeys` | `[]` | more `ssh-mldsa44-ed25519` public keys to authorize |
| `paseka_hardening_probe_private_key` | `~/.ssh/id_mldsa44_ed25519` | your post-quantum key, with its `.pub` beside it |
| `paseka_hardening_controller_ssh` | `ssh` | your ssh client, 10.6 or newer |
| `paseka_hardening_probe` / `_probe_via` | `controller` / `jump` | `manual`; `direct` logs in to the probe port instead of through the connection |
| `paseka_hardening_ssh_port` | `22` | the ssh port |
| `paseka_hardening_tcp_ports`, `_udp_ports` | `[]` | other ports the firewall opens, for example `[80, 443]` |
| `paseka_hardening_ssh_allow_users` | `[]` | optional `AllowUsers` |
| `paseka_hardening_ssh_penalty_exempt` | `[]` | addresses (CIDR) sshd's own per-source penalties never refuse |
| `paseka_hardening_fail2ban_ignoreip` | `[]` | addresses fail2ban never bans |
| `paseka_hardening_openssh_source` | `auto` | `distro` or `backport` |
| `paseka_hardening_openssh_build_cleanup` | `true` | remove the build packages the run installed, once the build is done |
| `paseka_hardening_crash_reboot` | `true` | reboot instead of freezing when systemd crashes |
| `paseka_hardening_auto_reboot` | `false` | reboot after updates that need it, at `_auto_reboot_time` |
| `paseka_hardening_upgrade` | `true` | install the pending upgrades before any change |
| `paseka_hardening_reboot_if_required` | `true` | reboot once when they need it, only before sshd first switches |
| `paseka_hardening_apt_wait` | `1800` | seconds to wait for an apt job that already runs |
| `paseka_hardening_firewall`, `_fail2ban`, `_auto_updates` | `true` | turn a part off |
| `paseka_hardening_dashboard_public` | `false` | the dashboard's public HTTPS address through Caddy, 80 and 443 open |
| `paseka_hardening_dashboard_domain` | `""` | its name; empty is `<IPv4 with dashes>.sslip.io` |
| `paseka_hardening_dashboard_upstream` | `127.0.0.1:8760` | paseka-api's `api.listen` |
| `paseka_hardening_dashboard_tls` | `acme` | `internal`: Caddy's own CA, for tests |
| `paseka_hardening_dashboard_acme_email` | `""` | an address for the certificate's expiry notices |

## What it changes on the server

- `/etc/ssh/paseka/sshd_config` and `/etc/systemd/system/ssh.service.d/50-paseka-pq.conf`;
  `ssh.socket` disabled and masked; host key `/etc/ssh/ssh_host_mldsa44_ed25519_key`. The
  distribution's `/etc/ssh/sshd_config` and `sshd_config.d/` are no longer read: change the
  role's variables, not those files. An `openssh-server` upgrade keeps `ssh.socket` masked: the
  package's scripts unmask only a mask they made themselves, and enable it again only while its
  links are still there.
- `/opt/paseka-openssh/<version>` (the build, when needed) and the tarball it was built from in
  `/usr/local/src/paseka-openssh`.
- `/etc/systemd/system.conf.d/50-paseka-crash-reboot.conf`.
- `/etc/paseka/firewall.nft` and `paseka-firewall.service` (`nft list table inet paseka_filter`).
- With the dashboard's public address: the `caddy` package and `/etc/caddy/Caddyfile`
  (`caddy.service`, `journalctl -u caddy`).
- `/etc/fail2ban/jail.d/paseka-sshd.local`, `/etc/fail2ban/filter.d/sshd.local`
  (`fail2ban-client status sshd`).
- `/etc/apt/apt.conf.d/20auto-upgrades`, `/etc/apt/apt.conf.d/52paseka-unattended-upgrades`.
- The admin account's `~/.ssh/authorized_keys` (keys added, none removed).

To undo the ssh part: remove the drop-in, `systemctl daemon-reload`, `systemctl unmask ssh.socket`
(Ubuntu: `systemctl enable --now ssh.socket`), `systemctl restart ssh.service`.
