#!/usr/bin/env bash
# licash-prover-job (job.sh) on this machine, with a fake prover: the files
# made returned as a tar and nothing else on stdout, a failure's code, a
# command refused, one job at a time, and a job stopped out of time, when
# its session ends and when told, its prover gone and the lock free. Needs
# bash, tar and flock. The image's own, over SSH: test-image.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../../.." && pwd)"
mkdir -p "$root/tmp"
work="$(mktemp -d "$root/tmp/prover-job-test.XXXXXX")"
trap 'kill $(jobs -p) 2>/dev/null || true; [[ -n "${KEEP:-}" ]] || rm -rf "$work"' EXIT

export LICASH_PROVER_JOB_STATE="$work/state"
export LICASH_PROVER_JOB_SP1="$work/fake-sp1"
export FAKE="$work/fake"
job="$here/job.sh"
mkdir -p "$FAKE"

# The prover: hp-prove reads its input and writes proof.json in its work
# directory; probe prints; "fail" exits 3; "sleep" proves for ever.
cat >"$LICASH_PROVER_JOB_SP1" <<'EOF'
#!/usr/bin/env bash
echo "$$" >"$FAKE/pid"
case "$1" in
hp-prove)
    [[ "$(cat "$2")" == input ]] || exit 9
    printf '{"seal":"%s"}\n' "$4" >"$3/proof.json"
    echo "proved $*"
    echo "proving" >&2
    ;;
probe) echo '{"device":"cpu"}' ;;
hp-exec) [[ "$2" == fail ]] && exit 3 ;;
chain-exec) exec sleep 300 ;;
esac
EOF
chmod +x "$LICASH_PROVER_JOB_SP1"

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}
# Exit code of the job run with the rest of the arguments, its stdout in
# $work/out.
run() {
    local code=0
    tar -c -C "$work/in" -f - . | "$job" "$@" >"$work/out" 2>"$work/err" || code=$?
    echo "$code"
}
gone() { ! kill -0 "$(cat "$FAKE/pid")" 2>/dev/null; }
free() { flock -n "$LICASH_PROVER_JOB_STATE/lock" true; }

mkdir -p "$work/in"
echo input >"$work/in/input.bin"

# Proven: what it made, as a tar, and its stdout as a file.
[[ $(run hp-prove input.bin . abcd) == 0 ]] || fail "hp-prove: $(cat "$work/err")"
listed=$(tar -t -f "$work/out" | sed 's|^\./||' | sort | tr '\n' ' ')
[[ "$listed" == "proof.json stdout " ]] || fail "hp-prove returned: $listed"
[[ $(tar -x -O -f "$work/out" ./proof.json) == '{"seal":"abcd"}' ]] || fail "proof.json"
[[ $(tar -x -O -f "$work/out" ./stdout) == "proved hp-prove input.bin . abcd" ]] || fail "stdout"
grep -q proving "$work/err" || fail "the prover's stderr is the job's"
[[ -z "$(ls "$LICASH_PROVER_JOB_STATE" | grep -v '^lock$' || true)" ]] || fail "a job's files left"
echo "ok: a proof's files returned, nothing else"

# Failed: its code, nothing on stdout.
[[ $(run hp-exec fail) == 3 ]] || fail "a failure's code"
[[ ! -s "$work/out" ]] || fail "a failure wrote to stdout"
echo "ok: a failure's code, and no output"

# Refused.
for refused in setup-install vkey "" stop-all; do
    [[ $(run $refused) == 2 ]] || fail "'$refused' not refused"
done
[[ $(run --within soon probe) == 2 ]] || fail "--within soon"
echo "ok: commands refused"

# Out of time: stopped, its prover gone and the lock free.
[[ $(run --within 1 chain-exec batch.bin) == 124 ]] || fail "out of time"
gone || fail "the prover outlived its time"
free || fail "the lock held after a job out of time"
echo "ok: a job out of time stopped"

# One at a time: busy while a job runs; stop ends it.
(tar -c -C "$work/in" -f - . | "$job" chain-exec batch.bin >/dev/null 2>&1) &
for _ in $(seq 1 50); do [[ -s "$FAKE/pid" ]] && ! gone && break; sleep 0.1; done
[[ $(run probe) == 75 ]] || fail "a second job ran beside the first"
"$job" stop 2>/dev/null || fail "stop"
gone || fail "stop left the prover"
free || fail "stop left the lock"
wait
[[ $(run probe) == 0 ]] || fail "a job after stop: $(cat "$work/err")"
echo "ok: one job at a time, and stop"

# Its session gone (the parent it ran under, killed): stopped within
# seconds.
rm -f "$FAKE/pid"
bash -c 'tar -c -C "$1" -f - . | "$2" chain-exec batch.bin >/dev/null 2>&1; true' _ "$work/in" "$job" &
session=$!
for _ in $(seq 1 50); do [[ -s "$FAKE/pid" ]] && ! gone && break; sleep 0.1; done
gone && fail "the job did not start"
kill -KILL "$session"
for _ in $(seq 1 50); do gone && free && break; sleep 0.1; done
gone || fail "the prover outlived its session"
free || fail "the lock held after its session"
echo "ok: a job stopped when its session ends"

echo "all passed"
