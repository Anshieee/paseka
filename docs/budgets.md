# Budgets

| | Limit |
|---|---|
| `paseka` CLI binary (static) | ≤ 512 KiB |
| `paseka --version` peak RSS / cold start / syscalls | ≤ 1 MiB / ≤ 3 ms / ≤ 40, no file opens |
| `paseka-inbox` daemon (static) | ≤ 2.5 MiB binary, ≤ 4 MiB peak RSS, ready ≤ 10 ms, 0 wake-ups when idle, publish p99 ≤ 50 ms (the lowest p99 of up to 3 rounds of 10,000 publishes, each on a fresh daemon; a round within the limit is the last), ≤ 128 KiB written per event |
| `paseka status` run | 1 file opened (`paseka.toml`), ≤ 4 MiB peak RSS |
| `paseka-engine` (static) | ≤ 5 MiB binary, ≤ 4 MiB peak RSS (the lowest of 3 runs, each a fresh process) and 0 wake-ups while `run` waits for the gateway and while `serve` is idle, `session_search` p50 ≤ 20 ms over 100 sessions of 100 messages |
| `paseka-aims` goals' run (static; a hive series starts it, no process between runs) | ≤ 2 MiB binary |
| `paseka-web` helper (static) | ≤ 2,752,512 B binary (ADR-0185), ≤ 80 MiB peak RSS for a `web_extract` reply near the 16 MiB cap |
| `paseka-tg` channel (static) | ≤ 3,670,016 B binary (ADR-0185), ≤ 4 MiB peak RSS and 0 wake-ups while blocked in `getUpdates` |
| `paseka-garden` daemon (static) | ≤ 2.75 MiB binary (ADR-0178), ≤ 4.25 MiB peak RSS, ready ≤ 10 ms, 0 wake-ups when idle, `pointers` p50 ≤ 10 ms and `search` p50 ≤ 20 ms on 2,000 facts, `places_search` p95 ≤ 100 ms on 1,000 places, ≤ 128 KiB written per seedbed write and per processed record |
| `paseka-garden-embed` helper (static, released; its glibc build with `onnx` is not released) | ≤ 2 MiB binary; the glibc build linked only to glibc's own libraries |
| `paseka-backup` (static) | ≤ 2 MiB binary, its own peak RSS ≤ 24 MiB in a run that copies a 64 MiB WAL database |
| `paseka-memory` daemon (static) | ≤ 2.5 MiB binary, ≤ 4 MiB peak RSS, ready ≤ 10 ms, 0 wake-ups when idle, `put` p50 ≤ 10 ms and `search` p50 ≤ 20 ms on 10,000 items, ≤ 128 KiB written per stored `put` |
| `paseka-connectors` daemon (static) | ≤ 2.5 MiB binary, ready ≤ 10 ms, 0 wake-ups with nothing due, ≤ 4 MiB peak RSS after 100 runs and after one MCP page of ten items of 1 MB (1,000,000 bytes) and one of 2 MiB over the cap, ≤ 16 KiB written per run |
| `paseka-api` daemon (static, with the web client) | ≤ 1.5 MiB binary, ≤ 4 MiB peak RSS after 200 requests with answers of 256 KiB, ready ≤ 10 ms, 0 wake-ups when idle |
| `paseka-hive-mcp` daemon (static) | ≤ 1 MiB binary, ≤ 2 MiB peak RSS, ready ≤ 10 ms, 0 wake-ups when idle |
| `paseka-plugins` host (static) | ≤ 10 MiB binary: the plugin host carries the core goals (ADR-0189), budget raised by the owner's decision |
| `paseka-plugin-nutrition`, `paseka-plugin-finances`, `paseka-plugin-activity` (static) | ≤ 2 MiB binary each |
| `paseka-plugin-garmin` (static) | ≤ 3.5 MiB binary |
| `paseka-connector-gmail` and `paseka-connector-calendar` source connectors and `paseka-connectors-https`, the holder of a run's grant (static) | ≤ 3 MiB binary each |
| `paseka-connector-custom`, the wrapper of the owner's own MCP server or CLI program (static) | ≤ 1 MiB binary |
| `paseka-feedback` and `paseka-feedback-upload` (static) | ≤ 2 MiB `paseka-feedback`, ≤ 2,490,368 B `paseka-feedback-upload` (ADR-0185) |
| `paseka-priv` root helper (static) | ≤ 768 KiB binary, ≤ 1 MiB peak RSS, 0 wake-ups when idle |
| `paseka-intake` (static; the developers' side of the feedback, not installed on an owner's host) | ≤ 2 MiB binary |
| each future daemon | ≤ 2.5 MiB binary, ≤ 4 MiB RSS, 0 wake-ups when idle |
