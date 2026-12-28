> [中文](deployment.md) · [English](../en/deployment.md)

# 部署与配置

## 1. 模型下载与准备（必读）

模型文件**不会**打进二进制或 Docker 镜像。离线/容器部署前请先准备好模型目录，再只读挂载至容器的 `/models`：

```text
/models/
├── i3model.onnx            # L1 快筛视觉模型（86 MB，支持自动下载）
├── m2model.onnx            # 轻量视觉模型（9.9 MB，可选，支持自动下载）
├── model.onnx              # 旧版视觉模型（24 MB，可选，支持自动下载）
├── freepik-nsfw-448.onnx   # L1 精判模型（331 MB，推荐，需脚本导出）
├── freepik-nsfw-448.json   # freepik 同名清单
├── marqo-nsfw-384.onnx     # 备选视觉模型（22 MB，推荐，需脚本导出）
├── marqo-nsfw-384.json     # marqo 同名清单
├── ppocrv5/                # PP-OCRv5_mobile（约 21 MB，可选）
│   ├── det.onnx            # 4.7 MB
│   ├── rec.onnx            # 16 MB
│   └── rec_dict.txt        # 73 KB
└── qwen3-asr-0.6b/         # Qwen3-ASR-0.6B（约 1.8 GB，可选）
    ├── model.safetensors
    ├── config.json
    ├── generation_config.json
    ├── preprocessor_config.json
    ├── tokenizer_config.json
    ├── vocab.json
    └── merges.txt
└── guard/                  # 文本语义安全护栏与提示词注入检测（可选）
    ├── yufeng-xguard-0.6b-onnx/        # YuFeng-XGuard-Reason-0.6B FP16 risk_logsumexp（约 1.4 GB）
    │   ├── model.onnx
    │   ├── model.onnx.data
    │   ├── guard_meta.json             # 必须为 output_mode: "risk_logsumexp"，含 SHA-256
    │   ├── tokenizer.json
    │   ├── tokenizer_config.json
    │   ├── special_tokens_map.json
    │   ├── LICENSE
    │   └── README.md
    └── prompt-injection-cjk-small/     # prompt-injection-guard-cjk-small（INT8 约 229 MB）
        ├── model_quantized.onnx        # CPU 默认加载 INT8；可另下载 FP32 model.onnx（563 MB）
        ├── config.json
        ├── tokenizer.json
        ├── tokenizer_config.json
        ├── special_tokens_map.json
        ├── LICENSE
        └── README.md
```

### 一键下载（推荐）

使用内置脚本 [scripts/download_models.sh](../../scripts/download_models.sh) 直接拉取到 `./models/`（幂等跳过已存在文件）：

```bash
# 仅下载基础视觉模型（i3model.onnx，86 MB）
./scripts/download_models.sh --vision

# 下载视觉 + PP-OCRv5（21 MB）+ Qwen3-ASR-0.6B（1.8 GB）
./scripts/download_models.sh --all

# 下载文本安全护栏（YuFeng-XGuard-Reason-0.6B + prompt-injection-cjk-small INT8，默认 ModelScope）
./scripts/download_models.sh --guard
# 若需额外下载 PI-CJK FP32 权重：NSFWRS_INJECTION_DOWNLOAD_FP32=1 ./scripts/download_models.sh --guard
# 若需从上游仓库现场导出（不经 ModelScope）：./scripts/download_models.sh --guard --source upstream

# 国内镜像加速示例
HF_ENDPOINT=https://hf-mirror.com NSFWRS_USE_CHINA_MIRROR=1 ./scripts/download_models.sh --all

# 可选：离线导出 Marqo（22 MB）+ Freepik（331 MB）现代视觉模型
# ./scripts/download_models.sh --modern
```

### 各模型手动获取方式

1. **基础视觉模型 `i3` / `m2` / `d`（内置自动下载 + 可手动下载）**
   - 非离线模式下 CLI 首次运行会自动按以下顺序查找并下载：
     1. `--model` / `NSFWRS_ONNX_MODEL` 指定路径
     2. 当前目录或可执行文件同级 `./model`
     3. 本地缓存（Windows：`%LOCALAPPDATA%\nsfwrs`；Linux/macOS：`~/.cache/nsfwrs`）
     4. 从 `https://github.com/HG-ha/nsfwrs/raw/main/model/<file>` 下载（失败自动回退 `HG-ha/nsfwpy`）；支持 `NSFWRS_USE_CHINA_MIRROR=1` 或 `NSFWRS_GITHUB_MIRROR` 自定义加速镜像。
   - 容器离线部署建议直接手动下载到宿主机 `./models/`：

   ```bash
   mkdir -p models
   curl -fsSL -o models/i3model.onnx \
     https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx
   # 可选：同时拉取 m2 / d
   # curl -fsSL -o models/m2model.onnx https://github.com/HG-ha/nsfwrs/raw/main/model/m2model.onnx
   # curl -fsSL -o models/model.onnx https://github.com/HG-ha/nsfwrs/raw/main/model/model.onnx
   ```

   > 若直接 `git clone` 仓库，请先执行 `git lfs pull`，否则 `model/*.onnx` 只是 LFS 指针文件（程序启动时会自动识别并拒绝指针文件）。

2. **推荐视觉模型 `marqo` / `freepik`（无内置直链，需离线导出）**
   - 上游许可证干净（`Marqo/nsfw-image-detection-384` Apache-2.0、`Freepik/nsfw_image_detector` MIT），在有网机器执行：

   ```bash
   pip install torch timm huggingface_hub onnx onnxruntime numpy pillow
   python3 scripts/export_models.py --models marqo freepik --out-dir ./models
   ```

   - 导出后会自动生成 `.onnx`、同名 `.json` 清单以及 `licenses/` 审计快照。
   - > 在 DGX Spark CUDA 上请保持 **FP32**（`marqo` 22 MB、`freepik` 331 MB）；`onnxconverter_common` FP16 在 `marqo` 上会出现 `Cast` 错误，在 `freepik` 上会 CUDA 溢出。

3. **OCR 模型 `ppocrv5/`（可选，约 21 MB）**
   - 直接运行 `./scripts/download_models.sh --ocr` 即可从 `PaddlePaddle/PP-OCRv5_mobile_{det,rec}_onnx`（Apache-2.0）拉取 `det.onnx`、`det.yml`、`rec.onnx`、`rec.yml` 并自动从 `rec.yml` 提取生成 `rec_dict.txt`。也可手动下载后放入 `./models/ppocrv5/`，设置 `NSFWRS_OCR_ENABLED=1` 与 `NSFWRS_OCR_DIR=/models/ppocrv5`。

4. **音频 ASR 模型 `qwen3-asr-0.6b/`（可选，约 1.8 GB）**
   - 使用 Apache-2.0 的 `Qwen/Qwen3-ASR-0.6B`：

   ```bash
   pip install huggingface_hub
   huggingface-cli download Qwen/Qwen3-ASR-0.6B --local-dir ./models/qwen3-asr-0.6b
   ```

   - 国内可先设置 `export HF_ENDPOINT=https://hf-mirror.com`。

5. **L2 视觉大模型（可选）**
   - 不挂载在 `nsfwrs` 容器内，需独立部署 Ollama / vLLM 等服务（例如 `ollama pull qwen4:35b-a3b`），并通过 `NSFWRS_L2_URL` 与 `NSFWRS_L2_MODEL` 对接。

---

## 2. 系统环境依赖

### 使用 Docker（推荐）
- **`cpu` / `cpu-lite`**：宿主机只需安装 Docker（镜像基于 `ubuntu:24.04`，已内置 `ffmpeg`、`curl` 与 `libopenblas0`；无需关心宿主机 glibc 版本）。
- **`cuda13`**：宿主机需安装 **NVIDIA Container Toolkit** 与支持 **CUDA 13.0** 的驱动（镜像基于 `nvidia/cuda:13.0.0-base-ubuntu24.04`，已内置 `cuda-cudart-13-0`、`libcublas-13-0`、`libcurand-13-0`、`libcudnn9-cuda-13` 及 ORT CUDA/TensorRT Provider；驱动最低兼容声明 `>= 535`，推荐 `>= 580`）。
- 宿主机数据目录权限：容器以非 root 用户 **`uid=10001`** 运行，Linux 下挂载 `./data` 前请执行 `chown -R 10001:10001 ./data`。

### 直接运行 Release 二进制
| 平台 / 产物 | 系统与运行库要求 |
| --- | --- |
| **Linux `x86_64`**（`nsfwrs-0.3.0-linux-x86_64`） | **`glibc >= 2.39`**、`libstdc++`（**`GLIBCXX >= 3.4.31`**）、`libgcc_s.so.1`（即 Ubuntu 24.04+ / Debian 13+；**不支持** Ubuntu 22.04 `glibc 2.35` 或 CentOS 7/8，老系统请改用 Docker）。该 Release 未开启 `asr`，**不需要** `libopenblas`；TLS 使用 `rustls`，**不需要** OpenSSL 运行时库。 |
| **Linux 自行开启 `--features asr`** | 除上述条件外，另需 `libopenblas0`（及 `libgfortran5`）。 |
| **Windows `x86_64`**（`-cpu.exe` / `-gpu.exe`） | Windows 10 `1903+` / Windows 11（64 位）；`-gpu.exe` 依赖系统内置 **DirectML**（兼容 NVIDIA / AMD / Intel 显卡，无需安装 CUDA）。 |
| **音视频审核（全平台裸机）** | 需要 `PATH` 中安装 **`ffmpeg` 与 `ffprobe`**（镜像内置 `6.1.1`，亦已实测兼容 `9.x`）；仅做图片/文字审核时无需安装。 |

> 另注：源码编译开启 `--features asr` 时，需要 `build-essential`、`pkg-config`、`libopenblas-dev`；`web/` 控制台构建需要 Node.js `22+`。

---

## 3. Docker 镜像（多架构）

仓库通过 `.github/workflows/docker.yml` 在原生 `linux/amd64` 与 `linux/arm64` runner 上构建多架构 manifest，并同步推送至 **GHCR**（`ghcr.io/hg-ha/nsfwrs`）和 **Docker Hub**（若配置了对应 Secret）：

| 标签 | Dockerfile | 架构 | 说明 |
| --- | --- | --- | --- |
| `cpu`、`latest` | `deploy/Dockerfile.cpu`（`ENABLE_ASR=1`） | `amd64`、`arm64` | 约 `593 MB`（ARM64），含 OCR + QR + ASR + cluster |
| `cpu-lite` | `deploy/Dockerfile.cpu`（`ENABLE_ASR=0`） | `amd64`、`arm64` | 精简 CPU 版，不含 ASR（适合纯图文/OCR 节点） |
| `cuda13` | `deploy/Dockerfile.cuda` | `amd64`、`arm64` | 约 `2.84 GB`（ARM64），CUDA 13.0 + TensorRT + ASR + cluster |

打 `vX.Y.Z` Tag 时会额外生成 `:X.Y.Z`、`:X.Y`、`:X.Y.Z-<variant>`、`:X.Y-<variant>` 以及每次构建的 `:sha-<7>-<variant>`。

## 4. 启动方式

### 单机 CPU（默认 SQLite）

```bash
docker compose -f deploy/docker-compose.yml up -d
```

### 单机 GPU（NVIDIA CUDA 13）

支持 `linux/amd64` 与 `linux/arm64`（如 DGX Spark GB10）：

```bash
docker compose -f deploy/docker-compose.cuda.yml up -d
```

### 多副本集群（PostgreSQL / MySQL + Redis + S3）

详见 [deploy/README.md](../../deploy/README.md) 与 [deploy/docker-compose.cluster.yml](../../deploy/docker-compose.cluster.yml)。

## 5. 常用环境变量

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
| `NSFWRS_USE_CHINA_MIRROR` / `NSFWRS_GITHUB_MIRROR` | 自动下载时的镜像加速 | 默认按时区自动判断 |
| `NSFWRS_BATCH_SIZE` / `NSFWRS_TILING` | 批大小与自适应切块 | `4` / `1` |

### 文本安全护栏与提示词注入
| 变量 | 说明 | 默认值 / 示例 |
| --- | --- | --- |
| `NSFWRS_MODELS_DIR` | 模型根目录（同时用于护栏目录路径防穿越校验） | `/models` |
| `NSFWRS_GUARD_ENABLED` / `NSFWRS_GUARD_DIR` | 开启 YuFeng-0.6B 护栏及目录 | `1` / `/models/guard/yufeng-xguard-0.6b-onnx` |
| `NSFWRS_GUARD_DEVICE` | YuFeng 推理设备 | 跟随主服务 `NSFWRS_DEVICE` |
| `NSFWRS_GUARD_REVIEW_THRESHOLD` / `NSFWRS_GUARD_BLOCK_THRESHOLD` | YuFeng 全局复核 / 拦截阈值 | 见系统设置 |
| `NSFWRS_GUARD_MAX_SEQ_LEN` / `NSFWRS_GUARD_MAX_CHUNKS` | 序列上限（`512..4096`）与滑窗块数上限（`1..16`；默认覆盖约 `38.9 KB` / `1.3 万` 中文字符） | `2048` / `10` |
| `NSFWRS_GUARD_INTRA_THREADS` / `NSFWRS_GUARD_CONCURRENCY` | ONNX 线程数与并发许可数 | `clamp(cpu/4,1,4)` / `2` |
| `NSFWRS_INJECTION_ENABLED` / `NSFWRS_INJECTION_DIR` | 开启 PI-CJK 注入检测及目录 | `1` / `/models/guard/prompt-injection-cjk-small` |
| `NSFWRS_INJECTION_DEVICE` / `NSFWRS_INJECTION_QUANTIZED` | PI-CJK 设备与 INT8 量化开关（`0` 强制 FP32） | `cpu` / CPU 默认优先 INT8 |
| `NSFWRS_INJECTION_REVIEW_THRESHOLD` / `NSFWRS_INJECTION_BLOCK_THRESHOLD` | PI-CJK 全局复核 / 拦截阈值 | 见系统设置 |
| `NSFWRS_INJECTION_MAX_SEQ_LEN` / `NSFWRS_INJECTION_MAX_CHUNKS` | 序列上限（`128..2048`）与滑窗块数上限（`1..16`） | `512` / `6` |
| `NSFWRS_INJECTION_INTRA_THREADS` / `NSFWRS_INJECTION_CONCURRENCY` | ONNX 线程数与并发许可数 | `clamp(cpu/4,1,4)` / `2` |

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
