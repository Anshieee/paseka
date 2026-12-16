# ADR-0121: `paseka doctor` checks that the qb gateway's login has its credential file

Status: accepted, archived: `crates/core/AGENTS.md`, `crates/core/src/doctor.rs` and ADR-0119
Date: 2026-11-29
Affects: crates/core, crates/toml-subset, dep:paseka-toml-subset, Cargo.lock, docs/dev/architecture/module-map.md, ci/doctor_run.py, ci/bootstrap_run.py, README.md, AGENTS.md
Relates to: ADR-0114 (the bootstrap installer and its gateway layout), ADR-0119 (the TOML subset library crate), ADR-0118 section 4.1 (the subset), ADR-0002 and ADR-0003 (qb knows nothing of the ecosystem)

## Context

ADR-0114, amended, made the `qb` check of `paseka doctor` ask C4G `GET /v1/model/routes` and fail,
naming `qb login`, on an `unavailable` route. The pinned qb 0.2.0 reads a login that was never
signed in (qbd status `unknown`) as `ready` until the first turn, when qbd marks it `auth_dead`.
So right after a fresh install, before `qb login` and before any turn, doctor printed `ok qb: ...,
route main ready` and exited 0, and every turn of the bot then failed.

paseka's deploy layer owns the gateway's layout: `deploy/bootstrap.sh` writes
`$HOME/.config/qb/gateway.toml` from `deploy/qb/gateway.toml.in`, with the login's `credentials`
path, and decides whether to run `qb login` by `test -e` on that path. ADR-0002 and ADR-0003 keep
qb from knowing the ecosystem; they do not keep paseka's doctor from checking the layout paseka's
installer made.

## Decision

1. When the routes of the turns are `ready` (or `degraded`), the `qb` check reads the gateway
   config of the account doctor runs as, `$HOME/.config/qb/gateway.toml` (`HOME` from the
   environment at run time), the path `deploy/bootstrap.sh` writes. No `paseka.toml` key names
   another path: a key would be a change of C9, and the default is the only layout paseka sets up.
2. It parses the file with `paseka-toml-subset` (ADR-0119); `paseka-core` joins its `users` and
   depends on it. The core holds no TOML reader of its own.
3. The logins that can serve a turn route are those of the route's `logins` array in its
   `[[routes]]` entry (qb's docs/config.md at the pinned commit: a route without `logins` is open
   to every login), else every `[[logins]]` entry. A login's credential is its `credentials` key
   (`credential` is accepted too), a path, absolute in qb's format; a relative one is taken from
   the config file's directory.
4. Doctor only checks that the credential file exists, as `test -e` does: it stats the path and
   never opens or prints the file, which holds a secret. A turn route none of whose logins has its
   credential file fails the check even when the gateway reads the route `ready`; the line says
   the model is not connected, names each such login with its path and carries the `qb login`
   todo (`QB_LOGIN`).
5. No file at the path (a gateway paseka's installer did not set up): the routes' verdict stands
   and the `ok` line says the credential was not checked and why. A file that cannot be read, is
   outside the subset, names no `[[logins]]`, or has a login without a name or a credential path
   fails, naming the file. An unknown, `unavailable` or `exhausted` route fails as before, without
   reading the file. The check is one file read and some `stat` calls; no network.

## Consequences

- A fresh install before `qb login` gets `FAIL qb: ..., route main ready, but the model is not
  connected: login anthropic-1 has no credential at <path> (qb login not done), sign the gateway
  in: ...` and exit 1; `ci/bootstrap_run.py` root mode checks it with the real pinned qb and no
  turn sent, and `ci/doctor_run.py` with the fake gateway.
- A gateway config using a TOML form outside the subset (an octal `socket_mode`, a float
  `spend_cap`, `[[routes.chain]]`) fails the check naming its line, although qb accepts it. The
  installer's template stays inside the subset; widening the subset needs its own ADR (ADR-0119).
  Amended 2026-11-30 by ADR-0136: doctor reads the file with `parse_with_floats`, so a float
  `spend_cap` or price no longer fails the check; the other forms still do. Amended again
  2026-11-30 by ADR-0136 section 5: doctor reads it with `parse_lenient`, so no TOML form qb
  accepts fails the check; only the logins and routes it reads count.
- A credential file that exists but that the vendor rejects still reads `ready` until the first
  turn, as before: doctor does not read the secret.
