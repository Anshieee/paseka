# ADR-0117: The engine runs without a sandbox unless the owner installs one

Status: accepted
Date: 2026-11-29
Affects: deploy/systemd, deploy/install.sh, deploy/bootstrap.sh, ci/install_run.py, ci/units_run.py, ci/bootstrap_run.py, .github/workflows/ci.yml
Takes over: ADR-0111 (the last section).
Amends: ADR-0042 section 8 (the user unit's hardening), ADR-0069 section 2 (the system unit's
sandbox), ADR-0073 (root only through `paseka-priv`), ADR-0111 (the system unit's drop-ins),
ADR-0114 (`--profile system`)
Amended by: ADR-0173 (section 3 and the CI of section 5: `--system` no longer refuses drop-ins 10 to 40 without 05, which only a host installed before this record has)

## Context

- Both units of the engine carried a sandbox in the unit itself. The system unit
  `deploy/systemd/system/paseka-engine.service` (ADR-0069) set `NoNewPrivileges=yes`, an empty
  `CapabilityBoundingSet=`, `RestrictSUIDSGID=yes`, a system call filter, a read-only file system
  and the home's secrets denied; the user unit `deploy/systemd/paseka-engine.service` (ADR-0042
  section 8) the same without the capability set. `NoNewPrivileges` is inherited by every tool
  process, so `sudo` fails whatever sudoers says, and root was reachable only through the fixed
  command list of `paseka-priv` (ADR-0073).
- Removing `NoNewPrivileges=yes` alone is not enough. For a unit run without `CAP_SYS_ADMIN`, a
  user unit or a system unit with `User=`, systemd implies it from `SystemCallFilter=`,
  `SystemCallArchitectures=`, `RestrictAddressFamilies=`, `RestrictNamespaces=`,
  `LockPersonality=`, `RestrictRealtime=`, `RestrictSUIDSGID=`, `MemoryDenyWriteExecute=`,
  `PrivateDevices=`, `ProtectKernel*=`, `ProtectClock=` and `ProtectHostname=` (systemd.exec(5)).
  In a user unit every namespace option (`ProtectSystem=`, `ProtectHome=`, `ReadWritePaths=`,
  `PrivateTmp=`, `InaccessiblePaths=`, ...) also implies `PrivateUsers=`: in that user namespace
  root is not mapped and no set-uid program gains root.
- The engine is the owner's own assistant on the owner's own host. The owner already lifted its
  file-system sandbox there by a host drop-in; on that host `systemctl show paseka-engine` still
  read `NoNewPrivileges=yes` and `CapabilityBoundingSet=` empty, so `sudo` from a tool failed. On
  2026-11-29 the owner decided that the assistant must not be denied root: no gate in front of it.
  The proposal of a temporary root by a one-time code (ADR-0105, pull request #269) was closed for
  that reason and is not adopted; its number stays unused.
- A sandbox stays useful for an owner who wants one, for example on a shared host.

## Decision

1. Neither unit holds a sandbox. Each keeps its account (the system unit's `User=`, `Group=`),
   environment, restart, `OOMPolicy=`, directories (the user unit's `StateDirectory=` and
   `RuntimeDirectory=`, the system unit's root `ExecStartPre=`), work directory, slice and the
   limits `MemoryMax=` and `TasksMax=`, which also hold a `sudo` child in the unit's cgroup. No
   option of the base units implies `NoNewPrivileges` or, in the user unit, a user namespace. The
   engine runs as a plain process of the account; its tools run `sudo` exactly as the account's
   sudoers allows. paseka writes no sudoers rule; whether the account has sudo is the host's
   choice. `UMask=0077` moves into the sandbox too: `sudo` uses the union of the caller's umask
   and its own, so 0077 would leave files a tool writes as root readable by root alone; the
   engine's directories are 0700 either way.
2. The sandbox is drop-in 05 of each unit, every option the unit held before, unchanged:
   `deploy/systemd/paseka-engine.service.d/05-sandbox.conf` for the user unit and
   `deploy/systemd/system/paseka-engine.service.d/05-sandbox.conf` for the system unit. A unit with
   its 05 is the unit before this ADR. 05 sorts before the drop-ins that narrow or widen it: the
   user unit's `10-deny-secrets.conf` (runbook part 6.2) and the system unit's 10 to 40 (ADR-0111;
   40 resets the lists of 05 to 30).
3. The choice is an install flag, not a key of `paseka.toml`, which the account (and so a
   sandboxed engine) could edit:
   - `deploy/install.sh --sandbox RELEASE_DIR` also writes the user unit's 05 into
     `${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/paseka-engine.service.d/`. Without it the
     script writes no drop-in, names `05-sandbox.conf` and `10-deny-secrets.conf` when they are
     there with a `kept` line, as they keep the sandbox (or its user namespace) on, removes nothing
     and says which of the two the engine runs with.
   - `deploy/install.sh --system ACCOUNT [--sandbox [--params FILE] [--owner-full-access]] [--root
     DIR]`: without `--sandbox` it writes the unit and the proxy's units only, prints `skipped
     <name>: only with --sandbox` per shipped drop-in, creates no drop-in directory, and names each
     installed shipped drop-in with a `kept` line, removing none (ADR-0111). `--params` and
     `--owner-full-access` fill or widen only the sandbox's drop-ins and are refused with the usage
     without `--sandbox`.
   - A host installed before this change has drop-ins 10 to 40 but no 05. They build on 05 (40's
     tmpfs over the runtime directory needs 05's bind of the paseka sockets), so the unit without
     05 under them is neither the sandbox nor a plain process. `--system` without `--sandbox` then
     fails before any write, naming them, `--sandbox` and the runbook: the owner either keeps the
     sandbox (`--sandbox` with the parameters as before, which adds 05) or removes them. An upgrade
     never keeps `NoNewPrivileges` silently.
   - `deploy/bootstrap.sh --sandbox` passes `--sandbox` to the account install (the user unit); it
     is refused with `--system-engine`, whose user unit is off. As root, `--user NAME --sandbox`
     does the same for profile `minimal` or `full`, and with `--profile system` passes `--sandbox`
     to `install.sh --system`; `--deny` and `--owner-full-access` need `--profile system
     --sandbox`. The drop-ins it writes join its records like the units and go on `--uninstall`.
4. `paseka-priv` stays for a sandboxed engine; runbook part 5 and the probe of part 6.4 apply only
   to one.
5. CI:
   - `ci/install_run.py` (job `release`): neither base unit sets an option of the lists above, the
     user unit none that makes a user namespace either; both 05 set `NoNewPrivileges=yes`, the
     system one an empty `CapabilityBoundingSet=`; `systemd-analyze security --offline` marks
     `NoNewPrivileges` off for each unit alone and on with its 05, the user unit with 05 within
     the exposure threshold 5.8; `--sandbox` writes the user 05 and nothing else, a run without
     it names and keeps 05 and 10; the system default writes no drop-in, `--sandbox` the drop-ins
     as before; 10 to 40 without 05 are refused before any write.
   - Job `systemd-units`: the exposure of `paseka-engine.service` is measured with
     `paseka-engine.service.d/` beside it, so with its sandbox, against the threshold it had, and
     fails unless the output shows `NoNewPrivileges` set. `ci/units_run.py default` runs the
     engine as installed without `--sandbox`: no drop-in of its own, `NoNewPrivs` 0, no seccomp
     filter, `CAP_SETUID` in its bounding set, the host's mount and user namespace; the workflow
     then installs with `--sandbox`, and `ci/units_run.py sandbox` requires 05 loaded and checks
     the sandbox as before. `ci/units_run.py system` runs the candidate's gateway turns without the
     sandbox (`NoNewPrivs` 0, `CAP_SETUID` bounded in) and with only 05 (`NoNewPrivs` 1, an empty
     bounding set) and verifies the five drop-ins with `--sandbox`.
   - `ci/bootstrap_run.py`: account mode installs no drop-in by default, `--sandbox` adds and
     records 05, `--uninstall` removes it, `--system-engine --sandbox` is refused; root mode passes
     `--sandbox` with `--deny` to `--profile system` and expects 05, 10 and 20.

## Consequences

- A fresh install runs the engine with the account's full rights, root by `sudo` included where
  sudoers grants it: what the engine's tools can do is what the account can do. A prompt injection
  reaches as far.
- An upgrade of a user-unit install without `--sandbox` drops the sandbox from the unit and names
  a `10-deny-secrets.conf` left by runbook part 6.2, which still puts the engine into a user
  namespace until removed. An upgrade of a system-unit install of before this change stops at the
  refusal of decision 3 until the owner chooses. With `--sandbox` either unit is as before.

## Rules carried over from retired ADRs

The sections named below are those of the retired record, so an old reference still finds its rule.

### From ADR-0111: `deploy/install.sh --system` installs the engine's system unit with its drop-in templates

- Decision 1, the drop-ins of the system unit, installed only with `--sandbox` (decision above) and
  read in name order. `10-host.conf` denies more paths of the host, the parameter
  `PASEKA_HOST_DENY`. `20-home-allowlist.conf` hides the home behind a read-only tmpfs and binds
  back the engine's binary, its web helper, the config, the state directory and the attachments.
  `30-secretary-health.conf` binds the data of the owner's assistant. `40-owner-full-access.conf`,
  only with `--owner-full-access`, resets the tmpfs and the denials of 10 to 30 and sets the
  runtime directory's tmpfs and the Docker socket's denial again; it keeps the binds, so what 20
  and 30 make writable stays writable.
- Decision 2: `deploy/install.sh --system ACCOUNT` fills the templates from the account's name, uid
  and home and from the `KEY=VALUE` lines of `--params FILE`, a host file outside the checkout. The
  values are absolute paths of `[A-Za-z0-9._/@+-]`, and an unknown key fails. A drop-in with a
  placeholder no input fills is skipped with one line. The same bytes stay, other bytes are
  replaced and named, nothing is removed, and no `systemctl` is called.
- The parameters are the root's input and no C9 keys. They hold the host's paths, which hard rule 7
  keeps out of the repository: so the drop-ins are templates.
- Decision 3: `cargo xtask personal` fails on a file under `deploy/` that holds a word, or a
  `/home/<word>` path, whose FNV-1a 64 hash is in its list. The list holds only hashes, so the
  check names no fragment.
