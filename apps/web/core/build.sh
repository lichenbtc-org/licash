#!/bin/sh
set -eu

core=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
out=${1:-"$core/pkg"}
version=$(sed -n 's/^wasm-bindgen = "=\([^"]*\)"$/\1/p' "$core/Cargo.toml")
if ! actual=$(wasm-bindgen --version) || [ "$actual" != "wasm-bindgen $version" ]; then
    echo "Expected wasm-bindgen CLI $version on PATH, found ${actual:-nothing}" >&2
    exit 1
fi

export CC_wasm32_unknown_unknown="${CC_wasm32_unknown_unknown:-clang}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-"$core/target"}"
# LICASH_WEB_FEATURES: the crate's features (vaults), none by default.
cargo build --locked --release --target wasm32-unknown-unknown --manifest-path "$core/Cargo.toml" \
    ${LICASH_WEB_FEATURES:+--features "$LICASH_WEB_FEATURES"}
wasm-bindgen --target web --out-dir "$out" \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/licash_web.wasm"
if command -v wasm-opt >/dev/null 2>&1; then
    wasm-opt -Oz "$out/licash_web_bg.wasm" -o "$out/licash_web_bg.wasm"
fi
# The garbling worker's script, beside the glue it imports, where the module
# has it to run.
case ",${LICASH_WEB_FEATURES:-}," in
*,vaults,*) cp "$core/garble-worker.js" "$out/garble-worker.js" ;;
esac
