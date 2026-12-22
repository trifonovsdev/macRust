#!/bin/bash
# film/render.sh <out.mp4>: renders the film in five parts at once and joins
# them with the music. Needs ffmpeg with libx264.
set -euo pipefail
out=$(realpath -m "${1:?usage: film/render.sh <out.mp4>}")
cd "$(dirname "$0")"
cargo build --release
bin=${CARGO_TARGET_DIR:-target}/release/film
parts=$(mktemp -d)
trap 'rm -r "$parts"' EXIT

frames=2160 count=5 pids=()
for ((i = 0; i < count; i++)); do
  # RGB parts: the one conversion to BT.709 happens in the final encode.
  "$bin" run $((frames * i / count)) $((frames * (i + 1) / count)) |
    ffmpeg -v error -y -f rawvideo -pix_fmt rgba -s 1920x1080 -r 60 -i - \
      -c:v libx264rgb -preset ultrafast -qp 8 "$parts/$i.mkv" &
  pids+=($!)
  echo "file '$i.mkv'" >> "$parts/list.txt"
done
for p in "${pids[@]}"; do wait "$p"; done

ffmpeg -v error -y -f concat -i "$parts/list.txt" -t 33.9 -i music/chopin-prelude-op28-no7.mp3 \
  -vf "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,fade=t=out:st=35.5:d=0.5:color=0xF0EEE6" \
  -af "afade=t=out:st=33.2:d=0.7,loudnorm=I=-16:TP=-1.5,apad" -t 36 \
  -c:v libx264 -preset slow -crf 17 -colorspace bt709 -color_primaries bt709 -color_trc bt709 \
  -movflags +faststart -c:a aac -b:a 192k -ar 48000 "$out"
