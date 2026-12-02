#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
command -v cargo >/dev/null
command -v prek >/dev/null

# The SP1 guest lockfiles are inputs to the pinned proof programs.
for manifest in Cargo.toml apps/Cargo.toml regtest/Cargo.toml sp1/host/Cargo.toml; do
    cargo update --manifest-path "$manifest"
done
prek update
git diff --stat -- Cargo.lock apps/Cargo.lock regtest/Cargo.lock sp1/host/Cargo.lock .pre-commit-config.yaml
