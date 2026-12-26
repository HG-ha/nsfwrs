<div align="center">
  <img src="assets/logo.svg" width="64" height="64" alt="nsfwrs logo" />
  <h1>nsfwrs</h1>
  <p>Offline-first multimodal content moderation server & CLI in Rust (Image · Video · Text · Audio)</p>
  <p><a href="README.md">中文</a> · <strong>English</strong></p>
  <p>
    <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg" /></a>
    <img alt="Rust" src="https://img.shields.io/badge/rust-stable-orange.svg" />
    <img alt="Docker Multi-Arch" src="https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ED.svg" />
  </p>
</div>

Evolved from [nsfwpy](https://github.com/HG-ha/nsfwpy) for self-hosted and air-gapped deployments. Provides four-modality moderation, an embedded zero-CDN web console, policy & wordlist editors, multi-project RBAC, evidence retention, and optional PostgreSQL / MySQL / Redis clustering.

## Use Cases

- **UGC & community platforms**: Low-cost screening for avatars, posts, comments, short videos, and voice messages.
- **Vertical accuracy without over-blocking**: Built-in `ecommerce`, `anime`, `gaming`, and `medical` profiles with domain allowlists reduce false positives.
- **Air-gapped & privacy-sensitive deployments**: `NSFWRS_OFFLINE=1` blocks all outbound network requests; audit logs and optional compressed evidence stay inside your infrastructure (local disk or S3-compatible storage).
- **Hybrid cost optimization**: Handle clear pass/block items locally with fast rules & vision models, escalating only gray-zone `review` items to local L2 VLM or upstream human review.

## Screenshots

Embedded zero-CDN React 19 console (`GET /ui`, UI currently in Simplified Chinese):

| Dashboard | Text Moderation |
| :---: | :---: |
| ![Dashboard](assets/screenshots/dashboard.png) | ![Text Moderation](assets/screenshots/text-moderation.png) |

| Policies & Wordlists (7 profiles + 8 sample packs) | Audit Logs (4-modality records & evidence) |
| :---: | :---: |
| ![Policies & Wordlists](assets/screenshots/policies.png) | ![Audit Logs](assets/screenshots/audit-logs.png) |

## Key Features

- **Image**: Two-stage L1 cascade (`i3` → `freepik` / `marqo`), adaptive tiling for tall screenshots & collages, SHA-256 + dHash L0 lists, single-flight cache coalescing, bounded safe decoding & GIF bomb protection.
- **Video**: Single-pass streaming `ffmpeg` pipeline, full-duration adaptive sampling, keyframe/scene-cut modes, multi-track embedded subtitles (SRT/ASS), multi-frame OCR + QR, optional audio ASR.
- **Text & rules**: Normalization (full-width, homoglyphs, zero-width, Trad→Simp), `aho-corasick` block/review/allowlist matching (with short ASCII word boundaries), regex rules, 200k sliding windows, spam-repeat detection.
- **Semantic safety guard (optional)**: `YuFeng-XGuard-Reason-0.6B` (single-forward `risk_logsumexp` ONNX, 29 risk categories) + `prompt-injection-guard-cjk-small` (CJK+EN prompt injection detection, INT8 by default on CPU), with per-profile `ignore_codes` / `block_codes` / `policy_prompt` and overlapping sliding windows.
- **Unified `strictness`**: All moderation endpoints accept `lenient` / `standard` (default) / `strict` to control final judgment strictness.
- **Audio**: Optional `Qwen3-ASR-0.6B` (`qwen-asr`, pure Rust CPU with OpenBLAS + ARM64 `NEON`/`DotProd`), piped into the shared text rule engine.
- **Optional L2 VLM review**: Local Ollama or OpenAI-compatible VLM on gray-zone items with domain rubrics (redirects disabled, SSRF-hardened).
- **Platform & cluster**: RBAC auth (Argon2 + HttpOnly cookie + login rate limiting), project isolation, S3-compatible evidence (MinIO / RustFS / Aliyun OSS); SQLite WAL by default, optional PG / MySQL / Redis cluster mode.

## Quick Start

```bash
# 1. Download models (images exclude weights; --all pulls vision/OCR/ASR, --guard adds text safety guards)
./scripts/download_models.sh --vision
# Add semantic guard & prompt injection models (defaults to ModelScope mirror):
# ./scripts/download_models.sh --guard
# Or without cloning the repo:
# mkdir -p models && curl -fsSL -o models/i3model.onnx \
#   https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx

# 2. Pull & run the CPU image (multi-arch: amd64 / arm64; grant uid 10001 write access to data on Linux)
mkdir -p data && sudo chown -R 10001:10001 data 2>/dev/null || true
docker pull ghcr.io/hg-ha/nsfwrs:cpu
docker run -d --name nsfwrs -p 18080:18080 \
  -v "$PWD/models:/models:ro" -v "$PWD/data:/data" \
  -e NSFWRS_MODEL_TYPE=i3 -e NSFWRS_ONNX_MODEL=/models/i3model.onnx \
  ghcr.io/hg-ha/nsfwrs:cpu

# GPU variant (NVIDIA CUDA 13, amd64 / arm64)
docker pull ghcr.io/hg-ha/nsfwrs:cuda13
# Or via Docker Compose:
# docker compose -f deploy/docker-compose.yml up -d
# docker compose -f deploy/docker-compose.cuda.yml up -d

# Open the console at http://127.0.0.1:18080/ui
```

> Prebuilt Linux / Windows binaries are available on [Releases](https://github.com/HG-ha/nsfwrs/releases). Use tag `cpu-lite` for CPU without ASR. See [Deployment & Config](docs/en/deployment.md) for `marqo` / `freepik` exports, mirror options, and all environment variables.

## Documentation

| Document | Description |
| --- | --- |
| [Deployment & Config](docs/en/deployment.md) | Multi-arch Docker tags, CPU/CUDA/cluster setup, model layout, environment variables |
| [API & CLI](docs/en/api.md) | Four-modality APIs, profiles & wordlists, review policies, auth & audit endpoints, CLI flags |
| [Benchmarks](docs/en/benchmarks.md) | `cpu` (20 vCPU / 4 vCPU concurrency QPS, latency, RAM) vs `cuda13` and sizing guidance |
| [Development & CI](docs/en/development.md) | Building `web/` & Rust features, exporting models (`marqo`/`freepik`), tests, GHCR + Docker Hub CI |
| [Cluster Deployment](deploy/README.en.md) | Multi-replica PostgreSQL / MySQL + Redis + RustFS setup & sync behavior |
| [Third-Party Notices](THIRD_PARTY_NOTICES.md) | Dependency & model license provenance |

## License

Licensed under [MIT](LICENSE).
