> [中文](../zh/deployment.md) · [English](deployment.md)

# Deployment & Configuration

## Docker Images (Multi-Arch)

GitHub Actions (`.github/workflows/docker.yml`) builds native `linux/amd64` and `linux/arm64` manifests and publishes to both **GHCR** (`ghcr.io/hg-ha/nsfwrs`) and **Docker Hub** (when configured):

| Tag | Dockerfile | Arch | Notes |
| --- | --- | --- | --- |
| `cpu`, `latest` | `deploy/Dockerfile.cpu` (`ENABLE_ASR=1`) | `amd64`, `arm64` | ~593 MB (ARM64), includes OCR + QR + ASR + cluster |
| `cpu-lite` | `deploy/Dockerfile.cpu` (`ENABLE_ASR=0`) | `amd64`, `arm64` | Lightweight CPU without ASR (for image/text/OCR nodes) |
| `cuda13` | `deploy/Dockerfile.cuda` | `amd64`, `arm64` | ~2.84 GB (ARM64), CUDA 13.0 + TensorRT + ASR + cluster |

Pushing a `vX.Y.Z` tag also publishes `:X.Y.Z`, `:X.Y`, `:X.Y.Z-<variant>`, `:X.Y-<variant>`, and every build pushes `:sha-<7>-<variant>`.

## Running

### 1. Single-Node CPU (default SQLite)

```bash
docker compose -f deploy/docker-compose.yml up -d
```

### 2. Single-Node GPU (NVIDIA CUDA 13)

Supports both `linux/amd64` and `linux/arm64` (including DGX Spark GB10):

```bash
docker compose -f deploy/docker-compose.cuda.yml up -d
```

### 3. Multi-Replica Cluster (PostgreSQL / MySQL + Redis + S3)

See [deploy/README.en.md](../../deploy/README.en.md) and [deploy/docker-compose.cluster.yml](../../deploy/docker-compose.cluster.yml).

## Model Layout

Models are **not** baked into images; mount them read-only at `/models`:

```text
/models/
├── i3model.onnx            # L1 fast vision model (86 MB, required)
├── freepik-nsfw-448.onnx   # L1 refine vision model (331 MB, optional)
├── marqo-nsfw-384.onnx     # Alternate vision model (22 MB, optional)
├── ppocrv5/                # PP-OCRv5_mobile models & dict (~21 MB, optional)
└── qwen3-asr-0.6b/         # Qwen3-ASR-0.6B weights (~1.8 GB, optional)
```

> Keep FP32 when exporting `marqo` / `freepik` for DGX Spark CUDA; `onnxconverter_common` FP16 caused `Cast` errors on `marqo` and CUDA overflow on `freepik`.

For CLI runs, models resolve in order: `--model` / env → `./model` next to cwd or binary → local cache (`%LOCALAPPDATA%\nsfwrs` on Windows, `~/.cache/nsfwrs` on Linux/macOS) → download (`d` / `m2` / `i3` from GitHub, falling back to [nsfwpy](https://github.com/HG-ha/nsfwpy)).

## Key Environment Variables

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
| `NSFWRS_BATCH_SIZE` / `NSFWRS_TILING` | Batch size & adaptive tiling | `4` / `1` |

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
