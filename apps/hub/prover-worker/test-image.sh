#!/usr/bin/env bash
# The hub's rented prover's image (apps/hub/Dockerfile, --target
# prover-worker) as a hub reaches it: started with the hub's key and a host
# key the hub made, logged into with that host key pinned, and a probe run
# through licash-prover-job, its report returned in the job's tar: the
# programs installed and SP1's Groth16 setup whole. No host key baked into
# the image. Needs Docker and an SSH client; no GPU (it probes the CPU).
#
#   apps/hub/prover-worker/test-image.sh <image>
set -euo pipefail
image="${1:?the image to test}"
root="$(cd "$(dirname "$0")/../../.." && pwd)"
mkdir -p "$root/tmp"
work="$(mktemp -d "$root/tmp/prover-image-test.XXXXXX")"
name="licash-prover-test-$$"
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; [[ -n "${KEEP:-}" ]] || rm -rf "$work"' EXIT

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    docker logs "$name" >&2 2>&1 || true
    exit 1
}

baked=$(docker run --rm --entrypoint sh "$image" -c 'ls /etc/ssh/ssh_host_* 2>/dev/null || true')
[[ -z "$baked" ]] || fail "host keys baked into the image: $baked"
echo "ok: no host key in the image"

ssh-keygen -q -t ed25519 -N '' -C hub -f "$work/hub"
ssh-keygen -q -t ed25519 -N '' -C host -f "$work/host"
docker run -d --name "$name" -p 127.0.0.1::22 --shm-size 2g \
    -e LICASH_PROVER_SSH_KEYS="$(cat "$work/hub.pub")" \
    -e LICASH_PROVER_HOST_KEY="$(base64 -w0 "$work/host")" \
    "$image" >/dev/null
port=$(docker port "$name" 22/tcp | head -n1 | sed 's/.*://')
printf '[127.0.0.1]:%s %s\n' "$port" "$(cut -d' ' -f1-2 "$work/host.pub")" >"$work/known_hosts"
ssh_to() {
    ssh -i "$work/hub" -p "$port" -o UserKnownHostsFile="$work/known_hosts" \
        -o StrictHostKeyChecking=yes -o BatchMode=yes -o ConnectTimeout=5 \
        -o LogLevel=ERROR root@127.0.0.1 "$@"
}
for _ in $(seq 1 30); do
    ssh_to true 2>/dev/null && break
    sleep 1
done
ssh_to true || fail "no SSH with the pinned host key"
echo "ok: SSH as root with the host key the hub made"

if ssh -i "$work/hub" -p "$port" -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no \
    -o BatchMode=yes -o PubkeyAuthentication=no -o LogLevel=ERROR root@127.0.0.1 true 2>/dev/null; then
    fail "logged in without a key"
fi
echo "ok: no login without a key"

tar -c -T /dev/null -f - | ssh_to licash-prover-job --within 600 probe >"$work/out.tar" ||
    fail "the probe job failed"
report=$(tar -x -O -f "$work/out.tar" ./stdout)
echo "probe: $report"
grep -q '"programs":\["[0-9a-f]\{64\}"' <<<"$report" || fail "no program installed"
if grep -qi 'groth16\|no programs' <<<"$report"; then
    fail "the Groth16 setup or the programs are missing"
fi
echo "ok: a probe through licash-prover-job, its programs and setup whole"

# Idle: kept while someone is logged in, gone some seconds after.
code=0
docker run --rm -e LICASH_PROVER_IDLE_EXIT=soon "$image" >/dev/null 2>&1 || code=$?
[[ $code -eq 2 ]] || fail "an idle time that is not seconds taken (exit $code)"
docker rm -f "$name" >/dev/null
docker run -d --name "$name" -p 127.0.0.1::22 --shm-size 2g \
    -e LICASH_PROVER_SSH_KEYS="$(cat "$work/hub.pub")" \
    -e LICASH_PROVER_HOST_KEY="$(base64 -w0 "$work/host")" \
    -e LICASH_PROVER_IDLE_EXIT=12 \
    "$image" >/dev/null
port=$(docker port "$name" 22/tcp | head -n1 | sed 's/.*://')
printf '[127.0.0.1]:%s %s\n' "$port" "$(cut -d' ' -f1-2 "$work/host.pub")" >"$work/known_hosts"
for _ in $(seq 1 30); do
    ssh_to true 2>/dev/null && break
    sleep 1
done
ssh_to sleep 20 || fail "no session on a machine that exits when idle"
[[ $(docker inspect -f '{{.State.Running}}' "$name") == true ]] ||
    fail "exited while someone was logged in"
for _ in $(seq 1 30); do
    [[ $(docker inspect -f '{{.State.Running}}' "$name") == false ]] && break
    sleep 1
done
[[ $(docker inspect -f '{{.State.Running}} {{.State.ExitCode}}' "$name") == "false 0" ]] ||
    fail "still running, idle"
echo "ok: kept while logged in, exited once idle"
echo "all passed"
