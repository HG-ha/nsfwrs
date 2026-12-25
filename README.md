<div align="center">
  <img src="assets/logo.svg" width="64" height="64" alt="nsfwrs logo" />
  <h1>nsfwrs</h1>
  <p>基于 Rust 的离线优先多模态内容审核服务与 CLI（图片 · 视频 · 文字 · 音频）</p>
  <p>
    <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg" /></a>
    <img alt="Rust" src="https://img.shields.io/badge/rust-stable-orange.svg" />
    <img alt="Docker Multi-Arch" src="https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ED.svg" />
  </p>
</div>

由 [nsfwpy](https://github.com/HG-ha/nsfwpy) 演进重构，集成 ONNX Runtime、PP-OCRv5 + 二维码识别、内嵌字幕解析、Qwen3-ASR 语音转写、可选本地 L2 大模型复核、多项目鉴权、证据留痕及集群后端（PostgreSQL / MySQL / Redis）。

程序名为 `nsfwrs`。模型**不会**打进二进制或 Docker 镜像。查找顺序：`--model` / 环境变量 → 当前目录或程序同级 `./model` → 本地缓存（Windows 为 `%LOCALAPPDATA%\nsfwrs`，Linux/macOS 为 `~/.cache/nsfwrs`）→ 自动下载（`d` / `m2` / `i3` 从 GitHub 下载，失败回退至 [nsfwpy](https://github.com/HG-ha/nsfwpy)）。

- **现代视觉模型（`marqo` / `freepik`）**：可通过 `scripts/export_models.py` 将 Apache-2.0 的 `Marqo/nsfw-image-detection-384` 与 MIT 的 `Freepik/nsfw_image_detector` 导出为动态 batch ONNX 及同名 `.json` 清单。

## 适用场景

- **UGC 社区与内容平台**：低成本初筛用户上传的头像、帖子配图、评论、短视频和语音消息。
- **垂直业务防误杀**：内置电商、二次元、游戏、医疗、综合等分领域策略与白名单（`ecommerce` / `anime` / `gaming` / `medical`），避免“一刀切”误拦泳装模特、插画立绘、游戏术语或科普内容。
- **内网隔离与数据合规**：默认 `NSFWRS_OFFLINE=1` 物理阻断外网请求，数据不出内网；自带审计留痕、证据图本地/S3 对象存储与多项目权限隔离。
- **混合架构降本**：用本地规则 + 轻量视觉模型过滤 90%+ 明确样本，仅将灰区 `review` 标记交给本地 L2 VLM 或上层人工复核系统处理。

## 界面预览

内置零外部 CDN 的 React 19 管理台（访问 `GET /ui`）：

| 总览仪表盘 | 文字审核（归一化 + 规则 + 消误杀） |
| :---: | :---: |
| ![总览仪表盘](assets/screenshots/dashboard.png) | ![文字审核](assets/screenshots/text-moderation.png) |

| 策略与词库（7 套预设 + 8 套示例词库） | 审计日志（四模态留痕与证据查看） |
| :---: | :---: |
| ![策略与词库](assets/screenshots/policies.png) | ![审计日志](assets/screenshots/audit-logs.png) |

## 核心能力

- **图片审核**：两级 L1 级联（`i3` 快筛 → `freepik` / `marqo` 精判）、长图/拼图自适应切块、SHA-256 + dHash L0 黑白名单、Redis/SQLite 缓存及进程内单飞合并（防并发击穿），并带安全解码上限与 GIF 解压炸弹防护。
- **视频审核**：单次流式 `ffmpeg` 管线（结合 `ffprobe` 元数据/旋转识别与优雅退出）、全时长自适应采样、关键帧/场景切换模式、多轨内嵌字幕（SRT/ASS）、多帧 OCR + 二维码及可选音轨 ASR。
- **文字与 OCR/ASR 规则引擎**：单遍规范化（全角、形近字、零宽字符、繁转简）、`aho-corasick` 拦截/复核/白名单匹配（含短 ASCII 词边界）、正则规则（手机号/引流联系方式/外链）、最长 200k 字符滑窗及重复刷屏检测。
- **音频审核**：可选 `asr` 特性（纯 Rust CPU 后端 `qwen-asr`，OpenBLAS + ARM64 `NEON`/`DotProd`），用 `Qwen3-ASR-0.6B` 转写后接入统一文本规则引擎。
- **可选 L2 视觉大模型复核**：支持本地 Ollama 或 OpenAI 兼容接口对灰区 `review` 样本按领域 rubric 复判（严格离线可用、禁用重定向并做 SSRF 防护）。
- **内置控制台（零外部 CDN）**：React 19 + Vite + TypeScript 编译后内嵌进二进制（`GET /ui`），包含仪表盘、工作台（Canvas 缩略图降采样）、文字/音频测试、复核队列、黑白名单、策略词库编辑器、审计日志、实时任务、项目与账号管理、系统设置（乐观锁 `expected_config_version`）及 API 文档（`GET /docs`）。
- **多项目平台与集群模式**：多角色鉴权（`admin` / `reviewer` / `viewer`、项目级 API Key、环境变量 API Key、Argon2 密码、HttpOnly Cookie、登录限流）、本地或 S3 兼容对象存储（MinIO / RustFS / 阿里云 OSS）留痕；默认单机 SQLite WAL，开启 `--features cluster` 后可选 `postgres://` / `mysql://` / `mariadb://` 与 Redis 缓存及 Pub/Sub 配置热同步。
- **灵活的复核策略**：默认无状态 `flag_only`，立即返回判定结果并附带 `review` 标记交由上层业务处理；亦支持 `sync_pass`、`sync_block`、`allow_and_review` 与带 SLA 过期的 `hold_and_review`。

## Docker 镜像（多架构自动构建）

GitHub Actions（`.github/workflows/docker.yml`）在原生 `linux/amd64` 与 `linux/arm64` runner 上构建并合并多架构 manifest，同步推送至 **GHCR**（`ghcr.io/hg-ha/nsfwrs`）和 **Docker Hub**（配置 `DOCKERHUB_USERNAME` 与 `DOCKERHUB_TOKEN` Secret 后启用；可选 `vars.DOCKERHUB_IMAGE` 自定义镜像名）：

| 标签 | Dockerfile | 架构 | 说明 |
| --- | --- | --- | --- |
| `cpu`、`latest` | `Dockerfile.cpu`（`ENABLE_ASR=1`） | `amd64`、`arm64` | 约 593 MB（ARM64），含 OCR + QR + ASR + cluster |
| `cpu-lite` | `Dockerfile.cpu`（`ENABLE_ASR=0`） | `amd64`、`arm64` | 精简 CPU 版，不含 ASR（适合纯图文/OCR 节点） |
| `cuda13`、`spark-cuda13` | `Dockerfile.spark` | `amd64`、`arm64` | 约 2.84 GB（ARM64），CUDA 13.0 + TensorRT + ASR + cluster |

### 快速启动

```bash
# 单机 CPU（外部挂载模型、数据与配置目录）
docker compose -f docker-compose.yml up -d

# NVIDIA DGX Spark / CUDA 13
docker compose -f docker-compose.spark.yml up -d

# 多副本集群（PostgreSQL / MySQL + Redis + Nginx）
# 详见 deploy/README.md 与 deploy/docker-compose.cluster.yml
```

## 实测性能（ARM64 20 vCPU / DGX Spark，镜像不含模型）

| 指标 | `nsfwrs:cpu`（20 vCPU / 4 vCPU） | `nsfwrs:spark-cuda13` |
| --- | --- | --- |
| 镜像体积 | **593 MB**（可执行文件 `38 MB`） | **2.84 GB** |
| 冷启动（4 模型全开） | `1.66 s` | — |
| 内存占用（空闲 → 压测后） | `2.74 → 3.26 GiB`（4 vCPU：`2.53 → 2.88 GiB`） | — |
| 文本规则（`/v2/classify-text`） | `1,953 QPS`（`p50 3.8 ms`）/ `1,386 QPS` | — |
| 图片热缓存（`l0-cache`） | `682 QPS`（`p50 11.7 ms`，SQLite） | — |
| 图片纯视觉（无缓存） | `20.8 QPS`（`c=1: 67.6 ms`）/ `15.5 QPS` | — |
| 图片视觉 + OCR + QR（无缓存） | `10.4 QPS`（`c=1: 237 ms`）/ `9.25 QPS` | — |
| 音频 ASR（`Qwen3-ASR-0.6B`，CPU） | `1.62 QPS`（`619 ms`）/ `0.49 QPS`（`2.04 s`） | `629–743 ms`（同样跑在 CPU） |
| 四路视频（`test_4ch.mp4`） | `2.34 s`（20 vCPU） | **`1.24 s`** |

> 部署建议：中小流量图文场景直接用 `nsfwrs:cpu` 多副本（如 4 vCPU / 4 GB）性价比最高；视频流量大或需要开启本地 L2 VLM 复核时建议上 `cuda13`；由于当前 `qwen-asr` 后端在两个镜像中均运行于 CPU，高频音频场景建议单独扩 8+ 核 CPU 副本。

## 源码构建

```bash
# 1. 构建内嵌前端控制台（零外部 CDN）
cd web && npm ci && npm run build && cd ..

# 2. 构建 Rust 服务/CLI（可选特性：cpu、cuda、tensorrt、directml、coreml、openvino、asr、cluster、embed-ort）
ORT_DYLIB_PATH=/path/to/libonnxruntime.so ./build.sh

# DGX Spark（aarch64，CUDA 13）
ORT_DYLIB_PATH=/path/to/libonnxruntime.so ./scripts/build_spark_arm64.sh cuda
```

Windows 单文件构建：`build.bat` → `dist\cpu\nsfwrs-cpu.exe`、`dist\gpu\nsfwrs-gpu.exe`。

### 离线导出新视觉模型

```bash
python3 scripts/export_models.py --models marqo freepik --out-dir model/
nsfwrs --offline -t freepik --model model/freepik-nsfw-448.onnx --v2 photo.jpg
```

> 在 DGX Spark CUDA 上请保持 FP32（`marqo` 22 MB、`freepik` 331 MB）；`onnxconverter_common` FP16 在 `marqo` 上会出现 `Cast` 错误，在 `freepik` 上会 CUDA 溢出。

## 命令行用法

```bash
nsfwrs image.jpg
nsfwrs --v2 -t marqo image.jpg
nsfwrs video.mp4 --fps 1.0 -f 120 --scene-threshold 0.35
nsfwrs --offline --web --host 0.0.0.0 --port 18080
```

视频（`mp4` / `mkv` / `webm` / `mov` / `avi` / `wmv` / `flv`）和音频解析依赖 **`PATH` 中的 `ffmpeg` / `ffprobe`**。

## API 概览

- **页面与状态**：`GET /ui`、`GET /docs`、`GET /openapi.json`、`GET /health`（开启鉴权且未登录时仅返回最小字段 `status` / `auth_required` / `version`）
- **审核接口**：
  - `POST /v2/classify` — 图片审核（`image`, `profile?`, `trust_level?`, `review_policy?`, `audit_mode?`, `tile?`, `use_ocr?`, `use_qr?`, `use_l2?`, `use_cache?`, `use_cloud?`）
  - `POST /v2/classify-text` — 文本审核（JSON `{ text, profile?, trust_level?, review_policy?, use_l2?, use_cloud? }`）
  - `POST /v2/classify-audio` — 音频审核（`file`/`audio`, `profile?`, `language?`, `review_policy?`, `use_l2?`, `use_cloud?`）
  - `POST /classify-video` — 视频审核（`video`, `profile?`, `audit_mode?`, `use_ocr?`, `use_qr?`, `use_subtitles?`, `use_asr?`, `fps?`, `max_frames?`, `scene_threshold?`, `keyframes_only?`, `batch_size?`, `top_k?`）
  - 兼容接口：`POST /classify`、`POST /classify-many`（单次最多 32 张）
- **策略与词库**：`GET/PUT/DELETE /v2/profiles`、`GET/PUT/DELETE /v2/wordlists`、`POST /v2/admin/reload`
- **黑白名单、复核、审计与任务**：`/v2/lists`、`/v2/review/queue`、`/v2/review/:id/resolve`、`/v2/audit/logs`、`/v2/jobs`、`/v2/dashboard`、`/v2/stats`、`/v2/evidence/:audit_id`
- **平台与鉴权**：`/v2/auth/{me,setup,login,logout}`、`/v2/projects`、`/v2/users`、`/v2/settings`（支持 `expected_config_version` 乐观锁）、`/v2/settings/test-{storage,l2,webhook}`

内置 7 套策略（`config/profiles/*.json`）：`default`、`all_in_one`、`ecommerce`、`anime`、`gaming`、`medical`、`strict_public`。
内置 8 套示例词库包（`config/wordlists/*.txt`）：`common`、`contraband`、`ecommerce`、`fraud`、`gaming`、`harassment`、`medical`、`politics`。生产合规词库请通过 `NSFWRS_WORDLIST_DIR` 外部挂载。

## 常用环境变量

核心变量均以 `NSFWRS_*` 命名（部分旧模型参数仍兼容 `NSFWARS_*` / `NSFWPY_*` 回退）：

- **核心与模型**：`NSFWRS_DEVICE`、`NSFWRS_MODEL_TYPE`、`NSFWRS_ONNX_MODEL`、`NSFWRS_MANIFEST`、`NSFWRS_REFINE_MODEL_TYPE`、`NSFWRS_REFINE_MODEL`、`NSFWRS_CASCADE_THRESHOLD`（默认 `0.10`）、`NSFWRS_OFFLINE`（`1`）、`NSFWRS_VERIFY_SHA256`（`1`）、`NSFWRS_BATCH_SIZE`、`NSFWRS_TILING`
- **多模态与 L2**：`NSFWRS_OCR_ENABLED`、`NSFWRS_OCR_DIR`、`NSFWRS_QR_ENABLED`、`NSFWRS_ASR_ENABLED`、`NSFWRS_ASR_MODEL_DIR`、`NSFWRS_ASR_THREADS`、`NSFWRS_L2_URL`、`NSFWRS_L2_MODEL`、`NSFWRS_L2_MODE`、`NSFWRS_L2_TRIGGER`
- **鉴权与安全**：`NSFWRS_AUTH_MODE`（`required`）、`NSFWRS_ADMIN_USER`、`NSFWRS_ADMIN_PASSWORD`、`NSFWRS_API_KEY`、`NSFWRS_CORS_ORIGINS`
- **存储与集群**：`NSFWRS_DB_PATH`（默认 `/data/nsfwrs.db`）、`NSFWRS_DB_URL`（`postgres://` / `mysql://` / `mariadb://`）、`NSFWRS_REDIS_URL`、`NSFWRS_DB_CONFIG_SYNC`、`NSFWRS_EVIDENCE_DIR`、`NSFWRS_OSS_{ENDPOINT,BUCKET,REGION,ACCESS_KEY,SECRET_KEY,PREFIX}`、`NSFWRS_POLICY_DIR`、`NSFWRS_WORDLIST_DIR`、`NSFWRS_AUDIT_RETENTION_DAYS`（`180`）
- **限流与调优**：`NSFWRS_HOST`、`NSFWRS_PORT`、`NSFWRS_MAX_CONCURRENCY`（`4`）、`NSFWRS_MAX_IMAGE_BYTES`（`20 MiB`）、`NSFWRS_MAX_VIDEO_BYTES`（`500 MiB`）、`NSFWRS_MAX_IMAGE_DIM`、`NSFWRS_MAX_GIF_DIM`、`NSFWRS_FFMPEG_TIMEOUT_SECS`、`NSFWRS_GPU_MEM_LIMIT`、`NSFWRS_TRT_MAX_WORKSPACE`

## 本地验证

```bash
cargo test --workspace --no-default-features --features cpu,load-dynamic
cargo check -p nsfwrs-cli --no-default-features --features cpu,load-dynamic,cluster
cargo check -p nsfwrs-api --no-default-features --features cpu,load-dynamic,asr
cd web && npm run build
```

许可证与第三方声明详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
