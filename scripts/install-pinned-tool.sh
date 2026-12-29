#!/usr/bin/env bash
# Install a tool the workflows use, at its pinned version, checked by its sha256.
#
#   scripts/install-pinned-tool.sh actionlint|cargo-llvm-cov|cargo-about|coverctl|cargo-dist
#
# It goes to ~/.cargo/bin. To update a tool, change its version and checksums
# here. The address of a download is written in this file and never given from
# outside.
#
# A script from the network is never piped into a shell: the server's answer
# would run unchecked, and a failed download would look like a failed check.
set -euo pipefail

fail() {
  if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::$1" >&2; else echo "install-pinned-tool: $1" >&2; fi
  exit 1
}

# choose <tool>: sets url, want (the archive's sha256) and program (its name in
# the archive and, without the platform, when installed).
choose() {
  local platform
  platform="$(uname -s)/$(uname -m)"
  case "$1 $platform" in
    "actionlint Linux/x86_64")
      url=https://github.com/rhysd/actionlint/releases/download/v1.7.10/actionlint_1.7.10_linux_amd64.tar.gz
      want=f4c76b71db5755a713e6055cbb0857ed07e103e028bda117817660ebadb4386f program=actionlint ;;
    "cargo-llvm-cov Linux/x86_64")
      url=https://github.com/taiki-e/cargo-llvm-cov/releases/download/v0.9.4/cargo-llvm-cov-x86_64-unknown-linux-gnu.tar.gz
      want=d01fe75620737e7319bedcee93cd3a44d312ed0c0702cff6d4ea3e1a1f98b482 program=cargo-llvm-cov ;;
    "cargo-about Linux/x86_64")
      url=https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/cargo-about-0.9.3-x86_64-unknown-linux-musl.tar.gz
      want=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4 program=cargo-about ;;
    "cargo-about Darwin/arm64")
      url=https://github.com/EmbarkStudios/cargo-about/releases/download/0.9.3/cargo-about-0.9.3-aarch64-apple-darwin.tar.gz
      want=45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349 program=cargo-about ;;
    "coverctl Linux/x86_64")
      url=https://github.com/klarlabs-studio/coverctl/releases/download/v1.22.0/coverctl-linux-amd64.tar.gz
      want=bc2a9ad4512a53a3699d2714708078de1de9eaf8dccd26fec6a3c2de96b6c8a1 program=coverctl-linux-amd64 ;;
    # The release builds on every platform. The version must be the
    # cargo-dist-version in dist-workspace.toml.
    "cargo-dist Linux/x86_64")
      url=https://github.com/axodotdev/cargo-dist/releases/download/v0.34.0/cargo-dist-x86_64-unknown-linux-gnu.tar.xz
      want=7fee44ff3ff71ed0064b32d4ec62fee6b58bd37c5887b12a86aedddc5af0c7b5 program=dist ;;
    "cargo-dist Linux/aarch64")
      url=https://github.com/axodotdev/cargo-dist/releases/download/v0.34.0/cargo-dist-aarch64-unknown-linux-gnu.tar.xz
      want=58efb33edf01342875bfd0c3ce2befa9d73075579ca1b3e5dd75b98c88f92e83 program=dist ;;
    "cargo-dist Darwin/arm64")
      url=https://github.com/axodotdev/cargo-dist/releases/download/v0.34.0/cargo-dist-aarch64-apple-darwin.tar.xz
      want=d1eec30e63eed23e5a5bd48fe96eae314799811bffca254ec1d2264638ba1890 program=dist ;;
    "cargo-dist Darwin/x86_64")
      url=https://github.com/axodotdev/cargo-dist/releases/download/v0.34.0/cargo-dist-x86_64-apple-darwin.tar.xz
      want=6aa89bb1e7c18f51ae8b148ce2fc6ab00ac46ed8173d4f2ed9afa12101218773 program=dist ;;
    "cargo-dist MINGW"*/x86_64 | "cargo-dist MSYS"*/x86_64)
      url=https://github.com/axodotdev/cargo-dist/releases/download/v0.34.0/cargo-dist-x86_64-pc-windows-msvc.zip
      want=7bb53fbc998321f77a3bbb044084a52747c8ed041cf6d6a604802aa57b9c80c6 program=dist.exe ;;
    *) fail "there is no pinned $1 for $platform" ;;
  esac
  if [ "$1" = cargo-dist ]; then
    local version
    version="$(sed -n 's/^cargo-dist-version = "\(.*\)"$/\1/p' "$(dirname "${BASH_SOURCE[0]}")/../dist-workspace.toml")"
    [[ "$url" == *"/v$version/"* ]] || fail "dist-workspace.toml asks for cargo-dist $version, and scripts/install-pinned-tool.sh pins another; update the version and its checksums there"
  fi
}

# download: puts what is at $url into $archive, which exists afterwards only
# when its checksum is $want. The options in $curl_options are for the test.
curl_options=(--proto '=https' --tlsv1.2)
download() {
  local got
  rm -f "$archive"
  # --retry-all-errors also repeats after an answer such as 503. curl waits
  # one second first and doubles that each time.
  curl "${curl_options[@]}" -fsSL --retry 5 --retry-all-errors --connect-timeout 20 -o "$archive.part" "$url" \
    || { rm -f "$archive.part"; fail "could not download $url, after 5 retries. Nothing was checked; run the job again."; }
  if command -v sha256sum > /dev/null 2>&1; then got="$(sha256sum < "$archive.part")"; else got="$(shasum -a 256 < "$archive.part")"; fi
  got="${got%% *}"
  if [ "$got" != "$want" ]; then
    rm -f "$archive.part"
    fail "$url has the checksum $got, expected $want. It was not used."
  fi
  mv "$archive.part" "$archive"
}

install_tool() {
  local work bin="$HOME/.cargo/bin" name found
  choose "$1"
  work="$(mktemp -d)"
  archive="$work/archive"
  download
  mkdir -p "$work/unpacked" "$bin"
  case "$url" in
    # Only Windows gets a zip. Its Git shell has no unzip and a tar that cannot
    # read one; the tar of Windows itself can. The relative path spares the
    # translation between the two kinds of paths.
    *.zip) (cd "$work/unpacked" && "${SYSTEMROOT:-C:\\Windows}/System32/tar.exe" -xf ../archive) ;;
    *.xz) tar -xJf "$archive" -C "$work/unpacked" ;;
    *) tar -xzf "$archive" -C "$work/unpacked" ;;
  esac
  found="$(find "$work/unpacked" -type f -name "$program" | head -n 1)"
  [ -n "$found" ] || fail "$url holds no $program"
  name="${program%-linux-amd64}"
  install -m 0755 "$found" "$bin/$name"
  rm -rf "$work"
  if [ -n "${GITHUB_PATH:-}" ]; then echo "$bin" >> "$GITHUB_PATH"; fi
  echo "installed $name from $url"
}

# The test sources this file to use its functions.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  [ "$#" = 1 ] || fail "usage: scripts/install-pinned-tool.sh actionlint|cargo-llvm-cov|cargo-about|coverctl|cargo-dist"
  install_tool "$1"
fi
