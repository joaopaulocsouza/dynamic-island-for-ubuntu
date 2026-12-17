#!/usr/bin/env bash
# Builds whisper.cpp and downloads a multilingual speech model for the island's voice feature.
# Everything goes in ~/.local/share/dynamic-island (~160 MB). No sudo, runs offline afterwards.
set -euo pipefail
dir="${XDG_DATA_HOME:-$HOME/.local/share}/dynamic-island"
mkdir -p "$dir"
tmp=$(mktemp -d "$dir/build.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

if [ ! -x "$dir/whisper-cli" ]; then
  cmake=$(command -v cmake || true)
  if [ -z "$cmake" ]; then
    python3 -m venv "$tmp/venv"
    "$tmp/venv/bin/pip" install -q cmake
    cmake="$tmp/venv/bin/cmake"
  fi
  git clone -q --depth 1 --branch v1.7.6 https://github.com/ggml-org/whisper.cpp "$tmp/src"
  "$cmake" -S "$tmp/src" -B "$tmp/src/build" -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DWHISPER_BUILD_TESTS=OFF
  "$cmake" --build "$tmp/src/build" -j"$(nproc)" --target whisper-cli
  install -m755 "$tmp/src/build/bin/whisper-cli" "$dir/whisper-cli"
fi

if [ ! -f "$dir/model.bin" ]; then
  curl -fL -o "$tmp/model.bin" https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin
  echo "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe  $tmp/model.bin" | sha256sum -c -
  mv "$tmp/model.bin" "$dir/model.bin"
fi
echo "Voice is ready."
