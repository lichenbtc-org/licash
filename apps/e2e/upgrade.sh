#!/usr/bin/env bash
# The upgrade test: state written by release beta-1 keeps working once the
# services and the wallet are replaced by this checkout's builds.
#
# 1. The images of git tag beta-1 are built from its source (not pulled: the
#    published hub image is the 15 GB production one, with the prover, and the
#    stack runs the `runtime` target), and the stack of docker-compose.yml
#    comes up on them over fresh volumes.
# 2. tests/upgrade.rs `upgrade_seed_with_beta_1` seeds it with the beta-1
#    wallet CLI (run from the beta-1 swaps image, which carries it): notes at
#    both hubs, a swap, two contracts, a bridge account, a Lightning payment
#    under way.
# 3. The services are stopped and recreated on the current images over the
#    same volumes (bitcoind, the Lightning nodes and the relay stay as they
#    are), the wallet file untouched.
# 4. `upgrade_verify_on_current` opens that wallet file with the current
#    wallet library and uses all of it: balances, a payment, the payment
#    under way, a swap, a cooperative close and a forced close of the two
#    contracts, the bridge account.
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
# Services of the stack that run Licash code, which the upgrade replaces.
services=(hub1 hub2 swaps swaps2 swaps3 bridge bridge2)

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

step "upgrading the services"
"${current[@]}" logs --no-color >"$logs/upgrade-beta-1.log" 2>&1 || true
stage=current
"${current[@]}" stop "${services[@]}"
"${current[@]}" up -d --no-build --wait
step "using it all on the current images"
"${cargo_test[@]}" upgrade_verify_on_current "$@"
step "done"
