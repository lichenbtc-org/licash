# The hub service, with the prover of its statement (sp1/host) on x86-64.
# Build from the repository root:
#   docker build -f apps/hub/Dockerfile -t licash-hub .
# --build-arg LICASH_HUB_FEATURES=forced-disputes builds the test image of
# a hub that disputes on request (docs/hub.md).
# --platform linux/arm64 or linux/arm/v7 cross-compiles (apps/image-build.sh),
# without a prover: such a hub responds to no contested exit on a network
# with genuine proofs (see docs/hub.md).
ARG TARGETARCH

FROM --platform=$BUILDPLATFORM rust:1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS build
ARG TARGETPLATFORM
# The commit built, if told (CI): the hub names the prover image of the
# same commit for the machines it rents (--rent-image).
ARG LICASH_REVISION
# Features of a test image only, as cargo takes them: forced-disputes for
# a hub that disputes holders' claims on request (docs/hub.md, "Disputes
# on request"). None in a release.
ARG LICASH_HUB_FEATURES=
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/apps/target,sharing=locked \
    LICASH_FEATURES="${LICASH_HUB_FEATURES:+licash-hub-service/$LICASH_HUB_FEATURES}" \
    apps/image-build.sh licash-hub-service:licash-hub

# The prover (sp1/host), one build that proves on the CPU, and on a GPU
# when the container is given one (an NVIDIA driver of CUDA 12.8 or newer,
# 570 on), through SP1 6.10.0's GPU server. Everything a proof needs is in
# the image, so that the prover runs with no network: SP1's public Groth16
# setup (circuit v6.1.0), the GPU server and the CUDA runtime it links,
# each pinned by its digest, and the programs contracts open under
# (sp1/programs). The prover-worker target below copies /opt/sp1 by its
# parts: name a new one there too.
FROM rust:1-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS prover-amd64
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang libclang-dev protobuf-compiler libprotobuf-dev golang-go patch \
    && rm -rf /var/lib/apt/lists/*
# Before the sources: no change of theirs fetches these again.
# SP1's Groth16 setup, as its SDK would download it (6.2 GB, 8.4 GB
# extracted: streamed, so that the image holds it once), each file checked
# against its digest, and marked complete as the SDK marks what it
# installed. Its verifying key is the one sp1-verifier 6.10.0 holds.
# SP1_CIRCUITS names a mirror of SP1's bucket (the digests hold either way).
ARG SP1_CIRCUITS=https://sp1-circuits.s3-us-east-2.amazonaws.com
RUN set -eu; \
    dir=/opt/sp1/share/licash-sp1/groth16/v6.1.0; \
    mkdir -p "$dir"; \
    curl -sSfL "$SP1_CIRCUITS/v6.1.0-groth16.tar.gz" \
        | tar -xz -C "$dir" --no-same-owner --exclude='._*' --exclude='*.sol'; \
    cd "$dir"; \
    printf '%s\n' \
        '4388a21c687fdd5f218d7e3d13190cac4c5355818d3605fd5fb811df468ee696  groth16_vk.bin' \
        'c3760e0e3b58487f8704680d5b3ad32a9fbca9f3cb0749d69055c4f1271ca167  groth16_pk.bin' \
        'd6a66be2702206e2b1a20bebf7096142864feac9e399a309e5e6e00353264cbc  groth16_circuit.bin' \
        '1fb0b3d5f59c45b8f41973b111604aba2402db3c8e887074300ab8d164def92b  constraints.json' \
        'ee2ac8e094712a87ec3b0dc50ed39704aa90ee066ce4c5bf6160d54f04014c94  groth16_witness.json' \
        | sha256sum -c -; \
    touch .complete
# The GPU server, where licash-sp1 points the SDK (<share>/.sp1/bin): the
# one it checks the digest of (sp1/host/src/probe.rs).
ADD --checksum=sha256:20ee4b96fa6e5a2ce8a9da523ee42b75c698658ae1d4366e57b52bdd642f1bdb \
    https://github.com/succinctlabs/sp1/releases/download/v6.10.0/sp1_gpu_server_v6.10.0_x86_64.tar.gz /tmp/gpu-server.tar.gz
RUN mkdir -p /opt/sp1/share/licash-sp1/.sp1/bin \
    && tar -xzf /tmp/gpu-server.tar.gz -C /opt/sp1/share/licash-sp1/.sp1/bin sp1-gpu-server \
    && rm /tmp/gpu-server.tar.gz \
    && echo "4043fe250c471515e144f4ae722b7ea3afd9bdc257609d3bcd9fea6247f74537  /opt/sp1/share/licash-sp1/.sp1/bin/sp1-gpu-server" | sha256sum -c -
COPY --from=nvidia/cuda:12.8.1-runtime-ubuntu24.04@sha256:ebef3c171eeef0298e4eb2e4be843105edf3b8b0ac45e0b43acee358e8046867 \
    /usr/local/cuda/lib64/libcudart.so.12* /opt/sp1/lib/licash-sp1/
# licash-setup, which checks the transcript of a holder's own Groth16
# setup of SP1's circuit (docs/sp1.md, "A setup of her own"): built from
# the gnark fork SP1 links, at its pinned hash, before the other sources.
COPY sp1/setup /src/sp1/setup
RUN --mount=type=cache,id=licash-setup-go,target=/root/go/pkg/mod,sharing=locked \
    mkdir -p /opt/sp1/bin && cd /src/sp1/setup \
    && GOTOOLCHAIN=local ./prepare.sh \
    && GOTOOLCHAIN=local CGO_ENABLED=0 go build -trimpath -o /opt/sp1/bin/licash-setup . \
    && rm -rf gnark
ENV CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=true
WORKDIR /src
COPY . .
RUN --mount=type=cache,id=licash-sp1-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=licash-sp1-target,target=/src/sp1/host/target,sharing=locked \
    set -eu; \
    # Built again whatever the cached target's times: a source edited while
    # an earlier build ran is older than what that build left.
    find sp1/host/src crates/licash/src crates/licash-chain/src crates/licash-hp/src crates/licash-statement/src -name '*.rs' -exec touch {} +; \
    cargo build --locked --release --manifest-path sp1/host/Cargo.toml --features cuda; \
    share=/opt/sp1/share/licash-sp1; \
    mkdir -p /opt/sp1/bin "$share/programs"; \
    cp sp1/host/target/release/licash-sp1 /opt/sp1/bin/; \
    cp sp1/programs/*.elf "$share/programs/"; \
    cp sp1/host/bench.bin "$share/"

# No prover on ARM: SP1's GPU server is x86-64 only, and a proof on the
# CPU takes more memory (48 GB) than ARM hubs have.
FROM --platform=$BUILDPLATFORM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS prover-none
RUN mkdir -p /opt/sp1
FROM prover-none AS prover-arm64
FROM prover-none AS prover-arm
FROM prover-${TARGETARCH} AS prover

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS runtime
# Root certificates, for notifications and Esplora over HTTPS; the C++
# runtime, for SP1's GPU server; an SSH client, for the machines it rents
# to prove (--rent-key).
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libstdc++6 openssh-client \
    && rm -rf /var/lib/apt/lists/*
RUN useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin licash \
    && mkdir -p /data && chown licash /data && chmod 700 /data
COPY --from=build /usr/local/bin/licash-hub /usr/local/bin/licash-hub
USER 10001
# The GPU's compute, when the container is given one (--gpus), and the CUDA
# runtime the GPU server links.
ENV LICASH_HUB_DATA=/data LICASH_HUB_LISTEN=0.0.0.0:8338 NVIDIA_DRIVER_CAPABILITIES=compute,utility \
    LD_LIBRARY_PATH=/usr/local/lib/licash-sp1
VOLUME /data
EXPOSE 8338
# Unhealthy once the hub halts (see docs/hub.md).
HEALTHCHECK --interval=30s --timeout=5s \
    CMD ["bash", "-c", "exec 3<>/dev/tcp/127.0.0.1/${LICASH_HUB_LISTEN##*:} && printf 'GET /health HTTP/1.0\\r\\n\\r\\n' >&3 && head -n1 <&3 | grep -q ' 200 '"]
ENTRYPOINT ["licash-hub"]
CMD ["run"]

# The hub's standby (docs/hub.md, "The standby"), `--target standby`: with
# Litestream, which restores its ledger from the hub's replica at each
# start (apps/hub/standby.sh). x86-64 and arm64, as Litestream's image.
FROM runtime AS standby
COPY --from=prover /opt/sp1/ /usr/local/
COPY --from=litestream/litestream:0.5.19@sha256:d079dc4d93507f3ac8c7b6a34ede85433056002eacc463f401dc5624e7fff25c \
    /usr/local/bin/litestream /usr/local/bin/litestream
COPY --chmod=755 apps/hub/standby.sh /usr/local/bin/licash-hub-standby
# Its starts are routine (each restore): told only of its alerts.
ENV LICASH_HUB_NOTIFY_KINDS=alert,reorg
ENTRYPOINT ["licash-hub-standby"]
CMD ["run"]

# The hub's prover on a GPU it rents (docs/hub.md, "Rented provers"),
# `--target prover-worker`, x86-64 only: the prover above behind an SSH
# server (apps/hub/prover-worker), as root, through which the hub runs each
# job (licash-prover-job). Root and no Litestream nor hub: it holds no
# secret but the job it is given. What changes with SP1's release alone
# (its Groth16 setup, its GPU server, the CUDA runtime: 8 GB) is a layer
# apart from what changes with each build (the prover and the programs),
# so that a host that pulled an earlier release pulls the small one alone.
# The parts copied are the prover stage's whole /opt/sp1.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS prover-worker
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libstdc++6 openssh-server \
    && rm -rf /var/lib/apt/lists/* /etc/ssh/ssh_host_*
COPY --from=prover /opt/sp1/share/licash-sp1/groth16/ /usr/local/share/licash-sp1/groth16/
COPY --from=prover /opt/sp1/share/licash-sp1/.sp1/ /usr/local/share/licash-sp1/.sp1/
COPY --from=prover /opt/sp1/lib/ /usr/local/lib/
COPY --from=prover /opt/sp1/bin/ /usr/local/bin/
COPY --from=prover /opt/sp1/share/licash-sp1/programs/ /usr/local/share/licash-sp1/programs/
COPY --from=prover /opt/sp1/share/licash-sp1/bench.bin /usr/local/share/licash-sp1/
COPY apps/hub/prover-worker/sshd.conf /etc/ssh/sshd_config.d/licash.conf
COPY --chmod=755 apps/hub/prover-worker/entrypoint.sh /usr/local/bin/licash-hub-prover
COPY --chmod=755 apps/hub/prover-worker/job.sh /usr/local/bin/licash-prover-job
# The GPU's compute and nvidia-smi (which the prover lists the GPU with),
# and the CUDA runtime the GPU server links.
ENV NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=compute,utility \
    LD_LIBRARY_PATH=/usr/local/lib/licash-sp1
EXPOSE 22
ENTRYPOINT ["licash-hub-prover"]

FROM runtime AS production
COPY --from=prover /opt/sp1/ /usr/local/
