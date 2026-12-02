#!/usr/bin/env bash
# Lay out sp1/setup/gnark, which go.mod builds gnark from: the fork SP1's
# Groth16 FFI links (github.com/p4u/gnark, at the version and hash of
# sp1-recursion-gnark-ffi 6.10.0's go.sum), with gnark.patch applied
# (Phase 1's update, and Phase 2's initialization: its Lagrange basis and
# its sums per wire, in parallel, their output the same).
set -euo pipefail
cd "$(dirname "$0")"
module=github.com/p4u/gnark@v0.0.0-20251217225531-cd7874155e26
sum=h1:5oL3XRAaCTzz3v3PvgnUQPuFG3VMP7XAxKEUL9091AA=
info="$(go mod download -json "$module")"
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
