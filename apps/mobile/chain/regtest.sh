#!/bin/sh
# Run the chain module's regtest tests against a throwaway Bitcoin Core.
#
#   regtest.sh [go test arguments]
#
# Core serves compact filters and listens on a loopback port Docker picks,
# so runs do not collide with each other or with anything else on the host.
set -eu

# Bitcoin Core 32.1, by digest.
IMAGE=${LICASH_BITCOIN_IMAGE:-bitcoin/bitcoin:32.1@sha256:d2454aaf2ff4ce1ebbc49f4aa05ed044c907b849a80a3f4c0ad23e488e50bbe0}

here=$(cd "$(dirname "$0")" && pwd)
name="licash-chain-$$"

"$here/upstream/materialize.sh" --check >/dev/null 2>&1 || "$here/upstream/materialize.sh"

docker run -d --rm --name "$name" -p 127.0.0.1::18444 -p 127.0.0.1::18443 "$IMAGE" \
	-regtest -listen=1 -bind=0.0.0.0:18444 -rpcbind=0.0.0.0 -rpcallowip=0.0.0.0/0 \
	-blockfilterindex=1 -peerblockfilters=1 -fallbackfee=0.0002 >/dev/null
trap 'docker rm -f "$name" >/dev/null 2>&1 || true' EXIT INT TERM

# As the user Core runs as: its RPC cookie is in that home.
cli() { docker exec -u bitcoin "$name" bitcoin-cli -regtest "$@"; }
tries=0
until cli getblockchaininfo >/dev/null 2>&1; do
	tries=$((tries + 1))
	[ "$tries" -lt 120 ] || {
		echo "regtest: Bitcoin Core did not start" >&2
		docker logs "$name" 2>&1 | tail -20 >&2
		exit 1
	}
	sleep 0.5
done
cli createwallet chain >/dev/null
cli -rpcwallet=chain generatetoaddress 101 "$(cli -rpcwallet=chain getnewaddress)" >/dev/null

p2p=$(docker port "$name" 18444/tcp | head -1)
rpc=$(docker port "$name" 18443/tcp | head -1)
cd "$here"
LICASH_BITCOIND_CONTAINER="$name" LICASH_BITCOIND_P2P="$p2p" LICASH_BITCOIND_RPC="http://$rpc" \
	go test -tags regtest -count=1 -p 1 -run '^TestRegtest' ./node/ ./mobile/ ./cmd/pin/ "$@"
