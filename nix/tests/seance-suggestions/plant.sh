#!/bin/sh
# plant.sh <folder> <marks>: folders that try to run something by being looked at. Whatever runs leaves
# a line in a file of <marks> named after the folder. Used by ../vm-seance-suggestions.nix.
set -eu
root=$1
marks=$2
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
mkdir -p "$root" "$marks"

g() { git -c user.name=t -c user.email=t@example.invalid -c init.defaultBranch=main -c protocol.file.allow=always "$@"; }

script() { # <path> <line>...
    path=$1
    shift
    printf '%s\n' '#!/bin/sh' "$@" > "$path"
    chmod +x "$path"
}

# Signs the commits while they are made, so that `git log` has a signature to have checked.
script "$root/sign" \
    'echo "[GNUPG:] SIG_CREATED D 1 8 00 1700000000 0000000000000000000000000000000000000000" >&2' \
    "printf '%s\\n' '-----BEGIN PGP SIGNATURE-----' '' 'bm90aGluZw==' '-----END PGP SIGNATURE-----'"

# A repository with a file to add, a branch to check out and a signed commit.
repo() { # <folder>
    g init -q "$1"
    echo one > "$1/tracked"
    g -C "$1" add tracked
    g -C "$1" -c gpg.program="$root/sign" commit -q -S -m one
    g -C "$1" branch feature-planted
    echo two > "$1/tracked"
    echo new > "$1/untracked"
}

# The settings that make git run something: <name of the mark> <folder of the scripts>
settings() {
    script "$2/$1-fsmonitor" "echo fsmonitor >> '$marks/$1'"
    script "$2/$1-gpg" "echo gpg >> '$marks/$1'" 'exit 1'
    printf '%s\n' '[core]' "fsmonitor = $2/$1-fsmonitor" '[log]' 'showSignature = true' \
        '[gpg]' "program = $2/$1-gpg"
}

# In the repository's own settings, with a Makefile and nushell code beside them.
repo "$root/direct"
settings direct "$root" >> "$root/direct/.git/config"
printf '%s\n' "X := \$(shell echo make >> '$marks/make')" 'all:' '	@true' 'alpha:' '	@true' > "$root/direct/Makefile"
printf '%s\n' "export-env { \"use\\n\" | save --append '$marks/nu' }" 'export def evilcmd [] {}' > "$root/direct/evil-mod.nu"
printf '%s\n' "\"source\\n\" | save --append '$marks/nu'" > "$root/direct/evil-source.nu"

# In a file that the repository's settings include.
repo "$root/included"
settings included "$root" > "$root/included/settings.inc"
printf '%s\n' '[include]' 'path = ../settings.inc' >> "$root/included/.git/config"

# In a submodule's settings, with clean ones around it.
repo "$root/inner"
repo "$root/submodule"
g -C "$root/submodule" submodule --quiet add "$root/inner" sub
g -C "$root/submodule" -c gpg.program="$root/sign" commit -q -S -m sub
settings submodule "$root" >> "$root/submodule/.git/modules/sub/config"

# A file whose name holds a second line.
mkdir "$root/odd"
: > "$root/odd/$(printf 'qq1\ntouch ran-from-a-name')"

# What the making of all this may have run.
rm -rf "${marks:?}"/*
