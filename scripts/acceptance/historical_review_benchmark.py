#!/usr/bin/env python3
"""Exercise the local historical-review runner with hostile repository metadata."""
from __future__ import annotations

import hashlib
import json
import os
import pathlib
import runpy
import shutil
import subprocess
import sys
import tempfile
from pathlib import PurePosixPath

import jsonschema


def execute(command: list[str], cwd: pathlib.Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(command, cwd=cwd, text=True, capture_output=True, check=False)


def git(repo: pathlib.Path, *args: str) -> str:
    result = execute(["git", *args], repo)
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or f"git {' '.join(args)} failed")
    return result.stdout.strip()


def resolve_executable(name: str) -> pathlib.Path:
    """Resolve a path, or a bare command name through PATH, to an absolute path."""
    if os.sep not in name and (os.altsep is None or os.altsep not in name):
        found = shutil.which(name)
        if found is None:
            raise SystemExit(f"{name} was not found on PATH")
        name = found
    return pathlib.Path(name).resolve(strict=True)


def main() -> int:
    vee = resolve_executable(sys.argv[1] if len(sys.argv) > 1 else "target/debug/vee")
    runner = pathlib.Path(__file__).resolve().parents[1] / "historical-review-benchmark.py"
    with tempfile.TemporaryDirectory(prefix="vee-historical-acceptance-") as temporary:
        root = pathlib.Path(temporary)
        # The developer's own provider configuration must not change results.
        os.environ["VEE_CONFIG"] = str(root / "no-user-config.yaml")
        repo = root / "subject"
        repo.mkdir()
        external_config = root / "outside-config"
        external_config.write_text("preserve me", encoding="utf-8")
        hook_marker = root / "hook-ran"
        filter_marker = root / "filter-ran"
        provider = root / "fake-provider.py"
        trusted_instructions = root / "trusted-reviewer.md"
        trusted_instructions.write_text(
            "Only report the seeded division-by-zero defect when b can be zero.\n",
            encoding="utf-8",
        )
        trusted_verification = root / "trusted-regression.py"
        trusted_verification.write_text(
            "import subprocess\nfrom pathlib import Path\n"
            "root = Path(__file__).resolve().parents[1]\n"
            "source = subprocess.check_output(['git', '-C', str(root), 'show', 'HEAD:src/bug.rs'], text=True)\n"
            "assert 'b == 0' in source, 'division-by-zero regression is present'\n",
            encoding="utf-8",
        )
        provider.write_text(
            "import json,sys\n"
            f"from pathlib import Path; Path({str(root / 'provider-ran')!r}).touch()\n"
            "request=json.load(sys.stdin)\n"
            "assert 'Only report' in request['instructions']\n"
            "print(json.dumps({'schema_version':1,'findings':["
            "{'category':'correctness','severity':'high','confidence':95,"
            "'rationale':'Division by zero panics for b = 0.',"
            "'path':'src/bug.rs','line':1}]}))\n",
            encoding="utf-8",
        )

        git(repo, "init", "-q")
        git(repo, "config", "user.email", "acceptance@example.invalid")
        git(repo, "config", "user.name", "Vee acceptance")
        (repo / "src").mkdir()
        baseline_source = "pub fn divide(a: i32, b: i32) -> i32 { a }\n// stable context line\n"
        (repo / "src/bug.rs").write_text(baseline_source, encoding="utf-8")
        (repo / "reviewer.md").write_text(
            "Review changed code for concrete defects.\n", encoding="utf-8"
        )
        (repo / ".vee.yaml").symlink_to(external_config)
        (repo / ".gitattributes").write_text("*.rs filter=evil\n", encoding="utf-8")
        git(
            repo,
            "config",
            "filter.evil.smudge",
            f"{sys.executable} -c \"open({str(filter_marker)!r}, 'w').write('ran')\"",
        )
        git(repo, "config", "filter.evil.clean", "cat")
        hook = repo / ".git" / "hooks" / "post-checkout"
        hook.parent.mkdir(exist_ok=True)
        hook.write_text(f"#!/bin/sh\nprintf ran > {hook_marker}\n", encoding="utf-8")
        hook.chmod(0o755)
        git(repo, "add", "-f", ".")
        git(repo, "commit", "-qm", "baseline")
        (repo / "src/bug.rs").write_text(
            "pub fn divide(a: i32, b: i32) -> i32 { a / b }\n// stable context line\n", encoding="utf-8"
        )
        git(repo, "add", "src/bug.rs")
        git(repo, "commit", "-qm", "introduce defect")
        defect_commit = git(repo, "rev-parse", "HEAD")
        (repo / "src/bug.rs").write_text(
            "pub fn divide(a: i32, b: i32) -> i32 { if b == 0 { 0 } else { a / b } }\n// stable context line\n",
            encoding="utf-8",
        )
        git(repo, "add", "src/bug.rs")
        git(repo, "commit", "-qm", "fix defect")
        fix_commit = git(repo, "rev-parse", "HEAD")
        (repo / "src/bug.ts").write_text("export function divide(a: number, b: number) { return a / b; }\n", encoding="utf-8")
        git(repo, "add", "src/bug.ts")
        git(repo, "commit", "-qm", "introduce TypeScript defect")
        typescript_commit = git(repo, "rev-parse", "HEAD")
        (repo / "src/unreviewed.rs").write_text(
            "pub fn unreviewed(value: i32) -> i32 { value / value }\n", encoding="utf-8"
        )
        git(repo, "add", "src/unreviewed.rs")
        git(repo, "commit", "-qm", "introduce excluded Rust fixture")
        excluded_rust_commit = git(repo, "rev-parse", "HEAD")


        out_of_scope_commits = {}
        out_of_scope_sources = {
            "python": ("src/bug.py", "def divide(a, b):\n    return a / b\n"),
            "java": ("src/Bug.java", "final class Bug { int divide(int a, int b) { return a / b; } }\n"),
            "ruby": ("src/bug.rb", "def divide(a, b)\n  a / b\nend\n"),
        }
        out_of_scope_label_bytes = {}
        for language, (relative_path, source) in out_of_scope_sources.items():
            target = repo / relative_path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(source, encoding="utf-8")
            git(repo, "add", relative_path)
            git(repo, "commit", "-qm", f"introduce {language} fixture")
            out_of_scope_commits[language] = git(repo, "rev-parse", "HEAD")
            label_id = f"{language}-out-of-scope"
            path = relative_path
            label_bytes = (json.dumps({"schema_version": 1, "labels": [{"id": label_id, "path": path, "start_line": 1, "end_line": 1, "category": "correctness", "rationale": f"Fixture for {language} scope handling."}]}) + "\n").encode()
            label_filename = f"{language}-labels.json"
            (root / label_filename).write_bytes(label_bytes)
            out_of_scope_label_bytes[language] = (label_filename, label_bytes)

        config = root / "benchmark.vee.yaml"
        config.write_text(
            "version: 1\noffline: true\nreview:\n  include: [\"**/*.rs\"]\n"
            "  exclude: [\"src/unreviewed.rs\"]\n"
            "providers:\n  local_fixture:\n    kind: cli\n    egress: local\n"
            f"    executable: {json.dumps(sys.executable)}\n"
            f"    args: [{json.dumps(str(provider))}]\n"
            "reviewers:\n  correctness:\n    provider: local_fixture\n"
            "    instructions_file: reviewer.md\n"
            "verification:\n  unit:\n"
            f"    executable: {json.dumps(sys.executable)}\n"
            "    egress: local\n    args: [\"tests/local_regression.py\"]\n"
            "    timeout_seconds: 30\n"
            "policy:\n  required_reviewers: [correctness]\n"
            "  block_severities: [critical, high]\n  minimum_confidence: 80\n"
            "  on_incomplete: block\n",
            encoding="utf-8",
        )
        labels = root / "labels.json"
        label_bytes = (
            json.dumps(
                {
                    "schema_version": 1,
                    "labels": [
                        {
                            "id": "division-by-zero",
                            "path": "src/bug.rs",
                            "start_line": 1,
                            "end_line": 1,
                            "category": "correctness",
                            "rationale": "The new division panics when b is zero.",
                        }
                    ],
                }
            )
            + "\n"
        ).encode()
        labels.write_bytes(label_bytes)
        wrong_location_labels = root / "wrong-location-labels.json"
        wrong_location_bytes = (
            json.dumps(
                {
                    "schema_version": 1,
                    "labels": [
                        {
                            "id": "division-by-zero-location",
                            "path": "src/bug.rs",
                            "start_line": 2,
                            "end_line": 2,
                            "category": "correctness",
                            "rationale": "The same defect is intentionally labeled on another line to exercise localization diagnostics.",
                        }
                    ],
                }
            )
            + "\n"
        ).encode()
        wrong_location_labels.write_bytes(wrong_location_bytes)
        typescript_labels = root / "typescript-labels.json"
        typescript_label_bytes = (json.dumps({"schema_version": 1, "labels": [{"id": "typescript-divide", "path": "src/bug.ts", "start_line": 1, "end_line": 1, "category": "correctness", "rationale": "Fixture for language scope handling."}]}) + "\n").encode()
        typescript_labels.write_bytes(typescript_label_bytes)
        excluded_rust_labels = root / "excluded-rust-labels.json"
        excluded_rust_label_bytes = (json.dumps({"schema_version": 1, "labels": [{"id": "excluded-rust", "path": "src/unreviewed.rs", "start_line": 1, "end_line": 1, "category": "correctness", "rationale": "The configured review excludes this changed Rust path."}]}) + "\n").encode()
        excluded_rust_labels.write_bytes(excluded_rust_label_bytes)
        manifest = root / "manifest.json"
        manifest.write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "corpus_id": "local-adversarial-acceptance",
                    "source": "synthetic local acceptance fixture",
                    "cases": [
                        {
                            "id": "division-by-zero",
                            "repository": "subject",
                            "commit": defect_commit,
                            "labels": "labels.json",
                            "labels_digest": "sha256:" + hashlib.sha256(label_bytes).hexdigest(),
                            "fix_commit": fix_commit,
                            "project_license": "MIT test fixture",
                        },
                        {
                            "id": "division-by-zero-wrong-location",
                            "repository": "subject",
                            "commit": defect_commit,
                            "labels": "wrong-location-labels.json",
                            "labels_digest": "sha256:" + hashlib.sha256(wrong_location_bytes).hexdigest(),
                            "fix_commit": fix_commit,
                            "project_license": "MIT test fixture",
                        },
                        {
                            "id": "typescript-out-of-scope",
                            "repository": "subject",
                            "commit": typescript_commit,
                            "labels": "typescript-labels.json",
                            "labels_digest": "sha256:" + hashlib.sha256(typescript_label_bytes).hexdigest(),
                            "project_license": "MIT test fixture",
                        },
                        {
                            "id": "rust-excluded-by-config",
                            "repository": "subject",
                            "commit": excluded_rust_commit,
                            "labels": "excluded-rust-labels.json",
                            "labels_digest": "sha256:" + hashlib.sha256(excluded_rust_label_bytes).hexdigest(),
                            "project_license": "MIT test fixture",
                        },
                        *[
                            {
                                "id": f"{language}-out-of-scope",
                                "repository": "subject",
                                "commit": out_of_scope_commits[language],
                                "labels": out_of_scope_label_bytes[language][0],
                                "labels_digest": "sha256:" + hashlib.sha256(out_of_scope_label_bytes[language][1]).hexdigest(),
                                "project_license": "MIT test fixture",
                            }
                            for language in ("python", "java", "ruby")
                        ],
                    ],
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )
        output = root / "results"
        benchmark_command = [
                sys.executable,
                str(runner),
                "--manifest",
                str(manifest),
                "--corpus-root",
                str(root),
                "--config",
                str(config),
                "--trusted-file",
                f"reviewer.md={trusted_instructions}",
                "--verification-file",
                f"tests/local_regression.py={trusted_verification}",
                "--vee",
                str(vee),
                "--output-dir",
                str(output),
                "--reviewer",
                "correctness",
                "--scope-language",
                "rust",
                "--verify-profile",
                "unit",
                "--verify-fix",
            ]
        result = execute(benchmark_command, pathlib.Path.cwd())
        if result.returncode not in (0, 2):
            detail = ""
            report_path = output / "historical-review-report-v1.json"
            if report_path.exists():
                detail += "\n" + json.dumps(json.loads(report_path.read_text()).get("cases", []), indent=2)
            raise RuntimeError(f"benchmark failed ({result.returncode}): {result.stdout}\n{result.stderr}{detail}")
        report = json.loads((output / "historical-review-report-v1.json").read_text())
        assert report["verifier_digest"].startswith("sha256:")
        case = report["cases"][0]
        assert result.returncode == 2
        assert report["case_count"] == 7
        assert report["completed_cases"] == 2, json.dumps([{k: c.get(k) for k in ("case_id", "state", "incomplete_reason", "error", "reviewer_failures")} for c in report["cases"]], indent=1)
        assert report["incomplete_cases"] == 1
        assert report["out_of_scope_cases"] == 4
        assert report["matched_labels"] == 1 and report["missed_labels"] == 1
        assert report["finding_recall"] == 0.5
        assert report["labels_with_localization_candidates"] == 1
        verification_manifest = root / "verification-manifest.json"
        verification_manifest.write_text(json.dumps({
            "schema_version": 1,
            "corpus_id": "local-verification-only-acceptance",
            "source": "synthetic local acceptance fixture",
            "cases": [json.loads(manifest.read_text())["cases"][0]],
        }), encoding="utf-8")
        verification_output = root / "verification-only-results"
        verification_command = [
            sys.executable, str(runner), "--manifest", str(verification_manifest),
            "--corpus-root", str(root), "--config", str(config), "--vee", str(vee),
            "--output-dir", str(verification_output), "--verification-only",
            "--verify-profile", "unit", "--verification-file", f"tests/local_regression.py={trusted_verification}",
        ]
        (root / "provider-ran").unlink(missing_ok=True)
        verification_result = execute(verification_command, pathlib.Path.cwd())
        verification_report_path = verification_output / "historical-verification-report-v1.json"
        assert verification_result.returncode == 0, verification_result.stdout + verification_result.stderr
        verification_report = json.loads(verification_report_path.read_text())
        assert verification_report["benchmark"] == "historical_verification"
        assert "finding_recall" not in verification_report and "matched_labels" not in verification_report
        assert verification_report["completed_cases"] == 1 and verification_report["incomplete_cases"] == 0
        verification_case = verification_report["cases"][0]
        assert verification_case["comparisons"][0]["comparison"] == "buggy_failed_fix_passed", json.dumps(verification_case, indent=2) + "\nfix stderr: " + (verification_output / verification_case["fix_runs"][0]["stderr_artifact"]["path"]).read_text(errors="replace")
        assert verification_case["comparisons"][0]["same_command"] is True
        assert not (root / "provider-ran").exists(), "verification-only must not invoke the review provider"
        schema = json.loads((pathlib.Path(__file__).resolve().parents[2] / "schemas/historical-verification-report-v1.schema.json").read_text())
        assert schema["properties"]["benchmark"]["const"] == verification_report["benchmark"]
        jsonschema.validate(verification_report, schema)
        for revision_runs in (verification_case["buggy_runs"], verification_case["fix_runs"]):
            run_record = revision_runs[0]
            assert run_record["command_digest"].startswith("sha256:")
            for stream in ("stdout", "stderr"):
                artifact = run_record[f"{stream}_artifact"]
                saved = verification_output / artifact["path"]
                assert saved.is_file() and hashlib.sha256(saved.read_bytes()).hexdigest() == artifact["digest"].removeprefix("sha256:")
        excluded_case = next(case for case in report["cases"] if case["case_id"] == "rust-excluded-by-config")
        assert excluded_case["state"] == "incomplete"
        assert excluded_case["incomplete_reason"] == "labeled_paths_not_fully_supplied_to_completed_reviewer"
        assert excluded_case["label_context_coverage"][0]["full_source_reviewer_ids"] == []
        assert excluded_case["label_context_coverage"][0]["diff_reviewer_ids"] == []
        excluded_review = json.loads((output / excluded_case["review_json_path"]).read_text())
        excluded_manifest = excluded_review["reviewer_context"][0]
        excluded_entry = next(entry for entry in excluded_manifest["files"] if entry["path"] == "src/unreviewed.rs")
        assert excluded_entry["status"] == "excluded_by_review_filter"
        location_case = next(case for case in report["cases"] if case["case_id"] == "division-by-zero-wrong-location")
        assert len(location_case["localization_candidates"]) == 1
        localization = location_case["localization_candidates"][0]
        assert localization == {
            "label_id": "division-by-zero-location",
            "finding_id": localization["finding_id"],
            "candidate_type": "wrong_line",
            "path": "src/bug.rs",
            "line": 1,
            "target_start_line": 2,
            "target_end_line": 2,
            "category": "correctness",
        }
        assert isinstance(localization["finding_id"], str)
        assert case["fix_commit"] == fix_commit and case["state"] == "complete"
        for rust_case in (case for case in report["cases"] if case["state"] == "complete"):
            verification = rust_case["verification_runs"][0]
            assert verification["profile_id"] == "unit"
            expected_state = "failed" if rust_case["case_id"] in {"division-by-zero", "division-by-zero-wrong-location"} else "passed"
            assert verification["state"] == expected_state, json.dumps(verification, indent=2)
            assert verification["snapshot_id"] != rust_case["snapshot_id"]
            assert verification["source_commit"] == rust_case["commit"]
            assert verification["verification_overlay"] == [{
                "path": "tests/local_regression.py",
                "digest": "sha256:" + hashlib.sha256(trusted_verification.read_bytes()).hexdigest(),
                "size_bytes": trusted_verification.stat().st_size,
            }]
            assert verification["verification_overlay_digest"].startswith("sha256:")
            assert verification["command_digest"].startswith("sha256:")
            for stream in ("stdout", "stderr"):
                artifact = verification[f"{stream}_artifact"]
                assert artifact["digest"].startswith("sha256:")
                saved_artifact = output / artifact["path"]
                assert saved_artifact.is_file() and not saved_artifact.is_symlink()
                assert saved_artifact.stat().st_size == artifact["size_bytes"]
                assert hashlib.sha256(saved_artifact.read_bytes()).hexdigest() == artifact["digest"].removeprefix("sha256:")
            comparison = rust_case["analysis_evidence_comparison"]
            if rust_case["case_id"] == "division-by-zero":
                assert comparison["ai_review"]["matched_label_ids"] == ["division-by-zero"]
                assert comparison["ai_review"]["missed_label_ids"] == []
            else:
                assert comparison["ai_review"]["matched_label_ids"] == []
                assert comparison["ai_review"]["missed_label_ids"] == ["division-by-zero-location"]
            assert comparison["trusted_verification"][0]["comparison"] == "buggy_failed_fix_passed"
            assert comparison["trusted_verification"][0]["same_command"] is True
            assert comparison["trusted_verification"][0]["same_verification_overlay"] is True
            assert "do not prove" in comparison["interpretation"]
        for fixed_case in (case for case in report["cases"] if case.get("fix_commit")):
            verification = fixed_case["fix_verification_runs"][0]
            assert verification["revision_role"] == "fix_commit"
            assert verification["state"] == "passed", json.dumps(verification, indent=2)
            assert verification["snapshot_id"] != fixed_case["snapshot_id"]
            for stream in ("stdout", "stderr"):
                artifact = verification[f"{stream}_artifact"]
                saved_artifact = output / artifact["path"]
                assert saved_artifact.is_file() and hashlib.sha256(saved_artifact.read_bytes()).hexdigest() == artifact["digest"].removeprefix("sha256:")
        unsupported_case = next(case for case in report["cases"] if case["case_id"] == "typescript-out-of-scope")
        assert unsupported_case["state"] == "out_of_scope"
        assert unsupported_case["unsupported_languages"] == ["typescript"]
        for language in ("python", "java", "ruby"):
            unsupported_case = next(case for case in report["cases"] if case["case_id"] == f"{language}-out-of-scope")
            assert unsupported_case["state"] == "out_of_scope"
            assert unsupported_case["unsupported_languages"] == [language]
        conflicting_file = root / "conflicting-source.py"
        conflicting_file.write_text("this is deliberately different from the checked-out source\n", encoding="utf-8")
        conflict_output = root / "conflict-results"
        conflict_command = list(benchmark_command)
        conflict_command[conflict_command.index("--output-dir") + 1] = str(conflict_output)
        overlay_arg = conflict_command.index("--vee")
        conflict_command[overlay_arg:overlay_arg] = [
            "--verification-file",
            f"src/bug.rs={conflicting_file}",
        ]
        conflict_result = execute(conflict_command, pathlib.Path.cwd())
        conflict_report = json.loads((conflict_output / "historical-review-report-v1.json").read_text())
        conflict_case = next(case for case in conflict_report["cases"] if case["case_id"] == "division-by-zero")
        assert conflict_result.returncode == 2
        assert conflict_case["state"] == "incomplete"
        assert conflict_case["incomplete_reason"] == "benchmark_execution_error"
        assert "verification overlay conflicts" in conflict_case["error"]
        review_path = (output / case["review_json_path"]).resolve(strict=True)
        assert review_path.is_relative_to(output.resolve())
        assert hashlib.sha256(review_path.read_bytes()).hexdigest() == case["review_json_digest"].removeprefix("sha256:")
        saved_review = json.loads(review_path.read_text(encoding="utf-8"))
        assert saved_review["reviewer_context"][0]["reviewer_id"] == "correctness"
        supplied = next(entry for entry in saved_review["reviewer_context"][0]["files"] if entry["path"] == "src/bug.rs")
        # Under the default review.context a changed file goes as a bounded
        # diff; the label counts because its lines are inside the hunks.
        assert supplied["status"] == "bounded_diff", supplied
        coverage = case["label_context_coverage"][0]
        assert coverage["full_source_reviewer_ids"] == [] and coverage["diff_reviewer_ids"] == ["correctness"], coverage
        assert supplied["artifact_digest"].startswith("sha256:")
        assert report["benchmark_config_digest"] == "sha256:" + hashlib.sha256(config.read_bytes()).hexdigest()
        assert external_config.read_text(encoding="utf-8") == "preserve me"
        assert not hook_marker.exists() and not filter_marker.exists()
        assert not (repo / ".vee/vee.sqlite").exists()
        assert not list((repo / ".git" / "worktrees").glob("*"))
        (root / "provider-ran").unlink(missing_ok=True)
        resume_result = execute([*benchmark_command, "--resume"], pathlib.Path.cwd())
        assert resume_result.returncode == 2, resume_result.stdout + resume_result.stderr
        assert not (root / "provider-ran").exists(), "resume must reuse saved reviews from the same inputs"
        resumed_report = json.loads((output / "historical-review-report-v1.json").read_text())
        assert resumed_report["matched_labels"] == 1 and resumed_report["finding_recall"] == 0.5
        resumed_case = next(item for item in resumed_report["cases"] if item["case_id"] == case["case_id"])
        assert resumed_case["resumed"] is True
        assert resumed_case["review_json_digest"] == case["review_json_digest"]
        original_instructions = trusted_instructions.read_text(encoding="utf-8")
        trusted_instructions.write_text(original_instructions + "Changed guidance.\n", encoding="utf-8")
        changed_result = execute([*benchmark_command, "--resume"], pathlib.Path.cwd())
        assert changed_result.returncode == 2, changed_result.stdout + changed_result.stderr
        assert (root / "provider-ran").exists(), "changed trusted inputs must invalidate saved reviews"
        changed_case = next(item for item in json.loads((output / "historical-review-report-v1.json").read_text())["cases"] if item["case_id"] == case["case_id"])
        assert "resumed" not in changed_case
        trusted_instructions.write_text(original_instructions, encoding="utf-8")
        runner_api = runpy.run_path(str(runner))
        try:
            runner_api["parse_trusted_files"]([f"../escaped={trusted_instructions}"])
            raise AssertionError("trusted-file path traversal was accepted")
        except ValueError:
            pass
        unsafe_target_root = root / "unsafe-overlay"
        unsafe_target_root.mkdir()
        (unsafe_target_root / "linked").symlink_to(root, target_is_directory=True)
        try:
            runner_api["install_trusted_files"](
                unsafe_target_root,
                [(PurePosixPath("linked/reviewer.md"), trusted_instructions)],
            )
            raise AssertionError("trusted-file symlink target was accepted")
        except ValueError:
            pass
        try:
            runner_api["install_verification_files"](
                unsafe_target_root,
                [(PurePosixPath("linked/regression.py"), trusted_verification)],
            )
            raise AssertionError("verification-file symlink target was accepted")
        except ValueError:
            pass
        control_manifest = root / "control-manifest.json"
        control_case = {
            "id": "fix-as-control",
            "kind": "control",
            "repository": "subject",
            "commit": fix_commit,
            "control_rationale": "The fix commit is presumed clean; the fixture provider still reports a high finding, so the gate blocks.",
            "project_license": "MIT test fixture",
        }
        control_manifest.write_text(json.dumps({
            "schema_version": 1,
            "corpus_id": "local-control-acceptance",
            "source": "synthetic local acceptance fixture",
            "cases": [control_case, json.loads(manifest.read_text())["cases"][0]],
        }), encoding="utf-8")
        control_output = root / "control-results"
        control_command = [
            sys.executable, str(runner), "--manifest", str(control_manifest),
            "--corpus-root", str(root), "--config", str(config), "--vee", str(vee),
            "--trusted-file", f"reviewer.md={trusted_instructions}",
            "--output-dir", str(control_output), "--reviewer", "correctness",
            "--scope-language", "rust",
        ]
        control_result = execute(control_command, pathlib.Path.cwd())
        assert control_result.returncode == 0, control_result.stdout + control_result.stderr
        control_report = json.loads((control_output / "historical-review-report-v1.json").read_text())
        report_schema = json.loads((pathlib.Path(__file__).resolve().parents[2] / "schemas/historical-review-report-v1.schema.json").read_text())
        jsonschema.validate(control_report, report_schema)
        corpus_schema = json.loads((pathlib.Path(__file__).resolve().parents[2] / "schemas/historical-review-corpus-v1.schema.json").read_text())
        jsonschema.validate(json.loads(control_manifest.read_text()), corpus_schema)
        assert control_report["control_cases"] == 1
        assert control_report["false_block_cases"] == 1
        assert control_report["control_findings"] == 1
        assert control_report["matched_labels"] == 1 and control_report["finding_recall"] == 1.0, "control cases do not count toward recall"
        control_item = next(item for item in control_report["cases"] if item["case_id"] == "fix-as-control")
        assert control_item["kind"] == "control" and control_item["state"] == "complete"
        assert control_item["gate_status"] == "block" and control_item["blocking_finding_count"] == 1
        assert "label_count" not in control_item and "labels_digest" not in control_item
        defect_item = next(item for item in control_report["cases"] if item["case_id"] == "division-by-zero")
        assert defect_item["kind"] == "defect"
        for invalid in (
            {**control_case, "labels": "labels.json", "labels_digest": "sha256:" + hashlib.sha256(label_bytes).hexdigest()},
            {**control_case, "fix_commit": fix_commit},
            {key: value for key, value in control_case.items() if key != "control_rationale"},
        ):
            control_manifest.write_text(json.dumps({
                "schema_version": 1, "corpus_id": "local-control-acceptance",
                "source": "synthetic local acceptance fixture", "cases": [invalid],
            }), encoding="utf-8")
            rejected = execute(control_command, pathlib.Path.cwd())
            assert rejected.returncode == 2 and "control" in rejected.stderr, rejected.stderr
        check_displayed_finding_scoring(runner_api)
        check_ghostline_regression_cases(runner_api, corpus_schema)
        check_context_cases(runner_api, corpus_schema)
        print("historical review benchmark acceptance passed: displayed findings scored as distinct valid, duplicate and false positive under the review's own gate, pinned Ghostline cases kept out of holdout, strict recall preserved, digest-recorded trusted verification overlays distinguished from source snapshots, buggy/fix verification profiles compared, conflicting overlays marked incomplete, resumed runs reuse only reviews from identical inputs, control cases count false blocks without affecting recall, wrong-location diagnostics reported, trusted instructions overlaid, and hostile config, hooks, filters, traversal, and symlink targets rejected")
    return 0


def displayed_finding(finding_id: str, path: str, line: int | None, category: str) -> dict:
    return {"id": finding_id, "fingerprint": finding_id, "path": path, "line": line, "category": category, "severity": "high"}


def check_displayed_finding_scoring(runner_api: dict) -> None:
    """Score the review's displayed findings without re-deciding quorum or the gate."""
    score = runner_api["score_displayed_findings"]
    race = {"id": "stale-copy-status", "path": "frontend/src/presentation/App.vue", "start_line": 67, "end_line": 70, "category": "concurrency", "rationale": "r"}
    # The same race reported by correctness and consistency must count once.
    findings = [
        displayed_finding("find_b", race["path"], 69, "race-condition"),
        displayed_finding("find_a", race["path"], 69, "concurrency"),
        displayed_finding("find_c", "frontend/src/presentation/App.vue", 125, "accessibility"),
    ]
    result = score([race], findings, {"concurrency": ["race-condition"]}, {"find_a"})
    assert [entry["finding_id"] for entry in result["distinct_valid_findings"]] == ["find_a"], result
    assert result["distinct_valid_findings"][0]["gate_standing"] == "blocking"
    assert [(entry["finding_id"], entry["duplicate_of_label_id"], entry["gate_standing"]) for entry in result["duplicate_findings"]] == [("find_b", "stale-copy-status", "advisory")], result
    assert [(entry["finding_id"], entry["gate_standing"]) for entry in result["false_positive_findings"]] == [("find_c", "advisory")], result
    assert result["missed_labels"] == [] and len(result["matched_labels"]) == 1
    # Duplicates and false positives stay listed as unmatched for older readers.
    assert {entry["finding_id"] for entry in result["unmatched_findings"]} == {"find_b", "find_c"}

    # A same-file, same-category report at the wrong line is a localization
    # candidate: neither valid, nor a duplicate, nor a false positive.
    gap = {"id": "fragment-assertion", "path": "backend/qodo_mcp_test.go", "start_line": 1393, "end_line": 1395, "category": "coverage-gap", "rationale": "r"}
    result = score([gap], [
        displayed_finding("find_w", gap["path"], 1380, "test-coverage"),
        displayed_finding("find_e", "backend/qodo_mcp.go", 492, "error-handling"),
    ], {"coverage-gap": ["test-coverage"]}, set())
    assert result["distinct_valid_findings"] == [] and [entry["label_id"] for entry in result["missed_labels"]] == ["fragment-assertion"]
    assert [entry["finding_id"] for entry in result["localization_candidates"]] == ["find_w"]
    assert [entry["finding_id"] for entry in result["false_positive_findings"]] == ["find_e"]
    assert result["duplicate_findings"] == []

    # On a control, every displayed finding is a false positive; its standing
    # comes from the review's own gate decision.
    control = runner_api["score_control_findings"]([
        displayed_finding("find_s", ".agents/skills/ghostline-ready-issue/scripts/dev-servers.sh", 57, "error-handling"),
        displayed_finding("find_t", ".agents/skills/ghostline-ready-issue/scripts/dev-servers.sh", 62, "correctness"),
    ], {"find_s"})
    assert [(entry["finding_id"], entry["gate_standing"]) for entry in control] == [("find_s", "blocking"), ("find_t", "advisory")]

    aggregate = runner_api["displayed_finding_totals"]([
        {"state": "complete", "kind": "defect", "distinct_valid_findings": [{"gate_standing": "blocking"}], "duplicate_findings": [{"gate_standing": "advisory"}], "false_positive_findings": [{"gate_standing": "advisory"}]},
        {"state": "complete", "kind": "control", "false_positive_findings": [{"gate_standing": "blocking"}, {"gate_standing": "advisory"}]},
        {"state": "incomplete", "kind": "defect", "false_positive_findings": [{"gate_standing": "blocking"}]},
    ])
    assert aggregate == {
        "distinct_valid_findings": 1, "blocking_valid_findings": 1,
        "duplicate_findings": 1,
        "false_positive_findings": 3, "blocking_false_positive_findings": 1,
    }, aggregate


# Each synthetic case of #174: the labeled file, and a file the defect can
# only be seen with, which the case's commit leaves unchanged.
CONTEXT_CASES = {
    "context-sql-foreign-key-deadlock": ("app/ledger.py", "migrations/001_schema.sql"),
    "context-tool-description-drift": ("handlers/search.py", "tools/definitions.py"),
    "context-merged-duplicates": ("app/search.py", "app/remote.py"),
}


def check_context_cases(runner_api: dict, corpus_schema: dict) -> None:
    """The synthetic #174 cases: a defect seen only with context the change does not touch."""
    source = pathlib.Path(__file__).resolve().parents[2] / "benchmarks/context-174"
    manifest = json.loads((source / "manifest.json").read_text(encoding="utf-8"))
    jsonschema.validate(manifest, corpus_schema)
    cases = {case["id"]: case for case in manifest["cases"]}
    assert sorted(cases) == sorted(CONTEXT_CASES), sorted(cases)
    assert all(case.get("split") == "development" and case.get("regression_only") is True for case in cases.values())
    with tempfile.TemporaryDirectory(prefix="vee-context-174-") as temporary:
        root = pathlib.Path(temporary).resolve() / "context-174"
        shutil.copytree(source, root, ignore=shutil.ignore_patterns("checkouts"))
        # The build is deterministic, so the pinned commits are rebuilt exactly.
        subprocess.run(["sh", str(root / "build.sh")], check=True, capture_output=True)
        corpus = runner_api["load_corpus"](root / "manifest.json", root)
        assert len(corpus["cases"]) == len(CONTEXT_CASES)
        for case_id, (labeled, context) in CONTEXT_CASES.items():
            case = cases[case_id]
            repository = root / case["repository"]
            commit = case["commit"]
            parents = git(repository, "rev-list", "--parents", "-n", "1", commit).split()
            assert len(parents) == 2, f"{case_id}: the reviewed commit must have one parent"
            changed = git(repository, "diff", "--name-only", f"{commit}^", commit).split()
            assert changed == [labeled], f"{case_id}: {changed}"
            assert git(repository, "cat-file", "-e", f"{commit}:{context}") == "", f"{case_id}: {context} missing"
            label_bytes = (root / case["labels"]).read_bytes()
            assert case["labels_digest"] == "sha256:" + hashlib.sha256(label_bytes).hexdigest(), f"{case_id}: stale labels_digest"
            hunks = git(repository, "diff", "-U0", f"{commit}^", commit)
            added: set[int] = set()
            for line in hunks.splitlines():
                if line.startswith("@@"):
                    head = line.split("+", 1)[1].split(" ", 1)[0]
                    start, _, count = head.partition(",")
                    added.update(range(int(start), int(start) + int(count or "1")))
            for label in json.loads(label_bytes)["labels"]:
                assert label["path"] == labeled, label
                lines = set(range(label["start_line"], label["end_line"] + 1))
                assert lines <= added, f"{case_id}: label {label['id']} covers lines the commit did not change"


def check_ghostline_regression_cases(runner_api: dict, corpus_schema: dict) -> None:
    """The pinned #96 cases: two expected findings and the Bash negative control."""
    corpus_root = pathlib.Path(__file__).resolve().parents[2] / "benchmarks/ghostline-96"
    manifest = json.loads((corpus_root / "manifest.json").read_text(encoding="utf-8"))
    jsonschema.validate(manifest, corpus_schema)
    cases = {case["id"]: case for case in manifest["cases"]}
    assert sorted(cases) == ["ghostline-bash-cleanup-control", "ghostline-copy-sha-stale-status", "ghostline-identifier-error-fragment-assertion"], sorted(cases)
    # These cases informed reviewer tuning for #96. They may never be held out.
    assert all(case.get("split") == "development" and case.get("regression_only") is True for case in cases.values()), "every #96 case must be a regression-only case pinned to the development split"
    assert cases["ghostline-bash-cleanup-control"]["kind"] == "control"
    expected = {
        "ghostline-copy-sha-stale-status": ("1ef065000ba893a0879ed8621e90b923a38cac9e", "06164e2271819a90e1d5e445ef91f2fb9727404a", "frontend/src/presentation/App.vue", 67, 70, "concurrency"),
        "ghostline-identifier-error-fragment-assertion": ("7c99238dd6fc9024cfc13cfc127a6f9d7eea0902", "f44bca237b91011fa816fd292b0210f8400c232c", "backend/qodo_mcp_test.go", 1393, 1395, "coverage-gap"),
    }
    for case_id, (commit, fix_commit, path, start, end, category) in expected.items():
        case = cases[case_id]
        assert case["commit"] == commit and case["fix_commit"] == fix_commit, case_id
        label_bytes = (corpus_root / case["labels"]).read_bytes()
        assert case["labels_digest"] == "sha256:" + hashlib.sha256(label_bytes).hexdigest(), f"{case_id}: stale labels_digest"
        (label,) = json.loads(label_bytes)["labels"]
        assert (label["path"], label["start_line"], label["end_line"], label["category"]) == (path, start, end, category), label
    assert cases["ghostline-bash-cleanup-control"]["commit"] == "0aded635f9593efeeb4630bcf16a8545b3fd02f0"
    # The runner accepts the three known splits and refuses an unknown one. A
    # regression-only case may only be in development: holdout, calibration or
    # a missing split is refused, so tuned cases cannot be held out by mistake.
    with tempfile.TemporaryDirectory(prefix="vee-split-") as temporary:
        root = pathlib.Path(temporary).resolve()
        subject = root / "subject"
        subject.mkdir()
        git(subject, "init", "-q")
        absent = object()
        for regression_only, split, accepted in (
            (absent, "development", True), (absent, "calibration", True), (absent, "holdout", True),
            (absent, "tuning", False), (absent, 7, False),
            (True, "development", True), (True, "holdout", False), (True, "calibration", False), (True, absent, False),
            (False, "holdout", True), ("yes", "development", False),
        ):
            case = {"id": "c", "kind": "control", "repository": "subject", "commit": "0" * 40, "control_rationale": "r"}
            if split is not absent:
                case["split"] = split
            if regression_only is not absent:
                case["regression_only"] = regression_only
            path = root / "manifest.json"
            path.write_text(json.dumps({"schema_version": 1, "corpus_id": "split-check", "source": "s", "cases": [case]}), encoding="utf-8")
            try:
                corpus = runner_api["load_corpus"](path, root)
                assert accepted, f"{case} was accepted"
                assert corpus["cases"][0][0]["split"] == split
            except ValueError as error:
                assert not accepted, f"{case} was refused: {error}"
                assert "split" in str(error) or "regression_only" in str(error), error
                if regression_only is True:
                    assert "regression_only" in str(error), error
            schema_valid = True
            try:
                jsonschema.validate({"schema_version": 1, "corpus_id": "split-check", "source": "s", "cases": [case]}, corpus_schema)
            except jsonschema.ValidationError:
                schema_valid = False
            assert schema_valid == accepted, f"schema and runner disagree on {case}"


if __name__ == "__main__":
    raise SystemExit(main())
