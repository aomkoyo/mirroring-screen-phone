#!/usr/bin/env bash
# Downloads pinned native runtime deps into src-tauri/deps (gitignored).
# Windows: FFmpeg 7.1 LGPL shared SDK (same BtbN pin as the original OBS plugin CI).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEPS="$ROOT/src-tauri/deps"
mkdir -p "$DEPS"

FFMPEG_URL="https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-07-31-14-10/ffmpeg-n7.1.5-12-g1fdbca85aa-win64-lgpl-shared-7.1.zip"

if [[ "${OS:-}" == "Windows_NT" && ! -f "$DEPS/ffmpeg/include/libavcodec/avcodec.h" ]]; then
  tmp="$(mktemp -d)"
  curl -fL -o "$tmp/ffmpeg.zip" "$FFMPEG_URL"
  unzip -q "$tmp/ffmpeg.zip" -d "$tmp"
  rm -rf "$DEPS/ffmpeg"
  mv "$tmp"/ffmpeg-n7.1* "$DEPS/ffmpeg"
  rm -rf "$tmp"
fi
for f in include/libavcodec/avcodec.h lib/avcodec.lib bin/avcodec-61.dll bin/avutil-59.dll bin/swresample-5.dll; do
  [[ "${OS:-}" != "Windows_NT" ]] || test -f "$DEPS/ffmpeg/$f" || { echo "missing $f"; exit 1; }
done
echo "deps ready in $DEPS"
