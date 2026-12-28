#!/usr/bin/env bash
# Build the GPU server that proves on BLS12-381, for development only: SP1
# has released none, so this builds `sp1-gpu-server` from the sources of
# its pull request (succinctlabs/sp1#3086, at the commit `sp1/host` pins),
# unpatched, in NVIDIA's CUDA 12.8.1 image, with no GPU needed:
#
#   sp1/build-gpu-server-bls12-381.sh <work-dir>
#
# It leaves <work-dir>/out/sp1-gpu-server (stripped), the CUDA runtime it
# links beside it (out/lib/libcudart.so.12) and out/SHA256SUMS. The host is
# then built with that server's sha256, and takes no other
# (`LICASH_SP1_BLS12_381_GPU_SERVER_SHA256`, docs/sp1.md). The hash is this
# build's alone: nvcc's kernels (`.nv_fatbin`, `__nv_relfatbin`) come out
# differently each time, the rest the same size.
#
# 15 to 25 minutes and 6 GB of memory on five cores, 6 GB of disk besides
# the image. CUDA_ARCHS names the compute capabilities of SP1's kernels: 86
# (RTX 3090, the one card a server built here has run on) and 89 (RTX
# 4090); an RTX 5090 needs 120 added, which was not tried.
set -euo pipefail
work=$(realpath -m "${1:?usage: build-gpu-server-bls12-381.sh <work-dir>}")
commit=3549a2730dd752524bb56913891f15b0270cbad9
base=nvidia/cuda:12.8.1-devel-ubuntu24.04@sha256:520292dbb4f755fd360766059e62956e9379485d9e073bbd2f6e3c20c270ed66
image=sp1-gpu-server-build:${commit:0:7}
CUDA_ARCHS=${CUDA_ARCHS:-86,89}
CPUS=${CPUS:-5}
MEMORY=${MEMORY:-14g}

mkdir -p "$work"/{out/lib,cargo,target,home,gopath,gocache,context}

if [ ! -d "$work/src/.git" ]; then
    git init -q "$work/src"
    git -C "$work/src" fetch -q --depth 1 https://github.com/succinctlabs/sp1 "$commit"
    git -C "$work/src" checkout -q FETCH_HEAD
fi
[ "$(git -C "$work/src" rev-parse HEAD)" = "$commit" ] || {
    echo "$work/src is not at $commit" >&2
    exit 1
}

# The toolchain of SP1's own release of the server: CUDA 12.8.1, Go 1.26.8,
# protoc 29.4, a stable Rust.
cat >"$work/context/Dockerfile" <<EOF
FROM $base
RUN apt-get update && apt-get install -y --no-install-recommends \\
    build-essential cmake pkg-config libssl-dev libclang-dev clang git curl unzip file ca-certificates
RUN curl -sfL -o /tmp/go.tgz https://dl.google.com/go/go1.26.8.linux-amd64.tar.gz \\
    && echo "d0f743b33e8d8945e6b1f432edd15785c70507121d6e2a723b21285eddf8b57b  /tmp/go.tgz" | sha256sum -c \\
    && tar -C /usr/local -xzf /tmp/go.tgz && rm /tmp/go.tgz
RUN curl -sfL -o /tmp/protoc.zip https://github.com/protocolbuffers/protobuf/releases/download/v29.4/protoc-29.4-linux-x86_64.zip \\
    && echo "3074ee900792fa7bf06ab56bd14af83048016cac08abf2a2ae34aaa571a9c110  /tmp/protoc.zip" | sha256sum -c \\
    && unzip -q /tmp/protoc.zip -d /usr/local && rm /tmp/protoc.zip
ENV RUSTUP_HOME=/opt/rustup RUSTUP_TOOLCHAIN=1.100.1
RUN curl -sfL https://sh.rustup.rs | CARGO_HOME=/opt/cargo sh -s -- -y --no-modify-path --profile minimal --default-toolchain 1.100.1
ENV PATH=/opt/cargo/bin:/usr/local/go/bin:/usr/local/cuda/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
EOF
docker build -t "$image" "$work/context"

cat >"$work/context/inside.sh" <<'EOF'
set -euo pipefail
cd /work/src
cargo build --locked --release -p sp1-gpu-server -j "$JOBS"
cp /work/target/release/sp1-gpu-server /work/out/sp1-gpu-server
strip /work/out/sp1-gpu-server
rm -f /work/out/lib/*
ldd /work/out/sp1-gpu-server | awk '$3 ~ "^/usr/local/cuda/" { print $1, $3 }' | while read -r name path; do
    cp -L "$path" "/work/out/lib/$name"
done
cd /work/out
sha256sum sp1-gpu-server $(find lib -type f | sort) >SHA256SUMS
[ "$(LD_LIBRARY_PATH=/work/out/lib ./sp1-gpu-server --version)" = 6.10.0 ]
EOF

docker run --rm --cpus "$CPUS" --memory "$MEMORY" \
    -v "$work:/work:z" \
    -e HOME=/work/home -e CARGO_HOME=/work/cargo -e CARGO_TARGET_DIR=/work/target \
    -e GOPATH=/work/gopath -e GOCACHE=/work/gocache -e GOFLAGS=-modcacherw \
    -e CUDA_PATH=/usr/local/cuda -e CUDA_ARCHS="$CUDA_ARCHS" -e SP1_CUDA_ENABLED=1 \
    -e JOBS="$CPUS" \
    "$image" bash /work/context/inside.sh
cat "$work/out/SHA256SUMS"
