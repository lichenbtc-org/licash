#!/usr/bin/env bash
# One job of the hub's prover on a machine it rented (the image of
# apps/hub/Dockerfile's prover-worker target), run by the hub over SSH:
#
#   licash-prover-job [--within <seconds>] <command> [args]... <job.tar >out.tar
#   licash-prover-job stop
#
# The job's files arrive as a tar on stdin, into a directory of their own,
# where `licash-sp1 <command> [args]...` runs, its arguments relative to it
# (hp-prove input.bin . <program> --assume chain.receipt). Its stderr is
# this script's; its stdout is kept as the file `stdout`. Once it
# succeeded, the files it made there (proof.json, receipt, bench.json,
# stdout) are written to stdout as a tar, and nothing else ever is.
#
# One job at a time: a GPU proves one proof at a time (docs/hub.md). The
# lock is held by the prover and the GPU server it starts as long as either
# lives, so a job left running is never run beside.
#
# A job ends with the SSH session that ran it (the hub gone, its connection
# lost), after --within seconds, or when `stop` ends it: its process group
# (the prover and its GPU server) killed, its directory removed.
#
# Exit codes: the prover's, else 2 for a refused command, 75 when another
# job holds the machine past 30 s, 124 out of time, 129 for a session lost.
set -euo pipefail

export PATH=/usr/local/bin:/usr/bin:/bin LC_ALL=C
export LD_LIBRARY_PATH=/usr/local/lib/licash-sp1
# The prover and its GPU server do not outlive this script (sp1/host).
export LICASH_SP1_WITH_PARENT=1

state="${LICASH_PROVER_JOB_STATE:-/tmp/licash-prover-job}"
prover="${LICASH_PROVER_JOB_SP1:-licash-sp1}"
mkdir -p "$state"
chmod 700 "$state"

say() { printf 'licash-prover-job: %s\n' "$*" >&2; }

# The job running, its process group and all: the prover leads a group of
# its own (LICASH_SP1_WITH_PARENT), its GPU server in it.
kill_job() {
    local pid
    pid=$(cat -- "$state/pid" 2>/dev/null) || return 0
    [[ $pid =~ ^[0-9]+$ ]] || return 0
    kill -KILL -- "-$pid" 2>/dev/null || true
    kill -KILL -- "$pid" 2>/dev/null || true
    rm -f -- "$state/pid"
}

if [[ "${1:-}" == stop ]]; then
    kill_job
    # Its lock is free once its last process is gone.
    for _ in $(seq 1 30); do
        if flock -n "$state/lock" true; then
            rm -rf -- "$state"/job.*
            exit 0
        fi
        sleep 1
    done
    say "a job still holds the machine"
    exit 75
fi

within=
if [[ "${1:-}" == --within ]]; then
    within="${2:-}"
    [[ $within =~ ^[0-9]+$ ]] || {
        say "--within takes seconds"
        exit 2
    }
    shift 2
fi
case "${1:-}" in
probe | bench | hp-prove | chain-prove | hp-exec | chain-exec) ;;
*)
    say "usage: licash-prover-job [--within <seconds>] probe|bench|hp-prove|chain-prove|hp-exec|chain-exec [args]... | stop"
    exit 2
    ;;
esac

exec 9>>"$state/lock"
# A job ending (its session just gone: it notices within a second, then
# its GPU server exits) is waited for, not taken for one running.
if ! flock -w 30 9; then
    say "another job holds the machine"
    exit 75
fi

# The SSH session this runs in, whose end ends the job: the nearest sshd
# above it (sshd-session, or sshd before OpenSSH 9.8). Run otherwise (a
# test), its parent.
comm_of() { cat -- "/proc/$1/comm" 2>/dev/null; }
parent_of() {
    local stat
    stat=$(cat -- "/proc/$1/stat" 2>/dev/null) || return 1
    # The fields after the command's name, which may hold spaces.
    read -r _ ppid _ <<<"${stat##*) }"
    printf '%s' "$ppid"
}
session=$PPID
pid=$PPID
while [[ $pid -gt 1 ]]; do
    if [[ $(comm_of "$pid") == sshd* ]]; then
        session=$pid
        break
    fi
    pid=$(parent_of "$pid") || break
done
session_comm=$(comm_of "$session")
# Alive: there, not a zombie, and still the same program.
alive() {
    local stat
    stat=$(cat -- "/proc/$session/stat" 2>/dev/null) || return 1
    stat="${stat##*) }"
    [[ ${stat:0:1} != Z && $(comm_of "$session") == "$session_comm" ]]
}

work=$(mktemp -d "$state/job.XXXXXX")
sent="$work.sent"
made="$work.made"
cleanup() {
    kill_job
    rm -rf -- "$work" "$sent" "$made"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 143' INT TERM

tar -x -C "$work" -f - --no-same-owner
cd "$work"
find . -type f | sort >"$sent"

# The lock's descriptor (9) is the prover's too, and its GPU server's.
"$prover" "$@" >stdout &
child=$!
printf '%s\n' "$child" >"$state/pid"
started=$SECONDS
code=0
while kill -0 "$child" 2>/dev/null; do
    if ! alive; then
        say "the SSH session ended: the job is stopped"
        exit 129
    fi
    if [[ -n $within && $((SECONDS - started)) -ge $within ]]; then
        say "out of time after ${within}s: the job is stopped"
        exit 124
    fi
    sleep 1
done
wait "$child" || code=$?
rm -f -- "$state/pid"
if [[ $code -ne 0 ]]; then
    say "licash-sp1 $1 exited $code"
    exit "$code"
fi

find . -type f | sort | comm -23 - "$sent" >"$made"
tar -c -f - -T "$made"
