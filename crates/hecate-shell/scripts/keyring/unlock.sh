#!/usr/bin/env bash
# Based on https://unix.stackexchange.com/a/602935

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

# Skip if already unlocked
if "${SCRIPT_DIR}/is_unlocked.sh"; then
    exit 1
fi

# Prompt for password if not provided. Exactly as typed: blanks and backslashes count.
if [[ -z "${UNLOCK_PASSWORD}" ]]; then
    echo -n 'Login password: ' >&2
    IFS= read -rs UNLOCK_PASSWORD || exit 1
fi

# Unlock the daemon that runs: other programs hold secrets and sessions from it.
printf '%s' "${UNLOCK_PASSWORD}" | python3 -I "${SCRIPT_DIR}/control.py"
case $? in
    0) ;;
    2)
        # none there
        printf '%s' "${UNLOCK_PASSWORD}" | gnome-keyring-daemon --daemonize --login > /dev/null
        ;;
    *)
        echo 'The keyring has another password' >&2
        exit 1
        ;;
esac
unset UNLOCK_PASSWORD
echo '' >&2
