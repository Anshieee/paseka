#!/usr/bin/env bash
# Static x86_64-unknown-linux-musl release of the shipped binaries and connectors (ADR-0042
# section 10, ADR-0056 section 6, ADR-0070, ADR-0071 section 8), the root helper paseka-priv included
# (ADR-0073), the backup paseka-backup (ADR-0118), the feedback paseka-feedback (ADR-0131), the
# garden's embedder helper paseka-garden-embed with the encoder engine (`native`, ADR-0075,
# ADR-0104), and the plugins' host paseka-plugins with the first-party plugins' programs and their
# packages under plugins/ (ADR-0133, ADR-0144, ADR-0147, ADR-0151), the connector runner's grant holder
# paseka-connectors-https and the custom connector wrapper paseka-connector-custom (ADR-0191,
# ADR-0193), the Gmail and Calendar connectors (ADR-0191), and the Python hive under hive-py/
# (ADR-0158): its package, scripts, texts, example config and runtime lock as tracked, its command
# bin/paseka-hive, VERSION with the build identity and the wheel of each runtime lock pin, fetched by
# pip with --require-hashes.
#   ci/release.sh OUT_DIR [REBUILD_DIR]
# Builds into ./target with the reproducibility settings of section 10, in two lanes at the same
# time (the second in ./target/lane-2, which maps to the same /target), copies the binaries into
# OUT_DIR and each connector of CONNECTORS into OUT_DIR/connectors/<name> (its binary and the
# manifest of deploy/connectors/<name>), writes OUT_DIR/SHA256SUMS over exactly these files by
# relative path, and fails unless each binary is static, OUT_DIR holds no other file, the released
# `paseka-connectors list` accepts every manifest and `deploy/install.sh --verify` accepts OUT_DIR, so
# the release holds and lists every binary the installer expects. Every binary embeds the build
# identity of ADR-0109, `git describe --tags --long --dirty` of the checkout (`untagged-<commits>-
# g<sha>[-dirty]` without a tag), passed as PASEKA_BUILD_VERSION; a checkout it cannot describe, a
# shallow one included, fails before any build, and every binary must answer `--version` with
# `<name> <identity>`. With REBUILD_DIR, which must not exist, it builds a second time from a clean
# REBUILD_DIR/target at the same time and fails, naming the file, unless both SHA256SUMS are
# identical. Results are GitHub annotations: one notice with every binary's `--version`, one with
# every binary's linkage, one with SHA256SUMS, one with the connector tree, one with the
# installer's check, one with the toolchain, and one with the comparison; an error per failed
# file.
set -euo pipefail

TRIPLE=x86_64-unknown-linux-musl
# Every [[bin]] of the workspace is here, in CONNECTORS or in ci/release_bins.py's list of the
# binaries the owner never gets; job `architecture` runs that check.
BINS=(paseka paseka-inbox paseka-engine paseka-aims paseka-web paseka-tg paseka-connectors paseka-connectors-https
  paseka-connector-custom paseka-memory paseka-hive-mcp paseka-priv
  paseka-backup paseka-feedback paseka-feedback-upload paseka-garden paseka-garden-embed paseka-plugins paseka-plugin-nutrition
  paseka-plugin-finances paseka-plugin-activity paseka-plugin-garmin paseka-api)
# The connectors, each its binary paseka-connector-<name> and the manifest deploy/connectors/<name>.
CONNECTORS=(test gmail calendar)
CONNECTOR_BINS=() CONNECTOR_FILES=()
for name in "${CONNECTORS[@]}"; do
  CONNECTOR_BINS+=("connectors/$name/paseka-connector-$name")
  CONNECTOR_FILES+=("connectors/$name/connector.json")
done
EXECUTABLES=("${BINS[@]}" "${CONNECTOR_BINS[@]}")
# The first-party plugin packages (ADR-0126 section 2, ADR-0129 section 10): every file of plugins/.
mapfile -t PLUGIN_FILES < <(cd "$(dirname "$0")/.." && find plugins -type f | LC_ALL=C sort)
# The hive (ADR-0158): the tracked files it runs from, its VERSION and one wheel per pin of its runtime
# lock, each a pure-Python py3-none-any wheel, the only kind deploy/install.sh installs without pip.
mapfile -t HIVE_TRACKED < <(cd "$(dirname "$0")/.." && git ls-files hive-py/hive hive-py/scripts hive-py/texts \
  hive-py/bin hive-py/config.example.toml hive-py/requirements.lock | LC_ALL=C sort)
mapfile -t HIVE_WHEELS < <(sed -nE 's/^([A-Za-z0-9_.-]+)==([A-Za-z0-9_.+!-]+) .*/\1 \2/p' \
  "$(dirname "$0")/../hive-py/requirements.lock" | while read -r name version; do
    echo "hive-py/wheels/$(printf '%s' "$name" | tr '.-' '__')-$version-py3-none-any.whl"
  done)
HIVE_FILES=("${HIVE_TRACKED[@]}" hive-py/VERSION "${HIVE_WHEELS[@]}")
FILES=("${EXECUTABLES[@]}" "${CONNECTOR_FILES[@]}" "${PLUGIN_FILES[@]}" "${HIVE_FILES[@]}")

usage() {
  echo "usage: ci/release.sh OUT_DIR [REBUILD_DIR]" >&2
  exit 2
}

[ "$#" -eq 1 ] || [ "$#" -eq 2 ] || usage
absolute() {
  case "$1" in
    /*) echo "$1" ;;
    *) echo "$PWD/$1" ;;
  esac
}
out=$(absolute "$1")
rebuild=""
if [ "$#" -eq 2 ]; then rebuild=$(absolute "$2"); fi

root=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$root"

# shellcheck source=ci/annotations.sh
. "$root/ci/annotations.sh"

# The build identity of ADR-0109; the reason and a non-zero exit when the checkout cannot give it.
identity() {
  local shallow described commits
  shallow=$(git rev-parse --is-shallow-repository 2>&1) || { echo "$shallow" >&2; return 1; }
  if [ "$shallow" != false ]; then
    echo "the checkout is shallow; fetch the whole history and its tags" >&2
    return 1
  fi
  if described=$(git describe --tags --long --dirty 2>/dev/null); then
    echo "$described"
    return
  fi
  if git describe --tags --abbrev=0 >/dev/null 2>&1; then
    echo "git describe --tags --long --dirty fails with a reachable tag" >&2
    return 1
  fi
  described=$(git describe --always --dirty 2>&1) || { echo "$described" >&2; return 1; }
  commits=$(git rev-list --count HEAD 2>&1) || { echo "$commits" >&2; return 1; }
  echo "untagged-$commits-g$described"
}
if ! PASEKA_BUILD_VERSION=$(identity 2>&1); then
  annotate error "build identity" \
    "release: cannot obtain the build identity: ${PASEKA_BUILD_VERSION//$'\n'/ }"
  exit 1
fi
if ! [[ $PASEKA_BUILD_VERSION =~ ^.+-[0-9]+-g[0-9a-f]{7,}(-dirty)?$ ]]; then
  annotate error "build identity" \
    "release: the build identity $PASEKA_BUILD_VERSION is not of the git describe shape"
  exit 1
fi
export PASEKA_BUILD_VERSION
cargo_home=$(mkdir -p "${CARGO_HOME:-$HOME/.cargo}" && cd "${CARGO_HOME:-$HOME/.cargo}" && pwd -P)
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH CARGO_INCREMENTAL=0
unset CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS

# Builds the release into the target directory $1 and stages it with SHA256SUMS in $2.
build() (
  mkdir -p "$1" "$2"
  target_dir=$(cd "$1" && pwd -P)
  out_dir=$(cd "$2" && pwd -P)
  # The last matching remap wins, so the target directory, which may lie in the checkout, is last.
  rustflags="" cflags=""
  for map in "$root=/paseka" "$cargo_home=/cargo" "$target_dir=/target"; do
    case "$map" in
      *[[:space:]]*) echo "release: a build path holds whitespace: $map" >&2; exit 1 ;;
    esac
    rustflags="$rustflags --remap-path-prefix=$map"
    cflags="$cflags -ffile-prefix-map=$map"
  done
  export RUSTFLAGS="${rustflags# }" TARGET_CFLAGS="${cflags# }"
  # Separate builds: one build of the packages unifies their features and changes the binaries.
  # A fat-LTO build links on about one thread and cargo locks its target directory for the whole
  # build, so the builds run in two lanes at the same time, the second in a target directory of
  # its own that maps to /target as well: no binary's bytes depend on its lane.
  lane=$target_dir/lane-2
  lane_bins=(paseka-hive-mcp paseka-priv paseka-backup paseka-feedback paseka-feedback-upload
    paseka-api paseka-garden paseka-garden-embed paseka-plugin-nutrition paseka-plugin-finances
    paseka-plugin-activity paseka-plugin-garmin paseka-connector-custom)
  cargo_release() { cargo build --release --locked --target "$TRIPLE" --target-dir "$target_dir" "$@"; }
  lane_release() {
    RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$lane=/target" \
      TARGET_CFLAGS="$TARGET_CFLAGS -ffile-prefix-map=$lane=/target" \
      cargo build --release --locked --target "$TRIPLE" --target-dir "$lane" "$@"
  }
  lane_2() {
    lane_release -p paseka-hive-mcp --bin paseka-hive-mcp
    lane_release -p paseka-priv
    lane_release -p paseka-backup
    lane_release -p paseka-feedback
    lane_release -p paseka-api
    lane_release -p paseka-garden --bin paseka-garden
    lane_release -p paseka-garden-embed --features native
    lane_release -p paseka-plugin-nutrition
    lane_release -p paseka-plugin-finances
    lane_release -p paseka-plugin-activity
    lane_release -p paseka-plugin-garmin
    lane_release -p paseka-connector-custom --bin paseka-connector-custom
  }
  lane_log=$(mktemp)
  lane_2 > "$lane_log" 2>&1 &
  lane_pid=$!
  cargo_release -p paseka-core
  cargo_release -p paseka-engine
  cargo_release -p paseka-engine --features web --bin paseka-web
  cargo_release -p paseka-channels --bin paseka-tg
  cargo_release -p paseka-memory --bin paseka-memory
  cargo_release -p paseka-connector-test
  cargo_release -p paseka-connector-google
  if wait "$lane_pid"; then lane_rc=0; else lane_rc=$?; fi
  echo "release: the builds of the second lane in $lane:"
  cat "$lane_log"
  rm -f "$lane_log"
  if [ "$lane_rc" -ne 0 ]; then
    echo "release: the second lane's builds failed with exit $lane_rc" >&2
    exit 1
  fi
  for name in "${BINS[@]}"; do
    from=$target_dir
    case " ${lane_bins[*]} " in *" $name "*) from=$lane ;; esac
    install -m 0755 "$from/$TRIPLE/release/$name" "$out_dir/$name"
  done
  for name in "${CONNECTORS[@]}"; do
    mkdir -p "$out_dir/connectors/$name"
    install -m 0755 "$target_dir/$TRIPLE/release/paseka-connector-$name" \
      "$out_dir/connectors/$name/paseka-connector-$name"
    install -m 0644 "$root/deploy/connectors/$name/connector.json" "$out_dir/connectors/$name/connector.json"
  done
  for file in "${PLUGIN_FILES[@]}"; do
    install -D -m 0644 "$root/$file" "$out_dir/$file"
  done
  for file in "${HIVE_TRACKED[@]}"; do
    mode=0644
    case "$file" in hive-py/bin/*) mode=0755 ;; esac
    install -D -m "$mode" "$root/$file" "$out_dir/$file"
  done
  printf '%s\n' "$PASEKA_BUILD_VERSION" > "$out_dir/hive-py/VERSION"
  chmod 0644 "$out_dir/hive-py/VERSION"
  # Every wheel must match a hash of the lock; touch only the wheels, whose bytes the hashes fix.
  python3 -m pip download --isolated --quiet --disable-pip-version-check --no-deps --only-binary=:all: \
    --require-hashes -r "$root/hive-py/requirements.lock" -d "$out_dir/hive-py/wheels"
  for wheel in "${HIVE_WHEELS[@]}"; do
    [ -f "$out_dir/$wheel" ] || { echo "release: pip download gave no $wheel" >&2; exit 1; }
    chmod 0644 "$out_dir/$wheel"
  done
  cd "$out_dir"
  sha256sum "${FILES[@]}" > SHA256SUMS
)

if [ -n "$rebuild" ]; then
  if [ -e "$rebuild" ]; then
    annotate error reproducibility "the rebuild directory $rebuild exists; it must be clean"
    exit 1
  fi
  mkdir -p "$rebuild"
  build "$rebuild/target" "$rebuild/out" > "$rebuild/build.log" 2>&1 &
  rebuild_pid=$!
fi

build "$root/target" "$out"

status=0
versions=""
for bin in "${BINS[@]}"; do
  if said=$("$out/$bin" --version 2>&1 </dev/null) && [ "$said" = "$bin $PASEKA_BUILD_VERSION" ]; then
    versions="$versions$said"$'\n'
  else
    annotate error "version $bin" "--version answers '$said', not '$bin $PASEKA_BUILD_VERSION'"
    status=1
  fi
done
if said=$("$out/hive-py/bin/paseka-hive" --version 2>&1 </dev/null) &&
  [ "$said" = "paseka-hive $PASEKA_BUILD_VERSION" ]; then
  versions="$versions$said"$'\n'
else
  annotate error "version paseka-hive" "--version answers '$said', not 'paseka-hive $PASEKA_BUILD_VERSION'"
  status=1
fi
if [ -n "$versions" ]; then annotate notice versions "${versions%$'\n'}"; fi
static=""
for bin in "${EXECUTABLES[@]}"; do
  desc=$(file -b "$out/$bin")
  case "$desc" in
    *interpreter* | *"dynamically linked"*)
      annotate error "static $bin" "$desc"; status=1 ;;
    *"static-pie linked"* | *"statically linked"*)
      static="$static$bin: $desc"$'\n' ;;
    *)
      annotate error "static $bin" "not a static executable: $desc"; status=1 ;;
  esac
done
if [ -n "$static" ]; then annotate notice "static binaries" "${static%$'\n'}"; fi
annotate notice SHA256SUMS "$(cat "$out/SHA256SUMS")"

extra=$(cd "$out" && find . ! -type d ! -path ./SHA256SUMS | sed 's|^\./||' | LC_ALL=C sort \
  | LC_ALL=C comm -23 - <(printf '%s\n' "${FILES[@]}" | LC_ALL=C sort))
# The runner's own discovery is the C11 check of the manifest: schema, patterns and contract major.
check=$(mktemp -d)
case "$out" in
  *\"* | *\\*) listed="the release path $out holds a quote or backslash"; listing=1 ;;
  *)
    printf '[connectors]\ndir = "%s"\nenabled = "%s"\n' "$out/connectors" "$(IFS=,; echo "${CONNECTORS[*]}")" > "$check/paseka.toml"
    if listed=$("$out/paseka-connectors" list --config "$check/paseka.toml" 2>&1); then listing=0
    else listing=$?; fi ;;
esac
rm -rf "$check"
if [ -n "$extra" ]; then
  annotate error connectors "files in $out outside SHA256SUMS: ${extra//$'\n'/, }"
  status=1
elif [ "$listing" -ne 0 ]; then
  annotate error connectors \
    "paseka-connectors list refuses a released manifest (exit $listing): $listed"
  status=1
else
  annotate notice connectors "$(cd "$out" && find connectors ! -type d | LC_ALL=C sort)
no file outside SHA256SUMS; paseka-connectors list of the release accepts every manifest: $listed"
fi
if verified=$(sh "$root/deploy/install.sh" --verify "$out" 2>&1); then
  annotate notice installer "$verified"
else
  annotate error installer "deploy/install.sh --verify refuses the release: $verified"
  status=1
fi
annotate notice toolchain \
  "$(rustc -V); $(cargo -V); x86_64-linux-musl-gcc $(x86_64-linux-musl-gcc -dumpfullversion)"

if [ -n "$rebuild" ]; then
  if wait "$rebuild_pid"; then rc=0; else rc=$?; fi
  echo "::group::rebuild in $rebuild/target"
  cat "$rebuild/build.log"
  echo "::endgroup::"
  if [ "$rc" -ne 0 ]; then
    annotate error reproducibility "the rebuild in $rebuild/target failed with exit $rc"
    exit 1
  fi
  if cmp -s "$out/SHA256SUMS" "$rebuild/out/SHA256SUMS"; then
    annotate notice reproducibility \
      "the rebuild from a clean $rebuild/target has the same SHA256SUMS over its ${#FILES[@]} files"
  else
    for file in "${FILES[@]}"; do
      first=$(awk -v f="$file" '$2 == f { print $1 }' "$out/SHA256SUMS")
      second=$(awk -v f="$file" '$2 == f { print $1 }' "$rebuild/out/SHA256SUMS")
      if [ "$first" != "$second" ]; then
        annotate error "reproducibility $file" \
          "$file differs: $first in ./target, $second in $rebuild/target"
      fi
    done
    status=1
  fi
fi
exit "$status"
