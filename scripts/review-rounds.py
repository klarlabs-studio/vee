#!/usr/bin/env python3
"""Rounds per change and findings per round, from saved reviews (#169).

    review-rounds.py DIRECTORY [--split YYYY-MM-DD] [--series REGEX]

DIRECTORY holds the JSON of saved reviews. A file name's first group of REGEX
names its change (by default `NAME-rN.json`). A round is a complete review of
content not reviewed before; new findings are those the round before did not
have. With --split, changes whose first review is older than that day (UTC)
are listed apart from the others. No model is asked, and only numbers are
printed.
"""

import argparse
import dataclasses
import datetime
import json
import pathlib
import re
import statistics
import sys

DEFAULT_SERIES = r"(.+)-r\d+\.json"
SEVERE = ("high", "critical")


@dataclasses.dataclass(frozen=True)
class Review:
    """What is counted of one saved review."""

    # Nanoseconds since 1970: too many for a float to keep apart.
    at: int
    content: str
    # Each finding's fingerprint and severity.
    findings: tuple


def only(kind, value):
    if type(value) is not kind:
        raise TypeError(f"not a {kind.__name__}")
    return value


def read_review(path):
    """The complete review in this file, checked; None for anything else.
    Nothing else reads the JSON."""
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        if raw["analysis_complete"] is not True:
            return None
        return Review(
            # A review ID ends in its time.
            at=int(only(str, raw["review_id"]).rsplit("_", 1)[1]),
            content=only(str, raw["change_set"]["digest"]),
            findings=tuple(
                (only(str, one["fingerprint"]), only(str, one["severity"]))
                for one in only(list, raw["findings"])
            ),
        )
    except (OSError, ValueError, KeyError, TypeError, IndexError, RecursionError):
        return None


def changes(directory, series):
    """Each change's complete reviews, oldest first, and the files left out."""
    found, skipped = {}, 0
    for path in sorted(pathlib.Path(directory).glob("*.json")):
        name = re.fullmatch(series, path.name)
        review = read_review(path) if name else None
        if review is None:
            skipped += 1
            continue
        found.setdefault(name[1], []).append(review)
    return [sorted(reviews, key=lambda one: one.at) for reviews in found.values()], skipped


def rounds(reviews):
    """The findings of each round, and of those the new ones."""
    seen, earlier, result = set(), set(), []
    for review in reviews:
        if review.content in seen:
            continue
        seen.add(review.content)
        new = [one for one in review.findings if one[0] not in earlier]
        result.append((review.findings, new))
        earlier = {fingerprint for fingerprint, _ in review.findings}
    return result


def measure(group):
    """The numbers of some changes."""
    per_change = [rounds(reviews) for reviews in group]
    counts = [len(one) for one in per_change]
    every = [entry for one in per_change for entry in one]
    if not every:
        return {"changes": 0}
    return {
        "changes": len(counts),
        "rounds": len(every),
        "rounds per change, mean": round(statistics.mean(counts), 2),
        "rounds per change, median": statistics.median(counts),
        "rounds per change, most": max(counts),
        "findings per round": round(sum(len(all_) for all_, _ in every) / len(every), 2),
        "new findings per round": round(sum(len(new) for _, new in every) / len(every), 2),
        "new high or critical findings": sum(
            severity in SEVERE for _, new in every for _, severity in new
        ),
    }


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("directory")
    parser.add_argument("--split", type=datetime.date.fromisoformat)
    parser.add_argument("--series", default=DEFAULT_SERIES)
    options = parser.parse_args(arguments)
    every, skipped = changes(options.directory, options.series)
    groups = {"all": every}
    if options.split:
        day = datetime.datetime.combine(options.split, datetime.time(), datetime.timezone.utc)
        start = int(day.timestamp()) * 10**9
        groups = {
            "before": [one for one in every if one[0].at < start],
            "after": [one for one in every if one[0].at >= start],
        }
    result = {name: measure(group) for name, group in groups.items()}
    result["files left out"] = skipped
    json.dump(result, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
