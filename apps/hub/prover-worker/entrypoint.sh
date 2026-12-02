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

unset LICASH_PROVER_SSH_KEYS LICASH_PROVER_HOST_KEY
exec /usr/sbin/sshd -D -e -p "$port"
