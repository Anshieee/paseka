# AGENTS.md: `paseka-feedback`

Feedback and anonymous statistics (ADR-0127, ADR-0131): `src/collect.rs` reads the engine's event
journal from its cursor (`src/journal.rs`, inode and offset across the rotation to `<file>.1`) and
the spool of marks (`src/spool.rs`) into turns, signals, cases and day aggregates in one
transaction; `src/outward.rs` is the second allowlist, the only place that decides what can leave;
`src/batch.rs` builds the pending batch (C13), takes the owner's answer for one sha256, exports the
approved bytes and keeps the sent log; `src/report.rs` drafts bug reports (C14) with
`src/guard.rs`, the guards of ADR-0127 section 8.5, and builds the issue link of an approved
report; `src/unit.rs` reads the owner inbox's `unit_failed` events read-only and offers one
anonymous report per error signature and build (ADR-0127 section 8.10); `src/upload.rs` sends an approved document to the project's intake `feedback.endpoint`
through the binary `paseka-feedback-upload` (`src/bin/`, ADR-0137), the crate's one network code; `src/insights.rs` is the owner's local report; `src/text.rs` the batch's summary in the
install language; `src/store.rs` the store and its lock.

Read the root `AGENTS.md` first. Rules specific to this crate:

- Nothing leaves without the owner's yes to the exact bytes: `approve` takes a hash prefix of at
  least 8 hex digits of a `pending` document only, and rebuilds its stored bytes through
  `outward.rs` before approving; `export` writes the approved bytes, never a rebuild. Only the
  binary `paseka-feedback-upload` opens a connection (it opens no store and reads no config; the
  library and `paseka-feedback` never use `ureq`, so they link no TLS), run only by
  `src/upload.rs`, and only for a document in state `approved`, after
  `batch::rebuilt` passes again, with exactly the approved bytes as the body and nothing that
  identifies the host but `User-Agent: paseka-feedback/<build>`; no timer, unit or tool runs it,
  only the owner's `upload` (or `/feedback send <hash>`). `feedback.share = "auto"` is refused.
- A field, kind or name reaches a batch or a report's context only through `outward.rs`: tool
  names of paseka's own list, `mcp` or `other`; route aliases `main`, `compact`, `small` or
  `custom`; no text, id, path, URL or exact time.
- A unit failure's report holds only the unit, result and error class `outward.rs` maps and
  their signature; nothing of the event's journal or host. The inbox is opened only with
  `feedback.share = ask`, the endpoint on and `feedback.issue_link` off; `report::issue_url` gives
  a unit report no link.
- Words reach a report only through `guard.rs`, and the owner's picked messages only through the
  report file, never through the issue link.
- `mark` writes one spool file and opens no database; every other writer holds `feedback.lock`.
- Tests use fictional data; build secret-shaped strings at run time so no scanner reads a token.
