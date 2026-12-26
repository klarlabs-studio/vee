#!/usr/bin/env python3
"""Fix dist's generated release workflow.

dist 0.34 renders a local post-announce job with the path "$/.github/..." and
without the permissions the called workflow needs, commits the Homebrew
formula to the shared tap as its own vendor's bot, and neither enables the
hardened runtime nor notarizes macOS binaries. It also signs prereleases,
which this project ships unsigned (ADR 0078). And it installs itself with a
script piped from the network into a shell, unchecked and without a retry. Run
after `dist generate`; running it again changes nothing.
"""
from pathlib import Path
import re

WORKFLOW = Path(__file__).resolve().parent.parent / ".github/workflows/release.yml"
# A prerelease is not signed or notarized (ADR 0078).
FINAL = "!fromJson(needs.plan.outputs.val).announcement_is_prerelease"
PERMISSIONS = """    permissions:
      contents: read
      packages: write
      id-token: write
      attestations: write
"""
# A prerelease skips the Homebrew job, and without a condition GitHub then
# skips every job after it, although `announce` itself ran (#138).
CONTAINER_IF = "    if: ${{ always() && needs.plan.result == 'success' && needs.announce.result == 'success' }}\n"
CERTIFICATE = f"""      - name: Load the signing certificate
        if: ${{{{ runner.os == 'macOS' && needs.plan.outputs.publishing == 'true' && {FINAL} }}}}
        shell: bash
        env:
          CERTIFICATE: ${{{{ secrets.CODESIGN_CERTIFICATE }}}}
          PASSWORD: ${{{{ secrets.CODESIGN_CERTIFICATE_PASSWORD }}}}
          IDENTITY: ${{{{ secrets.CODESIGN_IDENTITY }}}}
        run: |
          # dist signs when these exist, even empty, so an unsigned build must not
          # have them (ADR 0078). CODESIGN_OPTIONS turns on the hardened runtime.
          if [ -z "$CERTIFICATE" ] || [ -z "$PASSWORD" ] || [ -z "$IDENTITY" ]; then
            echo "::error::a final release needs the CODESIGN_* secrets (docs/release.md)"
            exit 1
          fi
          {{
            printf 'CODESIGN_CERTIFICATE<<END_OF_VALUE\\n%s\\nEND_OF_VALUE\\n' "$CERTIFICATE"
            printf 'CODESIGN_CERTIFICATE_PASSWORD<<END_OF_VALUE\\n%s\\nEND_OF_VALUE\\n' "$PASSWORD"
            printf 'CODESIGN_IDENTITY<<END_OF_VALUE\\n%s\\nEND_OF_VALUE\\n' "$IDENTITY"
            echo 'CODESIGN_OPTIONS=runtime'
          }} >> "$GITHUB_ENV"
"""
NOTARIZE = f"""      - name: Notarize macOS binaries
        if: ${{{{ runner.os == 'macOS' && needs.plan.outputs.publishing == 'true' && {FINAL} }}}}
        env:
          APPLE_NOTARY_KEY: ${{{{ secrets.APPLE_NOTARY_KEY }}}}
          APPLE_NOTARY_KEY_ID: ${{{{ secrets.APPLE_NOTARY_KEY_ID }}}}
          APPLE_NOTARY_ISSUER: ${{{{ secrets.APPLE_NOTARY_ISSUER }}}}
        run: python3 scripts/notarize-macos.py --directory target/distrib
"""

text = WORKFLOW.read_text()
text = text.replace("uses: $/.github/workflows/container.yml", "uses: ./.github/workflows/container.yml")
job = "  custom-container:\n"
start = text.index(job)
uses = text.index("    uses: ./.github/workflows/container.yml", start)
if "    permissions:" not in text[start:uses]:
    text = text[:uses] + PERMISSIONS + text[uses:]
if CONTAINER_IF not in text:
    text = text.replace(PERMISSIONS, CONTAINER_IF + PERMISSIONS, 1)
# The tap is shared by the organization's projects; commit as the account the
# token acts for, not as dist's vendor.
text = text.replace('GITHUB_USER: "axo bot"', 'GITHUB_USER: "github-actions[bot]"')
text = text.replace(
    'GITHUB_EMAIL: "admin+bot@axo.dev"',
    'GITHUB_EMAIL: "41898282+github-actions[bot]@users.noreply.github.com"',
)
# dist does not notarize.
if "name: Notarize macOS binaries" not in text:
    attest = "      - name: Attest\n        uses: actions/attest@v4\n"
    if text.count(attest) != 1:
        raise SystemExit("could not find the Attest step of build-local-artifacts")
    text = text.replace(attest, NOTARIZE + attest)
# dist imports whatever CODESIGN_* holds, an empty value included, so for an
# unsigned build the variables must not exist. Take them out of the job's
# environment and load them in a step that runs only for a signed build.
for line in (
    "      CODESIGN_CERTIFICATE: ${{ secrets.CODESIGN_CERTIFICATE }}\n",
    "      CODESIGN_CERTIFICATE_PASSWORD: ${{ secrets.CODESIGN_CERTIFICATE_PASSWORD }}\n",
    "      CODESIGN_IDENTITY: ${{ secrets.CODESIGN_IDENTITY }}\n",
):
    text = text.replace(line, "")
if "name: Load the signing certificate" not in text:
    build = "      - name: Build artifacts\n        run: |\n          # Actually do builds"
    if text.count(build) != 1:
        raise SystemExit("could not find the Build artifacts step of build-local-artifacts")
    text = text.replace(build, CERTIFICATE + build)
if re.search(r"^      CODESIGN_", text, re.M):
    raise SystemExit("a CODESIGN_* variable is still set for the whole job")
# Install the pinned dist by its checksum, on every runner.
INSTALL = "        shell: bash\n        run: scripts/install-pinned-tool.sh cargo-dist\n"
text = re.sub(
    r"        # we specify bash to get pipefail;.*\n        # failing\. .*\n        shell: bash\n"
    r"        run: \"curl [^\n]*cargo-dist-installer\.sh \| sh\"\n",
    lambda _: INSTALL,
    text,
)
text = text.replace("        run: ${{ matrix.install_dist.run }}\n", INSTALL)
if text.count(INSTALL) != 2 or "cargo-dist-installer" in text:
    raise SystemExit("could not replace both steps that install dist")
# No runner uses a container, and they all have Rust.
text = re.sub(
    r"      - name: Install Rust non-interactively if not already installed\n(?:        .*\n)+", "", text
)
if "| sh" in text:
    raise SystemExit("a script from the network is still piped into a shell")
WORKFLOW.write_text(text)
print(f"patched {WORKFLOW}")
