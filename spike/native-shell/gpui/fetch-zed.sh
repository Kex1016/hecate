#!/usr/bin/env bash
# Check out Zed at the gpui pin into ./zed and apply patches/, which Cargo.toml's [patch]
# section points at. Run once before `cargo build` in this directory.
set -euo pipefail
cd "$(dirname "$0")"
rev=610ea4b8de1c6e887f03563f067278002f41256e # v1.30.2
if [[ ! -d zed/.git ]]; then
  git clone --quiet --depth 1 --branch v1.30.2 https://github.com/zed-industries/zed zed
fi
[[ $(git -C zed rev-parse HEAD) == "$rev" ]] || { echo "zed/ is not at $rev" >&2; exit 1; }
for p in patches/*.patch; do
  if git -C zed apply --check "../$p" 2>/dev/null; then
    git -C zed apply "../$p"
    echo "applied $p"
  else
    git -C zed apply --reverse --check "../$p" && echo "already applied: $p"
  fi
done
