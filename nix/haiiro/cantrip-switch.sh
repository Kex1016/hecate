# Installs from before Cantrip still name IBM VGA 8x16 where hecate wrote it. Each function
# switches a value only while it is exactly what hecate wrote, and only once: its marker keeps a
# later choice of that same font. Sourced by the Home Manager activation and by
# nix/tests/cantrip-switch.nix.

# cantrip_dconf <marker> <key>...
# The caller gives dconf_read <key> and hecate_dconf <args>...
cantrip_dconf() {
  local marker=$1 key value failed=
  shift
  if [ -e "$marker" ] || [[ -v DRY_RUN ]]; then return 0; fi
  for key in "$@"; do
    # A key without a value reads as nothing and succeeds; a failed read is tried again next time.
    if ! value=$(dconf_read "$key" 2>/dev/null); then
      failed=1
    elif [ "$value" = "'IBM VGA 8x16 12'" ]; then
      hecate_dconf write "$key" "'Cantrip 12'" || failed=1
    fi
  done
  if [ -z "$failed" ]; then
    mkdir -p "$(dirname "$marker")"
    touch "$marker"
  fi
}

# cantrip_kdeglobals <marker> <kdeglobals>
# A link is somebody else's file and is left alone.
cantrip_kdeglobals() {
  local marker=$1 file=$2
  if [ -e "$marker" ] || [[ -v DRY_RUN ]]; then return 0; fi
  if [ -f "$file" ] && [ ! -L "$file" ]; then
    sed -i -E 's/^(fixed|font|menuFont|smallestReadableFont|toolBarFont)=IBM VGA 8x16,12,-1,5,400,0,0,0,0,0,0,0,0,0,0,1$/\1=Cantrip,12,-1,5,400,0,0,0,0,0,0,0,0,0,0,1/' "$file" || return 0
  fi
  mkdir -p "$(dirname "$marker")"
  touch "$marker"
}
