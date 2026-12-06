#!/usr/bin/env bash
# The web wallet in a browser against the regtest stack of apps/e2e: build
# the wallet and its page, bring the stack up and ready (the test
# `prepare_the_stack_for_the_browser`), run the Playwright tests, save the stack's
# logs and remove it. LICASH_E2E_KEEP=1 keeps the stack up.
# LICASH_WEB_BUILT=1: the wasm package (apps/web/core/pkg) is built.
# The vaults' tests (tests/vaults.spec.ts, slow) are the `vaults` project,
# the others the `chromium` one; both run on the same page.
# LICASH_E2E_BUILT=1: the stack's images are built. Playwright's chromium
# is installed if missing (`bunx playwright install chromium`).
set -euo pipefail
cd "$(dirname "$0")/../../.."
root=$PWD
export LICASH_E2E_PROJECT="${LICASH_E2E_PROJECT:-licash-e2e}"
logs="${LICASH_E2E_LOGS:-$root/apps/target/e2e}"
compose=(docker compose -p "$LICASH_E2E_PROJECT" -f "$root/apps/e2e/docker-compose.yml")
cleanup() {
    mkdir -p "$logs"
    "${compose[@]}" logs --no-color >"$logs/stack.log" 2>&1 || true
    if [[ -z "${LICASH_E2E_KEEP:-}" ]]; then
        "${compose[@]}" down -v --remove-orphans >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT

if [[ -z "${LICASH_WEB_BUILT:-}" ]]; then
    apps/web/core/build.sh
fi
(cd apps/ui && bun install --frozen-lockfile --silent && bun run build.ts web)
(cd apps/web/e2e && bun install --frozen-lockfile --silent && bunx playwright install chromium)

# The stack's own script would remove the stack with its logs at its end:
# this one does, once the browser has used it.
LICASH_E2E_KEEP=1 LICASH_E2E_LOGS="$logs" apps/e2e/run.sh prepare_the_stack_for_the_browser
cd apps/web/e2e
bunx playwright test "$@"
