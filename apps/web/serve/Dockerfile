# Build from the repository root:
#   docker build -f apps/web/serve/Dockerfile -t licash-web-serve .
FROM --platform=$BUILDPLATFORM rust:1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS wasm
WORKDIR /src
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang llvm ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add wasm32-unknown-unknown
COPY apps/web/core/Cargo.lock apps/web/core/Cargo.lock
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    version="$(awk -F '"' '/^name = "wasm-bindgen"$/ { getline; print $2; exit }' apps/web/core/Cargo.lock)" \
    && test -n "$version" \
    && cargo install --locked wasm-bindgen-cli --version "=$version"
COPY . .
# The commit exported logs say (the context has no .git): pass
# --build-arg LICASH_REVISION=<short hash>, else they say none.
ARG LICASH_REVISION
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    apps/web/core/build.sh /src/apps/web/core/pkg

FROM --platform=$BUILDPLATFORM oven/bun:1@sha256:3aa040e5445efa09d75bb428a64ba50db13e2b3ac9b6b0c7f145615f62b2ee18 AS view
WORKDIR /src/apps/ui
# build.ts asks git for the commit the About page says: none here (the
# context has no .git), so it says "unknown", but the command must exist.
RUN apt-get update \
    && apt-get install -y --no-install-recommends git \
    && rm -rf /var/lib/apt/lists/*
COPY apps/ui/package.json apps/ui/bun.lock ./
RUN bun install --frozen-lockfile
# build.ts imports csp.ts and reads the version the About page says from the
# desktop app's manifest.
COPY apps/ui/build.ts apps/ui/csp.ts apps/ui/index.html apps/ui/icon.svg apps/ui/manifest.webmanifest apps/ui/icon-192.png apps/ui/icon-512.png apps/ui/apple-touch-icon.png apps/ui/tsconfig.json ./
COPY apps/desktop/app/Cargo.toml /src/apps/desktop/app/Cargo.toml
COPY apps/ui/src ./src
COPY apps/web/serve/precompress.ts /src/apps/web/serve/precompress.ts
COPY --from=wasm /src/apps/web/core/pkg /src/apps/web/core/pkg
RUN bun run build.ts web
# The server sends a .br or .gz copy beside a file to a client that takes it:
# the wasm is a third smaller on the wire than as the server compresses it as it goes.
RUN bun run /src/apps/web/serve/precompress.ts dist/web

FROM --platform=$BUILDPLATFORM rust:1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS server
ARG TARGETPLATFORM
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/apps/target,sharing=locked \
    apps/image-build.sh licash-web-serve:licash-web-serve

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
RUN useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin licash
COPY --from=server /usr/local/bin/licash-web-serve /usr/local/bin/
COPY --from=view /src/apps/ui/dist/web/ /srv/licash-web/
USER 10001
ENV LICASH_WEB_ROOT=/srv/licash-web LICASH_WEB_LISTEN=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["licash-web-serve"]
