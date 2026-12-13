#!/usr/bin/env bash
# The media headless.sh expects, made with ffmpeg and ImageMagick:
#   make-media.sh <out dir>
# folder/: a 12 MP JPEG, two PNG stills, a 64x40 sprite, an animated WebP, a 1080p30 H.264 +
# Opus video, a FLAC with tags and an embedded cover; music/: the FLAC, an Ogg and cover.png.
# V2's screenshots used crops of D0's Scry boards for tarn.png, ridge.png and the cover.
set -eu
OUT=$(realpath -m ${1:?out dir}); mkdir -p $OUT/folder $OUT/music; cd $OUT
FF=${FFMPEG:-ffmpeg}; IM=${MAGICK:-magick}
$IM -size 1920x1196 gradient:'#191724-#31748f' -fill '#ebbcba' -draw 'circle 960,400 960,520' folder/tarn.png
$IM -size 2030x1290 plasma:'#26233a-#c4a7e7' folder/ridge.png
$IM -size 766x766 gradient:'#1f1d2e-#eb6f92' music/cover.png
$IM -size 4000x3000 plasma:navy-pink -blur 0x3 -quality 90 folder/dusk-photo.jpg
$IM folder/tarn.png -resize 64x40 folder/tiny-sprite.png
$FF -loglevel error -y -f lavfi -i "testsrc2=size=1920x1080:rate=30:duration=12" -f lavfi -i "sine=frequency=330:duration=12" \
  -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a libopus folder/timelapse.mkv
$FF -loglevel error -y -f lavfi -i "testsrc=size=480x270:rate=25:duration=3" -c:v libwebp_anim -loop 0 folder/loop.webp
$FF -loglevel error -y -f lavfi -i "sine=frequency=220:duration=30" -i music/cover.png -map 0 -map 1 -c:a flac -c:v png \
  -disposition:v attached_pic -metadata title="rain on pines" -metadata album="field recordings, autumn" \
  -metadata artist="cakes" -metadata date=2026 -metadata track=1/6 -metadata REPLAYGAIN_ALBUM_GAIN="-6.20 dB" \
  music/rain-on-pines.flac
$FF -loglevel error -y -f lavfi -i "sine=frequency=440:duration=20" -c:a libvorbis -metadata title="tarn at night" \
  -metadata track=2/6 music/tarn-at-night.ogg
cp music/rain-on-pines.flac folder/
