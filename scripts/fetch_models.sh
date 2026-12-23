#!/usr/bin/env bash
# Downloads the person detector and checks that it is the file we tested.
#
#   scripts/fetch_models.sh [--with-test-video] [folder]     (default: models/)
#
# yolox_s.onnx    YOLOX-S, Megvii, Apache-2.0, official release 0.1.1rc0
# vtest.avi       OpenCV's sample video, only for the tests
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
video=no
folder="$root/models"
for arg in "$@"; do
  case "$arg" in
    --with-test-video) video=yes ;;
    -*) echo "Unknown option: $arg" >&2; exit 2 ;;
    *) folder="$arg" ;;
  esac
done
mkdir -p "$folder"

checksum() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

fetch() { # name, sha256, url
  local file="$folder/$1" part="$folder/$1.part"
  if [[ -f "$file" ]] && [[ "$(checksum "$file")" == "$2" ]]; then
    echo "$1 is already there."
    return
  fi
  echo "Downloading $1 ..."
  curl --fail --location --silent --show-error --proto '=https' --proto-redir '=https' \
    --retry 3 --output "$part" "$3"
  local got
  got="$(checksum "$part")"
  if [[ "$got" != "$2" ]]; then
    rm -f "$part"
    echo "$1 is not the file we tested, so it was thrown away." >&2
    echo "  expected $2" >&2
    echo "  got      $got" >&2
    exit 1
  fi
  mv "$part" "$file"
  echo "$1 is ready."
}

fetch yolox_s.onnx c5c2d13e59ae883e6af3b45daea64af4833a4951c92d116ec270d9ddbe998063 \
  https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_s.onnx
if [[ "$video" == yes ]]; then
  fetch vtest.avi 45cddc9490be69345cbdab64ca583be65987e864ca408038e648db99e10516cf \
    https://raw.githubusercontent.com/opencv/opencv/4.10.0/samples/data/vtest.avi
fi
