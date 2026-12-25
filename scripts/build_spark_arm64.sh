#!/usr/bin/env bash
set -euo pipefail

# Build nsfwrs for NVIDIA DGX Spark (aarch64, GB10 sm_121, CUDA 13) without embedding Windows DLLs.
# Usage:
#   ORT_DYLIB_PATH=/path/to/libonnxruntime.so ./scripts/build_spark_arm64.sh [cuda|tensorrt|cpu]

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

BACKEND="${1:-cuda}"
case "$BACKEND" in
  cuda|tensorrt|cpu) ;;
  *)
    echo "Usage: $0 [cuda|tensorrt|cpu]" >&2
    exit 1
    ;;
esac

echo "=== nsfwrs DGX Spark (aarch64) build: backend=${BACKEND} ==="
echo "Arch: $(uname -m)"
if [[ -n "${ORT_DYLIB_PATH:-}" ]]; then
  echo "Using ORT_DYLIB_PATH=${ORT_DYLIB_PATH}"
  ls -lh "$ORT_DYLIB_PATH"
else
  echo "NOTE: ORT_DYLIB_PATH is not set."
  echo "For offline sm_121/CUDA 13 deployment, build ONNX Runtime from source once and set ORT_DYLIB_PATH:"
  echo "  ./build.sh --config Release --parallel --build_shared_lib \\"
  echo "    --use_cuda --use_tensorrt \\"
  echo "    --cuda_home /usr/local/cuda --cudnn_home /usr \\"
  echo "    --cmake_extra_defines CMAKE_CUDA_ARCHITECTURES=121"
fi

if [[ "${NSFWRS_CARGO_OFFLINE:-0}" == "1" ]]; then
  OFFLINE_FLAG=(--offline)
else
  OFFLINE_FLAG=()
fi

cargo build "${OFFLINE_FLAG[@]}" -p nsfwrs-cli --release --no-default-features --features "$BACKEND"

mkdir -p "dist/spark-${BACKEND}"
cp -f target/release/nsfwrs "dist/spark-${BACKEND}/nsfwrs"
strip "dist/spark-${BACKEND}/nsfwrs" || true
sha256sum "dist/spark-${BACKEND}/nsfwrs" > "dist/spark-${BACKEND}/nsfwrs.sha256"

echo "Built artifact:"
ls -lh "dist/spark-${BACKEND}/nsfwrs"
cat "dist/spark-${BACKEND}/nsfwrs.sha256"
