# ADR 0078: Prereleases are not signed

- **Status:** Accepted
- **Date:** 2026-12-21
- **Amends:** [ADR 0039](0039-releases-signed-with-a-maintainer-key.md) and
  [ADR 0040](0040-signed-and-notarized-macos-binaries.md), for prereleases only

## Context

ADR 0040 fails every release, prereleases included, unless the macOS
binaries are signed with a Developer ID and notarized. ADR 0039 has a
maintainer sign each release. An alpha or release candidate exists to be
tried and replaced, and should not wait on Apple or on a maintainer's key.

## Decision

**A version with a prerelease suffix ships unsigned.** The release workflow
gives dist no certificate and skips notarization when dist's plan says the
announcement is a prerelease. No maintainer signature is expected on it.

**A final release is unchanged.** It is signed and notarized, and fails if
it cannot be.

## Consequences

- Checksums and GitHub's build provenance attestations cover a prerelease as
  before; they are how to check one.
- macOS blocks a prerelease binary downloaded in a browser until the user
  allows it. The shell installer is not affected.
- The first final release after a run of prereleases is the first to
  exercise the signing secrets, so check them before tagging it.
