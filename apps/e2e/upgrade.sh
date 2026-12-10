#!/usr/bin/env bash
# The upgrade test: state written by release beta-1, before value notes, is
# refused by this checkout's builds and left as it is (docs/value-notes.md).
#
# 1. The images of git tag beta-1 are built from its source (not pulled: the
#    published hub image is the 15 GB production one, with the prover, and the
#    stack runs the `runtime` target), and the stack of docker-compose.yml
#    comes up on them over fresh volumes.
# 2. tests/upgrade.rs `upgrade_seed_with_beta_1` seeds it with the beta-1
#    wallet CLI (run from the beta-1 swaps image, which carries it): notes at
#    both hubs, a swap, two contracts, a bridge account, a Lightning payment
#    under way.
# 3. The hubs are stopped and started on the current image over the same
#    volumes: each exits, refusing its ledger of before value notes. They
#    start again on beta-1's image over those volumes.
# 4. `upgrade_refused_on_current` has the current wallet library refuse the
#    wallet file, and the beta-1 wallet CLI read the same balances from it.
#
# Logs go to apps/target/e2e/ as run.sh's do; LICASH_E2E_KEEP=1 keeps the
# stack up. LICASH_E2E_BUILT=1 and LICASH_E2E_BETA_BUILT=1 say the current
# and the beta-1 images are built already (loaded, in CI). Arguments go to
# the test binary.
set -euo pipefail
cd "$(dirname "$0")"
repo=$(git rev-parse --show-toplevel)
export LICASH_E2E_PROJECT="${LICASH_E2E_PROJECT:-licash-upgrade}"
logs="${LICASH_E2E_LOGS:-$PWD/../target/e2e}"
mkdir -p "$logs"
logs=$(cd "$logs" && pwd)
# The beta-1 wallet's file, and what the seed tells the verification.
export LICASH_E2E_UPGRADE_DIR="$logs/upgrade"
export LICASH_E2E_BETA_WALLET_IMAGE=licash-swaps:beta-1-e2e
export LICASH_E2E_BETA_SRC="${LICASH_E2E_BETA_SRC:-$repo/tmp/upgrade/beta-1-src}"
beta=(docker compose -p "$LICASH_E2E_PROJECT" -f docker-compose.yml -f docker-compose.beta.yml)
current=(docker compose -p "$LICASH_E2E_PROJECT" -f docker-compose.yml)

stage=beta-1
cleanup() {
    "${current[@]}" logs --no-color >"$logs/upgrade-$stage.log" 2>&1 || true
    if [[ -z "${LICASH_E2E_KEEP:-}" ]]; then
        "${current[@]}" down -v --remove-orphans >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT

start=$SECONDS
step() { echo "== $* ($((SECONDS - start)) s)"; }

# The source of the tag, which CI's shallow checkout may not have.
if ! git rev-parse -q --verify 'refs/tags/beta-1^{commit}' >/dev/null; then
    git fetch --depth 1 origin tag beta-1
fi
if [[ -z "${LICASH_E2E_BETA_BUILT:-}" ]]; then
    step "building the beta-1 images"
    rm -rf "$LICASH_E2E_BETA_SRC"
    mkdir -p "$LICASH_E2E_BETA_SRC"
    git -C "$repo" archive beta-1 | tar -x -C "$LICASH_E2E_BETA_SRC"
    "${beta[@]}" build hub1 swaps bridge
fi
if [[ -z "${LICASH_E2E_BUILT:-}" ]]; then
    step "building the current images"
    "${current[@]}" build hub1 swaps bridge
fi
# Fresh volumes and a fresh wallet: of an earlier run, nothing.
"${current[@]}" down -v --remove-orphans >/dev/null 2>&1 || true
rm -rf "$LICASH_E2E_UPGRADE_DIR"
mkdir -p "$LICASH_E2E_UPGRADE_DIR"
step "the stack on beta-1"
"${beta[@]}" up -d --no-build --wait
cargo_test=(cargo test --locked -p licash-e2e --test upgrade -- --ignored --test-threads=1 --exact --nocapture)
step "seeding it with the beta-1 wallet"
"${cargo_test[@]}" upgrade_seed_with_beta_1 "$@"

step "the current hubs on beta-1's ledgers"
"${current[@]}" logs --no-color >"$logs/upgrade-beta-1.log" 2>&1 || true
stage=current
hubs=(hub1 hub2)
"${current[@]}" stop "${hubs[@]}"
"${current[@]}" up -d --no-build --no-deps "${hubs[@]}"
for hub in "${hubs[@]}"; do
    id=$("${current[@]}" ps -aq "$hub")
    for _ in $(seq 120); do
        [[ $(docker inspect -f '{{.State.Status}}' "$id") == exited ]] && break
        sleep 1
    done
    status=$(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$id")
    if [[ $status == "exited 0" || $status != exited* ]]; then
        echo "$hub on the current image: $status, not refusing beta-1's ledger" >&2
        exit 1
    fi
    if ! docker logs "$id" 2>&1 | grep -q 'a ledger of a hub before value notes, left as it is'; then
        echo "$hub on the current image exited without refusing beta-1's ledger" >&2
        exit 1
    fi
done
step "beta-1's hubs again, over the ledgers they wrote"
"${current[@]}" logs --no-color >"$logs/upgrade-current.log" 2>&1 || true
stage=beta-1-again
"${beta[@]}" up -d --no-build --no-deps --wait "${hubs[@]}"
step "the wallet of beta-1 on the current library"
"${cargo_test[@]}" upgrade_refused_on_current "$@"
step "done"
