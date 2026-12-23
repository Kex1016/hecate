#!/usr/bin/env bash
# A home folder for the headless run: a project with folders, text, an image, an archive,
# a symlink, a hidden file, a script and a name clash for the conflict prompt.
#   harness/make-fixture.sh <dir>        (needs imagemagick's magick, tar, zip)
set -eu
H=$(realpath -m ${1:?dir}); rm -rf $H; mkdir -p $H/project/{docs,src} $H/{Documents,Downloads,Pictures,Music,Videos,.config,.local/share}
P=$H/project
cat > $P/README.md <<'MD'
# Tarn

A small project to show off Satchel.

- folders first, then files, sorted naturally
- `l` enters, `h` leaves, `Tab` spots
- the preview on the right is Scribe for text and Scry for media
MD
cat > $P/src/main.rs <<'RS'
fn main() {
    let names = ["tarn", "satchel", "scry"];
    for (i, name) in names.iter().enumerate() {
        println!("{i}: {name}");
    }
}
RS
printf 'buy candles\nfeed the cat\nreturn the grimoire\n' > $P/notes.txt
printf 'older notes, same name\n' > $P/docs/notes.txt
printf 'plan for the week\n' > $P/docs/plan.md
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do printf 'chapter %s\n' $i > $P/docs/chapter-$i.txt; done
printf '#!/bin/sh\necho hello\n' > $P/script.sh; chmod +x $P/script.sh
printf 'secret\n' > $P/.hidden
ln -s README.md $P/link-to-readme
magick -size 640x400 gradient:'#2a2438-#c9a86a' -fill '#e8e0f0' -draw 'circle 320,200 320,80' $P/tarn.png
(cd $P && tar czf bundle.tar.gz README.md src docs/plan.md && zip -qr spells.zip notes.txt src)
head -c 3000000 /dev/urandom > $P/blob.bin
touch -d '2026-11-02 10:00' $P/notes.txt
# F2b: templates, bookmarks Dolphin and GTK share (one remote), recent files.
mkdir -p $H/Templates $H/.config/gtk-3.0
printf '# Title\n\n' > "$H/Templates/Empty document.md"
printf '#!/bin/sh\nset -eu\n' > $H/Templates/script.sh
printf 'file://%s docs\nfile://%s pictures\nsftp://cakes@universe.local/srv/media universe\n' \
  $P/docs $H/Pictures > $H/.config/gtk-3.0/bookmarks
{
  echo '<?xml version="1.0" encoding="UTF-8"?>'
  echo '<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">'
  for f in notes.txt docs/plan.md tarn.png src/main.rs; do
    echo "  <bookmark href=\"file://$P/$f\" added=\"2026-12-12T10:00:00Z\" modified=\"2026-12-12T1$((RANDOM % 10)):00:00Z\" visited=\"2026-12-12T10:00:00Z\"/>"
  done
  echo '</xbel>'
} > $H/.local/share/recently-used.xbel
# actions of the user's own
mkdir -p $H/.config/hecate-satchel
cat > $H/.config/hecate-satchel/hecate-satchel.toml <<'TOML'
[[action]]
name = "Back up"
run = "cp %f %f.bak"

[[action]]
name = "Shrink for the web"
run = "true %f"
match = { mime = ["image/*"] }
TOML
