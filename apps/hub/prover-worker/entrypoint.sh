#!/usr/bin/env bash
# The hub's prover on a machine it rented (apps/hub/Dockerfile's
# prover-worker target): an SSH server as root, through which the hub runs
# each job with licash-prover-job, and nothing else.
#
#   LICASH_PROVER_SSH_KEYS  the public keys the hub logs in with, one a line;
#                           added to those the platform installed, if any
#   LICASH_PROVER_HOST_KEY  the server's ed25519 key, its OpenSSH private key
#                           file in base64, which the hub made and pins;
#                           else one made here, the hub trusting it on first
#                           use
#   LICASH_PROVER_SSH_PORT  the port it listens on, 22
#   LICASH_PROVER_IDLE_EXIT seconds after which, with no one logged in and no
#                           job run meanwhile, it exits, so that a machine
#                           its hub forgot stops (a platform bills a stopped
#                           machine's GPU no more); unset, it never does
#
# A platform that starts its own SSH server instead (its own entrypoint)
# runs licash-prover-job all the same.
set -euo pipefail
umask 077

say() { printf 'licash-hub-prover: %s\n' "$*" >&2; }

port="${LICASH_PROVER_SSH_PORT:-22}"
mkdir -p /root/.ssh /run/sshd
chmod 700 /root/.ssh
if [[ -n "${LICASH_PROVER_SSH_KEYS:-}" ]]; then
    printf '%s\n' "$LICASH_PROVER_SSH_KEYS" >>/root/.ssh/authorized_keys
fi
if [[ ! -s /root/.ssh/authorized_keys ]]; then
    say "no key to log in with (LICASH_PROVER_SSH_KEYS): nobody can"
fi

key=/etc/ssh/ssh_host_ed25519_key
if [[ -n "${LICASH_PROVER_HOST_KEY:-}" ]]; then
    base64 -d <<<"$LICASH_PROVER_HOST_KEY" >"$key"
    ssh-keygen -y -f "$key" >"$key.pub"
elif [[ ! -s "$key" ]]; then
    ssh-keygen -q -t ed25519 -N '' -f "$key"
fi
say "host key $(ssh-keygen -l -f "$key.pub")"

# SP1's executor maps its runs in /dev/shm, which a container has 64 MB of
# unless given more: a machine that cannot have more is refused by the
# hub's probe of it.
shm=$(df -Pk /dev/shm 2>/dev/null | awk 'NR == 2 { print $2 }')
if [[ -n "$shm" && "$shm" -lt 2000000 ]]; then
    mount -o remount,size=16g /dev/shm 2>/dev/null ||
        say "only ${shm} kB of /dev/shm, and it could not be grown"
fi

idle="${LICASH_PROVER_IDLE_EXIT:-}"
if [[ -n "$idle" && ! "$idle" =~ ^[1-9][0-9]*$ ]]; then
    say "LICASH_PROVER_IDLE_EXIT takes seconds, not '$idle'"
    exit 2
fi

unset LICASH_PROVER_SSH_KEYS LICASH_PROVER_HOST_KEY LICASH_PROVER_IDLE_EXIT
if [[ -z "$idle" ]]; then
    exec /usr/sbin/sshd -D -e -p "$port"
fi

# Someone logged in: a session's process, titled user@tty once
# authenticated (a scanner's connection, not authenticated, is not); or a
# job's lock held.
state="${LICASH_PROVER_JOB_STATE:-/tmp/licash-prover-job}"
busy() {
    local cmd
    for cmd in /proc/[0-9]*/cmdline; do
        # shellcheck disable=SC2015
        [[ -r $cmd ]] && [[ $(tr '\0' ' ' <"$cmd" 2>/dev/null) == sshd*@* ]] && return 0
    done
    [[ -e $state/lock ]] && ! flock -n "$state/lock" true 2>/dev/null
}

/usr/sbin/sshd -D -e -p "$port" &
sshd=$!
trap 'kill -TERM "$sshd" 2>/dev/null; wait "$sshd"; exit 143' INT TERM
last=$SECONDS
while kill -0 "$sshd" 2>/dev/null; do
    if busy; then
        last=$SECONDS
    elif ((SECONDS - last >= idle)); then
        say "no one for ${idle}s: exiting"
        kill -TERM "$sshd" 2>/dev/null || true
        wait "$sshd" || true
        exit 0
    fi
    sleep 5 &
    wait $! || true
done
wait "$sshd"
