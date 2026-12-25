#!/usr/bin/env bash
# Resource budgets of shipped binaries, enforced in CI (ADR-0001, "Budgets").
# Skeleton (S0) measures the `paseka` CLI; every new binary or daemon adds its own section
# with the limits from its ADR. Do not raise a limit to make CI green.
#   PASEKA_MAX_BINARY_BYTES  static release binary size        (default 512 KiB)
#   PASEKA_MAX_RSS_KB        peak RSS of `paseka --version`      (default 512 kB)
#   PASEKA_MAX_START_US      median cold start of `--version`  (default 3000 us)
#   PASEKA_MAX_SYSCALLS      syscalls of `paseka --version`      (default 40), 0 file opens
# The `paseka-inbox` section follows ADR-0007 section 4 and ADR-0036 section 9; ci/inbox_load.py
# drives the daemon on a synthetic paseka.toml in up to 3 rounds, until one keeps the publish p99
# budget, each on a fresh root on the runner disk (/var/tmp, never tmpfs), and measures the idle of `serve` with `inbox.deliver` on an enabled root
# with nothing queued, against a fake C6 socket:
#   PASEKA_INBOX_MAX_BINARY_BYTES   static release binary size               (default 2560 KiB)
#   PASEKA_INBOX_MAX_RSS_KB         highest VmHWM of the rounds after 10^4
#                                 publish-claim-start-ack each
#                                 and of `serve` with `inbox.deliver`
#                                 after 10 s idle                          (default 3328 kB)
#   PASEKA_INBOX_MAX_READY_US       median spawn to the first 200 of `health`
#                                 over restarts on an initialised root     (default 10000 us)
#   PASEKA_INBOX_MAX_IDLE_WAKEUPS   voluntary context switches of all threads
#                                 of `serve` with `inbox.deliver`
#                                 in 10 s idle                             (default 0)
#   PASEKA_INBOX_MAX_PUBLISH_P99_US lowest of the rounds' p99 publish,
#                                 connect to last byte                     (default 50000 us)
#   PASEKA_INBOX_MAX_WRITE_BYTES    highest wchar of the rounds over
#                                 their cycles per event                   (default 128 KiB)
# The first start on a fresh root is printed without a limit (ADR-0007 section 4).
# ci/status_run.py runs `paseka status` once against stdlib fake C1, C6 and C4G sockets, all up
# (ADR-0040 section 6): its syscalls are printed without a limit; it opens exactly 1 file
# (paseka.toml) and its peak RSS is held to PASEKA_INBOX_MAX_RSS_KB.
# The `paseka-engine` section follows ADR-0010 section 4; ci/engine_idle.py holds `run` blocked
# on a silent fake gateway, then `serve` holding one `inbox_turns`, on the same runner disk:
#   PASEKA_ENGINE_MAX_BINARY_BYTES  static release binary size               (default 5120 KiB)
#   PASEKA_ENGINE_MAX_RSS_KB        lowest VmHWM of 3 rounds, each a fresh process
#                                 and work directory, of `run` blocked on
#                                 the gateway and of `serve` idle          (default 4096 kB)
#   PASEKA_ENGINE_MAX_IDLE_WAKEUPS  voluntary context switches in 10 s idle
#                                 of `run` and of all `serve` threads,
#                                 the last round                           (default 0)
#   paseka-engine must not contain TLS code (ADR-0015 section 2).
# ci/engine_turn.py fills a session of `serve` with a conversation of 1 MiB and submits a turn with
# a photo of 2 MiB, whose first step the fake gateway answers `context_too_long`; the memory while
# the first and the retried step wait is printed without a limit of its own:
#   PASEKA_ENGINE_MAX_TURN_RSS_KB   VmHWM after that turn                    (default 11776 kB)
#   PASEKA_ENGINE_MAX_TURN_IDLE_KB  private written memory idle after it     (default 4096 kB)
# ci/session_search_run.py then fills a fresh journal through C6 `submit_turn` of `serve` with
# 100 sessions of 100 messages and has the fake gateway ask for 200 `session_search` calls in
# turn discovery, scroll and read; a call's latency runs from the gateway's answer carrying the
# call to the engine's next request (ADR-0051 section 7). The fill time and the p50 of each shape
# are printed without a limit:
#   PASEKA_ENGINE_MAX_SESSION_SEARCH_P50_US p50 session_search latency      (default 20000 us)
# The `paseka-web` section follows ADR-0015 section 2; ci/web_rss.py runs one `web_extract` on a
# build with the `web-loopback-http` test switch against a loopback fake Exa:
#   PASEKA_WEB_MAX_BINARY_BYTES     static release binary size               (default 2752512 B,
#                                 aws-lc-rs, ADR-0185)
#   PASEKA_WEB_MAX_RSS_KB           peak RSS of a web_extract whose Exa reply
#                                 is near the 16 MiB cap                   (default 47104 kB)
# The `paseka-tg` section follows ADR-0017 section 4; ci/tg_idle.py holds the channel blocked in
# `getUpdates` on a loopback fake Bot API that never answers, on the same runner disk:
#   PASEKA_TG_MAX_BINARY_BYTES      static release binary size               (default 3670016 B,
#                                 aws-lc-rs, ADR-0185)
#   PASEKA_TG_MAX_RSS_KB            VmHWM blocked in getUpdates              (default 3200 kB)
#   PASEKA_TG_MAX_IDLE_WAKEUPS      voluntary context switches of all threads
#                                 in 10 s idle                             (default 0)
# The `paseka-garden` section follows ADR-0047 section 7; ci/garden_run.py fills a fresh store on
# the same runner disk with 2,000 fictional facts through C7 `propose` into the seedbed and the
# night path `seedbed_take` and `seedbed_done`, lets them in through a judge that finds every
# fact compatible (ADR-0096 section 1), the embedder off, misses
# published to a fake C1 socket, and drives `serve` on the filled store:
#   PASEKA_GARDEN_MAX_BINARY_BYTES    static release binary size,
#                                   with the merges and splits of entities
#                                   (ADR-0178)                             (default 5120 KiB)
#   PASEKA_GARDEN_MAX_RSS_KB          VmHWM after 10^4 pointers, search
#                                   and propose                            (default 4352 kB)
#   PASEKA_GARDEN_MAX_READY_US        median spawn to the first 200 of
#                                   `health` over restarts on the filled
#                                   store                                  (default 10000 us)
#   PASEKA_GARDEN_MAX_IDLE_WAKEUPS    voluntary context switches of all
#                                   threads in 10 s idle                   (default 0)
#   PASEKA_GARDEN_MAX_POINTERS_P50_US p50 pointers, connect to last byte,
#                                   over the facts and the unprocessed
#                                   records the proposes leave             (default 10000 us)
#   PASEKA_GARDEN_MAX_SEARCH_P50_US   p50 search, as pointers                (default 20000 us)
#   PASEKA_GARDEN_MAX_WRITE_BYTES     wchar per seedbed write and per
#                                   processed record of the fill and of
#                                   both night phases                      (default 128 KiB)
# The night phases run on a copy of the filled store: 500 new records over all 200 people (the
# control), then 500 naming one person by its Cyrillic name, its Latin spelling and that
# spelling with a typo. The p50 of a propose into the seedbed and of `seedbed_done` per batch of
# 100 in each phase are printed without a limit.
# The places phase runs a daemon of its own on a fresh store, without the embedder helper:
# 1000 synthetic places through C7 `places_write` with a profile and a few verdicts, then 100
# `places_search` calls mixing the filters, `open_now` and `vibe` (ADR-0080 section 5):
#   PASEKA_GARDEN_MAX_PLACES_SEARCH_P95_US p95 places_search, connect to last
#                                   byte, on 1000 places                   (default 100000 us)
# The `paseka-garden-embed` sections follow ADR-0104: the released helper, the static musl build of
# its package with only the encoder engine (`native`), checked to be static, and its glibc build
# with `onnx`, which is not released, checked to be dynamically linked against glibc's own
# libraries only (ADR-0047 section 7); both held to
#   PASEKA_GARDEN_EMBED_MAX_BINARY_BYTES release binary size; for the glibc build `ldd` lists only
#                                   libc, libm, ld-linux, libgcc_s and the vDSO (default 1152 KiB)
# The `paseka-memory` section follows ADR-0051 section 7; ci/memory_run.py serves a fake engine's
# C6 `raw_sessions` that every start and search pulls from, fills a fresh archive on the same
# runner disk with 10,000 fictional notes through C10 `put` and drives `serve` on the filled
# archive:
#   PASEKA_MEMORY_MAX_BINARY_BYTES    static release binary size             (default 2048 KiB)
#   PASEKA_MEMORY_MAX_RSS_KB          VmHWM after 10^4 put, search and read
#                                   and an original of 4 MiB put in parts
#                                   and read back                          (default 3456 kB)
#   PASEKA_MEMORY_MAX_READY_US        median spawn to the first 200 of
#                                   `health` over restarts on the filled
#                                   archive                                (default 10000 us)
#   PASEKA_MEMORY_MAX_IDLE_WAKEUPS    voluntary context switches of all
#                                   threads in 10 s idle                   (default 0)
#   PASEKA_MEMORY_MAX_PUT_P50_US      p50 put, connect to last byte          (default 10000 us)
#   PASEKA_MEMORY_MAX_SEARCH_P50_US   p50 search, connect to last byte       (default 20000 us)
#   PASEKA_MEMORY_MAX_WRITE_BYTES     wchar per stored put of the fill       (default 128 KiB)
# The p50 of a read and the figures of the dialogue pull are printed without a limit.
# The `paseka-connectors` section follows ADR-0056 section 8; `ci/connectors_budget.py idle` starts
# `serve` on the same runner disk with four enabled connectors none of which is due for an hour
# and a fake C10 that answers the `sync` of each start:
#   PASEKA_CONNECTORS_MAX_BINARY_BYTES  static release binary size           (default 1536 KiB)
#   PASEKA_CONNECTORS_MAX_READY_US      median spawn to the ready line
#                                     `paseka-connectors: ready: ` over
#                                     restarts                             (default 10000 us)
#   PASEKA_CONNECTORS_MAX_IDLE_WAKEUPS  voluntary context switches of all
#                                     threads in 10 s with nothing due     (default 0)
# Its per-run rows need the user manager, so `ci/connectors_budget.py runs` measures them in job
# `systemd-units`, on that job's faster build of `ci/release.sh` (static musl, LTO off and 16
# codegen units, so not the shipped bytes; ADR-0056 section 8): 100 enabled test connectors, never
# run, so all due at start, run four at a time by `serve` into a fake C10, 100 items each:
#   PASEKA_CONNECTORS_MAX_RSS_KB        VmHWM of serve after the 100 runs    (default 4096 kB)
#   PASEKA_CONNECTORS_MAX_WRITE_BYTES   wchar of serve and its reaped
#                                     systemd-run children per run         (default 16 KiB)
# The `paseka-hive-mcp` section follows ADR-0071 section 8; ci/hive_mcp_budget.py starts `serve` on
# a synthetic paseka.toml whose hive CLI is a stdlib fake, and drives 40 MCP sessions of the five
# tools, a `hive_show` answer carrying a 256 KiB report and a `hive_file` one a 256 KiB text:
#   PASEKA_HIVE_MCP_MAX_BINARY_BYTES    static release binary size           (default 1024 KiB)
#   PASEKA_HIVE_MCP_MAX_RSS_KB          VmHWM of serve after the sessions    (default 2048 kB)
#   PASEKA_HIVE_MCP_MAX_READY_US        median spawn to the ready line over
#                                     restarts                             (default 10000 us)
#   PASEKA_HIVE_MCP_MAX_IDLE_WAKEUPS    voluntary context switches of all
#                                     threads in 10 s idle                 (default 0)
# The `paseka-priv` section follows ADR-0073; ci/priv_run.py starts `serve` as the runner's user on
# a policy allowing it `/bin/echo`, sends 200 calls alternating `run` and `list` on the same runner
# disk, captures 256 KiB of a 1 MiB output 4 times, then streams a 64 MiB output of a
# `stdout = "caller"` command into the client's pipe (ADR-0118 section 12.1), checks one audit line
# per call, does all of it in 5 rounds, each a fresh process, and holds the last one idle:
#   PASEKA_PRIV_MAX_BINARY_BYTES   static release binary size                (default 768 KiB)
#   PASEKA_PRIV_MAX_RSS_KB         lowest VmHWM of serve of the 5 rounds
#                                after the calls                           (default 1024 kB)
#   PASEKA_PRIV_MAX_IDLE_WAKEUPS   voluntary context switches of all threads
#                                in 10 s idle                              (default 0)
# The `paseka-backup` section follows ADR-0118 section 13:
#   PASEKA_BACKUP_MAX_BINARY_BYTES static release binary size                (default 2048 KiB)
# The `paseka-feedback` section follows ADR-0127 section 12 (2.5 MiB with the uploader; ADR-0137
# splits it: the store's binary without TLS, the uploader in its own binary), ADR-0131:
#   PASEKA_FEEDBACK_MAX_BINARY_BYTES static release binary size              (default 2048 KiB;
#                                    measured 1,926,832 B on the first build, ADR-0131)
#   PASEKA_FEEDBACK_UPLOAD_MAX_BINARY_BYTES static size of its uploader paseka-feedback-upload,
#                                    the only one with TLS (default 2490368 B, aws-lc-rs, ADR-0185;
#                                    first measured 1,696,688 B with ring, ADR-0137)
# The `paseka-intake` section follows ADR-0137 (the project's intake, not on owners' hosts):
#   PASEKA_INTAKE_MAX_BINARY_BYTES   static release binary size              (default 1792 KiB)
# The `paseka-aims` section follows ADR-0189 section 11 (the goals' run, a binary of the engine's
# package that a hive series starts; no process between runs):
#   PASEKA_AIMS_MAX_BINARY_BYTES     static release binary size              (default 2048 KiB)
# The `paseka-connector-gmail` section follows ADR-0191 section 10 (sizes only; a run is bounded by
# its unit's MemoryMax), with its sibling `paseka-connector-calendar` and the holder of their grant
# `paseka-connectors-https`, a sibling of `paseka-connectors` and the only TLS of the runner
# (`paseka-connectors` must contain no rustls):
#   PASEKA_CONNECTOR_GMAIL_MAX_BINARY_BYTES  static release binary size     (default 768 KiB)
#   PASEKA_CONNECTOR_CALENDAR_MAX_BINARY_BYTES static release binary size   (default 768 KiB)
#   PASEKA_CONNECTORS_HTTPS_MAX_BINARY_BYTES static release binary size     (default 2752512 B,
#                                          aws-lc-rs)
# The `paseka-connector-custom` section follows ADR-0193 section 7 (size only; the wrapper runs as
# a connector, bounded by its unit's MemoryMax):
#   PASEKA_CONNECTOR_CUSTOM_MAX_BINARY_BYTES static release binary size     (default 768 KiB)
# The plugins' sections follow ADR-0133 and ADR-0133 (sizes only in phase 1; no plugin process
# exists between calls):
#   PASEKA_PLUGINS_MAX_BINARY_BYTES           static release binary size     (default 3840 KiB)
#   PASEKA_PLUGIN_NUTRITION_MAX_BINARY_BYTES  static release binary size     (default 2048 KiB)
# The `paseka-api` section follows ADR-0130 section 7; ci/api_budget.py starts `serve` on a
# synthetic paseka.toml with a stdlib fake of the plugin host and sends 200 requests of a signed-in
# session, tool answers of 256 KiB among them:
#   PASEKA_API_MAX_BINARY_BYTES    static release binary size with the web client (default 1536 KiB)
#   PASEKA_API_MAX_RSS_KB          VmHWM of serve after the requests          (default 2304 kB)
#   PASEKA_API_MAX_READY_US        median spawn to the ready line over
#                                restarts                                  (default 10000 us)
#   PASEKA_API_MAX_IDLE_WAKEUPS    voluntary context switches of all threads
#                                in 10 s idle                              (default 0)
# Each section ends with one `::notice` annotation of its figures and budgets, which the public
# check-runs annotations API serves without the job log; GitHub keeps at most 10 notices per step.
# Usage: ci/budgets.sh [paseka [paseka-inbox [paseka-engine [paseka-web [paseka-web-loopback [paseka-tg
#   [paseka-garden [paseka-garden-embed [paseka-memory [paseka-connectors [paseka-hive-mcp [paseka-priv
#   [paseka-garden-embed-native [paseka-backup [paseka-feedback [paseka-plugins [paseka-plugin-nutrition [paseka-api [paseka-intake
#   [paseka-aims [paseka-connector-gmail [paseka-connector-custom]]]]]]]]]]]]]]]]]]]]]]
#   (paseka-inbox, paseka-engine, paseka-web, paseka-tg, paseka-garden, paseka-memory, paseka-connectors,
#   paseka-hive-mcp, paseka-priv, paseka-backup, paseka-feedback, paseka-plugins,
#   paseka-plugin-nutrition, paseka-api, paseka-intake, paseka-aims, paseka-connector-gmail and
#   paseka-connector-custom
#   default to siblings of paseka; paseka-plugin-finances, paseka-plugin-activity and paseka-plugin-garmin are
#   always siblings of paseka-plugin-nutrition;
#   paseka-web-loopback to target/web-loopback/x86_64-unknown-linux-musl/release/paseka-web;
#   paseka-garden-embed to target/x86_64-unknown-linux-gnu/release/paseka-garden-embed;
#   paseka-garden-embed-native to target/x86_64-unknown-linux-musl/release/paseka-garden-embed)
# Every section runs by default. PASEKA_BUDGETS_ONLY runs only the sections it names and
# PASEKA_BUDGETS_SKIP every section but those (not both together; an unknown name fails). A section
# is named by its notice title: paseka, paseka-inbox (with `paseka status`), paseka-engine,
# paseka-web (both builds), paseka-tg, paseka-garden, paseka-garden-embed, paseka-memory,
# paseka-connectors, paseka-hive-mcp, paseka-priv, paseka-garden-embed-native, paseka-backup,
# paseka-feedback (with its uploader), paseka-plugins (the host and the four plugin programs),
# paseka-api, paseka-intake, paseka-aims, paseka-connector-gmail, paseka-connector-custom; names are
# separated by spaces. A skipped section reads none of its
# arguments, so its binaries need not exist. CI splits the sections over the parallel jobs
# `budgets-1` and `budgets-2` of .github/workflows/ci.yml, each within the 10 notices of a step.
set -euo pipefail

sections=(paseka paseka-inbox paseka-engine paseka-web paseka-tg paseka-garden paseka-garden-embed paseka-memory
  paseka-connectors paseka-hive-mcp paseka-priv paseka-garden-embed-native paseka-backup paseka-feedback
  paseka-plugins paseka-api paseka-intake paseka-aims paseka-connector-gmail paseka-connector-custom)
read -ra only <<<"${PASEKA_BUDGETS_ONLY:-}"
read -ra skip <<<"${PASEKA_BUDGETS_SKIP:-}"
if [ "${#only[@]}" -gt 0 ] && [ "${#skip[@]}" -gt 0 ]; then
  echo "::error::set PASEKA_BUDGETS_ONLY or PASEKA_BUDGETS_SKIP, not both"
  exit 2
fi
for name in "${only[@]}" "${skip[@]}"; do
  case " ${sections[*]} " in
    *" $name "*) ;;
    *) echo "::error::unknown budgets section $name"; exit 2 ;;
  esac
done
selected() {
  if [ "${#only[@]}" -gt 0 ]; then [[ " ${only[*]} " == *" $1 "* ]]; else [[ " ${skip[*]} " != *" $1 "* ]]; fi
}
skipped=()
for name in "${sections[@]}"; do selected "$name" || skipped+=("$name"); done
if [ "${#skipped[@]}" -gt 0 ]; then echo "sections skipped: ${skipped[*]}"; fi

bin="${1:-target/x86_64-unknown-linux-musl/release/paseka}"
fail=0
notice() { echo "::notice title=$1 budgets::$2"; }
# The value of key $1 in the driver's output $run. A missing key fails the run (noted in
# $work/missing, as this runs in a subshell) instead of an empty value a `[ -gt ]` lets pass.
measured() {
  local value
  value=$(awk -v k="$1" '$1 == k {print $2}' <<<"$run")
  if [ -z "$value" ]; then echo "$1" >>"$work/missing"; fi
  printf '%s\n' "$value"
}
# Fails the run unless file(1) names $1 a static executable; a failing file(1), a missing binary
# or any other description fails too instead of passing silently. $2 names it in the error.
static_or_fail() {
  local desc
  if ! desc=$(file -b "$1" 2>&1); then echo "::error::$2: file(1) failed on $1: $desc"; fail=1; return; fi
  case "$desc" in
    *interpreter* | *"dynamically linked"*) echo "::error::$2 is dynamically linked, expected static: $desc"; fail=1 ;;
    *"static-pie linked"* | *"statically linked"*) ;;
    *) echo "::error::$2 is not a static executable: $desc"; fail=1 ;;
  esac
}

work=$(mktemp -d -p /var/tmp paseka-budgets.XXXXXX)
trap 'rm -rf "$work"' EXIT
fs_type=$(stat -f -c %T "$work")
echo "daemon work directory: $work on $fs_type"
case "$fs_type" in
  tmpfs | ramfs) echo "::error::$work is on $fs_type, the daemon budgets need the runner disk"; exit 1 ;;
esac

if selected paseka; then
  max_bytes="${PASEKA_MAX_BINARY_BYTES:-524288}"
  max_rss_kb="${PASEKA_MAX_RSS_KB:-512}"
  max_start_us="${PASEKA_MAX_START_US:-3000}"
  max_syscalls="${PASEKA_MAX_SYSCALLS:-40}"

  size=$(stat -c %s "$bin")
  echo "binary: $bin $size bytes (budget $max_bytes)"
  if [ "$size" -gt "$max_bytes" ]; then echo "::error::binary size $size > $max_bytes"; fail=1; fi
  static_or_fail "$bin" "paseka"

  rss=$( { /usr/bin/time -f '%M' "$bin" --version >/dev/null; } 2>&1 | tail -1)
  echo "peak RSS of --version: ${rss} kB (budget ${max_rss_kb} kB)"
  if [ "$rss" -gt "$max_rss_kb" ]; then echo "::error::peak RSS ${rss} kB > ${max_rss_kb} kB"; fail=1; fi

  start=$(python3 - "$bin" <<'PY'
import subprocess, sys, time
t = []
for _ in range(300):
    a = time.perf_counter()
    subprocess.run([sys.argv[1], "--version"], stdout=subprocess.DEVNULL, check=True)
    t.append(time.perf_counter() - a)
t.sort()
print(int(t[len(t) // 2] * 1e6))
PY
  )
  echo "cold start of --version: median ${start} us incl. spawn (budget ${max_start_us} us)"
  if [ "$start" -gt "$max_start_us" ]; then echo "::error::cold start ${start} us > ${max_start_us} us"; fail=1; fi

  if command -v strace >/dev/null; then
    trace=$(mktemp)
    strace -f -c -o "$trace" "$bin" --version >/dev/null
    calls=$(awk '$NF == "total" {print $4}' "$trace")
    opens=$(awk '$NF ~ /^open/ {s += $4} END {print s + 0}' "$trace")
    echo "syscalls of --version: ${calls} (budget ${max_syscalls}), file opens: ${opens} (budget 0)"
    if [ "$calls" -gt "$max_syscalls" ]; then echo "::error::syscalls ${calls} > ${max_syscalls}"; fail=1; fi
    if [ "$opens" -gt 0 ]; then echo "::error::--version opened ${opens} files"; fail=1; fi
    rm -f "$trace"
  else
    echo "::warning::strace not installed; syscall budget not checked"
  fi
  notice paseka "binary $size B (budget $max_bytes B); --version peak RSS $rss kB (budget $max_rss_kb kB); cold start median $start us (budget $max_start_us us); syscalls ${calls:-unchecked} (budget $max_syscalls)"
fi

if selected paseka-inbox; then
  inbox="${2:-$(dirname "$bin")/paseka-inbox}"
  inbox_max_bytes="${PASEKA_INBOX_MAX_BINARY_BYTES:-2621440}"
  inbox_max_rss_kb="${PASEKA_INBOX_MAX_RSS_KB:-3328}"
  inbox_max_ready_us="${PASEKA_INBOX_MAX_READY_US:-10000}"
  inbox_max_idle_wakeups="${PASEKA_INBOX_MAX_IDLE_WAKEUPS:-0}"
  inbox_max_p99_us="${PASEKA_INBOX_MAX_PUBLISH_P99_US:-50000}"
  inbox_max_write_bytes="${PASEKA_INBOX_MAX_WRITE_BYTES:-131072}"

  size=$(stat -c %s "$inbox")
  echo "binary: $inbox $size bytes (budget $inbox_max_bytes)"
  if [ "$size" -gt "$inbox_max_bytes" ]; then echo "::error::paseka-inbox binary size $size > $inbox_max_bytes"; fail=1; fi
  static_or_fail "$inbox" "paseka-inbox"

  if ! run=$(python3 "$(dirname "$0")/inbox_load.py" "$inbox" "$work" "$inbox_max_p99_us"); then
    echo "::error::paseka-inbox load run failed"
    exit 1
  fi
  cycles=$(measured cycles)
  idle_seconds=$(measured idle_seconds)

  ready=$(measured ready_us)
  echo "paseka-inbox ready: median ${ready} us of $(measured ready_restarts) restarts on the initialised root $(measured ready_root), spawn to the first 200 of health (budget ${inbox_max_ready_us} us)"
  if [ "$ready" -gt "$inbox_max_ready_us" ]; then echo "::error::paseka-inbox ready ${ready} us > ${inbox_max_ready_us} us"; fail=1; fi

  echo "paseka-inbox first start: median $(measured first_start_us) us of $(measured first_starts) fresh roots, spawn to the first 200 of health (no budget)"

  hwm=$(measured vmhwm_kb)
  echo "paseka-inbox peak RSS (VmHWM) after ${cycles} cycles, the highest of the rounds: ${hwm} kB (budget ${inbox_max_rss_kb} kB)"
  if [ "$hwm" -gt "$inbox_max_rss_kb" ]; then echo "::error::paseka-inbox peak RSS ${hwm} kB > ${inbox_max_rss_kb} kB"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-inbox voluntary context switches of all $(measured idle_threads) threads of serve with inbox.deliver in ${idle_seconds} s idle: ${wakeups} (budget ${inbox_max_idle_wakeups})"
  if [ "$wakeups" -gt "$inbox_max_idle_wakeups" ]; then echo "::error::paseka-inbox woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi
  deliver_hwm=$(measured deliver_vmhwm_kb)
  echo "paseka-inbox peak RSS (VmHWM) of serve with inbox.deliver after ${idle_seconds} s idle: ${deliver_hwm} kB (budget ${inbox_max_rss_kb} kB)"
  if [ "$deliver_hwm" -gt "$inbox_max_rss_kb" ]; then echo "::error::paseka-inbox serve with inbox.deliver peak RSS ${deliver_hwm} kB > ${inbox_max_rss_kb} kB"; fail=1; fi

  p50=$(measured publish_p50_us)
  p99=$(measured publish_p99_us)
  rounds=$(measured publish_rounds)
  round_p99s=$(measured publish_round_p99_us)
  IFS=, read -ra round_list <<<"$round_p99s"
  for i in "${!round_list[@]}"; do
    echo "paseka-inbox publish p99 of round $((i + 1)) of ${rounds}, ${cycles} connections: ${round_list[$i]} us"
  done
  echo "paseka-inbox publish p99, the lowest round of ${rounds}: ${p99} us, p50 over all rounds ${p50} us (budget p99 ${inbox_max_p99_us} us)"
  if [ "$p99" -gt "$inbox_max_p99_us" ]; then echo "::error::paseka-inbox publish p99 ${p99} us > ${inbox_max_p99_us} us"; fail=1; fi

  written=$(measured write_bytes_per_event)
  echo "paseka-inbox write bytes per event (highest wchar of the rounds over ${cycles} cycles): ${written} B (budget ${inbox_max_write_bytes} B)"
  if [ "$written" -gt "$inbox_max_write_bytes" ]; then echo "::error::paseka-inbox writes ${written} B per event > ${inbox_max_write_bytes} B"; fail=1; fi
  if ! status_run=$(python3 "$(dirname "$0")/status_run.py" "$bin" "$work"); then
    echo "::error::paseka status run failed"
    exit 1
  fi
  status_measured() { awk -v k="$1" '$1 == k {print $2}' <<<"$status_run"; }
  status_calls=$(status_measured status_syscalls)
  status_opens=$(status_measured status_opens)
  status_rss=$(status_measured status_rss_kb)
  echo "paseka status against fake daemons: syscalls ${status_calls} (no budget), file opens ${status_opens} (budget 1), peak RSS ${status_rss} kB (budget ${inbox_max_rss_kb} kB)"
  if [ "$status_opens" -ne 1 ]; then echo "::error::paseka status opened ${status_opens} files, expected 1"; fail=1; fi
  if [ "$status_rss" -gt "$inbox_max_rss_kb" ]; then echo "::error::paseka status peak RSS ${status_rss} kB > ${inbox_max_rss_kb} kB"; fail=1; fi
  notice paseka-inbox "binary $size B (budget $inbox_max_bytes B); VmHWM after $cycles cycles $hwm kB (budget $inbox_max_rss_kb kB); ready median $ready us (budget $inbox_max_ready_us us); idle wakeups $wakeups (budget $inbox_max_idle_wakeups); serve with inbox.deliver idle VmHWM $deliver_hwm kB (budget $inbox_max_rss_kb kB); publish p99 $p99 us, the lowest of $rounds rounds of $cycles ($round_p99s us) (budget $inbox_max_p99_us us); write $written B per event (budget $inbox_max_write_bytes B); paseka status syscalls $status_calls, file opens $status_opens (budget 1), peak RSS $status_rss kB (budget $inbox_max_rss_kb kB)"
fi

if selected paseka-engine; then
  engine="${3:-$(dirname "$bin")/paseka-engine}"
  engine_max_bytes="${PASEKA_ENGINE_MAX_BINARY_BYTES:-5242880}"
  engine_max_rss_kb="${PASEKA_ENGINE_MAX_RSS_KB:-4096}"
  engine_max_idle_wakeups="${PASEKA_ENGINE_MAX_IDLE_WAKEUPS:-0}"
  engine_max_search_us="${PASEKA_ENGINE_MAX_SESSION_SEARCH_P50_US:-20000}"

  size=$(stat -c %s "$engine")
  echo "binary: $engine $size bytes (budget $engine_max_bytes)"
  if [ "$size" -gt "$engine_max_bytes" ]; then echo "::error::paseka-engine binary size $size > $engine_max_bytes"; fail=1; fi
  static_or_fail "$engine" "paseka-engine"

  # Code growth raises every round and runner noise only some, so the lowest round is compared.
  rounds=3
  hwms=()
  serve_hwms=()
  for ((round = 1; round <= rounds; round++)); do
    if ! run=$(python3 "$(dirname "$0")/engine_idle.py" "$engine" "$work"); then
      echo "::error::paseka-engine idle run failed"
      exit 1
    fi
    hwms+=("$(measured vmhwm_kb)")
    serve_hwms+=("$(measured serve_vmhwm_kb)")
    echo "paseka-engine peak RSS (VmHWM) of round ${round} of ${rounds}: run blocked on the gateway after turn request $(measured request_id) ${hwms[-1]} kB, serve holding an inbox_turns ${serve_hwms[-1]} kB"
  done
  idle_seconds=$(measured idle_seconds)

  hwm=$(printf '%s\n' "${hwms[@]}" | sort -n | head -n 1)
  hwm_rounds=$(IFS=,; echo "${hwms[*]}")
  echo "paseka-engine peak RSS (VmHWM) blocked on the gateway, the lowest round of ${rounds}: ${hwm} kB (${hwm_rounds} kB) (budget ${engine_max_rss_kb} kB)"
  if [ "$hwm" -gt "$engine_max_rss_kb" ]; then echo "::error::paseka-engine peak RSS ${hwm} kB > ${engine_max_rss_kb} kB"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-engine voluntary context switches in ${idle_seconds} s idle, the last round: ${wakeups} (budget ${engine_max_idle_wakeups})"
  if [ "$wakeups" -gt "$engine_max_idle_wakeups" ]; then echo "::error::paseka-engine woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi

  serve_hwm=$(printf '%s\n' "${serve_hwms[@]}" | sort -n | head -n 1)
  serve_hwm_rounds=$(IFS=,; echo "${serve_hwms[*]}")
  echo "paseka-engine serve peak RSS (VmHWM) holding an inbox_turns, the lowest round of ${rounds}: ${serve_hwm} kB (${serve_hwm_rounds} kB) (budget ${engine_max_rss_kb} kB)"
  if [ "$serve_hwm" -gt "$engine_max_rss_kb" ]; then echo "::error::paseka-engine serve peak RSS ${serve_hwm} kB > ${engine_max_rss_kb} kB"; fail=1; fi

  serve_wakeups=$(measured serve_idle_wakeups)
  echo "paseka-engine serve voluntary context switches in ${idle_seconds} s idle, the last round: ${serve_wakeups} (budget ${engine_max_idle_wakeups})"
  if [ "$serve_wakeups" -gt "$engine_max_idle_wakeups" ]; then echo "::error::paseka-engine serve woke ${serve_wakeups} times in ${idle_seconds} s idle"; fail=1; fi
  if grep -aq rustls "$engine"; then echo "::error::paseka-engine contains rustls code"; fail=1; else echo "paseka-engine contains no rustls code"; fi
  engine_line="binary $size B (budget $engine_max_bytes B); idle VmHWM $hwm kB, the lowest of $rounds rounds ($hwm_rounds kB) (budget $engine_max_rss_kb kB); idle wakeups $wakeups in $idle_seconds s (budget $engine_max_idle_wakeups); serve idle VmHWM $serve_hwm kB, the lowest of $rounds rounds ($serve_hwm_rounds kB) (budget $engine_max_rss_kb kB); serve idle wakeups $serve_wakeups in $idle_seconds s (budget $engine_max_idle_wakeups)"

  engine_max_turn_rss_kb="${PASEKA_ENGINE_MAX_TURN_RSS_KB:-11776}"
  engine_max_turn_idle_kb="${PASEKA_ENGINE_MAX_TURN_IDLE_KB:-4096}"
  if ! run=$(python3 "$(dirname "$0")/engine_turn.py" "$engine" "$work"); then
    echo "::error::paseka-engine photo turn run failed"
    exit 1
  fi
  turn_hwm=$(measured after_vmhwm_kb)
  turn_idle=$(measured after_private_kb)
  turn_waits="RSS waiting for the first step $(measured turn_rss_kb) kB (private $(measured turn_private_kb) kB), for the retried step $(measured retry_rss_kb) kB (private $(measured retry_private_kb) kB)"
  turn_line="photo turn on a conversation of $(measured conversation_bytes) B: peak VmHWM $turn_hwm kB (budget $engine_max_turn_rss_kb kB), $(measured turn_vmhwm_kb) kB before its compaction; $turn_waits; idle after it private $turn_idle kB (budget $engine_max_turn_idle_kb kB), RSS $(measured after_rss_kb) kB; before it VmHWM $(measured filled_vmhwm_kb) kB, private $(measured filled_private_kb) kB"
  echo "paseka-engine $turn_line"
  if [ "$turn_hwm" -gt "$engine_max_turn_rss_kb" ]; then echo "::error::paseka-engine peak RSS of the photo turn ${turn_hwm} kB > ${engine_max_turn_rss_kb} kB"; fail=1; fi
  if [ "$turn_idle" -gt "$engine_max_turn_idle_kb" ]; then echo "::error::paseka-engine private memory after the photo turn ${turn_idle} kB > ${engine_max_turn_idle_kb} kB"; fail=1; fi

  if ! run=$(python3 "$(dirname "$0")/session_search_run.py" "$engine" "$work"); then
    echo "::error::paseka-engine session_search run failed"
    exit 1
  fi
  fill="$(measured fill_sessions) sessions of $(measured fill_messages) messages in $(measured fill_turns) submit_turn turns, $(measured fill_seconds) s"
  echo "paseka-engine session_search journal: $fill (no budget)"
  search_calls=$(measured search_calls)
  shapes="discovery p50 $(measured discovery_p50_us) us of $(measured discovery_calls), scroll p50 $(measured scroll_p50_us) us of $(measured scroll_calls), read p50 $(measured read_p50_us) us of $(measured read_calls)"
  search=$(measured search_p50_us)
  echo "paseka-engine session_search p50 over ${search_calls} calls, gateway answer to the next request: ${search} us (budget ${engine_max_search_us} us); $shapes (no budget)"
  if [ "$search" -gt "$engine_max_search_us" ]; then echo "::error::paseka-engine session_search p50 ${search} us > ${engine_max_search_us} us"; fail=1; fi
  notice paseka-engine "$engine_line; $turn_line; session_search p50 $search us over $search_calls calls (budget $engine_max_search_us us); $shapes; journal $fill"
fi

if selected paseka-web; then
  web="${4:-$(dirname "$bin")/paseka-web}"
  web_loopback="${5:-target/web-loopback/x86_64-unknown-linux-musl/release/paseka-web}"
  web_max_bytes="${PASEKA_WEB_MAX_BINARY_BYTES:-2752512}"
  web_max_rss_kb="${PASEKA_WEB_MAX_RSS_KB:-47104}"

  size=$(stat -c %s "$web")
  echo "binary: $web $size bytes (budget $web_max_bytes)"
  if [ "$size" -gt "$web_max_bytes" ]; then echo "::error::paseka-web binary size $size > $web_max_bytes"; fail=1; fi
  static_or_fail "$web" "paseka-web"

  if ! run=$(python3 "$(dirname "$0")/web_rss.py" "$web_loopback" "$work"); then
    echo "::error::paseka-web RSS run failed"
    exit 1
  fi
  rss=$(measured peak_rss_kb)
  echo "paseka-web peak RSS of one web_extract with a $(measured reply_bytes)-byte Exa reply: ${rss} kB (budget ${web_max_rss_kb} kB)"
  if [ "$rss" -gt "$web_max_rss_kb" ]; then echo "::error::paseka-web peak RSS ${rss} kB > ${web_max_rss_kb} kB"; fail=1; fi
  notice paseka-web "binary $size B (budget $web_max_bytes B); web_extract peak RSS $rss kB (budget $web_max_rss_kb kB)"
fi

if selected paseka-tg; then
  tg="${6:-$(dirname "$bin")/paseka-tg}"
  tg_max_bytes="${PASEKA_TG_MAX_BINARY_BYTES:-3670016}"
  tg_max_rss_kb="${PASEKA_TG_MAX_RSS_KB:-3200}"
  tg_max_idle_wakeups="${PASEKA_TG_MAX_IDLE_WAKEUPS:-0}"

  size=$(stat -c %s "$tg")
  echo "binary: $tg $size bytes (budget $tg_max_bytes)"
  if [ "$size" -gt "$tg_max_bytes" ]; then echo "::error::paseka-tg binary size $size > $tg_max_bytes"; fail=1; fi
  static_or_fail "$tg" "paseka-tg"

  if ! run=$(python3 "$(dirname "$0")/tg_idle.py" "$tg" "$work"); then
    echo "::error::paseka-tg idle run failed"
    exit 1
  fi
  idle_seconds=$(measured idle_seconds)

  hwm=$(measured vmhwm_kb)
  echo "paseka-tg peak RSS (VmHWM) blocked in getUpdates: ${hwm} kB (budget ${tg_max_rss_kb} kB)"
  if [ "$hwm" -gt "$tg_max_rss_kb" ]; then echo "::error::paseka-tg peak RSS ${hwm} kB > ${tg_max_rss_kb} kB"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-tg voluntary context switches of $(measured threads) threads in ${idle_seconds} s idle: ${wakeups} (budget ${tg_max_idle_wakeups})"
  if [ "$wakeups" -gt "$tg_max_idle_wakeups" ]; then echo "::error::paseka-tg woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi
  notice paseka-tg "binary $size B (budget $tg_max_bytes B); idle VmHWM $hwm kB (budget $tg_max_rss_kb kB); idle wakeups $wakeups in $idle_seconds s (budget $tg_max_idle_wakeups)"
fi

if selected paseka-garden; then
  garden="${7:-$(dirname "$bin")/paseka-garden}"
  garden_max_bytes="${PASEKA_GARDEN_MAX_BINARY_BYTES:-5242880}"
  garden_max_rss_kb="${PASEKA_GARDEN_MAX_RSS_KB:-4352}"
  garden_max_ready_us="${PASEKA_GARDEN_MAX_READY_US:-10000}"
  garden_max_idle_wakeups="${PASEKA_GARDEN_MAX_IDLE_WAKEUPS:-0}"
  garden_max_pointers_us="${PASEKA_GARDEN_MAX_POINTERS_P50_US:-10000}"
  garden_max_search_us="${PASEKA_GARDEN_MAX_SEARCH_P50_US:-20000}"
  garden_max_write_bytes="${PASEKA_GARDEN_MAX_WRITE_BYTES:-131072}"
  garden_max_places_us="${PASEKA_GARDEN_MAX_PLACES_SEARCH_P95_US:-100000}"

  size=$(stat -c %s "$garden")
  echo "binary: $garden $size bytes (budget $garden_max_bytes)"
  if [ "$size" -gt "$garden_max_bytes" ]; then echo "::error::paseka-garden binary size $size > $garden_max_bytes"; fail=1; fi
  static_or_fail "$garden" "paseka-garden"

  if ! run=$(python3 "$(dirname "$0")/garden_run.py" "$garden" "$work"); then
    echo "::error::paseka-garden run failed"
    exit 1
  fi
  requests=$(measured requests)
  idle_seconds=$(measured idle_seconds)

  seeded=$(measured write_bytes_per_seed)
  echo "paseka-garden write bytes per seedbed write (wchar over $(measured fill_facts) proposes filling a fresh store): ${seeded} B (budget ${garden_max_write_bytes} B)"
  if [ "$seeded" -gt "$garden_max_write_bytes" ]; then echo "::error::paseka-garden writes ${seeded} B per seedbed write > ${garden_max_write_bytes} B"; fail=1; fi
  processed=$(measured write_bytes_per_processed)
  echo "paseka-garden write bytes per processed record (wchar over seedbed_done of the $(measured fill_facts) records): ${processed} B (budget ${garden_max_write_bytes} B)"
  if [ "$processed" -gt "$garden_max_write_bytes" ]; then echo "::error::paseka-garden writes ${processed} B per processed record > ${garden_max_write_bytes} B"; fail=1; fi

  ready=$(measured ready_us)
  echo "paseka-garden ready: median ${ready} us of $(measured ready_restarts) restarts on the filled store, spawn to the first 200 of health (budget ${garden_max_ready_us} us)"
  if [ "$ready" -gt "$garden_max_ready_us" ]; then echo "::error::paseka-garden ready ${ready} us > ${garden_max_ready_us} us"; fail=1; fi

  pointers=$(measured pointers_p50_us)
  echo "paseka-garden pointers p50 over $(measured pointers_requests) connections: ${pointers} us, $(measured pointers_answered) answered with pointers (budget ${garden_max_pointers_us} us)"
  if [ "$pointers" -gt "$garden_max_pointers_us" ]; then echo "::error::paseka-garden pointers p50 ${pointers} us > ${garden_max_pointers_us} us"; fail=1; fi

  search=$(measured search_p50_us)
  echo "paseka-garden search p50 over $(measured search_requests) connections: ${search} us, $(measured search_records_answered) answered with an unprocessed record (budget ${garden_max_search_us} us)"
  if [ "$search" -gt "$garden_max_search_us" ]; then echo "::error::paseka-garden search p50 ${search} us > ${garden_max_search_us} us"; fail=1; fi

  propose=$(measured propose_p50_us)
  echo "paseka-garden propose p50 into the seedbed: ${propose} us (no budget)"

  night_records=$(measured night_records)
  control_bytes=$(measured control_write_bytes_per_processed)
  control_done=$(measured control_done_p50_us)
  echo "paseka-garden control night over ${night_records} records of $(measured control_entities) people: ${control_bytes} B per processed record (budget ${garden_max_write_bytes} B), seedbed_done p50 ${control_done} us per batch of $(measured night_batch) (no budget)"
  if [ "$control_bytes" -gt "$garden_max_write_bytes" ]; then echo "::error::paseka-garden writes ${control_bytes} B per processed record of the control night > ${garden_max_write_bytes} B"; fail=1; fi
  crowded_bytes=$(measured crowded_write_bytes_per_processed)
  crowded_done=$(measured crowded_done_p50_us)
  echo "paseka-garden crowded night over ${night_records} records of one person: ${crowded_bytes} B per processed record (budget ${garden_max_write_bytes} B), seedbed_done p50 ${crowded_done} us per batch of $(measured night_batch) (no budget)"
  if [ "$crowded_bytes" -gt "$garden_max_write_bytes" ]; then echo "::error::paseka-garden writes ${crowded_bytes} B per processed record of the crowded night > ${garden_max_write_bytes} B"; fail=1; fi

  places=$(measured places_search_p95_us)
  places_line="paseka-garden places_search p95 over $(measured places_search_calls) connections on $(measured places_count) places: ${places} us, $(measured places_search_hits) answered with a place (budget ${garden_max_places_us} us)"
  echo "$places_line"
  if [ "$places" -gt "$garden_max_places_us" ]; then echo "::error::paseka-garden places_search p95 ${places} us > ${garden_max_places_us} us"; fail=1; fi

  hwm=$(measured vmhwm_kb)
  echo "paseka-garden peak RSS (VmHWM) after ${requests} requests: ${hwm} kB (budget ${garden_max_rss_kb} kB)"
  if [ "$hwm" -gt "$garden_max_rss_kb" ]; then echo "::error::paseka-garden peak RSS ${hwm} kB > ${garden_max_rss_kb} kB"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-garden voluntary context switches of all $(measured idle_threads) threads in ${idle_seconds} s idle after $(measured published_misses) misses published: ${wakeups} (budget ${garden_max_idle_wakeups})"
  if [ "$wakeups" -gt "$garden_max_idle_wakeups" ]; then echo "::error::paseka-garden woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi
  notice paseka-garden "binary $size B (budget $garden_max_bytes B); VmHWM after $requests requests $hwm kB (budget $garden_max_rss_kb kB); ready median $ready us (budget $garden_max_ready_us us); idle wakeups $wakeups in $idle_seconds s (budget $garden_max_idle_wakeups); pointers p50 $pointers us (budget $garden_max_pointers_us us); search p50 $search us (budget $garden_max_search_us us); write $seeded B per seedbed write and $processed B per processed record (budget $garden_max_write_bytes B each); propose p50 $propose us (no budget); crowded night of $night_records records on one person $crowded_bytes B per processed record and seedbed_done p50 $crowded_done us per batch, control night on $(measured control_entities) people $control_bytes B and $control_done us (budget $garden_max_write_bytes B each, p50 no budget); places_search p95 $places us over $(measured places_search_calls) calls on $(measured places_count) places, $(measured places_search_hits) answered with a place (budget $garden_max_places_us us)"
fi

# Both builds of the helper share the size budget.
embed_max_bytes="${PASEKA_GARDEN_EMBED_MAX_BINARY_BYTES:-1179648}"
if selected paseka-garden-embed; then
  embed="${8:-target/x86_64-unknown-linux-gnu/release/paseka-garden-embed}"

  size=$(stat -c %s "$embed")
  echo "binary: $embed $size bytes (budget $embed_max_bytes)"
  if [ "$size" -gt "$embed_max_bytes" ]; then echo "::error::paseka-garden-embed binary size $size > $embed_max_bytes"; fail=1; fi
  if ! file "$embed" | grep -q 'dynamically linked'; then echo "::error::paseka-garden-embed is not dynamically linked"; fail=1; fi
  if ! libs=$(ldd "$embed" | awk '{print $1}' | xargs -n1 basename | sort | tr '\n' ' '); then
    echo "::error::ldd cannot list the libraries of paseka-garden-embed"
    exit 1
  fi
  echo "paseka-garden-embed dynamic libraries: $libs"
  for lib in $libs; do
    case "$lib" in
      linux-vdso.so.1 | libc.so.6 | libm.so.6 | ld-linux-x86-64.so.2 | libgcc_s.so.1) ;;
      *) echo "::error::paseka-garden-embed links $lib, only libc, libm, ld-linux and libgcc_s are allowed"; fail=1 ;;
    esac
  done
  notice paseka-garden-embed "binary $size B (budget $embed_max_bytes B); dynamic libraries ${libs% }"
fi

if selected paseka-memory; then
  memory="${9:-$(dirname "$bin")/paseka-memory}"
  memory_max_bytes="${PASEKA_MEMORY_MAX_BINARY_BYTES:-2097152}"
  memory_max_rss_kb="${PASEKA_MEMORY_MAX_RSS_KB:-3456}"
  memory_max_ready_us="${PASEKA_MEMORY_MAX_READY_US:-10000}"
  memory_max_idle_wakeups="${PASEKA_MEMORY_MAX_IDLE_WAKEUPS:-0}"
  memory_max_put_us="${PASEKA_MEMORY_MAX_PUT_P50_US:-10000}"
  memory_max_search_us="${PASEKA_MEMORY_MAX_SEARCH_P50_US:-20000}"
  memory_max_write_bytes="${PASEKA_MEMORY_MAX_WRITE_BYTES:-131072}"

  size=$(stat -c %s "$memory")
  echo "binary: $memory $size bytes (budget $memory_max_bytes)"
  if [ "$size" -gt "$memory_max_bytes" ]; then echo "::error::paseka-memory binary size $size > $memory_max_bytes"; fail=1; fi
  static_or_fail "$memory" "paseka-memory"

  if ! run=$(python3 "$(dirname "$0")/memory_run.py" "$memory" "$work"); then
    echo "::error::paseka-memory run failed"
    exit 1
  fi
  requests=$(measured requests)
  idle_seconds=$(measured idle_seconds)

  written=$(measured write_bytes_per_put)
  echo "paseka-memory write bytes per stored put (wchar over $(measured fill_items) puts filling a fresh archive): ${written} B (budget ${memory_max_write_bytes} B)"
  if [ "$written" -gt "$memory_max_write_bytes" ]; then echo "::error::paseka-memory writes ${written} B per stored put > ${memory_max_write_bytes} B"; fail=1; fi

  ready=$(measured ready_us)
  echo "paseka-memory ready: median ${ready} us of $(measured ready_restarts) restarts on the filled archive, spawn to the first 200 of health (budget ${memory_max_ready_us} us)"
  if [ "$ready" -gt "$memory_max_ready_us" ]; then echo "::error::paseka-memory ready ${ready} us > ${memory_max_ready_us} us"; fail=1; fi

  put=$(measured put_p50_us)
  echo "paseka-memory put p50 over $(measured put_requests) connections on the filled archive: ${put} us (budget ${memory_max_put_us} us)"
  if [ "$put" -gt "$memory_max_put_us" ]; then echo "::error::paseka-memory put p50 ${put} us > ${memory_max_put_us} us"; fail=1; fi

  search=$(measured search_p50_us)
  echo "paseka-memory search p50 over $(measured search_requests) connections: ${search} us (budget ${memory_max_search_us} us)"
  if [ "$search" -gt "$memory_max_search_us" ]; then echo "::error::paseka-memory search p50 ${search} us > ${memory_max_search_us} us"; fail=1; fi

  read_p50=$(measured read_p50_us)
  echo "paseka-memory read p50 over $(measured read_requests) connections: ${read_p50} us (no budget)"

  dialogue="$(measured dialogue_items) dialogue items and $(measured dialogue_skipped) skipped references"
  pulls=$(measured pull_requests)
  echo "paseka-memory pull from the fake engine: ${dialogue} at the first start, ${pulls} raw_sessions requests over the run, $(measured dialogue_reread) rows of the last page read again by each pull (no budget)"

  hwm=$(measured vmhwm_kb)
  echo "paseka-memory peak RSS (VmHWM) after ${requests} requests and an original of $(measured long_bytes) B in parts: ${hwm} kB (budget ${memory_max_rss_kb} kB)"
  long_peaks="$(measured short_vmhwm_kb) kB before the long original, $(measured body_vmhwm_kb) kB after one of $(measured body_bytes) B in one body (no budget)"
  echo "paseka-memory peak RSS (VmHWM) ${long_peaks}"
  if [ "$hwm" -gt "$memory_max_rss_kb" ]; then echo "::error::paseka-memory peak RSS ${hwm} kB > ${memory_max_rss_kb} kB"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-memory voluntary context switches of all $(measured idle_threads) threads in ${idle_seconds} s idle: ${wakeups} (budget ${memory_max_idle_wakeups})"
  if [ "$wakeups" -gt "$memory_max_idle_wakeups" ]; then echo "::error::paseka-memory woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi
  notice paseka-memory "binary $size B (budget $memory_max_bytes B); VmHWM after $requests requests and a long original in parts $hwm kB (budget $memory_max_rss_kb kB), $long_peaks; ready median $ready us (budget $memory_max_ready_us us); idle wakeups $wakeups in $idle_seconds s (budget $memory_max_idle_wakeups); put p50 $put us (budget $memory_max_put_us us); search p50 $search us (budget $memory_max_search_us us); write $written B per stored put (budget $memory_max_write_bytes B); read p50 $read_p50 us (no budget); pull $dialogue, $pulls requests (no budget)"
fi

if selected paseka-connectors; then
  connectors="${10:-$(dirname "$bin")/paseka-connectors}"
  connectors_max_bytes="${PASEKA_CONNECTORS_MAX_BINARY_BYTES:-1572864}"
  connectors_max_ready_us="${PASEKA_CONNECTORS_MAX_READY_US:-10000}"
  connectors_max_idle_wakeups="${PASEKA_CONNECTORS_MAX_IDLE_WAKEUPS:-0}"

  size=$(stat -c %s "$connectors")
  echo "binary: $connectors $size bytes (budget $connectors_max_bytes)"
  if [ "$size" -gt "$connectors_max_bytes" ]; then echo "::error::paseka-connectors binary size $size > $connectors_max_bytes"; fail=1; fi
  static_or_fail "$connectors" "paseka-connectors"

  if ! run=$(python3 "$(dirname "$0")/connectors_budget.py" idle "$connectors" "$work"); then
    echo "::error::paseka-connectors run failed"
    exit 1
  fi
  idle_seconds=$(measured idle_seconds)

  ready=$(measured ready_us)
  echo "paseka-connectors ready: median ${ready} us of $(measured ready_restarts) restarts with $(measured connectors) connectors, spawn to the ready line (budget ${connectors_max_ready_us} us)"
  if [ "$ready" -gt "$connectors_max_ready_us" ]; then echo "::error::paseka-connectors ready ${ready} us > ${connectors_max_ready_us} us"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-connectors voluntary context switches of all $(measured idle_threads) threads in ${idle_seconds} s with nothing due: ${wakeups} (budget ${connectors_max_idle_wakeups})"
  if [ "$wakeups" -gt "$connectors_max_idle_wakeups" ]; then echo "::error::paseka-connectors woke ${wakeups} times in ${idle_seconds} s with nothing due"; fail=1; fi
  notice paseka-connectors "binary $size B (budget $connectors_max_bytes B); ready median $ready us (budget $connectors_max_ready_us us); idle wakeups $wakeups in $idle_seconds s with nothing due (budget $connectors_max_idle_wakeups); VmHWM after 100 runs and wchar per run: job systemd-units"
fi

if selected paseka-hive-mcp; then
  hive_mcp="${11:-$(dirname "$bin")/paseka-hive-mcp}"
  hive_mcp_max_bytes="${PASEKA_HIVE_MCP_MAX_BINARY_BYTES:-1048576}"
  hive_mcp_max_rss_kb="${PASEKA_HIVE_MCP_MAX_RSS_KB:-2048}"
  hive_mcp_max_ready_us="${PASEKA_HIVE_MCP_MAX_READY_US:-10000}"
  hive_mcp_max_idle_wakeups="${PASEKA_HIVE_MCP_MAX_IDLE_WAKEUPS:-0}"

  size=$(stat -c %s "$hive_mcp")
  echo "binary: $hive_mcp $size bytes (budget $hive_mcp_max_bytes)"
  if [ "$size" -gt "$hive_mcp_max_bytes" ]; then echo "::error::paseka-hive-mcp binary size $size > $hive_mcp_max_bytes"; fail=1; fi
  static_or_fail "$hive_mcp" "paseka-hive-mcp"

  if ! run=$(python3 "$(dirname "$0")/hive_mcp_budget.py" "$hive_mcp" "$work/hive-mcp"); then
    echo "::error::paseka-hive-mcp run failed"
    exit 1
  fi
  idle_seconds=$(measured idle_seconds)
  requests=$(measured requests)

  ready=$(measured ready_us)
  echo "paseka-hive-mcp ready: median ${ready} us of $(measured ready_restarts) restarts, spawn to the ready line (budget ${hive_mcp_max_ready_us} us)"
  if [ "$ready" -gt "$hive_mcp_max_ready_us" ]; then echo "::error::paseka-hive-mcp ready ${ready} us > ${hive_mcp_max_ready_us} us"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-hive-mcp voluntary context switches of all $(measured idle_threads) threads in ${idle_seconds} s idle: ${wakeups} (budget ${hive_mcp_max_idle_wakeups})"
  if [ "$wakeups" -gt "$hive_mcp_max_idle_wakeups" ]; then echo "::error::paseka-hive-mcp woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi

  hwm=$(measured vmhwm_kb)
  echo "paseka-hive-mcp peak RSS (VmHWM) after ${requests} requests: ${hwm} kB (budget ${hive_mcp_max_rss_kb} kB)"
  if [ "$hwm" -gt "$hive_mcp_max_rss_kb" ]; then echo "::error::paseka-hive-mcp peak RSS ${hwm} kB > ${hive_mcp_max_rss_kb} kB"; fail=1; fi
  notice paseka-hive-mcp "binary $size B (budget $hive_mcp_max_bytes B); VmHWM after $requests requests $hwm kB (budget $hive_mcp_max_rss_kb kB); ready median $ready us (budget $hive_mcp_max_ready_us us); idle wakeups $wakeups in $idle_seconds s (budget $hive_mcp_max_idle_wakeups)"
fi

if selected paseka-priv; then
  priv="${12:-$(dirname "$bin")/paseka-priv}"
  priv_max_bytes="${PASEKA_PRIV_MAX_BINARY_BYTES:-786432}"
  priv_max_rss_kb="${PASEKA_PRIV_MAX_RSS_KB:-1024}"
  priv_max_idle_wakeups="${PASEKA_PRIV_MAX_IDLE_WAKEUPS:-0}"

  size=$(stat -c %s "$priv")
  echo "binary: $priv $size bytes (budget $priv_max_bytes)"
  if [ "$size" -gt "$priv_max_bytes" ]; then echo "::error::paseka-priv binary size $size > $priv_max_bytes"; fail=1; fi
  static_or_fail "$priv" "paseka-priv"

  if ! run=$(python3 "$(dirname "$0")/priv_run.py" "$priv" "$work"); then
    echo "::error::paseka-priv run failed"
    exit 1
  fi
  calls=$(measured calls)
  captures="$(measured captures) outputs of $(measured capture_bytes) B cut at the default cap"
  caller_bytes=$(measured caller_bytes)
  rounds=$(measured rounds)
  hwm_rounds=$(measured vmhwm_rounds_kb)
  idle_seconds=$(measured idle_seconds)

  hwm=$(measured vmhwm_kb)
  echo "paseka-priv peak RSS (VmHWM) after ${calls} calls, ${captures} and a ${caller_bytes} B caller output, the lowest round of ${rounds}: ${hwm} kB (${hwm_rounds} kB) (budget ${priv_max_rss_kb} kB)"
  if [ "$hwm" -gt "$priv_max_rss_kb" ]; then echo "::error::paseka-priv peak RSS ${hwm} kB > ${priv_max_rss_kb} kB"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-priv voluntary context switches of all $(measured idle_threads) threads in ${idle_seconds} s idle: ${wakeups} (budget ${priv_max_idle_wakeups})"
  if [ "$wakeups" -gt "$priv_max_idle_wakeups" ]; then echo "::error::paseka-priv woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi
  notice paseka-priv "binary $size B (budget $priv_max_bytes B); VmHWM after $calls calls, $captures and a $caller_bytes B caller output $hwm kB, the lowest of $rounds rounds ($hwm_rounds kB) (budget $priv_max_rss_kb kB); idle wakeups $wakeups in $idle_seconds s (budget $priv_max_idle_wakeups)"
fi

if selected paseka-garden-embed-native; then
  embed_native="${13:-target/x86_64-unknown-linux-musl/release/paseka-garden-embed}"

  size=$(stat -c %s "$embed_native")
  echo "binary: $embed_native $size bytes (budget $embed_max_bytes)"
  if [ "$size" -gt "$embed_max_bytes" ]; then echo "::error::paseka-garden-embed (native, musl) binary size $size > $embed_max_bytes"; fail=1; fi
  static_or_fail "$embed_native" "paseka-garden-embed (native, musl)"
  notice paseka-garden-embed-native "static musl binary with the encoder engine $size B (budget $embed_max_bytes B)"
fi

if selected paseka-backup; then
  backup="${14:-$(dirname "$bin")/paseka-backup}"
  backup_max_bytes="${PASEKA_BACKUP_MAX_BINARY_BYTES:-2097152}"

  size=$(stat -c %s "$backup")
  echo "binary: $backup $size bytes (budget $backup_max_bytes)"
  if [ "$size" -gt "$backup_max_bytes" ]; then echo "::error::paseka-backup binary size $size > $backup_max_bytes"; fail=1; fi
  static_or_fail "$backup" "paseka-backup"
  notice paseka-backup "binary $size B (budget $backup_max_bytes B)"
fi

if selected paseka-feedback; then
  feedback="${15:-$(dirname "$bin")/paseka-feedback}"
  feedback_max_bytes="${PASEKA_FEEDBACK_MAX_BINARY_BYTES:-2097152}"

  size=$(stat -c %s "$feedback")
  echo "binary: $feedback $size bytes (budget $feedback_max_bytes)"
  if [ "$size" -gt "$feedback_max_bytes" ]; then echo "::error::paseka-feedback binary size $size > $feedback_max_bytes"; fail=1; fi
  static_or_fail "$feedback" "paseka-feedback"
  feedback_size=$size
  uploader="$(dirname "$feedback")/paseka-feedback-upload"
  uploader_max_bytes="${PASEKA_FEEDBACK_UPLOAD_MAX_BINARY_BYTES:-2490368}"
  size=$(stat -c %s "$uploader")
  echo "binary: $uploader $size bytes (budget $uploader_max_bytes)"
  if [ "$size" -gt "$uploader_max_bytes" ]; then echo "::error::paseka-feedback-upload binary size $size > $uploader_max_bytes"; fail=1; fi
  static_or_fail "$uploader" "paseka-feedback-upload"
  if grep -qa 'rustls' "$feedback"; then echo "::error::paseka-feedback links TLS; only paseka-feedback-upload may (ADR-0137)"; fail=1; fi
  notice paseka-feedback "binary $feedback_size B (budget $feedback_max_bytes B); paseka-feedback-upload $size B (budget $uploader_max_bytes B)"
fi

if selected paseka-plugins; then
  plugins="${16:-$(dirname "$bin")/paseka-plugins}"
  plugins_max_bytes="${PASEKA_PLUGINS_MAX_BINARY_BYTES:-3932160}"
  size=$(stat -c %s "$plugins")
  echo "binary: $plugins $size bytes (budget $plugins_max_bytes)"
  if [ "$size" -gt "$plugins_max_bytes" ]; then echo "::error::paseka-plugins binary size $size > $plugins_max_bytes"; fail=1; fi
  static_or_fail "$plugins" "paseka-plugins"
  plugins_size=$size

  nutrition="${17:-$(dirname "$bin")/paseka-plugin-nutrition}"
  nutrition_max_bytes="${PASEKA_PLUGIN_NUTRITION_MAX_BINARY_BYTES:-2097152}"
  size=$(stat -c %s "$nutrition")
  echo "binary: $nutrition $size bytes (budget $nutrition_max_bytes)"
  if [ "$size" -gt "$nutrition_max_bytes" ]; then echo "::error::paseka-plugin-nutrition binary size $size > $nutrition_max_bytes"; fail=1; fi
  static_or_fail "$nutrition" "paseka-plugin-nutrition"
  nutrition_size=$size

  # The finances plugin's program (ADR-0144) beside the nutrition one, with the same size budget.
  finances="$(dirname "$nutrition")/paseka-plugin-finances"
  finances_max_bytes="${PASEKA_PLUGIN_FINANCES_MAX_BINARY_BYTES:-2097152}"
  size=$(stat -c %s "$finances")
  echo "binary: $finances $size bytes (budget $finances_max_bytes)"
  if [ "$size" -gt "$finances_max_bytes" ]; then echo "::error::paseka-plugin-finances binary size $size > $finances_max_bytes"; fail=1; fi
  static_or_fail "$finances" "paseka-plugin-finances"
  finances_size=$size

  # The activity plugin's program (ADR-0147) beside the nutrition one, with the same size budget.
  activity="$(dirname "$nutrition")/paseka-plugin-activity"
  activity_max_bytes="${PASEKA_PLUGIN_ACTIVITY_MAX_BINARY_BYTES:-2097152}"
  size=$(stat -c %s "$activity")
  echo "binary: $activity $size bytes (budget $activity_max_bytes)"
  if [ "$size" -gt "$activity_max_bytes" ]; then echo "::error::paseka-plugin-activity binary size $size > $activity_max_bytes"; fail=1; fi
  static_or_fail "$activity" "paseka-plugin-activity"
  activity_size=$size

  # The garmin source plugin's program (ADR-0151) beside it: rustls with aws-lc-rs (ADR-0185) and the bundled roots
  # add about 1 MiB to a plugin program's SQLite and JSON.
  garmin="$(dirname "$nutrition")/paseka-plugin-garmin"
  garmin_max_bytes="${PASEKA_PLUGIN_GARMIN_MAX_BINARY_BYTES:-3670016}"
  size=$(stat -c %s "$garmin")
  echo "binary: $garmin $size bytes (budget $garmin_max_bytes)"
  if [ "$size" -gt "$garmin_max_bytes" ]; then echo "::error::paseka-plugin-garmin binary size $size > $garmin_max_bytes"; fail=1; fi
  static_or_fail "$garmin" "paseka-plugin-garmin"
  notice paseka-plugins "paseka-plugins binary $plugins_size B (budget $plugins_max_bytes B); paseka-plugin-nutrition binary $nutrition_size B (budget $nutrition_max_bytes B); paseka-plugin-finances binary $finances_size B (budget $finances_max_bytes B); paseka-plugin-activity binary $activity_size B (budget $activity_max_bytes B); paseka-plugin-garmin binary $size B (budget $garmin_max_bytes B)"
fi

if selected paseka-api; then
  api="${18:-$(dirname "$bin")/paseka-api}"
  api_max_bytes="${PASEKA_API_MAX_BINARY_BYTES:-1572864}"
  api_max_rss_kb="${PASEKA_API_MAX_RSS_KB:-2304}"
  api_max_ready_us="${PASEKA_API_MAX_READY_US:-10000}"
  api_max_idle_wakeups="${PASEKA_API_MAX_IDLE_WAKEUPS:-0}"

  size=$(stat -c %s "$api")
  echo "binary: $api $size bytes (budget $api_max_bytes)"
  if [ "$size" -gt "$api_max_bytes" ]; then echo "::error::paseka-api binary size $size > $api_max_bytes"; fail=1; fi
  static_or_fail "$api" "paseka-api"

  if ! run=$(python3 "$(dirname "$0")/api_budget.py" "$api" "$work/api"); then
    echo "::error::paseka-api run failed"
    exit 1
  fi
  idle_seconds=$(measured idle_seconds)
  requests=$(measured requests)

  ready=$(measured ready_us)
  echo "paseka-api ready: median ${ready} us of $(measured ready_restarts) restarts, spawn to the ready line (budget ${api_max_ready_us} us)"
  if [ "$ready" -gt "$api_max_ready_us" ]; then echo "::error::paseka-api ready ${ready} us > ${api_max_ready_us} us"; fail=1; fi

  wakeups=$(measured idle_wakeups)
  echo "paseka-api voluntary context switches of all $(measured idle_threads) threads in ${idle_seconds} s idle: ${wakeups} (budget ${api_max_idle_wakeups})"
  if [ "$wakeups" -gt "$api_max_idle_wakeups" ]; then echo "::error::paseka-api woke ${wakeups} times in ${idle_seconds} s idle"; fail=1; fi

  hwm=$(measured vmhwm_kb)
  echo "paseka-api peak RSS (VmHWM) after ${requests} requests: ${hwm} kB (budget ${api_max_rss_kb} kB)"
  if [ "$hwm" -gt "$api_max_rss_kb" ]; then echo "::error::paseka-api peak RSS ${hwm} kB > ${api_max_rss_kb} kB"; fail=1; fi
  notice paseka-api "binary $size B (budget $api_max_bytes B); VmHWM after $requests requests $hwm kB (budget $api_max_rss_kb kB); ready median $ready us (budget $api_max_ready_us us); idle wakeups $wakeups in $idle_seconds s (budget $api_max_idle_wakeups)"
fi

if selected paseka-intake; then
  intake="${19:-$(dirname "$bin")/paseka-intake}"
  intake_max_bytes="${PASEKA_INTAKE_MAX_BINARY_BYTES:-1835008}"
  size=$(stat -c %s "$intake")
  echo "binary: $intake $size bytes (budget $intake_max_bytes)"
  if [ "$size" -gt "$intake_max_bytes" ]; then echo "::error::paseka-intake binary size $size > $intake_max_bytes"; fail=1; fi
  static_or_fail "$intake" "paseka-intake"
  notice paseka-intake "binary $size B (budget $intake_max_bytes B)"
fi

if selected paseka-aims; then
  aims="${20:-$(dirname "$bin")/paseka-aims}"
  aims_max_bytes="${PASEKA_AIMS_MAX_BINARY_BYTES:-2097152}"
  size=$(stat -c %s "$aims")
  echo "binary: $aims $size bytes (budget $aims_max_bytes)"
  if [ "$size" -gt "$aims_max_bytes" ]; then echo "::error::paseka-aims binary size $size > $aims_max_bytes"; fail=1; fi
  static_or_fail "$aims" "paseka-aims"
  notice paseka-aims "binary $size B (budget $aims_max_bytes B)"
fi
if selected paseka-connector-gmail; then
  gmail="${21:-$(dirname "$bin")/paseka-connector-gmail}"
  gmail_max_bytes="${PASEKA_CONNECTOR_GMAIL_MAX_BINARY_BYTES:-786432}"
  size=$(stat -c %s "$gmail")
  echo "binary: $gmail $size bytes (budget $gmail_max_bytes)"
  if [ "$size" -gt "$gmail_max_bytes" ]; then echo "::error::paseka-connector-gmail binary size $size > $gmail_max_bytes"; fail=1; fi
  static_or_fail "$gmail" "paseka-connector-gmail"
  calendar="$(dirname "$gmail")/paseka-connector-calendar"
  calendar_max_bytes="${PASEKA_CONNECTOR_CALENDAR_MAX_BINARY_BYTES:-786432}"
  calendar_size=$(stat -c %s "$calendar")
  echo "binary: $calendar $calendar_size bytes (budget $calendar_max_bytes)"
  if [ "$calendar_size" -gt "$calendar_max_bytes" ]; then echo "::error::paseka-connector-calendar binary size $calendar_size > $calendar_max_bytes"; fail=1; fi
  static_or_fail "$calendar" "paseka-connector-calendar"
  holder="$(dirname "$gmail")/paseka-connectors-https"
  holder_max_bytes="${PASEKA_CONNECTORS_HTTPS_MAX_BINARY_BYTES:-2752512}"
  holder_size=$(stat -c %s "$holder")
  echo "binary: $holder $holder_size bytes (budget $holder_max_bytes)"
  if [ "$holder_size" -gt "$holder_max_bytes" ]; then echo "::error::paseka-connectors-https binary size $holder_size > $holder_max_bytes"; fail=1; fi
  static_or_fail "$holder" "paseka-connectors-https"
  connectors="$(dirname "$holder")/paseka-connectors"
  if grep -aq rustls "$connectors"; then echo "::error::paseka-connectors contains rustls code"; fail=1; else echo "paseka-connectors contains no rustls code"; fi
  notice paseka-connector-gmail "binary $size B (budget $gmail_max_bytes B); paseka-connector-calendar binary $calendar_size B (budget $calendar_max_bytes B); paseka-connectors-https binary $holder_size B (budget $holder_max_bytes B)"
fi
if selected paseka-connector-custom; then
  custom="${22:-$(dirname "$bin")/paseka-connector-custom}"
  custom_max_bytes="${PASEKA_CONNECTOR_CUSTOM_MAX_BINARY_BYTES:-786432}"
  size=$(stat -c %s "$custom")
  echo "binary: $custom $size bytes (budget $custom_max_bytes)"
  if [ "$size" -gt "$custom_max_bytes" ]; then echo "::error::paseka-connector-custom binary size $size > $custom_max_bytes"; fail=1; fi
  static_or_fail "$custom" "paseka-connector-custom"
  notice paseka-connector-custom "binary $size B (budget $custom_max_bytes B)"
fi
if [ -s "$work/missing" ]; then
  while read -r key; do echo "::error::a driver did not report $key"; done <"$work/missing"
  fail=1
fi
exit "$fail"
