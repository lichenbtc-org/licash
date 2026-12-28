#!/usr/bin/env bash
# Lay out sp1/setup-bls12-381/gnark, which go.mod builds gnark from: the
# gnark SP1's Groth16 FFI links for BLS12-381 (succinctlabs/sp1#3086 at
# 3549a2730, at the version and hash of its go.sum), with gnark.patch applied
# (Phase 1's read and update, and Phase 2's initialization: its Lagrange
# basis and its sums per wire, in parallel, their output the same).
set -euo pipefail
cd "$(dirname "$0")"
module=github.com/consensys/gnark@v0.16.5
sum=h1:5usqHH6/rjb9nYvm5/97ht2F2cpC0kZXJBn7VtanyGo=
# Outside this module, whose replace would answer for the download.
info="$(cd / && go mod download -json "$module")"
src="$(sed -n 's/^\t"Dir": "\(.*\)",$/\1/p' <<<"$info")"
got="$(sed -n 's/^\t"Sum": "\(.*\)",$/\1/p' <<<"$info")"
if [ "$got" != "$sum" ] || [ ! -d "$src" ]; then
    echo "$module: $got, not $sum" >&2
    exit 1
fi
rm -rf gnark
cp -r "$src" gnark
chmod -R u+w gnark
patch -s -p1 -d gnark < gnark.patch
