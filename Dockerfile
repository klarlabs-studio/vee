# Vee in a container, for CI runners.
#
#   docker build .                   builds Vee from this checkout
#   docker build --target release .  packages prebuilt binaries from
#                                    dist/<amd64|arm64>/vee (the release workflow)
#
# The image holds Vee and Git. It suits API providers; reviewers that use an
# agent CLI need that CLI installed in a derived image.

# The web UI is prebuilt in web/dist and compiled into the binary, so only Rust
# is needed to build from source.
# Pinned like CI (.github/workflows/ci.yml); move both together. The digest
# holds the content behind the tag; get a new one with
# docker buildx imagetools inspect <image:tag>.
FROM rust:1.100.1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS source-build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --bin vee

# Vee runs Git at runtime; certificates are needed for hosting and provider APIs.
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
LABEL org.opencontainers.image.authors="klarlabs-studio" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.source="https://github.com/klarlabs-studio/vee"
RUN apt-get update \
    && apt-get install --yes --no-install-recommends git ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --uid 10001 vee \
    # CI checkouts are owned by another user, and CI may run the container as
    # another user, so this is system configuration rather than the vee user's.
    && git config --system --add safe.directory '*'
COPY LICENSE THIRD-PARTY-NOTICES.txt /usr/share/doc/vee/
WORKDIR /work
ENTRYPOINT ["vee"]

FROM runtime AS release
ARG TARGETARCH
COPY dist/${TARGETARCH}/vee /usr/local/bin/vee
USER vee

FROM runtime
COPY --from=source-build /src/target/release/vee /usr/local/bin/vee
USER vee
