#!/bin/sh
set -eu

core=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
out=${1:-"$core/pkg"}
version=$(sed -n 's/^wasm-bindgen = "=\([^"]*\)"$/\1/p' "$core/Cargo.toml")
if ! actual=$(wasm-bindgen --version) || [ "$actual" != "wasm-bindgen $version" ]; then
    echo "Expected wasm-bindgen CLI $version on PATH, found ${actual:-nothing}" >&2
    exit 1
fi

# The commit an exported log says it was built from (as the About page's):
# left unset where there is no git or repository, which is no failure.
if [ -z "${LICASH_REVISION:-}" ] \
    && revision=$(git -C "$core" rev-parse --short HEAD 2>/dev/null) && [ -n "$revision" ]; then
    export LICASH_REVISION="$revision"
fi

export CC_wasm32_unknown_unknown="${CC_wasm32_unknown_unknown:-clang}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-"$core/target"}"
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path "$core/Cargo.toml"
# The debugging names are 40% of the file and of no use to a person: a panic
# still says what and where. Removing them makes the download 14% smaller
# (measured). binaryen's `wasm-opt -Oz` on top shrinks the file as the
# browser reads it by 8% more, but compresses worse (+3% on the wire, and
# slower to load over a slow link): not run, so that every build is the same.
wasm-bindgen --target web --remove-name-section --remove-producers-section --out-dir "$out" \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/licash_web.wasm"
# The garbling worker's script, beside the glue it imports, where the module
# has it to run.
cp "$core/garble-worker.js" "$out/garble-worker.js"
