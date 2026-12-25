#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

ORT_VERSION="${ORT_VERSION:-1.20.1}"
ARCH="$(uname -m)"
case "$ARCH" in
  x86_64|amd64) ORT_ARCH="x64" ;;
  aarch64|arm64) ORT_ARCH="aarch64" ;;
  *)
    echo "Unsupported architecture: $ARCH" >&2
    exit 1
    ;;
esac

# Build embedded React + TypeScript console (web/dist) when Node is available.
if [[ -f "$ROOT/web/package.json" ]]; then
  echo "[0] Building web console (web/dist)..."
  (cd "$ROOT/web" && npm ci --no-audit --no-fund && npm run build)
fi

# Prefer system/explicit ORT_DYLIB_PATH (avoids downloading binaries or embedding Windows DLLs).
if [[ -n "${ORT_DYLIB_PATH:-}" ]]; then
  echo "[1/2] Building nsfwrs-cli (cpu, external ORT_DYLIB_PATH=$ORT_DYLIB_PATH)..."
  cargo build -p nsfwrs-cli --release --no-default-features --features cpu
  mkdir -p dist/cpu
  cp -f target/release/nsfwrs dist/cpu/nsfwrs
  strip dist/cpu/nsfwrs || true
  echo "[2/2] Done"
  ls -lh dist/cpu/nsfwrs
  exit 0
fi

EMBED_CPU="$ROOT/crates/core/embedded_cpu"
echo "=== Building nsfwrs Linux (${ORT_ARCH}) CPU release ==="

if [[ ! -f "$EMBED_CPU/libonnxruntime.so" ]]; then
  echo "[1/3] Downloading ONNX Runtime ${ORT_VERSION} (linux-${ORT_ARCH})..."
  tmp="$(mktemp -d)"
  archive="$tmp/ort.tgz"
  url="https://github.com/microsoft/onnxruntime/releases/download/v${ORT_VERSION}/onnxruntime-linux-${ORT_ARCH}-${ORT_VERSION}.tgz"
  curl -fsSL "$url" -o "$archive"
  tar -xzf "$archive" -C "$tmp"
  find "$EMBED_CPU" -maxdepth 1 -type f -name '*.dll' -delete
  cp -L "$tmp"/onnxruntime-linux-"${ORT_ARCH}"-"${ORT_VERSION}"/lib/libonnxruntime.so* "$EMBED_CPU/"
  if [[ ! -f "$EMBED_CPU/libonnxruntime.so" ]]; then
    first="$(find "$EMBED_CPU" -maxdepth 1 -name 'libonnxruntime.so*' | head -n 1)"
    cp -L "$first" "$EMBED_CPU/libonnxruntime.so"
  fi
  rm -rf "$tmp"
else
  echo "[1/3] Using existing $EMBED_CPU/libonnxruntime.so"
fi

echo "[2/3] Building nsfwrs-cli (cpu,embed-ort)..."
cargo build -p nsfwrs-cli --release --no-default-features --features cpu,embed-ort

mkdir -p dist/cpu
cp -f target/release/nsfwrs dist/cpu/nsfwrs
strip dist/cpu/nsfwrs || true
if command -v upx >/dev/null 2>&1; then
  upx --best --lzma dist/cpu/nsfwrs || true
fi

echo "[3/3] Done"
ls -lh dist/cpu/nsfwrs
