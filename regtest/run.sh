#!/usr/bin/env bash
# The contracts played on a throwaway Bitcoin Core regtest node: the hub
# service's ignored tests (apps/hub/tests/contracts.rs), a release build.
# Arguments go to the test binary: a test's name, --nocapture.
#
# LICASH_REGTEST_ARCHIVE names a cargo-nextest archive of those tests
# instead, as CI builds them once for its shards:
#   cargo nextest archive --release --locked --manifest-path apps/Cargo.toml \
#       -p licash-hub-service --test contracts --archive-file contracts.tar.zst
# They then run from it, each in a process of its own, one at a time, and
# arguments go to `cargo nextest run`: --partition slice:1/4, a test's name.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$root/tmp/regtest"
export TMPDIR="$root/tmp/regtest"
export LICHEN_BITCOIND="${LICHEN_BITCOIND:-$root/regtest/bitcoind-docker.sh}"

if [[ "$LICHEN_BITCOIND" == "$root/regtest/bitcoind-docker.sh" ]]; then
    image="${LICASH_BITCOIN_IMAGE:-bitcoin/bitcoin:32.1}"
    docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image"
    docker image inspect "$image" --format 'Bitcoin image: {{.Id}}'
fi
export LICASH_LITESTREAM="${LICASH_LITESTREAM:-$root/regtest/litestream-docker.sh}"
if [[ "$LICASH_LITESTREAM" == "$root/regtest/litestream-docker.sh" ]]; then
    image="${LICASH_LITESTREAM_IMAGE:-litestream/litestream:0.5.19}"
    docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image"
    docker image inspect "$image" --format 'Litestream image: {{.Id}}'
fi

cd "$root"
if [[ -n "${LICASH_REGTEST_ARCHIVE:-}" ]]; then
    # One at a time, as below: each test runs a hub's garbling on every
    # core. Every test run whatever fails, as the test binary does.
    exec cargo nextest run --archive-file "$LICASH_REGTEST_ARCHIVE" --workspace-remap "$root/apps" \
        --run-ignored only --test-threads 1 --no-fail-fast "$@"
fi
exec cargo test --release --locked --manifest-path apps/Cargo.toml \
    -p licash-hub-service --test contracts -- --ignored --test-threads=1 "$@"
