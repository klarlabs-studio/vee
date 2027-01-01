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
import datetime
import json
import pathlib
import re
import statistics
import sys

DEFAULT_SERIES = r"(.+)-r\d+\.json"
SEVERE = ("high", "critical")


def reviewed_at(review):
    """The review ID ends in its time in nanoseconds since 1970, too many for
    a float to keep apart."""
    return int(review["review_id"].rsplit("_", 1)[1])


def changes(directory, series):
    """Each change's complete reviews, oldest first, and the files left out."""
    found, skipped = {}, 0
    for path in sorted(pathlib.Path(directory).glob("*.json")):
        name = re.fullmatch(series, path.name)
        if not name:
            skipped += 1
            continue
        try:
            review = json.loads(path.read_text(encoding="utf-8"))
            if not review["analysis_complete"]:
                raise ValueError("incomplete")
            findings = review["findings"]
            if not all("fingerprint" in one and "severity" in one for one in findings):
                raise ValueError("a finding that cannot be counted")
            entry = (reviewed_at(review), review["change_set"]["digest"], findings)
        except (OSError, ValueError, KeyError, TypeError, IndexError):
            skipped += 1
            continue
        found.setdefault(name[1], []).append(entry)
    return [sorted(reviews, key=lambda one: one[0]) for reviews in found.values()], skipped


def rounds(reviews):
    """The findings of each round, and of those the new ones."""
    seen, earlier, result = set(), set(), []
    for _, digest, findings in reviews:
        if digest in seen:
            continue
        seen.add(digest)
        result.append((findings, [one for one in findings if one["fingerprint"] not in earlier]))
        earlier = {one["fingerprint"] for one in findings}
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
            one["severity"] in SEVERE for _, new in every for one in new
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
            "before": [one for one in every if one[0][0] < start],
            "after": [one for one in every if one[0][0] >= start],
        }
    result = {name: measure(group) for name, group in groups.items()}
    result["files left out"] = skipped
    json.dump(result, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
