#!/usr/bin/env bash
# Build a guest ELF in SP1's own build image (pinned by digest, as
# `cargo prove build --docker` builds) into sp1/guests/<name>.elf and write
# its id to sp1/guests/<name>.id:
#
#   sp1/build-guest.sh chain   # first: the statement compiles its id in
#   sp1/build-guest.sh hp
#
# A statement program's id is its verifying key's hash as SP1's Groth16
# proofs bind it (`vk.bytes32()`, the contract's `Recipe::program`); the
# chain program's is its verifying key's eight words, each little-endian
# (`vk.hash_u32()`, as the chain's journal names it and the statement's
# `verify_sp1_proof` takes it).
#
# The programs contracts open under are kept by id in sp1/programs/
# (docs/sp1.md). Each is built from the commit's sources alone (not the
# checkout's changes), its dependencies fetched first and the build itself
# offline, at the same paths in the same image on every machine: rebuilt
# from the same commit, each comes out the same, id and all.
set -euo pipefail
cd "$(dirname "$0")/.."
# SP1 6.10.0's image: its succinct toolchain (rustc 1.96.0-dev, sha256
# 9b889df8…f215511) and the clang that compiles libsecp256k1's C.
image=ghcr.io/succinctlabs/sp1@sha256:9363a70004271de441e863612c7aefbbc5c36f371f111cd8abb1672fa5ea99f1
name="${1:-}"
case "$name" in
    hp) dir=hp-guest ;;
    # The chain program the statements of chained contracts verify proofs of.
    chain) dir=chain-guest ;;
    *) echo 'usage: sp1/build-guest.sh hp | chain' >&2; exit 2 ;;
esac
# The guest's sources as the commit has them: the root manifest
# (crates/licash inherits from it), the crates the guest depends on, and
# the guest.
sources=(Cargo.toml crates/licash crates/licash-chain crates/licash-hp crates/licash-statement "sp1/$dir")
if [ -n "$(git status --porcelain -- "${sources[@]}")" ]; then
    echo "uncommitted changes in the guest's sources: built without them" >&2
fi
work="$(mktemp -d)"
trap 'docker run --rm -v "$work:/w" --entrypoint "" "$image" rm -rf /w/src/target; rm -rf "$work"' EXIT
mkdir "$work/src"
git archive HEAD -- "${sources[@]}" | tar -xf - -C "$work/src"
# Its dependencies, fetched here (git ones as this machine's git config
# finds them), kept between builds.
cargo_home="${LICASH_GUEST_CARGO:-$HOME/.cache/licash-sp1/cargo}"
mkdir -p "$cargo_home/registry" "$cargo_home/git"
CARGO_HOME="$cargo_home" cargo fetch --locked --manifest-path "$work/src/sp1/$dir/Cargo.toml"
# sp1-build's flags; `getrandom_backend="custom"` makes rand_core's OsRng
# use the zkVM's randomness syscall.
flags="$(printf -- '-C\x1fpasses=lower-atomic\x1f-C\x1flink-arg=--image-base=2013265920\x1f-C\x1fpanic=abort\x1f--cfg\x1fgetrandom_backend="custom"\x1f-C\x1fllvm-args=-misched-prera-direction=bottomup\x1f-C\x1fllvm-args=-misched-postra-direction=bottomup')"
docker run --rm --network none --platform linux/amd64 \
    -v "$work/src:/root/program" \
    -v "$cargo_home/registry:/root/.cargo/registry" -v "$cargo_home/git:/root/.cargo/git" \
    -w "/root/program/sp1/$dir" \
    -e CARGO_TARGET_DIR=/root/program/target -e RUSTUP_TOOLCHAIN=succinct -e RUSTC_BOOTSTRAP=1 \
    -e CARGO_ENCODED_RUSTFLAGS="$flags" \
    --entrypoint "" "$image" sh -euc '
        export RUSTC="$(rustup which rustc)"
        cargo build --locked --offline --release --target riscv64im-succinct-zkvm-elf
    '
elf="$work/src/target/riscv64im-succinct-zkvm-elf/release/licash-$dir"
sha256sum "$elf"
mkdir -p sp1/guests
cp "$elf" "sp1/guests/$name.elf"
# `licash-sp1 vkey` prints the statement's id, then the chain's form.
ids="$(cargo run --locked --release --manifest-path sp1/host/Cargo.toml -- vkey "sp1/guests/$name.elf")"
case "$name" in
    hp) echo "$ids" | sed -n 1p > "sp1/guests/$name.id" ;;
    chain) echo "$ids" | sed -n 2p > "sp1/guests/$name.id" ;;
esac
cat "sp1/guests/$name.id"
# The statements verify proofs of the chain program by the id kept in
# sp1/hp-guest/chain.id: a chain built to another is a chain no statement
# verifies, so it is named, never silently taken.
if [ "$name" = chain ] && [ "$(cat sp1/guests/chain.id)" != "$(cat sp1/hp-guest/chain.id 2>/dev/null)" ]; then
    echo "the chain program's id is not the one in sp1/hp-guest/chain.id: a new chain, which the statements built with that id do not verify (LICASH_CHAIN_ID_UPDATE=1 takes it)" >&2
    [ "${LICASH_CHAIN_ID_UPDATE:-}" = 1 ] || exit 1
    cp sp1/guests/chain.id sp1/hp-guest/chain.id
fi
