> [中文](deployment.md) · [English](../en/deployment.md)

# 部署与配置

## Docker 镜像（多架构）

仓库通过 `.github/workflows/docker.yml` 在原生 `linux/amd64` 与 `linux/arm64` runner 上构建多架构 manifest，并同步推送至 **GHCR**（`ghcr.io/hg-ha/nsfwrs`）和 **Docker Hub**（若配置了对应 Secret）：

| 标签 | Dockerfile | 架构 | 说明 |
| --- | --- | --- | --- |
| `cpu`、`latest` | `deploy/Dockerfile.cpu`（`ENABLE_ASR=1`） | `amd64`、`arm64` | 约 `593 MB`（ARM64），含 OCR + QR + ASR + cluster |
| `cpu-lite` | `deploy/Dockerfile.cpu`（`ENABLE_ASR=0`） | `amd64`、`arm64` | 精简 CPU 版，不含 ASR（适合纯图文/OCR 节点） |
| `cuda13` | `deploy/Dockerfile.cuda` | `amd64`、`arm64` | 约 `2.84 GB`（ARM64），CUDA 13.0 + TensorRT + ASR + cluster |

打 `vX.Y.Z` Tag 时会额外生成 `:X.Y.Z`、`:X.Y`、`:X.Y.Z-<variant>`、`:X.Y-<variant>` 以及每次构建的 `:sha-<7>-<variant>`。

## 启动方式

### 1. 单机 CPU（默认 SQLite）

```bash
docker compose -f deploy/docker-compose.yml up -d
```

### 2. 单机 GPU（NVIDIA CUDA 13）

支持 `linux/amd64` 与 `linux/arm64`（如 DGX Spark GB10）：

```bash
docker compose -f deploy/docker-compose.cuda.yml up -d
```

### 3. 多副本集群（PostgreSQL / MySQL + Redis + S3）

详见 [deploy/README.md](../../deploy/README.md) 与 [deploy/docker-compose.cluster.yml](../../deploy/docker-compose.cluster.yml)。

## 模型挂载目录

模型**不**包含在镜像中，建议只读挂载到 `/models`：

```text
/models/
├── i3model.onnx            # L1 快筛视觉模型（86 MB，必选）
├── freepik-nsfw-448.onnx   # L1 精判模型（331 MB，可选）
├── marqo-nsfw-384.onnx     # 备选视觉模型（22 MB，可选）
├── ppocrv5/                # PP-OCRv5_mobile 模型与字典（约 21 MB，可选）
└── qwen3-asr-0.6b/         # Qwen3-ASR-0.6B 模型（约 1.8 GB，可选）
```

> 在 DGX Spark CUDA 上导出 `marqo` / `freepik` 请保持 FP32；`onnxconverter_common` FP16 在 `marqo` 上会出现 `Cast` 错误，在 `freepik` 上会 CUDA 溢出。

CLI 本地运行时按以下顺序查找模型：`--model` / 环境变量 → 当前目录或程序同级 `./model` → 本地缓存（Windows `%LOCALAPPDATA%\nsfwrs`，Linux/macOS `~/.cache/nsfwrs`）→ 自动下载（`d` / `m2` / `i3` 从 GitHub 下载，失败回退至 [nsfwpy](https://github.com/HG-ha/nsfwpy)）。

## 常用环境变量

核心变量均以 `NSFWRS_*` 命名（部分旧模型参数兼容 `NSFWARS_*` / `NSFWPY_*` 回退）：

### 核心与模型
| 变量 | 说明 | 默认值 / 示例 |
| --- | --- | --- |
| `NSFWRS_DEVICE` | 推理后端 | `auto` / `cpu` / `cuda` / `tensorrt` / `dml` / `coreml` / `openvino` |
| `NSFWRS_MODEL_TYPE` | 主视觉模型类型 | `d` / `m2` / `i3` / `marqo` / `freepik` |
| `NSFWRS_ONNX_MODEL` | 主视觉模型路径 | `/models/i3model.onnx` |
| `NSFWRS_MANIFEST` | 可选自定义模型 JSON 清单 | 空 |
| `NSFWRS_REFINE_MODEL_TYPE` / `NSFWRS_REFINE_MODEL` | 级联精判模型类型与路径 | 如 `freepik` + `/models/freepik-nsfw-448.onnx` |
| `NSFWRS_CASCADE_THRESHOLD` | 触发精判阈值 | `0.10` |
| `NSFWRS_OFFLINE` | `1` 时物理阻断全部外网请求 | 镜像默认 `1` |
| `NSFWRS_VERIFY_SHA256` / `NSFWRS_EXPECTED_SHA256` | 模型校验开关与期望摘要 | `1` |
| `NSFWRS_BATCH_SIZE` / `NSFWRS_TILING` | 批大小与自适应切块 | `4` / `1` |

### 多模态与 L2 复核
| 变量 | 说明 |
| --- | --- |
| `NSFWRS_OCR_ENABLED` / `NSFWRS_OCR_DIR` | 开启 PP-OCRv5 及模型目录（如 `/models/ppocrv5`） |
| `NSFWRS_QR_ENABLED` | 开启二维码识别（`rqrr`） |
| `NSFWRS_ASR_ENABLED` / `NSFWRS_ASR_MODEL_DIR` / `NSFWRS_ASR_THREADS` | 开启 `Qwen3-ASR-0.6B`、模型目录及线程数（建议 `8`） |
| `NSFWRS_L2_URL` / `NSFWRS_L2_MODEL` / `NSFWRS_L2_MODE` / `NSFWRS_L2_TRIGGER` | 本地 Ollama / OpenAI 兼容 VLM 复核（如 `http://host.docker.internal:11434/api/chat`、`qwen4:35b-a3b`、`ollama`、`review`） |

### 鉴权与安全
| 变量 | 说明 |
| --- | --- |
| `NSFWRS_AUTH_MODE` | 设 `required` 强制登录鉴权（创建首个用户后也会自动启用） |
| `NSFWRS_ADMIN_USER` / `NSFWRS_ADMIN_PASSWORD` | 首次启动自动创建初始管理员账号 |
| `NSFWRS_API_KEY` | 可选全局环境变量 API Key（设置后 `/v2/auth/setup` 必须携带该密钥） |
| `NSFWRS_CORS_ORIGINS` | 跨域白名单（未设置时禁用，`*` 表示放行） |

### 存储、集群与限流
| 变量 | 说明 |
| --- | --- |
| `NSFWRS_DB_PATH` | 单机 SQLite WAL 路径（`/data` 存在时默认 `/data/nsfwrs.db`） |
| `NSFWRS_DB_URL` | 集群数据库连接串（`postgres://` / `mysql://` / `mariadb://`） |
| `NSFWRS_REDIS_URL` | 共享缓存、`list_gen` 失效与 Pub/Sub 配置热同步 |
| `NSFWRS_DB_CONFIG_SYNC` | 单机 SQLite 下强制开启 DB 配置同步（集群 DB 自动开启） |
| `NSFWRS_EVIDENCE_DIR` | 本地证据缩略图目录（`/data/evidence`） |
| `NSFWRS_OSS_{ENDPOINT,BUCKET,REGION,ACCESS_KEY,SECRET_KEY,PREFIX}` | S3 兼容证据存储（MinIO / RustFS / 阿里云 OSS） |
| `NSFWRS_POLICY_DIR` / `NSFWRS_WORDLIST_DIR` | 外部挂载策略与词库目录 |
| `NSFWRS_AUDIT_RETENTION_DAYS` | 审计保留天数（默认 `180`） |
| `NSFWRS_HOST` / `NSFWRS_PORT` | 监听地址与端口（容器默认 `0.0.0.0:18080`） |
| `NSFWRS_MAX_CONCURRENCY` | 单容器并发推理槽位（默认 `4`；4 核 CPU 建议 `2`） |
| `NSFWRS_MAX_IMAGE_BYTES` / `NSFWRS_MAX_VIDEO_BYTES` | 上传大小上限（默认 `20 MiB` / `500 MiB`） |
| `NSFWRS_MAX_IMAGE_DIM` / `NSFWRS_MAX_GIF_DIM` / `NSFWRS_MAX_GIF_FRAMES` | 解码防炸弹阈值 |
| `NSFWRS_FFMPEG_TIMEOUT_SECS` / `NSFWRS_GPU_MEM_LIMIT` / `NSFWRS_TRT_MAX_WORKSPACE` | 超时与显存上限 |
