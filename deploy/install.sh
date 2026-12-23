#!/bin/sh
# Installs a paseka release for the current account, without root (ADR-0042 section 10, ADR-0056
# section 6, ADR-0070, ADR-0071 section 8, ADR-0075, ADR-0078,
# ADR-0097, ADR-0101, ADR-0103, ADR-0115, ADR-0118), or as root the engine's system unit (ADR-0069, ADR-0111,
# ADR-0117).
#   deploy/install.sh [--sandbox] RELEASE_DIR
#   deploy/install.sh --connector NAME --dir DIR RELEASE_DIR
#   deploy/install.sh --verify RELEASE_DIR
#   deploy/install.sh --system ACCOUNT [--sandbox [--params FILE] [--owner-full-access]] [--root DIR]
# Before copying anything, all three check every file RELEASE_DIR/SHA256SUMS lists against it, and
# that it lists every paseka binary and otherwise only the root helper paseka-priv, connector files
# connectors/<name>/<file>, plugin package files plugins/<name>/... and the hive's files hive-py/...
# (ADR-0158); the third stops there and
# writes nothing. The first also copies the plugin packages into
# ${XDG_DATA_HOME:-$HOME/.local/share}/paseka/plugins (mode 0644; ADR-0129) and the files of every
# released connector but test, the first-party ones (gmail and calendar, ADR-0191), into
# ${XDG_DATA_HOME:-$HOME/.local/share}/paseka/connectors/<name>, connectors.dir of the paseka.toml
# deploy/bootstrap.sh writes (connector.json with mode 0644, the others 0755; issue #1016). The first
# puts the binaries into $HOME/.local/bin (mode 0755), the connector runner's grant holder
# paseka-connectors-https beside paseka-connectors and the custom connector wrapper
# paseka-connector-custom among them, and the user units beside this script into
# ${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user (mode 0644), not the test connector and not
# paseka-priv, which the owner installs as root (ADR-0073). The engine's
# user unit has no sandbox, so its tools may use sudo (ADR-0117); only with --sandbox it also puts
# the sandbox drop-in systemd/paseka-engine.service.d/05-sandbox.conf into the unit's drop-in
# directory, and without it it names 05-sandbox.conf and 10-deny-secrets.conf still there, which
# keep the sandbox (or its user namespace) on. The class slices
# hive-heads, hive-urgent and background get their caps appended (ADR-0103): CPUQuota a share of
# the CPUs (nproc), and the IOPS caps shares of the [host.io] table of paseka.toml, without which
# they get none. One info line says so, and whether the user manager lacks the io controller the
# caps need, then, as its last part, whether the engine's user unit runs in its sandbox. Before it
# replaces a slice of other bytes, it prints one line naming each Key=value of the installed file
# that the new one lacks; it writes and removes no drop-in of a slice. The second
# puts the files of connectors/NAME into DIR/NAME: connector.json with mode 0644, the others 0755.
# The fourth, as root, fills the placeholders of systemd/system/paseka-engine.service, its gateway
# proxy's two units and the system units' failure alert paseka-system-alert@.service for ACCOUNT
# and puts them into /etc/systemd/system (under DIR with --root, which needs no root). The
# engine's unit has no sandbox, so its tools may use sudo (ADR-0117); only with --sandbox it also fills the drop-ins of systemd/system/paseka-engine.service.d, the
# sandbox 05-sandbox.conf and the drop-ins 10 to 40 that narrow or widen it, for ACCOUNT and the
# KEY=VALUE lines of FILE; a drop-in with a placeholder neither fills is skipped with one line (kept
# and named when it is already in place), and
# 40-owner-full-access.conf is written only with --owner-full-access. It removes nothing, so a
# foreign file of the drop-in directory stays, and a run without --sandbox names each drop-in of
# the sandbox still in place.
# The first keeps the record $HOME/.local/bin/paseka-install.record: the release's identity (the
# installed paseka-engine --version), the install time in UTC and the sha256 of every binary, written by a
# rename after the last binary is in place, when a binary was written, no record exists or the
# record's sums are not the release's (its binaries copied by hand under an older record). Before
# copying a binary, the first and third name every installed binary whose sha256 is neither the
# record's nor the release's (docs/dev/runbooks/mvp-pilot-cutover.md part 1.3); without a record
# they say in one line that they cannot, unless no paseka binary is there either: then the first
# says it is a first install and the third nothing.
# The first keeps the manifest ${XDG_DATA_HOME:-$HOME/.local/share}/paseka/install.manifest
# (ADR-0042 section 12): one line "<sha256>  <path>" per file it put in place, the path bin/<name>
# in $HOME/.local/bin, plugins/<name>/... or connectors/<name>/<file> in
# ${XDG_DATA_HOME:-$HOME/.local/share}/paseka or
# units/<name> in the user unit directory; the drop-ins, the record, the hive and the link
# paseka-hive are not in it. Once every file of the release is in place, it removes each file
# that the release no longer ships and that one of these lists with its present bytes: the
# manifest, the record, or install-alpha9.manifest beside this script, the files v0.1.0-alpha.9
# put in place, for an install without a manifest. One line "removed <path>" names each file, and
# each directory under the plugins' or the connectors' directory left empty. A listed file with other bytes stays,
# named in one line when the manifest or the record lists it, and so does a unit that a link of
# a *.wants, *.requires or *.upholds directory there still enables, named with the command that
# disables it and kept in the manifest for the next run. Then it rewrites the manifest by a
# rename, only when its bytes change. The first and third read the manifest before anything is
# written and fail on a malformed line.
# A file already in place with the same bytes is left as it is, its mode set and named when it
# differs, and one with other bytes is replaced and named. It never writes paseka.toml or a secret and never calls systemctl: it prints
# the next steps for the operator. A failure exits 1 (2 for usage) with one line naming the step.
# The release's hive (ADR-0158), the files hive-py/... of SHA256SUMS, among them hive-py/VERSION
# (the build identity), hive-py/bin/paseka-hive and the wheels of hive-py/requirements.lock: the
# first, with python3 3.12 or newer on PATH (else one line says the hive was skipped), puts them,
# before any binary, into ${XDG_DATA_HOME:-$HOME/.local/share}/paseka/hive/releases/<identity>/
# with a venv of its own (python3 -m venv --without-pip, each pure-Python wheel unpacked after its
# sha256 is found in the lock), and when ${XDG_CONFIG_HOME:-$HOME/.config}/paseka/hive.toml exists
# runs `paseka-hive migrate` of that release on it, which checks the config and brings the store's
# schema up to date (additive, ADR-0068 section 5); a refusal fails before any binary is written.
# After the units it points hive/current at that release and hive/previous at the one before,
# removes the other releases and links $HOME/.local/bin/paseka-hive to current/bin/paseka-hive. It
# never writes hive.toml nor the hive's store.
set -eu

fail() {
  echo "install.sh: $1: $(printf '%s' "$2" | tr '\n' ' ')" >&2
  exit 1
}

usage() {
  echo "usage: deploy/install.sh [--sandbox | --connector NAME --dir DIR | --verify] RELEASE_DIR" >&2
  echo "       deploy/install.sh --system ACCOUNT [--sandbox [--params FILE] [--owner-full-access]] [--root DIR]" >&2
  exit 2
}

# Puts $1 at $2 with mode $3 through a rename in the target directory, so a running binary is
# replaced rather than rewritten; a regular file with the same bytes is left in place, only its
# mode set to $3 when it differs. A write or a mode set sets $changed to 1. On a failure it returns
# 1 with the tool's message in $reason.
place() {
  if [ -d "$2" ]; then
    reason="$2 is a directory"
    return 1
  fi
  if [ -f "$2" ] && [ ! -L "$2" ] && cmp -s "$1" "$2"; then
    if [ -n "$(find "$2" -prune -perm "$3" 2>/dev/null)" ]; then
      echo "unchanged $2"
      return 0
    fi
    reason=$(chmod "$3" "$2" 2>&1) || return 1
    changed=1
    echo "mode $3 set on $2"
    return 0
  fi
  written=installed
  if [ -e "$2" ] || [ -L "$2" ]; then written=replaced; fi
  tmp="$2.install.$$"
  if ! reason=$( { cp "$1" "$tmp" && chmod "$3" "$tmp" && mv -f "$tmp" "$2"; } 2>&1 ); then
    rm -f "$tmp"
    return 1
  fi
  changed=1
  echo "$written $2"
}

# Splits the SHA256SUMS line $1 into $want and $file.
entry() {
  want=${1%% *}
  file=${1#"$want" }
  file=${file#[ *]}
}

# The sha256 that the "<sha256>  <name>" lines $2 give the name $1, empty without one.
sum_of() {
  printf '%s\n' "$2" | awk -v name="$1" '$2 == name { print $1; exit }'
}

# Prints the installed binaries of $@ in $bindir whose sha256 is neither the one the record
# $record gives them nor the release's in $release_sums, under one heading line, or the one line
# that no record names them. Sets $recorded to the record's binary lines.
outside() {
  recorded=""
  if [ ! -e "$record" ]; then
    for bin in $bins; do
      if [ -e "$bindir/$bin" ]; then
        echo "no install record $record: binaries replaced outside install.sh cannot be named"
        return 0
      fi
    done
    if [ "$verify_mode" -eq 0 ]; then echo "first install into $bindir"; fi
    return 0
  fi
  { [ -f "$record" ] && [ -r "$record" ]; } || fail record "cannot read $record"
  identity_was="" installed_was=""
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      "identity "?*) identity_was=${line#identity } ;;
      "installed "?*) installed_was=${line#installed } ;;
      "sha256 "*)
        sha=${line#sha256 }
        name=${sha#* }
        sha=${sha%% *}
        case "$sha:$name" in
          *[!0-9a-f]*:* | *:"" | *:*[!A-Za-z0-9._-]*) fail record "$record has a malformed line: $line" ;;
        esac
        [ "${#sha}" -eq 64 ] || fail record "$record has a malformed line: $line"
        recorded="$recorded$sha  $name
" ;;
      *) fail record "$record has a malformed line: $line" ;;
    esac
  done < "$record"
  { [ -n "$identity_was" ] && [ -n "$installed_was" ]; } ||
    fail record "$record lacks its identity or installed line"
  found=""
  for bin in $bins; do
    [ -f "$bindir/$bin" ] || continue
    got=$(sha256sum < "$bindir/$bin" 2>&1) || fail record "$got"
    got=${got%% *}
    if [ "$got" != "$(sum_of "$bin" "$recorded")" ] && [ "$got" != "$(sum_of "$bin" "$release_sums")" ]; then
      found="$found  $bin $(printf '%.12s' "$got")
"
    fi
  done
  if [ -z "$found" ]; then
    echo "no binary in $bindir was replaced outside install.sh since it installed $identity_was at $installed_was"
    return 0
  fi
  echo "binaries replaced outside install.sh since it installed $identity_was at $installed_was ($record):"
  printf '%s' "$found"
}

# Reads the table [host.io] of the paseka.toml $1 into $device, $read_iops and $write_iops, all
# empty without the table; only that table form is read, so a host key in another form, a missing
# key or a malformed value fails the install.
host_io() {
  device="" read_iops="" write_iops="" table=""
  [ -f "$1" ] || return 0
  found=$(awk '
    function bad(why) { print "!" why; exit }
    /^[ \t]*(#|$)/ { next }
    /^[ \t]*\[/ {
      table = $0
      sub(/^[ \t]*\[[ \t]*/, "", table); sub(/[ \t]*\].*$/, "", table)
      if (table == "host" || (table ~ /^host\./ && table != "host.io")) bad("[" table "] is not read; use the table [host.io]")
      if (table == "host.io") print "table=host.io"
      next
    }
    table == "" && /^[ \t]*host[ \t]*[.=]/ { bad("host keys are read only from the table [host.io]") }
    table != "host.io" { next }
    {
      line = $0
      key = line; sub(/^[ \t]*/, "", key); sub(/[ \t]*=.*$/, "", key)
      value = line; sub(/^[^=]*=[ \t]*/, "", value); sub(/[ \t]*(#.*)?$/, "", value)
      if (key == "device") {
        if (value !~ /^"\/dev\/[A-Za-z0-9._:\/-]+"$/) bad("host.io.device must be a quoted path under /dev/, got " value)
        gsub(/"/, "", value)
      } else if (key == "read_iops" || key == "write_iops") {
        if (value !~ /^[1-9][0-9]*$/ || length(value) > 8 || value + 0 > 10000000) bad("host.io." key " must be an integer 1 to 10000000, got " value)
      } else bad("host.io has no key " key)
      print key "=" value
    }
  ' "$1") || fail host.io "cannot read $1"
  for item in $found; do
    case "$item" in
      !*) fail host.io "$1: $(printf '%s' "$found" | sed -n 's/^!//p')" ;;
      table=*) table=${item#table=} ;;
      device=*) device=${item#device=} ;;
      read_iops=*) read_iops=${item#read_iops=} ;;
      write_iops=*) write_iops=${item#write_iops=} ;;
    esac
  done
  if [ -n "$table" ] && { [ -z "$device" ] || [ -z "$read_iops" ] || [ -z "$write_iops" ]; }; then
    fail host.io "$1: [host.io] needs device, read_iops and write_iops"
  fi
}

# Writes to $2 the slice $1 of deploy/systemd with its caps appended: CPUQuota of $cpus CPUs and,
# with $device set, the IOPS shares of $read_iops and $write_iops; the percentages are ADR-0103's.
# paseka.slice and hive.slice get none.
class_slice() {
  case "$1" in
    hive-heads.slice) cpu=50 read=33 write=20 ;;
    hive-urgent.slice) cpu=0 read=15 write=10 ;;
    background.slice) cpu=25 read=25 write=20 ;;
    *) cpu=0 read=0 write=0 ;;
  esac
  {
    cat "$here/systemd/$1"
    if [ "$cpu" -gt 0 ]; then echo "CPUQuota=$((cpus * cpu))%"; fi
    if [ -n "$device" ] && [ "$read" -gt 0 ]; then
      echo "IOReadIOPSMax=$device $(share "$read_iops" "$read")"
      echo "IOWriteIOPSMax=$device $(share "$write_iops" "$write")"
    fi
  } > "$2"
}

# Prints one line naming each Key=value of the installed slice $2 that the file $1 about to
# replace it lacks in the same section, nothing when $2 is missing, has $1's bytes or loses no key.
# On a failure it returns 1 with the reason in $reason.
dropped() {
  { [ -f "$2" ] && ! cmp -s "$1" "$2"; } || return 0
  keys=$(awk '
    FNR == 1 { section = ""; new = FILENAME == ARGV[1] }
    /^[ \t]*([#;]|$)/ { next }
    /^[ \t]*\[/ { section = $0; gsub(/[ \t]/, "", section); next }
    {
      key = $0; sub(/^[ \t]*/, "", key); sub(/[ \t]*=.*$/, "", key)
      value = $0; sub(/^[^=]*=?[ \t]*/, "", value); sub(/[ \t]*$/, "", value)
      item = key "=" value
      if (new) { carried[section SUBSEP item] = 1; next }
      if (!((section SUBSEP item) in carried)) { out = out sep item; sep = "; " }
    }
    END { print out }
  ' "$1" "$2" 2>&1) || { reason="cannot read $2: $keys"; return 1; }
  if [ -n "$keys" ]; then
    echo "the new ${2##*/} drops from $2: $keys; a host-local key belongs in a drop-in $2.d/<name>.conf, which this script leaves in place (docs/runbooks/io-classes.md 2.4)"
  fi
}

# $2 percent of $1, at least 1.
share() {
  n=$(($1 * $2 / 100))
  if [ "$n" -lt 1 ]; then n=1; fi
  echo "$n"
}

# Whether $1 is a C11 connector name.
is_name() {
  case "$1" in
    dialogue | [!a-z]* | *[!a-z0-9_-]*) return 1 ;;
  esac
  [ "${#1}" -ge 1 ] && [ "${#1}" -le 64 ]
}

# Whether $1 is an absolute path of only characters a unit file takes unquoted and as no
# specifier, without a .. component.
is_path() {
  case "$1" in
    /*) ;;
    *) return 1 ;;
  esac
  case "$1" in
    *[!A-Za-z0-9._/@+-]* | */../* | */..) return 1 ;;
  esac
}

# Appends the KEY=VALUE lines of the parameter file $1 to the sed script $script and their keys
# to $given.
read_params() {
  { [ -f "$1" ] && [ -r "$1" ]; } || fail params "cannot read $1"
  keys="PASEKA_HOST_DENY, PASEKA_SECRETARY_CHECKOUT, PASEKA_SECRETARY_BRAIN, PASEKA_HEALTH_LOG and PASEKA_HEALTH_DATA"
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      "" | "#"*) continue ;;
    esac
    key=${line%%=*}
    value=${line#*=}
    [ "$key" != "$line" ] || fail params "$1: not KEY=VALUE: $line"
    case "$given" in
      *" $key "*) fail params "$1: $key is given twice" ;;
    esac
    case "$key" in
      PASEKA_HOST_DENY)
        case "$value" in
          "" | *[!A-Za-z0-9._/@+\ -]*)
            fail params "$1: $key must be absolute paths separated by spaces, got $value" ;;
        esac
        list=""
        for item in $value; do
          is_path "${item#-}" || fail params "$1: $key must be absolute paths separated by spaces, got $item"
          list="$list${list:+ }$item"
        done
        [ -n "$list" ] || fail params "$1: $key names no path"
        value=$list ;;
      PASEKA_SECRETARY_CHECKOUT | PASEKA_SECRETARY_BRAIN | PASEKA_HEALTH_LOG | PASEKA_HEALTH_DATA)
        is_path "$value" || fail params "$1: $key must be one absolute path of [A-Za-z0-9._/@+-], got $value" ;;
      *) fail params "$1: no key $key; the keys are $keys" ;;
    esac
    given="$given$key "
    echo "s|<$key>|$value|g" >> "$script"
  done < "$1"
}

# Fills the template $1 into $2 by $script; returns 1 with the placeholders of $1 that $given
# lacks in $missing.
render() {
  missing=""
  grep -o '<PASEKA_[A-Z_]*>' "$1" | sort -u > "$work/placeholders"
  while IFS= read -r found; do
    found=${found#<}
    found=${found%>}
    case "$given" in
      *" $found "*) ;;
      *) missing="$missing${missing:+ }$found" ;;
    esac
  done < "$work/placeholders"
  [ -z "$missing" ] || return 1
  sed -f "$script" "$1" > "$2" || fail system "cannot fill $1"
  if grep -q '<PASEKA_' "$2"; then fail system "$1 keeps a placeholder after filling"; fi
}

# The engine's system unit, its gateway proxy's units, the failure alert and the drop-ins, filled
# for $account.
system_install() {
  case "$account" in
    "" | -* | *[!A-Za-z0-9._-]*) fail system "$account is not an account name" ;;
  esac
  if [ -z "$root" ] && [ "$(id -u)" -ne 0 ]; then
    fail system "run as root, or stage the files under a directory with --root DIR"
  fi
  entry=$(getent passwd "$account") || fail system "no account $account"
  uid=$(printf '%s\n' "$entry" | cut -d: -f3)
  home=$(printf '%s\n' "$entry" | cut -d: -f6)
  [ "$uid" != 0 ] || fail system "$account is root; name the account that owns the deployment"
  is_path "$home" || fail system "the home $home of $account is not an absolute path of [A-Za-z0-9._/@+-]"
  work=$(mktemp -d) || fail system "mktemp failed"
  trap 'rm -rf "$work"' EXIT
  script=$work/fill.sed
  printf 's|<PASEKA_USER>|%s|g\ns|<PASEKA_UID>|%s|g\ns|<PASEKA_HOME>|%s|g\n' "$account" "$uid" "$home" \
    > "$script"
  given=" PASEKA_USER PASEKA_UID PASEKA_HOME "
  if [ -n "$params" ]; then read_params "$params"; fi

  source=$here/systemd/system
  unitdir=$root/etc/systemd/system
  dropdir=$unitdir/paseka-engine.service.d
  optional=40-owner-full-access.conf
  changed=0
  reason=$(mkdir -p "$unitdir" 2>&1) || fail system "$reason"
  if [ "$sandbox" -eq 1 ]; then
    reason=$(mkdir -p "$dropdir" 2>&1) || fail system "$reason"
  fi
  for unit in paseka-engine.service paseka-qb-proxy.socket paseka-qb-proxy.service \
    paseka-system-alert@.service; do
    render "$source/$unit" "$work/$unit" || fail system "$unit has placeholders no input fills: $missing"
    place "$work/$unit" "$unitdir/$unit" 0644 || fail system "$reason"
  done
  for template in "$source"/paseka-engine.service.d/*.conf; do
    name=${template##*/}
    if [ "$sandbox" -eq 0 ]; then
      if [ -e "$dropdir/$name" ]; then
        echo "kept $dropdir/$name: a drop-in of the sandbox, which this run without --sandbox does not write; rm it to run the engine without the sandbox (docs/dev/runbooks/mvp-pilot-cutover.md part 6.3)"
      else
        echo "skipped $name: only with --sandbox"
      fi
      continue
    fi
    if [ "$name" = "$optional" ] && [ "$full" -eq 0 ]; then
      if [ -e "$dropdir/$name" ]; then
        echo "kept $dropdir/$name: without --owner-full-access, as this script removes nothing (docs/dev/runbooks/mvp-pilot-cutover.md part 6.3)"
      else
        echo "skipped $name: only with --owner-full-access"
      fi
      continue
    fi
    if ! render "$template" "$work/$name"; then
      if [ -e "$dropdir/$name" ]; then
        echo "kept $dropdir/$name: no $missing in the parameters, as this script removes nothing; rm it to run the engine without it (docs/dev/runbooks/mvp-pilot-cutover.md part 6.3)"
      else
        echo "skipped $name: no $missing in the parameters"
      fi
      continue
    fi
    place "$work/$name" "$dropdir/$name" 0644 || fail system "$reason"
  done
  if [ "$changed" -eq 0 ]; then
    echo "nothing changed in $unitdir: every file is in place with the same bytes"
    return 0
  fi
  cat <<EOF
next, as root:
  systemctl daemon-reload
  systemctl enable --now paseka-engine.service  # the first time
  systemctl stop paseka-qb-proxy.service && systemctl restart paseka-qb-proxy.socket paseka-engine.service  # on a change
and as $account the user units' drop-ins of docs/dev/runbooks/mvp-pilot-cutover.md part 6.3
EOF
}

# Says the hive was skipped and why; the rest of the install goes on.
hive_skip() {
  hive_target=""
  echo "skipped the hive $hive_identity: $1; install python3 3.12 or newer and run this script again (ADR-0158)"
}

# Puts the release's hive into $hive_target with its venv, before any binary, and with hive.toml
# runs its migrate (ADR-0158). Sets $hive_target, empty when skipped.
hive_stage() {
  hive_target=$hive_dir/releases/$hive_identity
  if ! command -v python3 > /dev/null 2>&1; then
    hive_skip "python3 is not on PATH"
    return 0
  fi
  if ! pyver=$(python3 -I -c 'import sys; print("%d.%d.%d" % sys.version_info[:3]); sys.exit(sys.version_info < (3, 12))' 2>&1); then
    hive_skip "python3 is $pyver"
    return 0
  fi
  changed=0
  wheels=""
  while IFS= read -r file; do
    case "$file" in
      "") continue ;;
      hive-py/wheels/*)
        wheels="$wheels$file$nl"
        continue ;;
      hive-py/bin/*) mode=0755 ;;
      *) mode=0644 ;;
    esac
    target=$hive_target/${file#hive-py/}
    reason=$(mkdir -p "${target%/*}" 2>&1) || fail hive "$reason"
    place "$release/$file" "$target" "$mode" > /dev/null || fail hive "$reason"
  done <<HIVE
$hive_files
HIVE
  marker="python $pyver$nl"
  while IFS= read -r wheel; do
    [ -n "$wheel" ] || continue
    case "${wheel##*/}" in
      *-py3-none-any.whl) ;;
      *) fail hive "$wheel is no pure-Python py3-none-any wheel, the only kind this script installs" ;;
    esac
    sum=$(sum_of "$wheel" "$release_sums")
    grep -q -e "--hash=sha256:$sum" "$release/hive-py/requirements.lock" ||
      fail hive "$wheel (sha256 $sum) is not pinned in hive-py/requirements.lock"
    marker="${marker}sha256 $sum ${wheel##*/}$nl"
  done <<WHEELS
$wheels
WHEELS
  venv=$hive_target/venv
  if [ -f "$venv/.paseka-hive" ] && [ "$(cat "$venv/.paseka-hive")$nl" = "$marker" ]; then
    venv_line="its venv unchanged"
  else
    made=$hive_target/.venv.$$
    rm -rf "$made"
    reason=$(python3 -I -m venv --without-pip "$made" 2>&1) || { rm -rf "$made"; fail hive "python3 -m venv --without-pip: $reason"; }
    site=$("$made/bin/python" -I -c 'import sysconfig; print(sysconfig.get_paths()["purelib"])' 2>&1) ||
      { rm -rf "$made"; fail hive "the venv's site-packages: $site"; }
    while IFS= read -r wheel; do
      [ -n "$wheel" ] || continue
      reason=$("$made/bin/python" -I -m zipfile -e "$release/$wheel" "$site" 2>&1) ||
        { rm -rf "$made"; fail hive "cannot unpack $wheel: $reason"; }
    done <<WHEELS
$wheels
WHEELS
    printf '%s' "$marker" > "$made/.paseka-hive" || { rm -rf "$made"; fail hive "cannot write $made/.paseka-hive"; }
    reason=$( { rm -rf "$venv" && mv "$made" "$venv"; } 2>&1) || fail hive "cannot move $made to $venv: $reason"
    changed=1
    venv_line="a new venv of python $pyver"
  fi
  if [ "$changed" -eq 1 ]; then
    echo "installed the hive $hive_identity into $hive_target, $venv_line"
  else
    echo "unchanged the hive $hive_identity in $hive_target, $venv_line"
  fi
  if [ -e "$hive_config" ]; then
    said=$(HIVE_CONFIG=$hive_config "$hive_target/bin/paseka-hive" migrate 2>&1 < /dev/null) ||
      fail hive "the hive $hive_identity refuses $hive_config or its store, so neither it nor a binary was switched: $said"
    echo "$said"
  fi
}

# The pid of a live process whose command line names release directory $1, or nothing. A dispatcher
# or a head started before the last switches runs from its own release, not current: removing that
# release under it fails each of its ticks with FileNotFoundError until it is restarted (04.12.2026).
hive_release_user() {
  for proc in /proc/[0-9]*; do
    { tr '\0' '\n' < "$proc/cmdline"; } 2>/dev/null | grep -qF -e "$1/" || continue
    echo "${proc#/proc/}"
    return 0
  done
  return 0
}

# Points hive/current at $hive_target and hive/previous at the release before it, removes the
# other releases no live process runs from and links $bindir/paseka-hive (ADR-0158).
hive_switch() {
  [ -n "$hive_target" ] || return 0
  now_at=releases/$hive_identity
  was=""
  if [ -L "$hive_dir/current" ]; then was=$(readlink "$hive_dir/current"); fi
  if [ "$was" != "$now_at" ]; then
    reason=$( { ln -sfn "$now_at" "$hive_dir/.current.$$" && mv -Tf "$hive_dir/.current.$$" "$hive_dir/current"; } 2>&1) ||
      fail hive "cannot point $hive_dir/current at $now_at: $reason"
    if [ -n "$was" ]; then
      reason=$( { ln -sfn "$was" "$hive_dir/.previous.$$" && mv -Tf "$hive_dir/.previous.$$" "$hive_dir/previous"; } 2>&1) ||
        fail hive "cannot point $hive_dir/previous at $was: $reason"
      echo "switched the hive $hive_dir/current to $hive_identity, previous ${was#releases/}"
    else
      echo "switched the hive $hive_dir/current to $hive_identity"
    fi
  fi
  kept=""
  if [ -L "$hive_dir/previous" ]; then kept=$(readlink "$hive_dir/previous"); fi
  for old in "$hive_dir"/releases/*; do
    [ -d "$old" ] || continue
    case "releases/${old##*/}" in
      "$now_at" | "$kept") continue ;;
    esac
    user=$(hive_release_user "$old")
    if [ -n "$user" ]; then
      echo "kept the hive release $old, neither current nor previous: process $user still runs from it"
      continue
    fi
    reason=$(rm -rf "$old" 2>&1) || fail hive "cannot remove $old: $reason"
    echo "removed the hive release $old, neither current nor previous"
  done
  link=$bindir/paseka-hive
  want=$hive_dir/current/bin/paseka-hive
  if [ -L "$link" ] && [ "$(readlink "$link")" = "$want" ]; then
    return 0
  fi
  [ ! -d "$link" ] || fail hive "$link is a directory"
  reason=$( { ln -sfn "$want" "$link.install.$$" && mv -Tf "$link.install.$$" "$link"; } 2>&1) ||
    fail hive "cannot link $link: $reason"
  echo "installed $link -> $want"
}

# Whether $1 is a path of the manifest: bin/<name>, units/<name>, plugins/<plugin>/<path> or
# connectors/<connector>/<file>, of
# the characters a release path or a unit name takes, with no empty component and none that starts
# with a dot.
owned() {
  case "$1" in
    *[!A-Za-z0-9._/@-]* | */ | *//* | */.*) return 1 ;;
    bin/?* | units/?*)
      case "${1#*/}" in
        */*) return 1 ;;
      esac ;;
    plugins/?*/?*)
      plugin=${1#plugins/}
      is_name "${plugin%%/*}" || return 1 ;;
    connectors/?*/?*)
      plugin=${1#connectors/}
      case "${plugin#*/}" in
        */*) return 1 ;;
      esac
      is_name "${plugin%%/*}" || return 1 ;;
    *) return 1 ;;
  esac
}

# Appends the lines "<sha256> <path> $2" of the manifest $1 to $listed; a malformed line fails the
# step manifest.
manifest_read() {
  { [ -f "$1" ] && [ -r "$1" ]; } || fail manifest "cannot read $1"
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      "" | "#"*) continue ;;
    esac
    sha=${line%%  *}
    rel=${line#"$sha"  }
    case "$sha" in
      *[!0-9a-f]*) fail manifest "$1 has a malformed line: $line" ;;
    esac
    { [ "${#sha}" -eq 64 ] && [ "$rel" != "$line" ] && owned "$rel"; } ||
      fail manifest "$1 has a malformed line: $line"
    listed="$listed$sha $rel $2$nl"
  done < "$1"
}

# Sets $listed to the files this script may have put in place, "<sha256> <path> <origin>" per
# line: those of the manifest and of the record (origin installed), and those of
# install-alpha9.manifest (origin alpha9).
read_listed() {
  listed=""
  [ -f "$baseline" ] || fail verify "${baseline##*/} is missing in $here"
  manifest_read "$baseline" alpha9
  if [ -e "$manifest" ] || [ -L "$manifest" ]; then manifest_read "$manifest" installed; fi
  while IFS= read -r line; do
    [ -n "$line" ] || continue
    listed="$listed${line%% *} bin/${line#*  } installed$nl"
  done <<RECORDED
$recorded
RECORDED
}

# Sets $by to a link of a *.wants, *.requires or *.upholds directory of $unitdir that enables the
# unit $1, an instance of it when it is a template, or the timer, socket or path unit of its name;
# returns 1 without one.
enabled() {
  stem=${1%.*}
  for by in "$unitdir"/*.wants/* "$unitdir"/*.requires/* "$unitdir"/*.upholds/*; do
    { [ -L "$by" ] || [ -e "$by" ]; } || continue
    case "${by##*/}" in
      "$1" | "$stem.timer" | "$stem.socket" | "$stem.path") return 0 ;;
    esac
    case "$1" in
      *@.*)
        case "${by##*/}" in
          "${1%%@*}"@*) return 0 ;;
        esac ;;
    esac
  done
  return 1
}

# Removes each file of $listed that the release no longer ships ($installing) and that still has
# a sha256 $listed gives it, naming it, and the directories under $plugindir or $connectordir that
# leaves empty.
# Keeps one with other bytes, naming it when its origin is installed, and a unit still enabled,
# naming it and adding it to $installing for the next run (ADR-0042 section 12).
remove_stale() {
  stale=$(listed=$listed installing=$installing awk '
    BEGIN {
      n = split(ENVIRON["installing"], lines, "\n")
      for (i = 1; i <= n; i++) if (split(lines[i], f, " ") >= 2) shipped[f[2]] = 1
      n = split(ENVIRON["listed"], lines, "\n")
      for (i = 1; i <= n; i++) {
        if (split(lines[i], f, " ") < 3 || (f[2] in shipped)) continue
        if (!(f[2] in sums)) order[++m] = f[2]
        sums[f[2]] = sums[f[2]] " " f[1]
        if (f[3] == "installed") mine[f[2]] = 1
      }
      for (i = 1; i <= m; i++) print order[i], ((order[i] in mine) ? "installed" : "alpha9") sums[order[i]]
    }' 2>&1) || fail remove "$stale"
  while read -r rel origin known; do
    [ -n "$rel" ] || continue
    case "$rel" in
      bin/*) target=$bindir/${rel#bin/} ;;
      units/*) target=$unitdir/${rel#units/} ;;
      *) target=$datadir/paseka/$rel ;;
    esac
    { [ -f "$target" ] && [ ! -L "$target" ]; } || continue
    got=$(sha256sum < "$target" 2>&1) || fail remove "$got"
    got=${got%% *}
    case " $known " in
      *" $got "*) ;;
      *)
        if [ "$origin" = installed ]; then
          echo "kept $target: the release no longer ships it, but its bytes changed since this script installed it"
        fi
        continue ;;
    esac
    case "$rel" in
      units/*)
        if enabled "${rel#units/}"; then
          echo "kept $target: the release no longer ships it, but $by enables it; once systemctl --user disable --now ${by##*/} has run, the next install removes it"
          installing="$installing$got  $rel$nl"
          continue
        fi ;;
    esac
    reason=$(rm -f "$target" 2>&1) || fail remove "cannot remove $target: $reason"
    echo "removed $target"
    case "$rel" in
      plugins/* | connectors/*)
        top=$plugindir
        case "$rel" in connectors/*) top=$connectordir ;; esac
        parent=${target%/*}
        while [ "$parent" != "$top" ] && rmdir "$parent" 2> /dev/null; do
          echo "removed $parent"
          parent=${parent%/*}
        done ;;
    esac
  done <<STALE
$stale
STALE
}

# Writes $installing, by path, to $manifest through a rename when its bytes differ.
manifest_write() {
  made=$manifest.install.$$
  if ! reason=$( {
    mkdir -p "${manifest%/*}" &&
      { echo "$manifest_head"; printf '%s' "$installing" | LC_ALL=C sort -k 2; } > "$made" &&
      chmod 0644 "$made"
  } 2>&1 ); then
    rm -f "$made"
    fail manifest "$reason"
  fi
  if [ -f "$manifest" ] && [ ! -L "$manifest" ] && cmp -s "$made" "$manifest"; then
    rm -f "$made"
    return 0
  fi
  reason=$(mv -f "$made" "$manifest" 2>&1) || { rm -f "$made"; fail manifest "$reason"; }
  echo "listed the $(($(wc -l < "$manifest") - 1)) files this script put in place in $manifest"
}

here=$(dirname "$0")
if [ "${1:-}" = --system ]; then
  [ "$#" -ge 2 ] || usage
  account=$2 params="" full=0 sandbox=0 root=""
  shift 2
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --params) [ "$#" -ge 2 ] || usage; params=$2; shift 2 ;;
      --owner-full-access) full=1; shift ;;
      --sandbox) sandbox=1; shift ;;
      --root) [ "$#" -ge 2 ] || usage; root=$2; shift 2 ;;
      *) usage ;;
    esac
  done
  # --params and --owner-full-access only fill or widen the sandbox's drop-ins.
  if [ "$sandbox" -eq 0 ] && { [ -n "$params" ] || [ "$full" -eq 1 ]; }; then usage; fi
  case "$root" in
    "" | /*) ;;
    *) root=$(pwd)/$root ;;
  esac
  system_install
  exit 0
fi

connector="" dir="" connector_mode=0 dir_given=0 verify_mode=0 sandbox=0
while [ "$#" -gt 1 ]; do
  case "$1" in
    --sandbox) sandbox=1; shift ;;
    --connector) [ "$#" -gt 2 ] || usage; connector=$2; connector_mode=1; shift 2 ;;
    --dir) [ "$#" -gt 2 ] || usage; dir=$2; dir_given=1; shift 2 ;;
    --verify) verify_mode=1; shift ;;
    *) usage ;;
  esac
done
if [ "$#" -ne 1 ] || [ "$connector_mode" -ne "$dir_given" ]; then usage; fi
if [ "$verify_mode" -eq 1 ] && [ "$connector_mode" -eq 1 ]; then usage; fi
if [ "$sandbox" -eq 1 ] && [ "$verify_mode$connector_mode" != 00 ]; then usage; fi
case "$1" in
  -*) usage ;;
esac
release=$1
set -- paseka paseka-inbox paseka-engine paseka-aims paseka-web paseka-tg paseka-connectors paseka-connectors-https \
  paseka-connector-custom paseka-memory paseka-hive-mcp \
  paseka-backup paseka-feedback paseka-feedback-upload paseka-garden paseka-garden-embed paseka-plugins paseka-plugin-nutrition \
  paseka-plugin-finances paseka-plugin-activity paseka-plugin-garmin paseka-api
units="paseka-engine.service paseka-inbox.service paseka-tg.service paseka-plugins.service paseka-connectors.service paseka-memory.service
  paseka-hive-mcp.service paseka-garden.service paseka-night.service paseka-night.timer paseka-uncertain.service
  paseka-uncertain.timer paseka-hive-watchdog.service paseka-hive-watchdog.timer paseka-backup.service
  paseka-backup.timer paseka-backup-replicate.service paseka-backup-replica-watch.service paseka-backup-replica-watch.timer
  paseka-backup-replica-check.service paseka-backup-replica-check.timer paseka-alert@.service paseka-api.service paseka-hive.service paseka-hive-steward.service paseka-hive-steward.timer
  paseka-hive-rotation.service paseka-hive-rotation.timer"
slices="paseka.slice hive.slice hive-heads.slice hive-urgent.slice background.slice"

[ "$(id -u)" -ne 0 ] || fail account "run as the account that owns the deployment, not root"
case "${HOME:-}" in
  /*) ;;
  *) fail account "HOME is not an absolute path" ;;
esac
if [ "$connector_mode" -eq 1 ]; then
  is_name "$connector" || fail connector "$connector is not a connector name"
  [ -n "$dir" ] || fail connector "the --dir value is empty"
fi

sums=$release/SHA256SUMS
[ -f "$sums" ] || fail verify "no SHA256SUMS in $release"
[ -r "$sums" ] || fail verify "cannot read $sums"
nl="
"
listed=" " released=" " release_sums="" plugin_files="" connector_files="" hive_files=$nl
alien="which is neither a paseka binary, paseka-priv, a file connectors/<name>/<file>, a file plugins/<name>/... nor a file hive-py/..."
while IFS= read -r line || [ -n "$line" ]; do
  entry "$line"
  case "$want" in
    *[!0-9a-f]*) fail verify "SHA256SUMS has a malformed line: $line" ;;
  esac
  [ "${#want}" -eq 64 ] || fail verify "SHA256SUMS has a malformed line: $line"
  case "$file" in
    connectors/*/*/* | connectors/*/.* | connectors/*/ | *[!A-Za-z0-9._/-]* | plugins/*/.* | plugins/*/)
      fail verify "SHA256SUMS lists $file, $alien" ;;
    hive-py/*)
      case "$file" in
        */./* | */../* | */.* | */) fail verify "SHA256SUMS lists $file, $alien" ;;
      esac
      hive_files="$hive_files$file$nl" ;;
    plugins/*/*)
      case "$file" in
        */./* | */../* | */.*) fail verify "SHA256SUMS lists $file, $alien" ;;
      esac
      name=${file#plugins/}
      name=${name%%/*}
      is_name "$name" || fail verify "SHA256SUMS lists $file, whose $name is not a plugin name"
      plugin_files="$plugin_files$file
" ;;
    connectors/*/*)
      name=${file#connectors/}
      name=${name%%/*}
      is_name "$name" || fail verify "SHA256SUMS lists $file, whose $name is not a connector name"
      base=${file##*/}
      if [ "$base" = connector.json ]; then released="$released$name "; fi
      # The test connector only with --connector test (ADR-0056 section 6).
      if [ "$name" != test ]; then connector_files="$connector_files$file$nl"; fi ;;
    paseka-priv) ;;
    *)
      case " $* " in
        *" $file "*) listed="$listed$file " ;;
        *) fail verify "SHA256SUMS lists $file, $alien" ;;
      esac ;;
  esac
  [ -f "$release/$file" ] || fail verify "$file is missing in $release"
  [ -r "$release/$file" ] || fail verify "cannot read $release/$file"
  got=$(sha256sum < "$release/$file" 2>&1) || fail verify "$got"
  [ "$want" = "${got%% *}" ] || fail verify "$file does not match SHA256SUMS"
  release_sums="$release_sums$want  $file
"
done < "$sums"
for bin in "$@"; do
  case "$listed" in
    *" $bin "*) ;;
    *) fail verify "SHA256SUMS does not list $bin" ;;
  esac
done
for file in hive-py/VERSION hive-py/bin/paseka-hive hive-py/scripts/hive.py hive-py/requirements.lock; do
  case "$hive_files" in
    *"$nl$file$nl"*) ;;
    *) fail verify "SHA256SUMS does not list $file" ;;
  esac
done
read -r hive_identity < "$release/hive-py/VERSION" || fail verify "cannot read $release/hive-py/VERSION"
case "$hive_identity" in
  "" | .* | *[!A-Za-z0-9._+-]*) fail verify "hive-py/VERSION holds no build identity: $hive_identity" ;;
esac
bins=$*
bindir=$HOME/.local/bin
record=$bindir/paseka-install.record
case "${XDG_DATA_HOME:-}" in
  /*) datadir=$XDG_DATA_HOME ;;
  *) datadir=$HOME/.local/share ;;
esac
manifest=$datadir/paseka/install.manifest
manifest_head="# The files deploy/install.sh put in place; the next install removes those its release no longer ships (ADR-0042 section 12)."
baseline=$here/install-alpha9.manifest
if [ "$verify_mode" -eq 1 ]; then
  echo "verified $release: SHA256SUMS matches every file it lists, among them the $# binaries this script installs: $* and the hive $hive_identity"
  outside
  read_listed
  exit 0
fi

if [ "$connector_mode" -eq 1 ]; then
  case "$released" in
    *" $connector "*) ;;
    *) fail connector "no connector $connector in $release (released:${released% })" ;;
  esac
  target=$dir/$connector
  reason=$(mkdir -p "$target" 2>&1) || fail connector "$reason"
  while IFS= read -r line || [ -n "$line" ]; do
    entry "$line"
    case "$file" in
      "connectors/$connector/"*) ;;
      *) continue ;;
    esac
    base=${file##*/}
    mode=0755
    if [ "$base" = connector.json ]; then mode=0644; fi
    place "$release/$file" "$target/$base" "$mode" || fail connector "$reason"
  done < "$sums"
  target=$(cd "$target" && pwd -P) || fail connector "cannot resolve $target"
  cat <<EOF
next, in paseka.toml (see docs/paseka.example.toml), to connect $connector:
  [connectors] dir = "${target%/*}", "$connector" in enabled, with state, log and run_dir
  [memory] socket, where paseka-memory serves C10
  [connectors.$connector] secrets (the stash secrets of its manifest's key; for gmail and calendar
  "GOOGLE_OAUTH_CLIENT,GOOGLE_OAUTH_TOKEN") or key_file, and allow, read, write, network or
  landlock only to grant it more
then, as this account:
  $HOME/.local/bin/paseka-connectors list
  systemctl --user restart paseka-connectors.service
EOF
  exit 0
fi

case "${XDG_CONFIG_HOME:-}" in
  /*) config=$XDG_CONFIG_HOME ;;
  *) config=$HOME/.config ;;
esac
unitdir=$config/systemd/user
for unit in $units $slices; do
  [ -f "$here/systemd/$unit" ] || fail verify "$unit is missing in $here/systemd"
done
sandbox_dropin=$here/systemd/paseka-engine.service.d/05-sandbox.conf
[ -f "$sandbox_dropin" ] || fail verify "paseka-engine.service.d/05-sandbox.conf is missing in $here/systemd"
host_io "$config/paseka/paseka.toml"
cpus=$(nproc 2>&1) || fail slices "nproc: $cpus"

hive_dir=$datadir/paseka/hive
hive_config=$config/paseka/hive.toml

outside
read_listed

hive_stage

reason=$(mkdir -p "$bindir" 2>&1) || fail binaries "$reason"
changed=0
for bin in "$@"; do
  place "$release/$bin" "$bindir/$bin" 0755 || fail binaries "$reason"
done
# The release's binary lines as outside() reads the record's into $recorded: a record that names
# other sums, of an older release whose binaries were since copied by hand, is written anew.
release_recorded=""
for bin in "$@"; do
  release_recorded="$release_recorded$(sum_of "$bin" "$release_sums")  $bin
"
done
if [ "$changed" -eq 1 ] || [ ! -e "$record" ] || [ "$recorded" != "$release_recorded" ]; then
  identity=$("$bindir/paseka-engine" --version 2>&1) || fail record "$bindir/paseka-engine --version: $identity"
  case "$identity" in
    "paseka-engine "*) identity=${identity#paseka-engine } ;;
    *) fail record "$bindir/paseka-engine --version answers $identity" ;;
  esac
  case "$identity" in
    "" | *[!A-Za-z0-9._+-]*) fail record "$bindir/paseka-engine --version answers paseka-engine $identity" ;;
  esac
  made="$record.install.$$"
  lines=""
  for bin in "$@"; do
    lines="${lines}sha256 $(sum_of "$bin" "$release_sums") $bin
"
  done
  now=$(date -u +%Y-%m-%dT%H:%M:%SZ) || fail record "date failed"
  if ! reason=$( {
    printf 'identity %s\ninstalled %s\n%s' "$identity" "$now" "$lines" > "$made" &&
      mv -f "$made" "$record"
  } 2>&1 ); then
    rm -f "$made"
    fail record "$reason"
  fi
  echo "recorded $identity in $record"
fi

# The first-party plugin packages (ADR-0129 section 10) into plugins.dir's default; a plugin stays
# off until the owner turns it on.
plugindir=$datadir/paseka/plugins
while IFS= read -r file; do
  [ -n "$file" ] || continue
  target=$plugindir/${file#plugins/}
  reason=$(mkdir -p "${target%/*}" 2>&1) || fail plugins "$reason"
  place "$release/$file" "$target" 0644 || fail plugins "$reason"
done <<PLUGINS
$plugin_files
PLUGINS
# The first-party connectors into connectors.dir of bootstrap's paseka.toml (issue #1016); the
# runner runs those connectors.enabled names, and with their grant in the stash they read.
connectordir=$datadir/paseka/connectors
while IFS= read -r file; do
  [ -n "$file" ] || continue
  target=$connectordir/${file#connectors/}
  reason=$(mkdir -p "${target%/*}" 2>&1) || fail connectors "$reason"
  mode=0755
  if [ "${file##*/}" = connector.json ]; then mode=0644; fi
  place "$release/$file" "$target" "$mode" || fail connectors "$reason"
done <<CONNECTORS
$connector_files
CONNECTORS
installing=$(printf '%s' "$release_sums" | awk -v bins=" $bins " '
  index(bins, " " $2 " ") { print $1 "  bin/" $2; next }
  $2 ~ /^plugins\// { print $1 "  " $2; next }
  $2 ~ /^connectors\// && $2 !~ /^connectors\/test\// { print $1 "  " $2 }
')$nl

reason=$(mkdir -p "$unitdir" 2>&1) || fail units "$reason"
for unit in $units; do
  place "$here/systemd/$unit" "$unitdir/$unit" 0644 || fail units "$reason"
done
hive_switch
# The engine's sandbox (ADR-0117): 05 only on request; this script removes no drop-in.
dropdir=$unitdir/paseka-engine.service.d
kept_sandbox=0
if [ "$sandbox" -eq 1 ]; then
  reason=$(mkdir -p "$dropdir" 2>&1) || fail units "$reason"
  place "$sandbox_dropin" "$dropdir/05-sandbox.conf" 0644 || fail units "$reason"
else
  for name in 05-sandbox.conf 10-deny-secrets.conf; do
    if [ -e "$dropdir/$name" ]; then
      kept_sandbox=1
      echo "kept $dropdir/$name: a drop-in of the engine's sandbox, which this run without --sandbox does not write; while it is there the engine's tools cannot use sudo; rm it to run the engine without the sandbox (docs/dev/runbooks/mvp-pilot-cutover.md part 6.2)"
    fi
  done
fi
for slice in $slices; do
  made="$unitdir/.$slice.$$"
  reason=$(class_slice "$slice" "$made" 2>&1) || { rm -f "$made"; fail slices "$reason"; }
  dropped "$made" "$unitdir/$slice" || { rm -f "$made"; fail slices "$reason"; }
  place "$made" "$unitdir/$slice" 0644 || { rm -f "$made"; fail slices "$reason"; }
  rm -f "$made"
done
# shellcheck disable=SC2086 # unit names hold no space
unit_sums=$(cd "$unitdir" && sha256sum -- $units $slices 2>&1) || fail units "$unit_sums"
installing="$installing$(printf '%s\n' "$unit_sums" | sed 's|^\([0-9a-f]*\)  |\1  units/|')$nl"
# Only now that every file of the release is in place (ADR-0042 section 12).
remove_stale
manifest_write
if [ ! -f "$config/paseka/paseka.toml" ]; then
  echo "write $config/paseka/paseka.toml before the first start (see docs/paseka.example.toml)"
fi
# What a standard host gives the class slices and the engine, in one line: none of it stops the
# install. The part on the engine's user unit comes last, where bootstrap.sh cuts it off beside
# the system unit.
uid=$(id -u)
controllers="/sys/fs/cgroup/user.slice/user-$uid.slice/user@$uid.service/cgroup.controllers"
controller=""
if [ ! -r "$controllers" ]; then
  controller="cannot read $controllers to tell whether the user manager has the io controller they need"
else
  case " $(cat "$controllers") " in
    *" io "*) ;;
    *) controller="the user manager has no io controller, which they need until io is delegated to user@.service" ;;
  esac
fi
io=""
if [ -z "$device" ]; then
  io="optional: no IOPS caps on the class slices, as there is no [host.io] in $config/paseka/paseka.toml, which names the device and its read and write IOPS${controller:+, and $controller}; nothing needs fixing unless you want IOPS caps (docs/runbooks/io-classes.md); "
elif [ -n "$controller" ]; then
  io="the IOPS caps of [host.io] may take no effect: $controller (docs/runbooks/io-classes.md); "
fi
if [ "$sandbox" -eq 1 ]; then
  echo "info: ${io}the engine's user unit runs in its sandbox $dropdir/05-sandbox.conf: its tools cannot use sudo (ADR-0117)"
elif [ "$kept_sandbox" -eq 1 ]; then
  echo "info: ${io}the engine's user unit keeps the sandbox drop-ins named above until they are removed (ADR-0117)"
else
  echo "info: ${io}the engine's user unit runs without a sandbox: its tools may use sudo where this account has it, and --sandbox adds one (ADR-0117)"
fi
cat <<EOF
next, as this account:
  systemctl --user daemon-reload
  systemctl --user enable --now paseka-plugins.service paseka-engine.service paseka-inbox.service paseka-tg.service paseka-uncertain.timer
  $bindir/paseka status  # on an upgrade, before the restart: wait while its session line reads running
  systemctl --user restart paseka-plugins.service paseka-engine.service paseka-inbox.service paseka-tg.service  # on an upgrade
  $bindir/paseka status
the product plugins in $plugindir are off until turned on, for example (ADR-0129):
  $bindir/paseka plugin enable nutrition
  $bindir/paseka plugin enable finances
the root helper paseka-priv is not installed here: the owner installs it as root to
/usr/local/lib/paseka/ (docs/dev/runbooks/mvp-pilot-cutover.md part 5.2)
the archive, once paseka.toml has [memory] (docs/dev/runbooks/memory-archive.md):
  systemctl --user enable --now paseka-memory.service
  systemctl --user try-restart paseka-memory.service  # on an upgrade
the connector runner, once paseka.toml has [connectors] and memory.socket serves C10; the
paseka.toml of deploy/bootstrap.sh's profile full has both, with gmail and calendar from
$datadir/paseka/connectors enabled, which read once the dashboard granted google (docs/connectors.md):
  systemctl --user enable --now paseka-connectors.service
  systemctl --user try-restart paseka-connectors.service  # on an upgrade
the hive tools for the engine, once paseka.toml has [hive_mcp] and a drop-in names the hive's root
(docs/dev/runbooks/mvp-pilot-cutover.md):
  systemctl --user enable --now paseka-hive-mcp.service
  systemctl --user try-restart paseka-hive-mcp.service  # on an upgrade
the hive (ADR-0158), once $hive_config is the hive's config (from
$hive_dir/current/config.example.toml); an upgrade's install.sh migrates its store first:
  systemctl --user enable --now paseka-hive.service paseka-hive-steward.timer paseka-hive-rotation.timer
  systemctl --user try-restart paseka-hive.service  # on an upgrade
  $bindir/paseka-hive board
the hive's stall watchdog, once $config/paseka/hive-watchdog.env names the hive (HIVE_CLI=$bindir/paseka-hive,
HIVE_CONFIG), a drop-in its root and the hive's config has [watchdog]
(docs/dev/runbooks/mvp-pilot-cutover.md part 7):
  systemctl --user enable --now paseka-hive-watchdog.timer
the garden, once paseka.toml has [garden] (docs/dev/runbooks/garden-service.md); the embedder
paseka-garden-embed also needs the weight file its convert writes, which this script does not install:
  systemctl --user enable --now paseka-garden.service
  systemctl --user try-restart paseka-garden.service  # on an upgrade
the night gardener, once paseka.toml has [night] and the garden runs; a dry run first
(docs/dev/runbooks/night-gardener.md):
  PASEKA_NIGHT_STATE=\${XDG_STATE_HOME:-\$HOME/.local/state}/paseka/night $bindir/paseka-engine night --dry-run
  systemctl --user enable --now paseka-night.timer
the web dashboard on api.listen (default 127.0.0.1:8760; ADR-0130), then a one-time login link:
  systemctl --user enable --now paseka-api.service
  systemctl --user try-restart paseka-api.service  # on an upgrade
  $bindir/paseka-api login
the nightly local backup into ~/.local/share/paseka-backup, once the package restic is installed
(docs/runbooks/backup-restore.md):
  systemctl --user enable --now paseka-backup.timer
continuous replication, once backup.toml has [replication] enabled = true, paseka-backup init
wrote the age key and Litestream v0.3.14 is in $bindir (docs/runbooks/backup-restore.md):
  systemctl --user enable --now paseka-backup-replicate.service paseka-backup-replica-watch.timer paseka-backup-replica-check.timer
  systemctl --user try-restart paseka-backup-replicate.service  # on an upgrade
EOF
