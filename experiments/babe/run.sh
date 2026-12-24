#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
root=$(cd ../.. && pwd)
export CARGO_HOME="$root/tmp/cargo"
export CARGO_TARGET_DIR="$root/tmp/target"
export LICHEN="${LICHEN:?Set LICHEN to the absolute path of a Lichen Git clone containing 9689ec5}"
echo "Experimental fixtures: https://github.com/succinctlabs/sp1/tree/3549a2730dd752524bb56913891f15b0270cbad9/crates/verifier/tests/fixtures"
sha256sum -c <<'EOF'
706880f0f8a9490a8a53860485e6673469bc59f7e8d13917c927119ec027e86d  groth16_proof.bin
3def80b9245ecbed0f0916de69c68734817fcfa7410fb6c65187d3aa0312f41a  groth16_vk.bin
EOF
rustc -V
case "${1:-compare}" in
    verify|verify-strict)
        export LICHEN_BITCOIND="${LICHEN_BITCOIND:?Set LICHEN_BITCOIND to the absolute path of Bitcoin Core bitcoind}"
        mkdir -p "$root/tmp"
        export TMPDIR="$root/tmp"
        feature=reveal
        if [[ "$1" == verify-strict ]]; then
            echo "Strict reference: streams about 8 GB through a temporary file."
            feature=strict
        else
            echo "BLS full-curve masks and integer lift, with an isolated Bitcoin regtest."
        fi
        exec cargo test --locked --release --no-default-features --features "$feature" -- --test-threads=1 --include-ignored --nocapture
        ;;
    compare) echo "BN254 vs BLS full-curve masks and integer lift, no subgroup gates" ;;
    *) echo "Usage: $0 [compare|verify|verify-strict]" >&2; exit 2 ;;
esac
for curve in bn bls; do
    echo "$curve"
    flags=(--locked --release --no-default-features --features "$curve")
    cargo test "${flags[@]}" -- --test-threads=1 --nocapture
    cargo run "${flags[@]}"
done
