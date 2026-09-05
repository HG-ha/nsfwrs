#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT"

ORT_VERSION="${ORT_VERSION:-1.20.1}"
EMBED_CPU="$ROOT/core/embedded_cpu"

echo "=== Building nsfwrs Linux CPU release ==="

if [[ ! -f "$EMBED_CPU/libonnxruntime.so" ]]; then
  echo "[1/3] Downloading ONNX Runtime ${ORT_VERSION} (linux-x64)..."
  tmp="$(mktemp -d)"
  archive="$tmp/ort.tgz"
  url="https://github.com/microsoft/onnxruntime/releases/download/v${ORT_VERSION}/onnxruntime-linux-x64-${ORT_VERSION}.tgz"
  curl -fsSL "$url" -o "$archive"
  tar -xzf "$archive" -C "$tmp"
  find "$EMBED_CPU" -maxdepth 1 -type f -name '*.dll' -delete
  cp -L "$tmp"/onnxruntime-linux-x64-"${ORT_VERSION}"/lib/libonnxruntime.so* "$EMBED_CPU/"
  if [[ ! -f "$EMBED_CPU/libonnxruntime.so" ]]; then
    first="$(find "$EMBED_CPU" -maxdepth 1 -name 'libonnxruntime.so*' | head -n 1)"
    cp -L "$first" "$EMBED_CPU/libonnxruntime.so"
  fi
  rm -rf "$tmp"
else
  echo "[1/3] Using existing $EMBED_CPU/libonnxruntime.so"
fi

echo "[2/3] Building nsfwrs-cli (cpu)..."
cargo build -p nsfwrs-cli --release --no-default-features --features cpu

mkdir -p dist/cpu
cp -f target/release/nsfwrs dist/cpu/nsfwrs
strip dist/cpu/nsfwrs || true
if command -v upx >/dev/null 2>&1; then
  upx --best --lzma dist/cpu/nsfwrs || true
fi

echo "[3/3] Done"
ls -lh dist/cpu/nsfwrs
