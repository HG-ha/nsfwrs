> [中文](development.md) · [English](../en/development.md)

# 源码构建与 CI

## 本地构建

```bash
# 1. 构建内嵌 React 19 控制台（零外部 CDN）
cd web && npm ci && npm run build && cd ..

# 2. 构建 Rust 服务/CLI（Linux CPU，外部 ONNX Runtime 动态库）
ORT_DYLIB_PATH=/path/to/libonnxruntime.so ./scripts/build.sh

# DGX Spark / ARM64 CUDA 13
ORT_DYLIB_PATH=/path/to/libonnxruntime.so ./scripts/build_spark_arm64.sh cuda
```

- Windows 单文件构建：`scripts\build.bat` → `dist\cpu\nsfwrs-cpu.exe`、`dist\gpu\nsfwrs-gpu.exe`。
- 可选 Cargo 特性：`cpu`、`cuda`、`tensorrt`、`directml`、`coreml`、`openvino`、`asr`、`cluster`、`embed-ort`。

## 离线导出视觉模型

```bash
python3 scripts/export_models.py --models marqo freepik --out-dir model/
nsfwrs --offline -t freepik --model model/freepik-nsfw-448.onnx --v2 photo.jpg
```

## 离线导出 YuFeng 安全护栏 ONNX（`risk_logsumexp`）

[scripts/export_yufeng_onnx.py](../../scripts/export_yufeng_onnx.py) 会将 `Alibaba-AAIG/YuFeng-XGuard-Reason-0.6B` 导出为单次前向 ONNX，使用显式 4D causal+padding mask（绕开 `transformers` `_vmap` 导出限制），输出形状固定为 `[1, 30]`（29 个风险 logit + 全词表 `logsumexp`，共 `120 B` FP32），并在校验 PyTorch 与 ORT 对齐后写入 `guard_meta.json`（含 SHA-256）：

```bash
python3 scripts/export_yufeng_onnx.py \
  --hf-repo Alibaba-AAIG/YuFeng-XGuard-Reason-0.6B \
  --revision <commit-sha> \
  --license Apache-2.0 \
  --dtype fp16 \
  --out-dir models/guard/yufeng-xguard-0.6b-onnx
```

- 已下载本地权重时可用 `--model-dir /path/to/yufeng-0.6b` 跳过联网下载。
- 服务端仅接受 `output_mode: "risk_logsumexp"` 格式，不兼容旧版全词表 logits 导出。

## 测试与检查

```bash
cargo test --workspace --no-default-features --features cpu,load-dynamic
cargo check -p nsfwrs-cli --no-default-features --features cpu,load-dynamic,cluster
cargo check -p nsfwrs-api --no-default-features --features cpu,load-dynamic,asr
cd web && npm run build
```

## GitHub Actions 自动构建 Docker（GHCR + Docker Hub）

工作流位于 [.github/workflows/docker.yml](../../.github/workflows/docker.yml)：

- 在 `ubuntu-24.04`（`linux/amd64`）和 `ubuntu-24.04-arm`（`linux/arm64`）上原生构建（零 QEMU），覆盖 **`cpu`**、**`cpu-lite`**、**`cuda13`** 三个变体（共 6 个目标）。
- 一次构建按 digest 同时推送至 **GHCR**（`ghcr.io/<owner>/nsfwrs`）和 **Docker Hub**（配置以下 Secret 后自动开启）：
  - `DOCKERHUB_USERNAME`：Docker Hub 用户名。
  - `DOCKERHUB_TOKEN`：具备 Read & Write 权限的 Personal Access Token。
  - 可选 Repository Variable `DOCKERHUB_IMAGE`：自定义镜像名（如 `yourname/nsfwrs`）。
- PR 阶段仅执行构建验证（`type=cacheonly`），不推送镜像；`main` 与 `v*` Tag 会合并并推送多架构 manifest。
- 未配置 Docker Hub Secret（如 Fork 仓库）时，自动仅推送 GHCR。
