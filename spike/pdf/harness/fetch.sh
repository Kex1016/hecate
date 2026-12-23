#!/bin/bash
b=$1; u=$2; d=$3
curl -sL --max-time 40 --max-filesize 40000000 -A "Mozilla/5.0 (X11; Linux x86_64)" -o "$d/$b" "$u" || true
head -c 1024 "$d/$b" 2>/dev/null | grep -aq '%PDF' || rm -f "$d/$b"
