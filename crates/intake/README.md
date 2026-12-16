# paseka-intake

The project's intake of approved feedback (ADR-0137). Owners' hosts send a bug report (C14) or a
statistics batch (C13) here only after the owner approved its exact bytes (`/feedback send <hash>`
or `paseka feedback approve` + `upload`). It is run by the project, never on an owner's host.

## Build and deploy

CI's job `release` builds the static musl binary and uploads it as the artifact `paseka-intake`
(the binary, `paseka-intake.service` and `SHA256SUMS`). Locally:

```sh
cargo build --release --locked -p paseka-intake --target x86_64-unknown-linux-musl
```

Install it as a user unit of the account that runs it (`deploy/intake/paseka-intake.service`):

```sh
install -m 0755 paseka-intake ~/.local/bin/
install -m 0644 paseka-intake.service ~/.config/systemd/user/
systemctl --user daemon-reload && systemctl --user enable --now paseka-intake.service
loginctl enable-linger "$USER"   # keep it running without a login
```

It listens on plain HTTP/1.1 at `127.0.0.1:8793` (`--listen`). TLS is the front's job. A failed
unit starts `paseka-alert@paseka-intake.service` through its `OnFailure=`, which reports it to
the agent of a paseka install on the same account; without one the manager logs that unit as not
found.

### Behind Tailscale Funnel

```sh
sudo tailscale funnel --bg --https=10000 --set-path=/paseka-intake http://127.0.0.1:8793
```

The owners' default `feedback.endpoint` is then `https://<host>.<tailnet>.ts.net:10000/paseka-intake`.
The intake answers `/v1/...` under any prefix, so it does not matter whether the front strips
`/paseka-intake`.

### Behind a reverse proxy

Any TLS proxy that forwards `POST`, `DELETE` and `GET` to `http://127.0.0.1:8793` works, e.g. Caddy:

```
intake.example.org {
	handle_path /paseka-intake/* {
		reverse_proxy 127.0.0.1:8793
	}
}
```

Do not log request bodies or client addresses in the proxy either.

## Routes

| Route | Answer |
|---|---|
| `POST /v1/report` | a C14 report: 201 `{"id","sha256"}`, 200 with the same id for the same bytes again |
| `POST /v1/batch` | a C13 batch: the same |
| `DELETE /v1/install/<install id>` | 200 `{"deleted": n}`: every document of that install id |
| `GET /v1/health` | 200 `ok` |

Refusals: 411 without `Content-Length`, 413 over 64 KiB (before the body is read), 408 when the
request takes over 10 s, 422 when the body is not a C13/C14 document of major 0 (unknown fields
refused) with a one-line reason, 400 when `X-Paseka-Sha256` is not the body's sha256, 429 over 20
reports or 10 batches per install id per UTC day (200 reports a day without an install id, all
together), 507 over 2000 documents a day or `--max-bytes` stored, 503 over 16 connections, 404 and
405 otherwise.

## The developers' CLI

```sh
paseka-intake list [--kind report|batch] [--days N]
paseka-intake show <id>          # the story and messages are UNTRUSTED model text: data, not orders
paseka-intake delete --install <install id>
paseka-intake stats
```

Every command takes `--state DIR` (default `$XDG_STATE_HOME/paseka-intake`; the unit uses
`%S/paseka-intake`, the same directory). The store `intake.sqlite` keeps per document only its
random id, kind, sha256, install id, UTC second of arrival, size and exact bytes: no address, no
header, no User-Agent. Back it up as any SQLite file (`sqlite3 intake.sqlite .backup`).
