# The one-time switch from IBM VGA to Cantrip (nix/haiiro/cantrip-switch.sh).
{ pkgs }:
pkgs.runCommand "cantrip-switch" { } ''
  set -euo pipefail
  source ${../haiiro/cantrip-switch.sh}

  declare -A db
  dconf_read() { printf '%s' "''${db[$1]-}"; }
  hecate_dconf() { db[$2]=$3; }
  db[a]="'IBM VGA 8x16 12'"
  db[b]="'IBM VGA 8x16 14'"
  db[c]="'Inter 12'"
  cantrip_dconf state/dconf a b c d
  [ "''${db[a]}" = "'Cantrip 12'" ]
  [ "''${db[b]}" = "'IBM VGA 8x16 14'" ]
  [ "''${db[c]}" = "'Inter 12'" ]
  [ -z "''${db[d]-}" ]
  # Chosen again afterwards: kept.
  db[a]="'IBM VGA 8x16 12'"
  cantrip_dconf state/dconf a
  [ "''${db[a]}" = "'IBM VGA 8x16 12'" ]
  # A failed write is tried again next time.
  hecate_dconf() { return 1; }
  cantrip_dconf state/failed a
  [ ! -e state/failed ]
  # So is a failed read, and the keys that could be read are switched all the same.
  hecate_dconf() { db[$2]=$3; }
  dconf_read() { [ "$1" != a ] && printf '%s' "''${db[$1]-}"; }
  db[e]="'IBM VGA 8x16 12'"
  cantrip_dconf state/unread a e
  [ "''${db[e]}" = "'Cantrip 12'" ] && [ ! -e state/unread ]

  old='IBM VGA 8x16,12,-1,5,400,0,0,0,0,0,0,0,0,0,0,1'
  new='Cantrip,12,-1,5,400,0,0,0,0,0,0,0,0,0,0,1'
  printf '%s\n' "fixed=$old" "font=IBM VGA 8x16,14,-1,5,400,0,0,0,0,0,0,0,0,0,0,1" \
    "menuFont=Inter,12" "toolBarFont=$old" > kdeglobals
  cantrip_kdeglobals state/kde kdeglobals
  printf '%s\n' "fixed=$new" "font=IBM VGA 8x16,14,-1,5,400,0,0,0,0,0,0,0,0,0,0,1" \
    "menuFont=Inter,12" "toolBarFont=$new" | diff - kdeglobals
  echo "font=$old" > kdeglobals
  cantrip_kdeglobals state/kde kdeglobals
  [ "$(cat kdeglobals)" = "font=$old" ]

  echo "font=$old" > theirs
  ln -s theirs linked
  cantrip_kdeglobals state/linked linked
  [ -L linked ] && [ "$(cat theirs)" = "font=$old" ]

  DRY_RUN=1
  cantrip_kdeglobals state/dry theirs
  [ "$(cat theirs)" = "font=$old" ] && [ ! -e state/dry ]
  touch $out
''
