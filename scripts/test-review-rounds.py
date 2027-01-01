#!/usr/bin/env python3
"""Tests of review-rounds.py."""

import contextlib
import importlib.util
import io
import json
import pathlib
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("review-rounds.py")
spec = importlib.util.spec_from_file_location("review_rounds", SCRIPT)
review_rounds = importlib.util.module_from_spec(spec)
spec.loader.exec_module(review_rounds)

DAY = 86_400 * 10**9
# 2026-12-20 00:00 UTC in nanoseconds.
START = 1_797_724_800 * 10**9


def finding(name, severity="medium"):
    return {"fingerprint": name, "severity": severity, "rationale": "secret words"}


def review(at, digest, findings, complete=True):
    return {
        "review_id": f"rev_abc_{at}",
        "analysis_complete": complete,
        "change_set": {"digest": digest},
        "findings": findings,
    }


def run(reviews, *arguments):
    with tempfile.TemporaryDirectory() as directory:
        for name, content in reviews.items():
            text = content if isinstance(content, str) else json.dumps(content)
            pathlib.Path(directory, name).write_text(text, encoding="utf-8")
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            review_rounds.main([directory, *arguments])
        return out.getvalue()


class ReviewRounds(unittest.TestCase):
    def test_counts_rounds_and_new_findings_in_time_order(self):
        text = run(
            {
                "private-r2.json": review(START + 2, "b", [finding("x"), finding("y", "high")]),
                "private-r1.json": review(START + 1, "a", [finding("x")]),
                # The same content again is no round.
                "private-r3.json": review(START + 3, "b", []),
                "other-r1.json": review(START + 4, "c", []),
            }
        )
        self.assertEqual(
            json.loads(text)["all"],
            {
                "changes": 2,
                "rounds": 3,
                "rounds per change, mean": 1.5,
                "rounds per change, median": 1.5,
                "rounds per change, most": 2,
                "findings per round": 1.0,
                "new findings per round": 0.67,
                "new high or critical findings": 1,
            },
        )
        for private in ("private", "other", "secret"):
            self.assertNotIn(private, text)

    def test_splits_changes_by_the_day_of_their_first_review(self):
        text = run(
            {
                "a-r1.json": review(START, "a", []),
                "a-r2.json": review(START + 9 * DAY, "b", []),
                "b-r1.json": review(START + 8 * DAY, "c", []),
            },
            "--split",
            "2026-12-26",
        )
        result = json.loads(text)
        self.assertEqual((result["before"]["rounds"], result["after"]["rounds"]), (2, 1))

    def test_leaves_out_what_is_no_complete_review(self):
        text = run(
            {
                "a-r1.json": review(START, "a", [], complete=False),
                "b-r1.json": "not json",
                "notes.json": {},
            }
        )
        self.assertEqual(
            json.loads(text), {"all": {"changes": 0}, "files left out": 3}
        )

    def test_leaves_out_a_review_with_a_finding_it_cannot_count(self):
        text = run(
            {
                "a-r1.json": review(START, "a", [{"severity": "low"}]),
                "b-r1.json": review(START, "b", [{"fingerprint": "x"}]),
                "c-r1.json": review(START, "c", ["not a finding"]),
            }
        )
        self.assertEqual(
            json.loads(text), {"all": {"changes": 0}, "files left out": 3}
        )

    def test_keeps_every_nanosecond_of_a_review_time(self):
        day = 1_798_243_200 * 10**9  # 2026-12-26 00:00 UTC
        text = run(
            {
                # Named against their order in time, one nanosecond apart.
                "a-r1.json": review(START + 1, "a", []),
                "a-r2.json": review(START, "b", [finding("x", "high")]),
                "a-r3.json": review(START + 2, "c", [finding("x", "high")]),
                "b-r1.json": review(day - 1, "d", []),
            },
            "--split",
            "2026-12-26",
        )
        result = json.loads(text)
        self.assertEqual(result["before"]["changes"], 2)
        # In time order the finding is there, gone and there again.
        self.assertEqual(result["before"]["new high or critical findings"], 2)

    def test_reads_a_review_whole_or_not_at_all(self):
        good = review(START, "a", [finding("x")])
        wrong = {
            "analysis_complete": "no",
            "review_id": 7,
            "change_set": {"digest": ["a"]},
            "findings": {"x": 1},
        }
        reviews = {
            f"{field}-r1.json": dict(good, **{field: value})
            for field, value in wrong.items()
        }
        for field in ("fingerprint", "severity"):
            broken = dict(finding("x"), **{field: ["x"]})
            reviews[f"{field}-r1.json"] = review(START, "a", [broken])
        reviews["deep-r1.json"] = "[" * 100_000
        self.assertEqual(
            json.loads(run(reviews)),
            {"all": {"changes": 0}, "files left out": len(reviews)},
        )


if __name__ == "__main__":
    unittest.main()
