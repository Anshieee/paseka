"""The fixtures of paseka-civil's comparison with an independent reader of the same zone files.

``python3 ci/civil_zones.py [--zoneinfo DIR]`` rewrites ``crates/civil/tests/fixtures/zoneinfo/``:
the compiled files of ZONES copied from DIR (``/usr/share/zoneinfo``) and ``table.txt``, what
Python's ``zoneinfo`` makes of those same files. The table's first line names the version of the
time zone data; then ``zone NAME`` starts a zone and each line ``T OFFSET LOCAL`` is one instant: Unix
time, offset from UTC in seconds, local ``YYYY-MM-DDTHH:MM:SS``.

The instants of a zone are the second before and the second of every transition of its file and of
every change of offset its rule makes in RULE_YEARS, and a few far away.
The test ``crates/civil/tests/zoneinfo.rs`` reads only the committed files, so new zone data on a host
changes nothing until this script is run again.
"""

from __future__ import annotations

import argparse
import datetime as dt
import shutil
import struct
from pathlib import Path
from zoneinfo import ZoneInfo

OUT = Path(__file__).resolve().parents[1] / "crates/civil/tests/fixtures/zoneinfo"
ZONES = (
    "UTC",                  # no transition at all
    "Asia/Kathmandu",       # a 45-minute offset, no rule
    "America/New_York",
    "Europe/Kyiv",
    "America/Santiago",     # summer over the new year
    "Australia/Lord_Howe",  # a half-hour shift
    "Antarctica/Troll",     # a two-hour shift
    "Europe/Dublin",        # many irregular years
    "America/Nuuk",         # transitions of its rule before midnight of the day it names
    "Pacific/Apia",         # crossed the date line: a day that never was
    "Africa/Casablanca",    # shifts around Ramadan
)
# Around the end of the listed transitions (2037), a century year without and one with a 29 February.
RULE_YEARS = ((2036, 2050), (2099, 2101), (2399, 2401))
EPOCH = dt.datetime(1970, 1, 1, tzinfo=dt.timezone.utc)
DAY = 86_400


def transitions(data: bytes) -> list[int]:
    """The transition times of the 64-bit block of a TZif file of version 2 or later (RFC 8536)."""
    def counts(at: int) -> tuple[int, ...]:
        if data[at:at + 4] != b"TZif":
            raise ValueError("not a TZif header")
        return struct.unpack(">6l", data[at + 20:at + 44])
    isut, isstd, leap, times, types, chars = counts(0)
    second = 44 + times * 5 + types * 6 + chars + leap * 8 + isstd + isut
    times = counts(second)[3]
    return list(struct.unpack(f">{times}q", data[second + 44:second + 44 + times * 8]))


def local(zone: ZoneInfo, t: int) -> dt.datetime:
    return (EPOCH + dt.timedelta(seconds=t)).astimezone(zone)


def offset(zone: ZoneInfo, t: int) -> int:
    return int(local(zone, t).utcoffset().total_seconds())


def unix(year: int) -> int:
    return int((dt.datetime(year, 1, 1, tzinfo=dt.timezone.utc) - EPOCH).total_seconds())


def changes(zone: ZoneInfo, start: int, end: int) -> list[int]:
    """The first second of each new offset from `start` to `end`, for offsets that hold over a day."""
    found = []
    for day in range(start, end, DAY):
        low, high = day, day + DAY
        if offset(zone, low) == offset(zone, high):
            continue
        while high - low > 1:
            mid = (low + high) // 2
            low, high = (mid, high) if offset(zone, mid) == offset(zone, low) else (low, mid)
        found.append(high)
    return found


def instants(zone: ZoneInfo, listed: list[int]) -> list[int]:
    # Python's datetime ends with year 9999 and starts with year 1.
    first, last = unix(2), unix(9999)
    edges = [t for t in listed if first < t < last]
    for start, end in RULE_YEARS:
        edges += changes(zone, unix(start), unix(end))
    far = [first, unix(1000), unix(1800), -(1 << 31), 0, 1 << 31, unix(5000), last]
    return sorted({t + d for t in edges for d in (-1, 0)} | set(far))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--zoneinfo", type=Path, default=Path("/usr/share/zoneinfo"))
    source = ap.parse_args().zoneinfo
    version = (source / "tzdata.zi").read_text(encoding="utf-8").split("\n", 1)[0].removeprefix("# version ")
    shutil.rmtree(OUT, ignore_errors=True)
    lines = [f"tzdata {version}"]
    for name in ZONES:
        path = OUT / name
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source / name, path)
        with path.open("rb") as f:
            zone = ZoneInfo.from_file(f, key=name)
        lines.append(f"zone {name}")
        for t in instants(zone, transitions(path.read_bytes())):
            at = local(zone, t)
            lines.append(f"{t} {offset(zone, t)} {at.replace(tzinfo=None).isoformat()}")
    (OUT / "table.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{len(lines) - 1 - len(ZONES)} instants of {len(ZONES)} zones, tzdata {version}")


if __name__ == "__main__":
    main()
