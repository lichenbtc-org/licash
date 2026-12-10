#!/bin/sh
# Refresh compatible Cargo lockfile versions, the remote Git hooks and the
# Dockerfiles' base image digests (needs cargo, prek and docker). Review the
# diff and run `prek run --all-files` and `scripts/check clippy` before
# committing (clippy runs at push, not at commit); review manifest, CI,
# mobile and SP1 guest pins separately. A base image keeps its tag and moves
# to the digest the tag names now. CI's actions are pinned to commits, each
# with its version in a comment (a prek hook refuses a tag): to move one,
# resolve its new tag with `git ls-remote --tags https://github.com/OWNER/REPO`
# (the `^{}` line of an annotated tag) and replace both the commit and the
# comment.
set -eu

cd "$(dirname "$0")/.."
command -v cargo >/dev/null
command -v prek >/dev/null
command -v docker >/dev/null

# The SP1 guest lockfiles are inputs to the pinned proof programs.
for manifest in Cargo.toml apps/Cargo.toml apps/web/core/Cargo.toml apps/desktop/app/Cargo.toml \
    regtest/Cargo.toml sp1/host/Cargo.toml; do
    cargo update --manifest-path "$manifest"
done
prek update

# Each `FROM image:tag@sha256:...` of a Dockerfile moves to the multi-arch
# index digest its tag names now (CI builds several architectures from it).
refs=$(git ls-files | grep -E '(^|/)Dockerfile[^/]*$' | xargs grep -h -i -E '^[[:space:]]*from[[:space:]]' |
    tr -s ' \t' '\n' | grep '@sha256:' | sort -u || true)
for ref in $refs; do
    tag=${ref%@*}
    old=${ref#*@}
    new=$(docker buildx imagetools inspect "$tag" | sed -n 's/^Digest: *//p' | head -n 1)
    case $new in sha256:*) ;; *) echo "no digest for $tag" >&2; exit 1 ;; esac
    [ "$new" = "$old" ] ||
        git ls-files | grep -E '(^|/)Dockerfile[^/]*$' |
            xargs sed -i "/^[[:space:]]*[Ff][Rr][Oo][Mm][[:space:]]/s|$tag@$old|$tag@$new|g"
done

git diff --stat -- Cargo.lock apps/Cargo.lock apps/web/core/Cargo.lock \
    apps/desktop/app/Cargo.lock regtest/Cargo.lock sp1/host/Cargo.lock \
    .pre-commit-config.yaml $(git ls-files | grep -E '(^|/)Dockerfile[^/]*$')
