#!/usr/bin/env bash
# The media app.sh drives, made with ffmpeg and ImageMagick:
#   app-media.sh <out dir> [D0 boards dir]
# wallpapers/: 22 stills (crops of D0's ScryGallery tiles when the boards dir is given, else
#   plasma), a 4:12 video with four chapters, two sound tracks and two subtitle tracks, and a
#   FLAC; music/field/: six tagged tracks and a cover.png.
set -eu
OUT=$(realpath -m ${1:?out dir}); BOARDS=${2:-}
FF=${FFMPEG:-ffmpeg}; IM=${MAGICK:-magick}
W=$OUT/wallpapers; M=$OUT/music/field; mkdir -p $W $M
names=(aurora crescent dusk hollow moonlake pines ridge tarn)
if [[ -n $BOARDS && -f $BOARDS/ScryGallery.png ]]; then
  # The board is 2880 wide at 2x; tiles 408x230, six to a row, rows 304 apart.
  i=0
  for r in 0 1 2 3; do for c in 0 1 2 3 4 5; do
    x=$((128 + c * 443)); y=$((245 + r * 304))
    case $r in
      0) n=${names[$c]};; 1) n=$([[ $c -lt 2 ]] && echo ${names[$((c + 6))]} || echo dithered-${names[$((c - 2))]});;
      2) n=dithered-${names[$((c + 2))]};; 3) n=phone-${names[$((c + 1))]}-2;;
    esac
    [[ $r == 1 && ($c == 2 || $c == 3) ]] && { i=$((i + 1)); continue; }
    [[ $r == 3 && $c -gt 3 ]] && continue
    ext=png; [[ $n == dusk || $n == ridge || $n == phone-* ]] && ext=jpg
    $IM $BOARDS/ScryGallery.png -crop 408x230+$x+$y +repage -filter point -resize 400% $W/$n.$ext
    i=$((i + 1))
  done; done
  $IM $BOARDS/ScryAudio.png -crop 768x768+360+432 +repage $M/cover.png
else
  for n in ${names[@]}; do $IM -size 1920x1080 plasma:'#191724-#c4a7e7' $W/$n.png; done
  $IM -size 766x766 gradient:'#1f1d2e-#eb6f92' $M/cover.png
fi
# 4:12 with the board's chapters, a commentary track and two subtitle tracks.
cat > $OUT/chapters.txt <<'CH'
;FFMETADATA1
title=timelapse
[CHAPTER]
TIMEBASE=1/1
START=0
END=70
title=dusk
[CHAPTER]
TIMEBASE=1/1
START=70
END=140
title=the lake
[CHAPTER]
TIMEBASE=1/1
START=140
END=205
title=the ridge
[CHAPTER]
TIMEBASE=1/1
START=205
END=252
title=stars out
CH
printf '1\n00:00:01,000 --> 00:04:00,000\nthe lake at dusk\n' > $OUT/en.srt
printf '1\n00:00:01,000 --> 00:04:00,000\na tó alkonyatkor\n' > $OUT/hu.srt
$FF -loglevel error -y -i $OUT/en.srt $OUT/hu.ass
$FF -loglevel error -y -f lavfi -i "testsrc2=size=1280x720:rate=24:duration=252" \
  -f lavfi -i "sine=frequency=330:duration=252" -f lavfi -i "sine=frequency=550:duration=252" \
  -i $OUT/en.srt -i $OUT/hu.ass -i $OUT/chapters.txt \
  -map 0:v -map 1:a -map 2:a -map 3 -map 4 -map_metadata 5 -map_chapters 5 \
  -c:v libx264 -preset ultrafast -crf 30 -pix_fmt yuv420p -c:a libopus -b:a 48k -c:s copy \
  -metadata:s:a:0 language=eng -metadata:s:a:1 language=eng -metadata:s:a:1 title=commentary \
  -metadata:s:s:0 language=eng -metadata:s:s:1 language=hun $W/timelapse.mkv
$FF -loglevel error -y -f lavfi -i "sine=frequency=220:duration=40" -i $M/cover.png -map 0 -map 1 -c:a flac -c:v png \
  -disposition:v attached_pic -metadata title="rain on pines" -metadata album="field recordings, autumn" \
  -metadata artist=cakes -metadata date=2026 -metadata track=1/6 -metadata REPLAYGAIN_ALBUM_GAIN="-6.20 dB" \
  $M/rain-on-pines.flac
cp $M/rain-on-pines.flac $W/
t=2
for title in "tarn at night" "the hollow" "aurora (slow)" "ridge wind" "dusk, again"; do
  file=$(echo "$title" | tr -d '(),' | tr ' ' -)
  $FF -loglevel error -y -f lavfi -i "sine=frequency=$((200 + t * 40)):duration=$((20 + t * 7))" -c:a libvorbis \
    -metadata title="$title" -metadata artist=cakes -metadata album="field recordings, autumn" \
    -metadata track=$t/6 $M/$(printf %02d $t)-$file.ogg
  t=$((t + 1))
done
mv $M/rain-on-pines.flac $M/01-rain-on-pines.flac
