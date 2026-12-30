# syntax=docker/dockerfile:1.7
#
# Arroyo, the engine of the continuous pipelines (pipelines.md D1607, D1612): one
# binary, copied into pnex-pipeline-worker-rs. Built apart because it takes most of an
# hour and changes rarely: .github/workflows/arroyo.yml publishes it.
#
# Upstream code, unmodified, at the commit of its pull request #1259 (Iggy connector).
# Built with that connector only: no file, no HTTP, no Python. Its crates turn the others
# on by default, so their manifests are edited, and the build proves the result (SEC-163).
FROM rust:1.99.1-trixie AS build
ARG ARROYO_COMMIT=4d8e5fa6a1cc884efd9a0b03eadadfaac4d02d4e
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake clang libclang-dev protobuf-compiler \
      libsasl2-dev postgresql sudo \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN git init -q . \
 && git fetch -q --depth 1 https://github.com/ArroyoSystems/arroyo "$ARROYO_COMMIT" \
 && git checkout -q FETCH_HEAD \
 && test "$(git rev-parse HEAD)" = "$ARROYO_COMMIT"
# Its web page is not shipped, but the build embeds the folder. Its build script reads
# the schema of a live database.
RUN mkdir -p webui/dist && touch webui/dist/index.html \
 && service postgresql start \
 && until sudo -u postgres pg_isready -q; do sleep 1; done \
 && sudo -u postgres psql -qc "CREATE USER arroyo WITH PASSWORD 'arroyo' SUPERUSER" \
 && sudo -u postgres createdb -O arroyo arroyo \
 && export DATABASE_URL=postgres://arroyo:arroyo@127.0.0.1:5432/arroyo \
 && for f in $(ls crates/arroyo-api/migrations/*.sql | sort -V); do \
      psql -q -v ON_ERROR_STOP=1 "$DATABASE_URL" -f "$f"; done \
 && sed -i 's#^\(arroyo-connectors = { path = "[^"]*"\) }#\1, default-features = false }#' \
      crates/arroyo/Cargo.toml crates/arroyo-api/Cargo.toml \
      crates/arroyo-planner/Cargo.toml crates/arroyo-worker/Cargo.toml \
 && test "$(grep -l '^arroyo-connectors = .*default-features = false' crates/*/Cargo.toml | wc -l)" = 4 \
 && LIBZ_SYS_STATIC=1 CARGO_NET_GIT_FETCH_WITH_CLI=true CARGO_PROFILE_RELEASE_DEBUG=false \
    CARGO_PROFILE_RELEASE_STRIP=true \
    cargo build --release --locked -p arroyo --bin arroyo --features arroyo-connectors/iggy \
 && install -D -m 0755 target/release/arroyo /out/arroyo \
 && cp LICENSE* /out/
RUN cd /tmp && for c in single_file filesystem webhook polling_http kafka; do \
      echo "CREATE TABLE t (value TEXT) WITH (connector = '$c'); SELECT value FROM t;" > q.sql; \
      timeout 60 /out/arroyo run -s "/tmp/state-$c" q.sql > said 2>&1; cat said; \
      grep -qi "unknown connector" said || exit 1; \
    done

# It must start where it will run.
FROM cgr.dev/chainguard/glibc-dynamic:latest AS check
COPY --from=build /out/arroyo /arroyo
RUN ["/arroyo", "--version"]

FROM scratch
COPY --from=check /arroyo /arroyo
COPY --from=build /out/LICENSE* /licenses/
