# The server, as one binary in a small image.
#
# Three stages: one that builds the web client, one that has a Rust toolchain,
# and one that has neither. What ships is the binary, its templates and fonts,
# which are compiled in, the built client it serves, and the licences under
# /licenses, and nothing else: no compiler, no source, no package manager.

FROM node:22-bookworm-slim@sha256:be979e5523c76fa4d5ca4ebd3099078f220aa47ec39c48ad5b5df9314debd6eb AS web
WORKDIR /web
# The lock file first, for the same reason as the Rust manifests below.
COPY src/apps/web/package.json src/apps/web/package-lock.json ./
RUN npm ci
COPY src/apps/web/ ./
RUN npm run build
# The client is in dist now. Only the production packages stay, so the build
# stage can list their licences (scripts/third-party-licences.pl).
RUN npm prune --omit=dev

# The toolchain the product is built and tested with. A dependency needs 1.94,
# so an older image does not fail late, it fails at the first crate. The exact
# patch, and this line is the pin (docs/upstream.toml records the same one):
# `rust-toolchain.toml` says `stable` for contributors' machines and is kept out
# of the build context (.dockerignore), because rustup would obey it over the
# image and download the day's stable in the middle of a build.
FROM rust:1.100.1-bookworm@sha256:49b7b30d7c9511319995d1d5f6ad7a1859588064d6d8cb67dac487c548d71d86 AS build
WORKDIR /src

# The build keeps what it compiled between builds, in caches the builder holds
# rather than in the image: the crates it downloaded, and the target directory.
# A laboratory that upgrades by `git pull` and `docker compose up -d --build`
# then compiles what changed, a few minutes, instead of every dependency again,
# a quarter of an hour. This file used to say the manifests were copied first
# for that reason, and then built everything in one step after copying the
# source, so every change to the source threw the dependency build away.
#
# The binary is copied out of the cached target directory inside the same step,
# because a cache is not part of any layer the next stage can copy from.
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --bin xlarge-server \
    && cp target/release/xlarge-server /usr/local/bin/xlarge-server

# The licences the image carries under /licenses: ours (LICENSE, NOTICE), every
# third-party crate, font and npm package (THIRD-PARTY-LICENSES.txt), and
# SurrealDB's Business Source License 1.1 in full (SurrealDB-BUSL-1.1.txt),
# which asks to be displayed on each copy. Made from Cargo.lock and the web
# client's production packages by the script `just third-party-licences` runs.
COPY --from=web /web/node_modules src/apps/web/node_modules
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    scripts/third-party-licences.pl /usr/share/xlarge/licenses src/apps/web \
    && cp LICENSE NOTICE /usr/share/xlarge/licenses/

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
# Certificates, because the server talks to a bucket over TLS. Nothing else is
# installed: a smaller image is a smaller thing to keep patched.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

# Not root. A server that is compromised should not also be the machine.
RUN useradd --system --create-home --uid 10001 xlarge \
    && mkdir -p /srv/xlarge/files \
    && chown xlarge:xlarge /srv/xlarge /srv/xlarge/files
# The folder files are kept in exists in the image and belongs to the server's
# user, so the volume mounted over it starts out as theirs. Without it Docker
# made the volume for root and every upload — a logo, an attachment, a
# spreadsheet — was refused `files.not_written` (found by the self-host drill).
USER xlarge
WORKDIR /srv/xlarge

COPY --from=build /usr/local/bin/xlarge-server /usr/local/bin/xlarge-server
COPY --from=web /web/dist /usr/share/xlarge/web
COPY --from=build /usr/share/xlarge/licenses/ /licenses/

ENV XLARGE_DB=ws://database:8000 \
    XLARGE_NS=yerly \
    XLARGE_FILES=/srv/xlarge/files \
    XLARGE_WEB=/usr/share/xlarge/web \
    XLARGE_LISTEN=0.0.0.0 \
    XLARGE_PORT=3001
EXPOSE 3001

# The default is to serve. `docker run ... xlarge-server admin ...` still works, which
# is how a tenant is created on a machine nobody has a shell on.
ENTRYPOINT ["xlarge-server"]
CMD ["serve"]
