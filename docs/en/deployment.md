> [中文](../zh/deployment.md) · [English](deployment.md)

# Deployment & Configuration

## 1. Downloading & Preparing Models (Read First)

Models are **not** baked into binaries or Docker images. Prepare a local model directory before running offline or mounting it read-only at `/models`:

```text
/models/
├── i3model.onnx            # L1 fast vision model (86 MB, auto-downloadable)
├── m2model.onnx            # Lightweight vision model (9.9 MB, optional, auto-downloadable)
├── model.onnx              # Legacy vision model (24 MB, optional, auto-downloadable)
├── freepik-nsfw-448.onnx   # L1 refine vision model (331 MB, recommended, export via script)
├── freepik-nsfw-448.json   # freepik sidecar manifest
├── marqo-nsfw-384.onnx     # Alternate vision model (22 MB, recommended, export via script)
├── marqo-nsfw-384.json     # marqo sidecar manifest
├── ppocrv5/                # PP-OCRv5_mobile (~21 MB, optional)
│   ├── det.onnx            # 4.7 MB
│   ├── rec.onnx            # 16 MB
│   └── rec_dict.txt        # 73 KB
└── qwen3-asr-0.6b/         # Qwen3-ASR-0.6B (~1.8 GB, optional)
    ├── model.safetensors
    ├── config.json
    ├── generation_config.json
    ├── preprocessor_config.json
    ├── tokenizer_config.json
    ├── vocab.json
    └── merges.txt
└── guard/                  # Semantic text guard & prompt injection detector (optional)
    ├── yufeng-xguard-0.6b-onnx/        # YuFeng-XGuard-Reason-0.6B FP16 risk_logsumexp (~1.4 GB)
    │   ├── model.onnx
    │   ├── model.onnx.data
    │   ├── guard_meta.json             # Must be output_mode: "risk_logsumexp" (with SHA-256)
    │   ├── tokenizer.json
    │   ├── tokenizer_config.json
    │   ├── special_tokens_map.json
    │   ├── LICENSE
    │   └── README.md
    └── prompt-injection-cjk-small/     # prompt-injection-guard-cjk-small (INT8 ~229 MB)
        ├── model_quantized.onnx        # Default INT8 on CPU; optional FP32 model.onnx (563 MB)
        ├── config.json
        ├── tokenizer.json
        ├── tokenizer_config.json
        ├── special_tokens_map.json
        ├── LICENSE
        └── README.md
```

### One-Click Download (Recommended)

Use [scripts/download_models.sh](../../scripts/download_models.sh) to populate `./models/` (idempotent; skips existing files):

```bash
# Baseline vision model only (i3model.onnx, 86 MB)
./scripts/download_models.sh --vision

# Vision + PP-OCRv5 (21 MB) + Qwen3-ASR-0.6B (1.8 GB)
./scripts/download_models.sh --all

# Text safety guards (YuFeng-XGuard-Reason-0.6B + prompt-injection-cjk-small INT8, ModelScope default)
./scripts/download_models.sh --guard
# Include PI-CJK FP32 weights: NSFWRS_INJECTION_DOWNLOAD_FP32=1 ./scripts/download_models.sh --guard
# Export directly from upstream (skip ModelScope): ./scripts/download_models.sh --guard --source upstream

# Mirror acceleration example (mainland China)
HF_ENDPOINT=https://hf-mirror.com NSFWRS_USE_CHINA_MIRROR=1 ./scripts/download_models.sh --all

# Optional: export Marqo (22 MB) + Freepik (331 MB) modern vision models
# ./scripts/download_models.sh --modern
```

### Manual Setup Per Model

1. **Baseline vision models `i3` / `m2` / `d` (auto-download or manual)**
   - Outside offline mode, the CLI resolves and downloads in order:
     1. `--model` / `NSFWRS_ONNX_MODEL`
     2. `./model` next to the cwd or executable
     3. Local cache (`%LOCALAPPDATA%\nsfwrs` on Windows, `~/.cache/nsfwrs` on Linux/macOS)
     4. `https://github.com/HG-ha/nsfwrs/raw/main/model/<file>` (falling back to `HG-ha/nsfwpy`); supports `NSFWRS_USE_CHINA_MIRROR=1` and `NSFWRS_GITHUB_MIRROR`.
   - For Docker/offline deployments, download directly into `./models/`:

   ```bash
   mkdir -p models
   curl -fsSL -o models/i3model.onnx \
     https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx
   # Optional:
   # curl -fsSL -o models/m2model.onnx https://github.com/HG-ha/nsfwrs/raw/main/model/m2model.onnx
   # curl -fsSL -o models/model.onnx https://github.com/HG-ha/nsfwrs/raw/main/model/model.onnx
   ```

   > If cloning via Git, run `git lfs pull`; otherwise `model/*.onnx` files are LFS pointers (rejected safely at startup).

2. **Recommended modern vision models `marqo` / `freepik` (exported offline)**
   - Permissive upstream licenses (`Marqo/nsfw-image-detection-384` Apache-2.0, `Freepik/nsfw_image_detector` MIT). Run on a machine with internet access:

   ```bash
   pip install torch timm huggingface_hub onnx onnxruntime numpy pillow
   python3 scripts/export_models.py --models marqo freepik --out-dir ./models
   ```

   - Writes `.onnx`, sidecar `.json` manifests, and `licenses/` snapshots.
   - > Keep **FP32** on DGX Spark CUDA (`marqo` 22 MB, `freepik` 331 MB); `onnxconverter_common` FP16 caused `Cast` errors on `marqo` and CUDA overflow on `freepik`.

3. **OCR model `ppocrv5/` (optional, ~21 MB)**
   - Run `./scripts/download_models.sh --ocr` to download `det.onnx`, `det.yml`, `rec.onnx`, and `rec.yml` from Apache-2.0 `PaddlePaddle/PP-OCRv5_mobile_{det,rec}_onnx` and automatically extract `rec_dict.txt` from `rec.yml`. Then set `NSFWRS_OCR_ENABLED=1` and `NSFWRS_OCR_DIR=/models/ppocrv5`.

4. **Audio ASR model `qwen3-asr-0.6b/` (optional, ~1.8 GB)**
   - Download Apache-2.0 `Qwen/Qwen3-ASR-0.6B`:

   ```bash
   pip install huggingface_hub
   huggingface-cli download Qwen/Qwen3-ASR-0.6B --local-dir ./models/qwen3-asr-0.6b
   ```

   - Optional mirror in mainland China: `export HF_ENDPOINT=https://hf-mirror.com`.

5. **L2 VLM review (optional)**
   - Hosted separately from the `nsfwrs` container (e.g. `ollama pull qwen4:35b-a3b`), connected via `NSFWRS_L2_URL` and `NSFWRS_L2_MODEL`.

---

## 2. System Requirements

### Docker (Recommended)
- **`cpu` / `cpu-lite`**: Any host with Docker installed (image is based on `ubuntu:24.04` with `ffmpeg`, `curl`, and `libopenblas0` preinstalled — host glibc version does not matter).
- **`cuda13`**: Host requires **NVIDIA Container Toolkit** and an NVIDIA driver supporting **CUDA 13.0** (image is based on `nvidia/cuda:13.0.0-base-ubuntu24.04` with `cuda-cudart-13-0`, `libcublas-13-0`, `libcurand-13-0`, `libcudnn9-cuda-13`, and ORT CUDA/TensorRT providers bundled; minimum driver metadata `>= 535`, recommended `>= 580`).
- Data directory ownership: Containers run as non-root **`uid=10001`**. On Linux, run `chown -R 10001:10001 ./data` before mounting `./data:/data`.

### Prebuilt Release Binaries
| Platform / Asset | OS & Library Requirements |
| --- | --- |
| **Linux `x86_64`** (`nsfwrs-0.3.0-linux-x86_64`) | **`glibc >= 2.39`**, `libstdc++` (**`GLIBCXX >= 3.4.31`**), and `libgcc_s.so.1` (Ubuntu 24.04+ / Debian 13+; will **not** run on Ubuntu 22.04 `glibc 2.35` or CentOS 7/8 — use Docker on older distros). Built without `asr`, so `libopenblas` is not required; TLS uses `rustls`, so no OpenSSL runtime library is required. |
| **Linux built with `--features asr`** | Additionally requires `libopenblas0` (and `libgfortran5`). |
| **Windows `x86_64`** (`-cpu.exe` / `-gpu.exe`) | 64-bit Windows 10 `1903+` / Windows 11. `-gpu.exe` uses built-in **DirectML** (NVIDIA / AMD / Intel GPUs, no CUDA Toolkit required). |
| **Video & Audio (bare metal, all OS)** | Requires **`ffmpeg` and `ffprobe` on `PATH`** (images ship `6.1.1`; also tested with `9.x`). Not required for image/text-only moderation. |

> Building from source with `--features asr` requires `build-essential`, `pkg-config`, and `libopenblas-dev`. Building the embedded `web/` console requires Node.js `22+`.

---

## 3. Docker Images (Multi-Arch)

GitHub Actions (`.github/workflows/docker.yml`) builds native `linux/amd64` and `linux/arm64` manifests and publishes to both **GHCR** (`ghcr.io/hg-ha/nsfwrs`) and **Docker Hub** (when configured):

| Tag | Dockerfile | Arch | Notes |
| --- | --- | --- | --- |
| `cpu`, `latest` | `deploy/Dockerfile.cpu` (`ENABLE_ASR=1`) | `amd64`, `arm64` | ~593 MB (ARM64), includes OCR + QR + ASR + cluster |
| `cpu-lite` | `deploy/Dockerfile.cpu` (`ENABLE_ASR=0`) | `amd64`, `arm64` | Lightweight CPU without ASR (for image/text/OCR nodes) |
| `cuda13` | `deploy/Dockerfile.cuda` | `amd64`, `arm64` | ~2.84 GB (ARM64), CUDA 13.0 + TensorRT + ASR + cluster |

Pushing a `vX.Y.Z` tag also publishes `:X.Y.Z`, `:X.Y`, `:X.Y.Z-<variant>`, `:X.Y-<variant>`, and every build pushes `:sha-<7>-<variant>`.

## 4. Running

### Single-Node CPU (default SQLite)

```bash
docker compose -f deploy/docker-compose.yml up -d
```

### Single-Node GPU (NVIDIA CUDA 13)

Supports both `linux/amd64` and `linux/arm64` (including DGX Spark GB10):

```bash
docker compose -f deploy/docker-compose.cuda.yml up -d
```

### Multi-Replica Cluster (PostgreSQL / MySQL + Redis + S3)

See [deploy/README.en.md](../../deploy/README.en.md) and [deploy/docker-compose.cluster.yml](../../deploy/docker-compose.cluster.yml).

## 5. Key Environment Variables

Variables use the `NSFWRS_*` prefix (`NSFWARS_*` / `NSFWPY_*` fallbacks remain on legacy model vars):

### Core & Models
| Variable | Description | Default / Example |
| --- | --- | --- |
| `NSFWRS_DEVICE` | Inference backend | `auto` / `cpu` / `cuda` / `tensorrt` / `dml` / `coreml` / `openvino` |
| `NSFWRS_MODEL_TYPE` | Primary vision model | `d` / `m2` / `i3` / `marqo` / `freepik` |
| `NSFWRS_ONNX_MODEL` | Primary ONNX path | `/models/i3model.onnx` |
| `NSFWRS_MANIFEST` | Optional custom JSON manifest | Empty |
| `NSFWRS_REFINE_MODEL_TYPE` / `NSFWRS_REFINE_MODEL` | Cascade refine model | e.g. `freepik` + `/models/freepik-nsfw-448.onnx` |
| `NSFWRS_CASCADE_THRESHOLD` | Escalation threshold | `0.10` |
| `NSFWRS_OFFLINE` | Block all outbound requests when `1` | `1` in Docker images |
| `NSFWRS_VERIFY_SHA256` / `NSFWRS_EXPECTED_SHA256` | Model SHA-256 verification | `1` |
| `NSFWRS_USE_CHINA_MIRROR` / `NSFWRS_GITHUB_MIRROR` | Mirror override for auto-download | Auto-detected by timezone |
| `NSFWRS_BATCH_SIZE` / `NSFWRS_TILING` | Batch size & adaptive tiling | `4` / `1` |

### Text Safety Guard & Prompt Injection
| Variable | Description | Default / Example |
| --- | --- | --- |
| `NSFWRS_MODELS_DIR` | Models root directory (also confinement root for guard dir validation) | `/models` |
| `NSFWRS_GUARD_ENABLED` / `NSFWRS_GUARD_DIR` | Enable YuFeng-0.6B guard & directory | `1` / `/models/guard/yufeng-xguard-0.6b-onnx` |
| `NSFWRS_GUARD_DEVICE` | YuFeng inference device | Follows `NSFWRS_DEVICE` |
| `NSFWRS_GUARD_REVIEW_THRESHOLD` / `NSFWRS_GUARD_BLOCK_THRESHOLD` | Global YuFeng review / block thresholds | See Settings |
| `NSFWRS_GUARD_MAX_SEQ_LEN` / `NSFWRS_GUARD_MAX_CHUNKS` | Max seq len (`512..4096`) & sliding-window chunks (`1..16`; covers ~`38.9 KB` / `13k` CJK chars by default) | `2048` / `10` |
| `NSFWRS_GUARD_INTRA_THREADS` / `NSFWRS_GUARD_CONCURRENCY` | ONNX intra threads & concurrency permits | `clamp(cpu/4,1,4)` / `2` |
| `NSFWRS_INJECTION_ENABLED` / `NSFWRS_INJECTION_DIR` | Enable PI-CJK detector & directory | `1` / `/models/guard/prompt-injection-cjk-small` |
| `NSFWRS_INJECTION_DEVICE` / `NSFWRS_INJECTION_QUANTIZED` | PI-CJK device & INT8 toggle (`0` forces FP32) | `cpu` / prefers INT8 on CPU |
| `NSFWRS_INJECTION_REVIEW_THRESHOLD` / `NSFWRS_INJECTION_BLOCK_THRESHOLD` | Global PI-CJK review / block thresholds | See Settings |
| `NSFWRS_INJECTION_MAX_SEQ_LEN` / `NSFWRS_INJECTION_MAX_CHUNKS` | Max seq len (`128..2048`) & sliding-window chunks (`1..16`) | `512` / `6` |
| `NSFWRS_INJECTION_INTRA_THREADS` / `NSFWRS_INJECTION_CONCURRENCY` | ONNX intra threads & concurrency permits | `clamp(cpu/4,1,4)` / `2` |

### Multimodal & L2 Review
| Variable | Description |
| --- | --- |
| `NSFWRS_OCR_ENABLED` / `NSFWRS_OCR_DIR` | Enable PP-OCRv5 & model directory (e.g. `/models/ppocrv5`) |
| `NSFWRS_QR_ENABLED` | Enable QR decoding (`rqrr`) |
| `NSFWRS_ASR_ENABLED` / `NSFWRS_ASR_MODEL_DIR` / `NSFWRS_ASR_THREADS` | Enable `Qwen3-ASR-0.6B`, model dir, and thread count (8 recommended) |
| `NSFWRS_L2_URL` / `NSFWRS_L2_MODEL` / `NSFWRS_L2_MODE` / `NSFWRS_L2_TRIGGER` | Local Ollama or OpenAI-compatible VLM review (e.g. `http://host.docker.internal:11434/api/chat`, `qwen4:35b-a3b`, `ollama`, `review`) |

### Auth & Security
| Variable | Description |
| --- | --- |
| `NSFWRS_AUTH_MODE` | Set `required` to enforce auth (also auto-enabled after creating the first user) |
| `NSFWRS_ADMIN_USER` / `NSFWRS_ADMIN_PASSWORD` | Bootstrap admin account on first startup |
| `NSFWRS_API_KEY` | Optional global env API key (also required to call `/v2/auth/setup` when set) |
| `NSFWRS_CORS_ORIGINS` | Allowed CORS origins (unset = disabled, `*` = permissive) |

### Storage, Cluster & Limits
| Variable | Description |
| --- | --- |
| `NSFWRS_DB_PATH` | SQLite WAL path (defaults to `/data/nsfwrs.db` if `/data` exists) |
| `NSFWRS_DB_URL` | Cluster DSN (`postgres://` / `mysql://` / `mariadb://`) |
| `NSFWRS_REDIS_URL` | Shared cache, `list_gen` invalidation & Pub/Sub config sync |
| `NSFWRS_DB_CONFIG_SYNC` | Force DB config sync under SQLite (auto-enabled on PG/MySQL) |
| `NSFWRS_EVIDENCE_DIR` | Local evidence directory (`/data/evidence`) |
| `NSFWRS_OSS_{ENDPOINT,BUCKET,REGION,ACCESS_KEY,SECRET_KEY,PREFIX}` | S3-compatible evidence backend (MinIO / RustFS / Aliyun OSS) |
| `NSFWRS_POLICY_DIR` / `NSFWRS_WORDLIST_DIR` | External policy & wordlist directories |
| `NSFWRS_AUDIT_RETENTION_DAYS` | Audit retention days (default `180`) |
| `NSFWRS_HOST` / `NSFWRS_PORT` | Listen address & port (container default `0.0.0.0:18080`) |
| `NSFWRS_MAX_CONCURRENCY` | Per-container inference permits (default `4`; `2` recommended on 4 vCPU) |
| `NSFWRS_MAX_IMAGE_BYTES` / `NSFWRS_MAX_VIDEO_BYTES` | Upload caps (default `20 MiB` / `500 MiB`) |
| `NSFWRS_MAX_IMAGE_DIM` / `NSFWRS_MAX_GIF_DIM` / `NSFWRS_MAX_GIF_FRAMES` | Decode bomb safety limits |
| `NSFWRS_FFMPEG_TIMEOUT_SECS` / `NSFWRS_GPU_MEM_LIMIT` / `NSFWRS_TRT_MAX_WORKSPACE` | Timeouts & VRAM limits |
