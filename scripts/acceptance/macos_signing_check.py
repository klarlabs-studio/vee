#!/usr/bin/env python3
"""Check `scripts/macos-signing-check.py` and its workflow (#135).

- The certificate is read with a throwaway self-signed certificate: its
  name, SHA-1 and expiry date, and whether CODESIGN_IDENTITY matches it by
  name or by SHA-1.
- The certificate password never appears in a command's arguments.
- On macOS, the temporary keychain is gone after cleanup.
- The workflow starts only by hand, refuses any ref but main, can only read
  the repository, pins every action by SHA, and hands each secret only to
  the step that needs it.

Needs `openssl`; the keychain part runs only on macOS CI runners."""

from __future__ import annotations

import base64
import datetime
import importlib.util
import os
import platform
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
SCRIPT = ROOT / "scripts" / "macos-signing-check.py"
WORKFLOW = ROOT / ".github" / "workflows" / "macos-signing-check.yml"

NAME = "Developer ID Application: Example Org (ABCDE12345)"
PASSWORD = "correct horse battery staple 7"


def load_script():
    spec = importlib.util.spec_from_file_location("macos_signing_check", SCRIPT)
    assert spec and spec.loader
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def make_certificate(scratch: Path, openssl: str) -> str:
    """A self-signed certificate valid for 10 days, as a base64 .p12."""
    key, cert, p12 = scratch / "key.pem", scratch / "cert.pem", scratch / "cert.p12"
    subprocess.run(
        [openssl, "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "10",
         "-subj", f"/CN={NAME}", "-keyout", str(key), "-out", str(cert)],
        check=True, capture_output=True,
    )
    env = dict(os.environ, TEST_P12_PASSWORD=PASSWORD)
    subprocess.run(
        [openssl, "pkcs12", "-export", "-inkey", str(key), "-in", str(cert),
         "-passout", "env:TEST_P12_PASSWORD", "-out", str(p12)],
        check=True, capture_output=True, env=env,
    )
    return base64.b64encode(p12.read_bytes()).decode()


def check_certificate(module) -> None:
    openssl = module.find_openssl()
    with tempfile.TemporaryDirectory() as scratch_dir:
        scratch = Path(scratch_dir)
        encoded = make_certificate(scratch, openssl)
        commands: list[list[str]] = []
        real_run = module.run

        def recording_run(args, **kwargs):
            commands.append([str(arg) for arg in args])
            return real_run(args, **kwargs)

        module.run = recording_run
        try:
            work = scratch / "work"
            work.mkdir(mode=0o700)
            os.environ["CODESIGN_CERTIFICATE_PASSWORD"] = PASSWORD
            certificate = module.read_certificate(encoded, work)
        finally:
            module.run = real_run
            del os.environ["CODESIGN_CERTIFICATE_PASSWORD"]

        assert certificate.name == NAME, certificate
        assert re.fullmatch(r"[0-9A-F]{40}", certificate.sha1), certificate
        days = (certificate.expires - datetime.datetime.now(datetime.timezone.utc)).days
        assert 8 <= days <= 10, certificate.expires
        assert commands, "no openssl command ran"
        for command in commands:
            assert PASSWORD not in " ".join(command), command
        assert not list(work.glob("*.p12")), "the decoded certificate was left on disk"

        # CODESIGN_IDENTITY may be the name or the SHA-1, as codesign accepts.
        assert module.identity_matches(NAME, certificate)
        colons = ":".join(certificate.sha1[i : i + 2] for i in range(0, 40, 2))
        assert module.identity_matches(colons.lower(), certificate)
        assert module.identity_matches(f"  {certificate.sha1} ", certificate)
        assert not module.identity_matches("Developer ID Application: Other (ZZZZZ99999)", certificate)
        assert not module.identity_matches("", certificate)

        # A wrong password says so, and does not echo it.
        os.environ["CODESIGN_CERTIFICATE_PASSWORD"] = "xq-not-it-91"
        try:
            module.read_certificate(encoded, work)
        except module.SigningCheckError as error:
            assert "password" in str(error), error
            assert "xq-not-it-91" not in str(error), error
        else:
            raise AssertionError("a wrong password was accepted")
        finally:
            del os.environ["CODESIGN_CERTIFICATE_PASSWORD"]


def check_expiry(module) -> None:
    now = datetime.datetime(2026, 12, 23, tzinfo=datetime.timezone.utc)
    expires = module.parse_end_date("notAfter=Jan 10 12:00:00 2027 GMT")
    assert expires == datetime.datetime(2027, 1, 10, 12, tzinfo=datetime.timezone.utc), expires
    far = datetime.datetime(2027, 6, 1, tzinfo=datetime.timezone.utc)
    assert module.expiry_problem(far, now) is None
    soon = module.expiry_problem(datetime.datetime(2027, 1, 1, tzinfo=datetime.timezone.utc), now)
    assert soon and soon.startswith("warning"), soon
    gone = module.expiry_problem(datetime.datetime(2026, 12, 1, tzinfo=datetime.timezone.utc), now)
    assert gone and gone.startswith("error"), gone


def check_keychain_cleanup(module) -> None:
    if platform.system() != "Darwin" or not os.environ.get("CI"):
        # It changes the user's keychain search list, so only on a CI runner.
        print("skipping the keychain check: it runs on macOS CI runners only")
        return
    with tempfile.TemporaryDirectory() as scratch_dir:
        work = Path(scratch_dir) / "work"
        work.mkdir(mode=0o700)
        keychain = module.create_keychain(work)
        assert keychain.exists(), keychain
        module.cleanup(work)
        assert not keychain.exists(), keychain
        assert not work.exists(), work
        listed = subprocess.run(
            ["security", "list-keychains", "-d", "user"], capture_output=True, text=True, check=True
        ).stdout
        assert str(keychain) not in listed, listed
        module.cleanup(work)  # twice is harmless


def check_workflow() -> None:
    text = WORKFLOW.read_text()
    lines = text.splitlines()

    triggers = text.split("\non:", 1)[1].split("\npermissions:", 1)[0]
    assert triggers.strip() == "workflow_dispatch:", triggers
    permissions = text.split("\npermissions:", 1)[1].split("\n\n", 1)[0]
    assert permissions.strip() == "contents: read", permissions
    assert "write" not in text.replace("contents: read", ""), "nothing may be written"
    for word in ("upload-artifact", "gh release", "attest", "git push"):
        assert word not in text, f"the check publishes nothing, found {word!r}"

    uses = [line.split("uses:", 1)[1].strip() for line in lines if "uses:" in line]
    assert uses, "no actions"
    for action in uses:
        assert re.fullmatch(r"[\w.-]+/[\w.-]+@[0-9a-f]{40}( # .+)?", action), action
    assert "persist-credentials: false" in text

    steps = text.split("\n      - ")[1:]
    assert "refs/heads/main" in steps[0] and "exit 1" in steps[0], "the first step refuses other refs"
    assert "secrets." not in steps[0]
    secret_steps = {}
    for step in steps:
        for name in re.findall(r"secrets\.([A-Z_]+)", step):
            secret_steps.setdefault(name, []).append(step.split("\n", 1)[0])
    codesign = {"CODESIGN_CERTIFICATE", "CODESIGN_CERTIFICATE_PASSWORD", "CODESIGN_IDENTITY"}
    notary = {"APPLE_NOTARY_KEY", "APPLE_NOTARY_KEY_ID", "APPLE_NOTARY_ISSUER"}
    assert set(secret_steps) == codesign | notary, secret_steps
    for name, where in secret_steps.items():
        assert len(where) == 1, f"{name} reaches more than one step: {where}"
    assert len({secret_steps[name][0] for name in codesign}) == 1
    assert len({secret_steps[name][0] for name in notary}) == 1
    assert secret_steps["CODESIGN_CERTIFICATE"] != secret_steps["APPLE_NOTARY_KEY"]
    for step in steps:
        # Secrets reach a step through env, never on a command line.
        run = step.split("run:", 1)[1] if "run:" in step else ""
        assert "secrets." not in run, step
    cleanup = steps[-1]
    assert "if: always()" in cleanup and "cleanup" in cleanup, cleanup
    assert "secrets." not in cleanup


def main() -> int:
    module = load_script()
    check_expiry(module)
    check_certificate(module)
    check_keychain_cleanup(module)
    check_workflow()
    print("ok  macOS signing check")
    return 0


if __name__ == "__main__":
    sys.exit(main())
