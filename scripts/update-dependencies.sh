#!/bin/sh
# Refresh compatible Cargo lockfile versions and the remote Git hooks
# (needs cargo and prek). Review the diff and run `prek run --all-files`
# and `scripts/check clippy` before committing (clippy runs at push, not at
# commit); review manifest, CI, image, mobile and SP1 guest pins
# separately. CI's actions are pinned to commits, each with its version in
# a comment (a prek hook refuses a tag): to move one, resolve its new tag
# with `git ls-remote --tags https://github.com/OWNER/REPO` (the `^{}` line
# of an annotated tag) and replace both the commit and the comment.
set -eu

cd "$(dirname "$0")/.."
command -v cargo >/dev/null
command -v prek >/dev/null

# The SP1 guest lockfiles are inputs to the pinned proof programs.
for manifest in Cargo.toml apps/Cargo.toml apps/web/core/Cargo.toml apps/desktop/app/Cargo.toml \
    regtest/Cargo.toml sp1/host/Cargo.toml; do
    cargo update --manifest-path "$manifest"
done
prek update
git diff --stat -- Cargo.lock apps/Cargo.lock apps/web/core/Cargo.lock \
    apps/desktop/app/Cargo.lock regtest/Cargo.lock sp1/host/Cargo.lock \
    .pre-commit-config.yaml
