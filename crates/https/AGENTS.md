# AGENTS.md: `paseka-https`

The HTTPS client of the modules that reach the network through a broker (ADR-0191): the `Https`
trait, an HTTP/1.1 `Client` over a `Dial` that keeps its connection alive, the request head and
the response parser (`Content-Length` and chunked), and TLS with rustls, aws-lc-rs and the
bundled web roots (ADR-0185).

Read the root `AGENTS.md` first. Rules specific to this crate:

- It is a library crate (class `"lib"`, ADR-0072): no workspace dependency, no binary; it reads
  no environment or `paseka.toml`, spawns nothing and opens no socket. A user's `Dial` gets the
  socket (from its broker, or its own checked connect) and hands it to `tls`. Its users are
  `paseka-plugin-garmin` and `paseka-core` (only its binary `paseka-connectors-https`); a new user
  needs an ADR. `cargo xtask arch` enforces this.
- One connection per host stays open between requests and is dialed again only when the server
  closed it or said `Connection: close`: a broker gives a run at most 32 connections.
- A header with a line break is refused before anything is sent; a response is at most
  `MAX_RESPONSE` bytes. Each user's `Dial` sets `TIMEOUT` on its sockets.
- Dependencies are `rustls` and `webpki-roots` (ADR-0191); a new one needs an ADR.
- Check: as the root `AGENTS.md`, "Commands", says.
