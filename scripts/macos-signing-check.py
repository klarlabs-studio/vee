#!/usr/bin/env python3
"""Check the macOS signing secrets before a final release (#135).

No final release has used the CODESIGN_* secrets yet, so the first one would
find out at the tag whether they work. This script, run by the
`macos-signing-check` workflow, finds out earlier and publishes nothing:

    macos-signing-check.py prepare --work DIR
        reads the certificate in CODESIGN_CERTIFICATE and reports its name,
        SHA-1 and expiry date, and whether CODESIGN_IDENTITY matches it; then
        imports it into a temporary keychain, signs a small test binary with
        the hardened runtime and a secure timestamp, and puts it in
        DIR/archives as an archive `notarize-macos.py` can check and notarize.
    macos-signing-check.py cleanup --work DIR
        deletes the keychain and DIR; safe to run more than once.

The certificate password reaches openssl only through the environment
(`-passin env:`), never as an argument a log or `ps` could show. `security
import` takes a passphrase only as an argument, so the certificate is first
re-encrypted in memory with a random throwaway passphrase, and that is what
`security` sees. The decoded certificate is on disk, readable only by its
owner, only while openssl or `security` reads it.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import datetime
import os
import platform
import re
import secrets
import shutil
import subprocess
import sys
import tarfile
from dataclasses import dataclass
from pathlib import Path

PASSWORD_ENV = "CODESIGN_CERTIFICATE_PASSWORD"
EXPORT_ENV = "SIGNING_CHECK_EXPORT_PASSPHRASE"
KEYCHAIN = "signing-check.keychain-db"
WARN_DAYS = 30
TEST_PROGRAM = "int main(void) { return 0; }\n"

_keychain_passwords: dict[Path, str] = {}


class SigningCheckError(Exception):
    pass


@dataclass(frozen=True)
class Certificate:
    name: str
    sha1: str
    expires: datetime.datetime


def run(args, **kwargs) -> subprocess.CompletedProcess:
    kwargs.setdefault("capture_output", True)
    kwargs.setdefault("check", False)
    return subprocess.run([str(arg) for arg in args], **kwargs)


def find_openssl() -> str:
    """OpenSSL 3 reads the .p12 files Keychain Access exports; macOS's own
    LibreSSL may not, so Homebrew's comes first."""
    for candidate in (
        os.environ.get("OPENSSL"),
        "/opt/homebrew/opt/openssl@3/bin/openssl",
        "/usr/local/opt/openssl@3/bin/openssl",
        shutil.which("openssl"),
    ):
        if candidate and Path(candidate).is_file():
            return candidate
    raise SigningCheckError("openssl is not installed")


def private_file(path: Path, content: bytes) -> Path:
    path.unlink(missing_ok=True)
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, "wb") as file:
        file.write(content)
    return path


def decode(encoded: str) -> bytes:
    try:
        return base64.b64decode("".join(encoded.split()), validate=True)
    except binascii.Error as error:
        raise SigningCheckError("CODESIGN_CERTIFICATE is not base64") from error


def open_p12(openssl: str, p12: Path, *options: str) -> bytes:
    """The .p12 as PEM, opened with the password from the environment; tries
    OpenSSL 3's legacy algorithms for an older export."""
    if not os.environ.get(PASSWORD_ENV):
        raise SigningCheckError(f"{PASSWORD_ENV} is empty")
    base = [openssl, "pkcs12", "-in", p12, "-passin", f"env:{PASSWORD_ENV}", *options]
    for extra in ([], ["-legacy"]):
        result = run([*base, *extra])
        if result.returncode == 0 and result.stdout:
            return result.stdout
    raise SigningCheckError(
        f"the certificate does not open with {PASSWORD_ENV}: a wrong password, or not a .p12 file"
    )


def parse_end_date(line: str) -> datetime.datetime:
    value = " ".join(line.split("=", 1)[1].split())
    parsed = datetime.datetime.strptime(value, "%b %d %H:%M:%S %Y GMT")
    return parsed.replace(tzinfo=datetime.timezone.utc)


def expiry_problem(expires: datetime.datetime, now: datetime.datetime) -> str | None:
    day = expires.strftime("%Y-%m-%d")
    if expires <= now:
        return f"error: the certificate expired on {day}"
    days = (expires - now).days
    if days < WARN_DAYS:
        return f"warning: the certificate expires on {day}, in {days} days"
    return None


def common_name(subject: str) -> str:
    """The CN of an RFC 2253 subject, such as `subject=CN=a\\, b,O=c`."""
    value = subject.split("=", 1)[1] if subject.startswith("subject=") else subject
    for part in re.split(r"(?<!\\),", value):
        key, _, field = part.strip().partition("=")
        if key == "CN":
            return re.sub(r"\\(.)", r"\1", field)
    raise SigningCheckError("the certificate has no common name")


def read_certificate(encoded: str, work: Path, openssl: str | None = None) -> Certificate:
    openssl = openssl or find_openssl()
    p12 = private_file(work / "certificate.p12", decode(encoded))
    try:
        pem = open_p12(openssl, p12, "-nokeys", "-clcerts")
    finally:
        p12.unlink(missing_ok=True)
    details = run(
        [openssl, "x509", "-noout", "-subject", "-nameopt", "RFC2253", "-enddate", "-fingerprint", "-sha1"],
        input=pem,
    )
    if details.returncode != 0:
        raise SigningCheckError("the .p12 holds no readable certificate")
    lines = details.stdout.decode().splitlines()
    subject = next(line for line in lines if line.startswith("subject="))
    end = next(line for line in lines if line.startswith("notAfter="))
    fingerprint = next(line for line in lines if "fingerprint=" in line.lower())
    return Certificate(
        name=common_name(subject),
        sha1=fingerprint.split("=", 1)[1].replace(":", "").strip().upper(),
        expires=parse_end_date(end),
    )


def identity_matches(identity: str, certificate: Certificate) -> bool:
    """codesign accepts the certificate's name or its SHA-1 as the identity."""
    identity = identity.strip()
    if not identity:
        return False
    if identity == certificate.name:
        return True
    return re.sub(r"[\s:]", "", identity).upper() == certificate.sha1


def search_list() -> list[str]:
    listed = run(["security", "list-keychains", "-d", "user"], text=True).stdout
    return [line.strip().strip('"') for line in listed.splitlines() if line.strip()]


def create_keychain(work: Path) -> Path:
    path = work / KEYCHAIN
    password = secrets.token_hex(24)
    for command in (
        ["security", "create-keychain", "-p", password, path],
        ["security", "set-keychain-settings", "-lut", "3600", path],
        ["security", "unlock-keychain", "-p", password, path],
        ["security", "list-keychains", "-d", "user", "-s", path, *search_list()],
    ):
        if run(command).returncode != 0:
            raise SigningCheckError(f"could not set up the temporary keychain ({command[1]})")
    _keychain_passwords[path] = password
    return path


def import_certificate(keychain: Path, encoded: str, work: Path, openssl: str) -> None:
    source = private_file(work / "certificate.p12", decode(encoded))
    reexported = work / "throwaway.p12"
    throwaway = secrets.token_hex(24)
    try:
        pem = open_p12(openssl, source, "-nodes")
        exported = run(
            [openssl, "pkcs12", "-export", "-passout", f"env:{EXPORT_ENV}",
             # Algorithms every macOS `security` imports.
             "-keypbe", "PBE-SHA1-3DES", "-certpbe", "PBE-SHA1-3DES", "-macalg", "sha1"],
            input=pem,
            env={**os.environ, EXPORT_ENV: throwaway},
        )
        del pem
        if exported.returncode != 0:
            raise SigningCheckError("could not prepare the certificate for the keychain")
        private_file(reexported, exported.stdout)
        imported = run(
            ["security", "import", reexported, "-k", keychain, "-P", throwaway,
             "-f", "pkcs12", "-T", "/usr/bin/codesign"]
        )
        if imported.returncode != 0:
            raise SigningCheckError("security could not import the certificate")
    finally:
        source.unlink(missing_ok=True)
        reexported.unlink(missing_ok=True)
    allowed = run(
        ["security", "set-key-partition-list", "-S", "apple-tool:,apple:,codesign:", "-s",
         "-k", _keychain_passwords[keychain], keychain]
    )
    if allowed.returncode != 0:
        raise SigningCheckError("could not let codesign use the key")


def identity_in_keychain(keychain: Path, sha1: str) -> tuple[bool, bool]:
    """Whether the keychain has the identity, and whether macOS calls it valid."""
    found = run(["security", "find-identity", "-p", "codesigning", keychain], text=True).stdout
    valid = run(["security", "find-identity", "-v", "-p", "codesigning", keychain], text=True).stdout
    return sha1 in found.upper(), sha1 in valid.upper()


def sign_test_binary(keychain: Path, sha1: str, work: Path) -> Path:
    source = work / "signing-check.c"
    source.write_text(TEST_PROGRAM)
    binary_dir = work / "vee-signing-check"
    binary_dir.mkdir()
    binary = binary_dir / "vee"
    if run(["cc", "-O2", "-o", binary, source]).returncode != 0:
        raise SigningCheckError("could not compile the test binary")
    signed = run(
        ["codesign", "--force", "--sign", sha1, "--options", "runtime", "--timestamp",
         "--keychain", keychain, binary],
        text=True,
    )
    if signed.returncode != 0:
        raise SigningCheckError(f"codesign failed: {signed.stderr.strip()}")
    archives = work / "archives"
    archives.mkdir()
    arch = "aarch64" if platform.machine() == "arm64" else "x86_64"
    archive = archives / f"vee-signing-check-{arch}-apple-darwin.tar.xz"
    with tarfile.open(archive, "w:xz") as tar:
        tar.add(binary, arcname="vee-signing-check/vee")
    return archive


def cleanup(work: Path) -> None:
    keychain = work / KEYCHAIN
    remaining = [path for path in search_list() if Path(path) != keychain]
    if len(remaining) != len(search_list()):
        run(["security", "list-keychains", "-d", "user", "-s", *remaining])
    if keychain.exists():
        run(["security", "delete-keychain", keychain])
    _keychain_passwords.pop(keychain, None)
    shutil.rmtree(work, ignore_errors=True)


def summary(lines: list[str]) -> None:
    for line in lines:
        print(line)
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if path:
        with open(path, "a", encoding="utf-8") as file:
            file.write("\n".join(lines) + "\n")


def prepare(work: Path) -> int:
    missing = [name for name in ("CODESIGN_CERTIFICATE", PASSWORD_ENV, "CODESIGN_IDENTITY") if not os.environ.get(name)]
    if missing:
        raise SigningCheckError("missing secrets: " + ", ".join(missing))
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    openssl = find_openssl()
    encoded = os.environ["CODESIGN_CERTIFICATE"]
    certificate = read_certificate(encoded, work, openssl)
    now = datetime.datetime.now(datetime.timezone.utc)
    matches = identity_matches(os.environ["CODESIGN_IDENTITY"], certificate)
    problem = expiry_problem(certificate.expires, now)
    summary([
        "## macOS signing check",
        "",
        f"- Certificate: {certificate.name}",
        f"- SHA-1: {certificate.sha1}",
        f"- Expires: {certificate.expires:%Y-%m-%d} ({(certificate.expires - now).days} days)",
        f"- CODESIGN_IDENTITY matches it: {'yes' if matches else 'no'}",
    ])
    failed = False
    if not certificate.name.startswith("Developer ID Application:"):
        print("::error::the certificate is not a Developer ID Application certificate")
        failed = True
    if problem:
        print(f"::{problem.split(':', 1)[0]}::{problem.split(': ', 1)[1]}")
        failed = failed or problem.startswith("error")
    if not matches:
        print("::error::CODESIGN_IDENTITY names neither this certificate nor its SHA-1; the release's codesign would not find it")
        failed = True
    if failed:
        return 1

    keychain = create_keychain(work)
    import_certificate(keychain, encoded, work, openssl)
    found, valid = identity_in_keychain(keychain, certificate.sha1)
    if not found:
        raise SigningCheckError("the imported certificate is not usable for code signing")
    archive = sign_test_binary(keychain, certificate.sha1, work)
    summary([
        f"- Valid for code signing in the keychain: {'yes' if valid else 'no (its chain may be incomplete)'}",
        f"- Signed a test binary with the hardened runtime and a secure timestamp: {archive.name}",
    ])
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("command", choices=["prepare", "cleanup"])
    parser.add_argument("--work", type=Path, required=True)
    options = parser.parse_args(argv)
    if options.command == "cleanup":
        cleanup(options.work)
        print("removed the temporary keychain and files")
        return 0
    try:
        return prepare(options.work)
    except SigningCheckError as error:
        print(f"::error::{error}")
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
