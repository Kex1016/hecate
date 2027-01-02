#!/usr/bin/env bash
# password.sh <file>: asks for a password on a clear screen and writes what came to <file>.
printf '\033[H\033[2J'
IFS= read -rs -p 'Password: ' word
printf %s "$word" > "$1"
echo
