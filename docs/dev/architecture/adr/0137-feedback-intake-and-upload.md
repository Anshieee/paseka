# ADR-0137: Feedback phase 2 (alpha): the project's intake `paseka-intake` and the upload from `paseka-feedback`

Status: accepted
Date: 2026-11-30
Amended by: ADR-0185 (decisions 9 and 10: `aws-lc-rs` in place of ring; the uploader's size budget).
Affects: crates/intake, bin:paseka-intake, crates/feedback, bin:paseka-feedback-upload, crates/channels, dep:ureq, dep:paseka-contracts, dep:rusqlite, dep:serde_json, dep:sha2, contract:C9, Cargo.toml, Cargo.lock, docs/dev/architecture/module-map.md, AGENTS.md, deploy/intake, ci/budgets.sh, ci/release.sh, deploy/install.sh, ci/install_run.py, ci/release_assets_run.py, .github/workflows/ci.yml, docs/paseka.example.toml
Relates to: ADR-0127 (feedback; this amends its sections 9.1 to 9.3, 12, 13, 14 and open questions 2 and 8), ADR-0131 (the crate `paseka-feedback`), ADR-0134 (`/feedback` and `/bug` in `paseka-tg`), ADR-0015 (ureq with rustls), ADR-0130 (the hand-written HTTP of `paseka-api`), ADR-0001 (budgets)

## Context

Phase 1 (ADR-0127 section 9.1) ends at a file and a link to a public GitHub issue: after
`/feedback send <hash>` the bot hands the owner the approved JSON file and a
`github.com/.../issues/new` link. The project's owner decided on 2026-11-30 that this is not
friendly to non-technical owners: they need a GitHub account, and the issue is public. The
project now runs its own intake, so an approved document can go to the developers by one HTTPS
request with no registration and nothing public.

## Decision

1. **The intake lives in this repository**: the class-2 module crate `crates/intake`, package and
   binary `paseka-intake`, contracts C13 and C14. It is a standalone project service, run by the
   project on its own host, never installed on an owner's host; class 2 fits because it speaks only
   contracts over the wire and links only `paseka-contracts` and library crates (no new class is
   needed for "a module run elsewhere"). It is not in `deploy/install.sh`, `deploy/bootstrap.sh` or
   the owner release; CI's job `release` builds it static for musl and uploads it as its own
   artifact `paseka-intake` (binary, `deploy/intake/paseka-intake.service`, `SHA256SUMS`).
   Amends ADR-0127 section 9.3 ("outside this repository") and open question 2 (who runs it: the
   project; error trackers stay out).
2. **The upload is synchronous at send.** `paseka-feedback upload [SHA]` posts the approved
   document (with no SHA every approved, not sent document, oldest first) to
   `{feedback.endpoint}/v1/report` (C14) or `{feedback.endpoint}/v1/batch` (C13) through the uploader binary of decision 9:
   `Content-Type: application/json`, the body exactly the approved bytes, `X-Paseka-Sha256: <hex>`,
   `User-Agent: paseka-feedback/<build>` and nothing else that identifies the host (no hostname,
   no cookie, no proxy, no redirect). Timeouts: connect 10 s, total 30 s. Before the request the
   stored bytes are checked again by `batch::rebuilt` (their sha256 is the approved one and the
   outward projection gives the same bytes); anything else is refused without a connection.
   Success is 200 or 201 with JSON `{"id", "sha256"}` whose `sha256` is ours: the document becomes
   `sent` and the sent log records the endpoint's host and the intake's id (`sent` prints "sent to
   <host> as <id>"). Any other answer leaves it `approved` with one short error line (no answer
   body over 300 characters) and exit 1. There is no timer and no oneshot unit in this step: a
   retry is `upload` run again (`/feedback send <hash>` runs it again, and `approve` of an already
   approved document is a no-op). Amends ADR-0127 section 9.2.
3. **Consent stays as in ADR-0127 sections 6 to 9.** Nothing leaves without the owner's yes to
   the exact bytes; the model has no path to `upload` (it is not a tool; only the owner's
   `/feedback send <hash>` in `paseka-tg` or the owner's own shell runs it). `export` keeps writing
   the approved bytes to a file; with an endpoint set the document stays `approved` after an
   export (the file is the owner's, the sent log records uploads), with the endpoint off `export`
   marks it `sent` as in phase 1.
4. **The intake** (`paseka-intake serve`, plain HTTP/1.1 on `127.0.0.1:8793` by default; TLS is
   the front's job: Tailscale Funnel or a reverse proxy). The routes are `POST /v1/report`,
   `POST /v1/batch`, `DELETE /v1/install/<install id>` (deletes every document of that install
   id, the owner's right of ADR-0127 section 9.3; the id is 128 random bits only the owner's
   documents carry) and `GET /v1/health`, also under any prefix a front leaves before `/v1/`.
   Checks before storing: `Content-Length` required (411) and at most 64 KiB (413, before any
   byte of the body is read), the whole request within 10 s (408), UTF-8 JSON that parses into
   the generated C13 or C14 type with unknown fields refused and a contract version of major 0
   (422 with a one-line reason), `X-Paseka-Sha256` when present equal to the body's sha256 (400).
   Limits: 16 connections (503), per install id and UTC day 20 reports and 10 batches (429), 200
   reports a day without an install id all together (a report carries one only when the owner
   shares statistics, C14), 2000 documents a day and `--max-bytes` (default 1 GiB) of stored
   bodies (507). The same sha256 again gives 200 with the existing id and stores nothing.
   The store `intake.sqlite` (WAL, 0600, directory 0700) keeps per document only a random 64-bit
   id, kind, sha256 (unique), install id, the UTC second of arrival, size and the exact bytes:
   never the peer address, a header or the User-Agent, and the log names kind, id, size and status
   only. The hand-written HTTP of `paseka-api` (ADR-0130) is the model: no async runtime, no HTTP
   framework, no TLS. The developers' CLI is the same binary: `list`, `show` (the story and
   messages printed as escaped JSON under a header that says they are untrusted model text),
   `delete --install`, `stats`, each with `--state DIR`.
5. **Bug reports stay at the intake**, readable only by the developers; nothing is public by
   default. The GitHub new-issue link becomes an opt-in for technical owners,
   `feedback.issue_link = true`: after a successful upload of a report the bot also gives the
   link, as phase 1 did. With the endpoint off, phase 1's file and link stay. Picked messages are
   never in the link. Amends open question 8.
6. **Keys, C9 0.27.0, additive** (amends ADR-0127 section 13):

   | Key | Default | Meaning |
   |---|---|---|
   | `feedback.endpoint` | `https://secretary-pulse.tail6e5ce6.ts.net:10000/paseka-intake` | The project's intake (its prototype host; the project will move it and change the default). `off` or empty: no upload, phase 1's file and issue link |
   | `feedback.issue_link` | `false` | Also give the public GitHub new-issue link after a report's upload |

   `paseka-feedback` refuses an endpoint that is not `https://`, holds user information, a query
   or a fragment; `http://127.0.0.1` and `http://localhost` are accepted for tests only.
7. **The preview says where it goes.** With an endpoint, the report's preview and the batch's
   summary say that sending delivers it to the Paseka developers' server (its host), that only
   the developers read it and that nothing is public; with the endpoint off they keep phase 1's
   wording (a file, and for a report a public issue).
8. **`paseka-tg`**: `/feedback send <hash>` runs `approve <hash>` then `upload <hash>`. On success
   the reply is `upload`'s own line in the install language ("Sent to the Paseka developers,
   number <id>. Thank you!"), with the issue link only when `issue_link` is on. On a failed upload,
   or with the endpoint off, it falls back to phase 1 (`export`: the file and its text) with one
   line in the owner's language that it could not be delivered, that the file can be forwarded by
   hand and that `/feedback send <hash>` tries again (the last part not with the endpoint off).
9. **Dependency and the split**: `ureq` 3 with `rustls` (ring, bundled webpki roots; the ADR-0015
   stack that `paseka-channels` already links, so no new package enters `Cargo.lock`) in
   `paseka-feedback`, used only by its second binary `paseka-feedback-upload`
   (`src/bin/paseka-feedback-upload.rs`), the crate's one network code. It takes the endpoint,
   the kind and the sha256 as arguments and exactly the approved bytes (at most 64 KiB) on its
   standard input, posts them and prints the answer of a 200 or 201; it reads no config, opens no
   store, writes no file and runs with an empty environment. `paseka-feedback upload` keeps every
   decision (the state, `batch::rebuilt`, the sha256 of the answer, the sent log) and runs the
   uploader from its own directory, never from `PATH`. This is the privilege split ADR-0127
   section 9.2 sketched (the uploader apart from the store), here as two binaries rather than
   two units: the store's binary links no TLS (the first build with both in one binary was
   3,245,952 B, over the 2.5 MiB of ADR-0127 section 12), and the TLS binary touches no store.
   `ci/release.sh` ships it beside `paseka-feedback`, `deploy/install.sh` installs it with the
   other binaries. The package is built at opt-level `z`, as `paseka-channels` is (ADR-0132):
   both binaries run once per owner command and have size budgets only. The `paseka-intake` dependencies
   are `paseka-contracts`, `rusqlite` (bundled), `serde_json` and `sha2`, all already in the
   workspace.
10. **Budgets** (amends ADR-0127 section 12, "2.5 MiB with the uploader"): the store's binary
    `paseka-feedback` stays at 2 MiB without TLS (measured 1,926,832 B) and `ci/budgets.sh` fails
    when it holds `rustls`; the uploader `paseka-feedback-upload` is its own binary with a first
    budget of 2 MiB (measured 1,696,688 B at opt-level `z`: the floor of the ADR-0015 stack of
    ureq, rustls, ring and webpki roots on its own, which `paseka-tg` carries as well; compiling
    out the stack's log statements changed nothing); `paseka-intake` gets 1,835,008 B
    (1.75 MiB; first measured 1,483,520 B). No existing budget is raised.

## Consequences

- A non-technical owner sends a report or a batch with one command and needs no account anywhere.
- The project runs a public endpoint; its limits, the 64 KiB cap and the absence of any address in
  the store bound what an abuser can do to the disk and what a leak of the store reveals.
- Owners' hosts connect to the project's host only when the owner sends, never in the background.
- The default endpoint is a prototype host; moving it is a change of the default and of the
  owners' `paseka.toml` only where they set it.
- ADR-0127 section 14.2 is split: this ADR is its alpha step (upload at send, the intake, deletion
  by install id); the unit and timer for retries and the install question stay for a later step.

## Alternatives considered

- **Keep GitHub issues** (phase 1): needs an account, makes reports public.
- **An intake outside this repository**: one more repository to keep in step with C13 and C14;
  here the intake is built against the same generated types and fixtures in the same CI.
- **A third-party form or tracker**: it would see the owner's address and its own cookies, and
  ADR-0127 section 9.3 already rules third-party analytics out.
- **Upload by a timer-driven unit now**: more moving parts before the first owner uses it; the
  synchronous upload at send keeps every byte under the owner's eyes and a retry is one command.
