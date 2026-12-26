> [中文](../zh/development.md) · [English](development.md)

# Development & CI

## Build from Source

```bash
# 1. Build embedded React 19 console (zero external CDN)
cd web && npm ci && npm run build && cd ..

# 2. Build Rust server/CLI (Linux CPU, external ORT dylib)
ORT_DYLIB_PATH=/path/to/libonnxruntime.so ./scripts/build.sh

# DGX Spark / ARM64 CUDA 13
ORT_DYLIB_PATH=/path/to/libonnxruntime.so ./scripts/build_spark_arm64.sh cuda
```

- Windows single-file builds: `scripts\build.bat` → `dist\cpu\nsfwrs-cpu.exe`, `dist\gpu\nsfwrs-gpu.exe`.
- Optional Cargo features: `cpu`, `cuda`, `tensorrt`, `directml`, `coreml`, `openvino`, `asr`, `cluster`, `embed-ort`.

## Exporting Modern Vision Models (Offline)

```bash
python3 scripts/export_models.py --models marqo freepik --out-dir model/
nsfwrs --offline -t freepik --model model/freepik-nsfw-448.onnx --v2 photo.jpg
```

## Exporting YuFeng Guard ONNX (`risk_logsumexp`)

[scripts/export_yufeng_onnx.py](../../scripts/export_yufeng_onnx.py) exports `Alibaba-AAIG/YuFeng-XGuard-Reason-0.6B` as a single-forward ONNX graph with an explicit 4D causal+padding mask (avoiding `transformers` `_vmap` export failures). Output shape is `[1, 30]` (29 risk logits + full-vocab `logsumexp`, `120 B` FP32). `guard_meta.json` (with SHA-256 digests) is only written after PyTorch-vs-ORT parity checks pass:

```bash
python3 scripts/export_yufeng_onnx.py \
  --hf-repo Alibaba-AAIG/YuFeng-XGuard-Reason-0.6B \
  --revision <commit-sha> \
  --license Apache-2.0 \
  --dtype fp16 \
  --out-dir models/guard/yufeng-xguard-0.6b-onnx
```

- Pass `--model-dir /path/to/yufeng-0.6b` to export from locally cached weights without downloading.
- The Rust server strictly requires `output_mode: "risk_logsumexp"` (legacy full-vocabulary logits exports are rejected).

## Verification

```bash
cargo test --workspace --no-default-features --features cpu,load-dynamic
cargo check -p nsfwrs-cli --no-default-features --features cpu,load-dynamic,cluster
cargo check -p nsfwrs-api --no-default-features --features cpu,load-dynamic,asr
cd web && npm run build
```

## GitHub Actions Docker CI (GHCR + Docker Hub)

Defined in [.github/workflows/docker.yml](../../.github/workflows/docker.yml):

- Native builds (no QEMU) on `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) for **`cpu`**, **`cpu-lite`**, and **`cuda13`** (6 targets total).
- Pushes once by digest to both **GHCR** (`ghcr.io/<owner>/nsfwrs`) and **Docker Hub** when the following secrets are configured:
  - `DOCKERHUB_USERNAME`: Docker Hub username.
  - `DOCKERHUB_TOKEN`: Personal Access Token with Read & Write scope.
  - Optional repository variable `DOCKERHUB_IMAGE`: custom image name (e.g. `yourname/nsfwrs`).
- Pull requests run build-only verification (`type=cacheonly`); `main` pushes and `v*` tags publish multi-arch manifests.
- Forks without Docker Hub secrets gracefully publish to GHCR only.
