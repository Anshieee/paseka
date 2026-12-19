"""The eval metrics of a published release: its table in the notes, its files as assets (ADR-0125,
ADR-0180).

``python3 -m ci.release_metrics --repo OWNER/NAME --tag TAG --commit SHA --evals DIR --work DIR
[--dry-run]``, with the token in ``GH_TOKEN``. Workflow ``release.yml`` (job ``metrics``) runs it
after ``publish``:

- the previous release is the newest release before ``TAG`` in semver order, only stable ones for
  a stable ``TAG``; its asset ``paseka-evals-release-metrics.json`` is ``--previous`` when it has
  one;
- profile ``fast`` is the artifact ``evals-fast`` of the newest successful ``ci.yml`` run, and
  profile ``long`` the artifact ``evals-long`` of the newest successful ``assurance.yml`` run,
  whose head is ``SHA`` or an ancestor of it: ``ci.yml`` runs on a push only to ``main``, so a tag
  on a ``release/*`` commit takes ``fast`` from the run of its release pull request or of the
  ``main`` commit it was cut from; a profile without its artifact is carried by the runner;
- ``DIR/paseka-evals table`` writes the release metrics file and the Markdown table; the file is
  uploaded as the asset and the table appended to the notes, replacing the table of an earlier
  attempt;
- the metric records of the snapshot evals (ADR-0180 section 5 item 4): the file ``records.jsonl``
  of the newest live artifact ``metrics-evals-snapshot`` and of ``metrics-night-replay``, of any
  workflow run whose head is ``SHA`` or an ancestor of it, joined into the asset
  ``paseka-metrics.jsonl`` (one ``paseka-metric`` version 1 record per line; a record whose
  ``subject.commit`` is null gets the run's head). No such artifact means no record of that job;
  with no record at all the asset is not uploaded. A line that is no such record fails.

``--dry-run`` reads and downloads as above, then prints the notes instead of writing anything.
Exit 1 with an ``::error`` naming the failed step; the release and its notes stay as they were.
"""

from __future__ import annotations

import argparse
import io
import json
import os
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from contextlib import contextmanager
from pathlib import Path

from ci.release_cycle import parse, sort_key

ASSET = "paseka-evals-release-metrics.json"
RECORDS_ASSET = "paseka-metrics.jsonl"
# ADR-0180 section 5: the artifacts of the snapshot eval jobs of ci.yml and assurance.yml.
RECORD_ARTIFACTS = ("metrics-evals-snapshot", "metrics-night-replay")
RECORDS = "records.jsonl"
FAST = ("ci.yml", "evals-fast")
LONG = ("assurance.yml", "evals-long")
REPORT = "report.json"
# Everything from the marker on is this driver's section, so a rerun replaces it.
MARKER = "<!-- paseka-evals release metrics -->"
HEADING = "## Eval metrics"
API = "https://api.github.com"


class ApiError(Exception):
    pass


class Failed(Exception):
    def __init__(self, step: str, message: str):
        super().__init__(f"{step}: {message}")
        self.step = step


@contextmanager
def _step(name: str):
    try:
        yield
    except (ApiError, OSError, ValueError, KeyError, zipfile.BadZipFile) as e:
        raise Failed(name, str(e)) from e


class GitHub:
    """The REST calls of the driver, the one seam its tests replace."""

    def __init__(self, repo: str, token: str | None, api: str = API):
        self.repo = repo
        self.token = token
        self.api = api.rstrip("/")

    def _send(self, method: str, url: str, data: bytes | None = None,
              headers: dict[str, str] | None = None) -> tuple[bytes, str | None]:
        if not url.startswith("https://"):
            url = f"{self.api}/repos/{self.repo}/{url}"
        req = urllib.request.Request(url, data=data, method=method)
        req.add_header("Accept", "application/vnd.github+json")
        req.add_header("X-GitHub-Api-Version", "2022-11-28")
        req.add_header("User-Agent", "paseka-release-metrics")
        for key, value in (headers or {}).items():
            req.add_header(key, value)
        if self.token:
            # Unredirected: downloads redirect to signed storage URLs, which refuse a second
            # credential.
            req.add_unredirected_header("Authorization", f"Bearer {self.token}")
        try:
            with urllib.request.urlopen(req, timeout=120) as resp:
                return resp.read(), resp.headers.get("Link")
        except urllib.error.HTTPError as e:
            detail = e.read().decode("utf-8", "replace")[:300]
            raise ApiError(f"{method} {url}: HTTP {e.code} {detail}") from e
        except urllib.error.URLError as e:
            raise ApiError(f"{method} {url}: {e.reason}") from e

    def _pages(self, path: str, key: str | None) -> list[dict]:
        sep = "&" if "?" in path else "?"
        url, items = f"{path}{sep}per_page=100", []
        while url:
            body, link = self._send("GET", url)
            page = json.loads(body)
            items += page if key is None else page[key]
            url = _next_link(link)
        return items

    def releases(self) -> list[dict]:
        return self._pages("releases", None)

    def runs(self, workflow: str, query: dict[str, str]) -> list[dict]:
        return self._pages(f"actions/workflows/{workflow}/runs?{urllib.parse.urlencode(query)}",
                           "workflow_runs")

    def artifacts(self, name: str) -> list[dict]:
        return self._pages(f"actions/artifacts?{urllib.parse.urlencode({'name': name})}",
                           "artifacts")

    def is_ancestor(self, ancestor: str, commit: str) -> bool:
        body, _ = self._send("GET", f"compare/{ancestor}...{commit}?per_page=1")
        return json.loads(body)["status"] in ("ahead", "identical")

    def download_asset(self, asset: dict, dest: Path) -> None:
        body, _ = self._send("GET", f"releases/assets/{asset['id']}",
                             headers={"Accept": "application/octet-stream"})
        dest.write_bytes(body)

    def download_artifact(self, artifact: dict, dest: Path) -> None:
        body, _ = self._send("GET", f"actions/artifacts/{artifact['id']}/zip")
        with zipfile.ZipFile(io.BytesIO(body)) as zf:
            zf.extractall(dest)

    def upload_asset(self, release: dict, path: Path) -> None:
        for asset in release["assets"]:
            if asset["name"] == path.name:
                self._send("DELETE", f"releases/assets/{asset['id']}")
        url = release["upload_url"].split("{", 1)[0]
        self._send("POST", f"{url}?{urllib.parse.urlencode({'name': path.name})}",
                   data=path.read_bytes(), headers={"Content-Type": "application/octet-stream"})

    def edit_notes(self, release: dict, body: str) -> None:
        self._send("PATCH", f"releases/{release['id']}", data=json.dumps({"body": body}).encode(),
                   headers={"Content-Type": "application/json"})


def _next_link(link: str | None) -> str | None:
    for part in (link or "").split(","):
        url, _, rel = part.partition(";")
        if rel.strip() == 'rel="next"':
            return url.strip().strip("<>")
    return None


def previous_release(releases: list[dict], tag: str) -> dict | None:
    """The newest published release before ``tag`` in semver order; stable only for a stable tag."""
    parsed = parse(tag)
    if parsed is None:
        raise ValueError(f"{tag} is not a version tag vX.Y.Z[-PRE]")
    stable = parsed[1] is None
    earlier = [
        r for r in releases
        if not r["draft"] and (p := parse(r["tag_name"])) is not None
        and (not stable or p[1] is None) and sort_key(r["tag_name"]) < sort_key(tag)
    ]
    return max(earlier, key=lambda r: sort_key(r["tag_name"]), default=None)


def _newest_first(runs: list[dict]) -> list[dict]:
    return sorted(runs, key=lambda r: (r["created_at"], r["id"]), reverse=True)


def profile_artifact(gh, source: tuple[str, str], commit: str) -> dict | None:
    """The live artifact of the newest successful run, of any event, whose head is ``commit`` or
    an ancestor of it."""
    workflow, name = source
    live = {a["workflow_run"]["id"]: a for a in gh.artifacts(name) if not a["expired"]}
    if not live:
        return None
    for run in _newest_first(gh.runs(workflow, {"status": "success"})):
        if run["id"] not in live:
            continue
        if run["head_sha"] == commit or gh.is_ancestor(run["head_sha"], commit):
            return live[run["id"]]
    return None


def records_artifact(gh, name: str, commit: str) -> dict | None:
    """The newest live artifact ``name``, of any workflow and run, whose run's head is ``commit`` or
    an ancestor of it. The eval jobs are informational, so the run's conclusion does not count."""
    live = sorted((a for a in gh.artifacts(name) if not a["expired"]),
                  key=lambda a: (a["created_at"], a["id"]), reverse=True)
    for art in live:
        head = art["workflow_run"]["head_sha"]
        if head == commit or gh.is_ancestor(head, commit):
            return art
    return None


def read_records(path: Path, head: str) -> list[str]:
    """The records of one ``records.jsonl`` as compact JSON lines, ``subject.commit`` filled."""
    out = []
    for number, line in enumerate(path.read_text("utf-8").splitlines(), 1):
        if not line.strip():
            continue
        try:
            record = json.loads(line)
        except ValueError as e:
            raise ValueError(f"line {number} is not JSON: {e}") from None
        if (not isinstance(record, dict) or record.get("kind") != "paseka-metric"
                or record.get("version") != 1):
            raise ValueError(f"line {number} is no paseka-metric version 1 record")
        subject = record.get("subject")
        if isinstance(subject, dict) and subject.get("commit") is None:
            subject["commit"] = head
        out.append(json.dumps(record, ensure_ascii=False, separators=(",", ":")))
    return out


def table_argv(evals: Path, tag: str, reports: list[Path], previous: Path | None,
               out_metrics: Path, out_md: Path) -> list[str]:
    argv = [str(evals / "paseka-evals"), "table", "--release", tag]
    for report in reports:
        argv += ["--report", str(report)]
    if previous is not None:
        argv += ["--previous", str(previous)]
    return argv + ["--out-metrics", str(out_metrics), "--out-md", str(out_md)]


def compose_notes(old: str | None, table: str) -> str:
    """The notes with the table appended after the marker; an earlier table is replaced."""
    kept = (old or "").split(MARKER, 1)[0].rstrip()
    head = f"{kept}\n\n" if kept else ""
    return f"{head}{MARKER}\n{HEADING}\n\n{table.rstrip()}\n"


def run(gh, tag: str, commit: str, evals: Path, work: Path, dry_run: bool) -> None:
    work.mkdir(parents=True, exist_ok=True)
    with _step("previous release"):
        releases = gh.releases()
        this = next((r for r in releases if r["tag_name"] == tag and not r["draft"]), None)
        if this is None:
            raise Failed("previous release", f"no published release {tag}")
        prev = previous_release(releases, tag)
        previous = None
        asset = next((a for a in prev["assets"] if a["name"] == ASSET), None) if prev else None
        if asset is not None:
            previous = work / "previous" / ASSET
            previous.parent.mkdir(exist_ok=True)
            gh.download_asset(asset, previous)
        print(f"previous release: {prev['tag_name'] if prev else 'none'}, "
              f"metrics file: {'yes' if previous else 'no'}")
    reports = []
    for step, source in (("fast report", FAST), ("long report", LONG)):
        with _step(step):
            artifact = profile_artifact(gh, source, commit)
            if artifact is None:
                print(f"{step}: no {source[1]} artifact; the runner carries the profile")
                continue
            dest = work / source[1]
            gh.download_artifact(artifact, dest)
            if not (dest / REPORT).is_file():
                raise Failed(step, f"artifact {source[1]} of run {artifact['workflow_run']['id']} "
                                   f"holds no {REPORT}")
            print(f"{step}: {source[1]} of run {artifact['workflow_run']['id']}")
            reports.append(dest / REPORT)
    records = []
    with _step("records"):
        for name in RECORD_ARTIFACTS:
            art = records_artifact(gh, name, commit)
            if art is None:
                print(f"records: no {name} artifact")
                continue
            dest = work / name
            gh.download_artifact(art, dest)
            run_id = art["workflow_run"]["id"]
            if not (dest / RECORDS).is_file():
                raise Failed("records", f"artifact {name} of run {run_id} holds no {RECORDS}")
            try:
                found = read_records(dest / RECORDS, art["workflow_run"]["head_sha"])
            except ValueError as e:
                raise Failed("records", f"{RECORDS} of {name} of run {run_id}: {e}") from None
            print(f"records: {len(found)} of {name} of run {run_id}")
            records += found
    out_records = work / RECORDS_ASSET
    if records:
        out_records.write_text("\n".join(records) + "\n", "utf-8")
    out_metrics, out_md = work / ASSET, work / "release-table.md"
    argv = table_argv(evals, tag, reports, previous, out_metrics, out_md)
    with _step("table"):
        done = subprocess.run(argv, capture_output=True, text=True, check=False)
        sys.stdout.write(done.stdout)
        if done.returncode != 0:
            raise Failed("table", f"paseka-evals table exited {done.returncode}: "
                                  f"{done.stderr.strip()}")
        notes = compose_notes(this["body"], out_md.read_text("utf-8"))
    if dry_run:
        upload = f"{out_metrics}" + (f" and {out_records}" if records else "")
        print(f"dry run: would upload {upload} and set the notes of {tag} to:\n{notes}")
        return
    with _step("upload"):
        gh.upload_asset(this, out_metrics)
        if records:
            gh.upload_asset(this, out_records)
    with _step("notes"):
        gh.edit_notes(this, notes)
    print(f"{tag}: table appended to the notes, {ASSET} uploaded, "
          f"{len(records)} records in {RECORDS_ASSET if records else 'no asset'}")


def _escape(text: str) -> str:
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def main(argv: list[str], gh=None) -> int:
    parser = argparse.ArgumentParser(prog="release_metrics.py")
    parser.add_argument("--repo", required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--evals", required=True, type=Path, help="the paseka-evals checkout")
    parser.add_argument("--work", required=True, type=Path)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args(argv)
    if gh is None:
        token = os.environ.get("GH_TOKEN")
        if not token and not args.dry_run:
            print("::error title=release metrics::GH_TOKEN is not set")
            return 1
        gh = GitHub(args.repo, token, os.environ.get("GITHUB_API_URL", API))
    try:
        run(gh, args.tag, args.commit, args.evals, args.work, args.dry_run)
    except Failed as e:
        print(f"::error title=release metrics {e.step}::{_escape(str(e))}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
