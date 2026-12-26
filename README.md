<div align="center">
  <img src="assets/logo.svg" width="64" height="64" alt="nsfwrs logo" />
  <h1>nsfwrs</h1>
  <p>基于 Rust 的离线优先多模态内容审核服务与 CLI（图片 · 视频 · 文字 · 音频）</p>
  <p><strong>中文</strong> · <a href="README.en.md">English</a></p>
  <p>
    <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg" /></a>
    <img alt="Rust" src="https://img.shields.io/badge/rust-stable-orange.svg" />
    <img alt="Docker Multi-Arch" src="https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ED.svg" />
  </p>
</div>

由 [nsfwpy](https://github.com/HG-ha/nsfwpy) 演进重构，面向自建/内网部署场景，提供四模态检测、零外部 CDN 管理控制台、策略词库、多项目鉴权、证据留痕以及可选 PostgreSQL / MySQL / Redis 集群模式。

## 适用场景

- **UGC 社区与内容平台**：低成本初筛用户头像、配图、评论、短视频和语音消息。
- **垂直业务防误杀**：内置电商、二次元、游戏、医疗等分领域策略与白名单，避免“一刀切”。
- **内网隔离与数据合规**：默认 `NSFWRS_OFFLINE=1` 物理阻断外网请求，支持审计留痕与本地/S3 证据存储。
- **混合降本**：本地规则与轻量视觉模型过滤绝大多数明确样本，仅将灰区 `review` 标记交给 L2 大模型或上层复核系统。

## 界面预览

内置零外部 CDN 的 React 19 控制台（启动后访问 `GET /ui`）：

| 总览仪表盘 | 文字审核（归一化 + 规则 + 消误杀） |
| :---: | :---: |
| ![总览仪表盘](assets/screenshots/dashboard.png) | ![文字审核](assets/screenshots/text-moderation.png) |

| 策略与词库（7 套预设 + 8 套示例词库） | 审计日志（四模态留痕与证据查看） |
| :---: | :---: |
| ![策略与词库](assets/screenshots/policies.png) | ![审计日志](assets/screenshots/audit-logs.png) |

## 核心特性

- **图片**：两级 L1 级联（`i3` → `freepik` / `marqo`）、长图/拼图自适应切块、SHA-256 + dHash 黑白名单、缓存单飞合并、安全解码与 GIF 炸弹防护。
- **视频**：单次流式 `ffmpeg` 管线、全时长自适应采样、关键帧/场景切换、多轨内嵌字幕（SRT/ASS）、多帧 OCR + 二维码、可选音轨 ASR。
- **文字与规则**：全角/形近字/零宽/繁转简规范化、`aho-corasick` 拦截/复核/白名单（含短 ASCII 词边界）、正则、200k 滑窗与刷屏检测。
- **语义安全护栏（可选）**：`YuFeng-XGuard-Reason-0.6B`（`risk_logsumexp` 单次前向 ONNX，29 类风险）+ `prompt-injection-guard-cjk-small`（中/日/韩/英提示词注入检测，CPU 默认 INT8），支持按场景配置 `ignore_codes` / `block_codes` / `policy_prompt` 与滑窗防尾包绕过。
- **统一严格度（`strictness`）**：所有审核接口均支持 `lenient` / `standard`（默认）/ `strict` 三档最终校验严格度。
- **音频**：可选 `Qwen3-ASR-0.6B`（纯 Rust CPU 后端 `qwen-asr`，OpenBLAS + ARM64 `NEON`/`DotProd`），转写后复用同一文本规则引擎。
- **可选 L2 复核**：支持本地 Ollama 或 OpenAI 兼容 VLM 对灰区样本按领域 rubric 复判（禁用重定向、SSRF 防护）。
- **平台与集群**：多角色鉴权（Argon2 + HttpOnly Cookie + 登录限流）、项目隔离、S3 兼容留痕（MinIO / RustFS / OSS）；默认 SQLite WAL，可选 PG / MySQL / Redis 集群。

## 快速开始

```bash
# 1. 下载模型（镜像不含模型；--all 拉取基础视觉/OCR/ASR，--guard 追加文本安全护栏）
./scripts/download_models.sh --vision
# 追加文本语义护栏与提示词注入检测（默认从 ModelScope 拉取）：
# ./scripts/download_models.sh --guard
# 未克隆仓库也可直接下载基础视觉模型：
# mkdir -p models && curl -fsSL -o models/i3model.onnx \
#   https://github.com/HG-ha/nsfwrs/raw/main/model/i3model.onnx

# 2. 拉取并启动 CPU 镜像（amd64 / arm64 自动匹配；Linux 宿主机需授权 uid 10001 写 data）
mkdir -p data && sudo chown -R 10001:10001 data 2>/dev/null || true
docker pull ghcr.io/hg-ha/nsfwrs:cpu
docker run -d --name nsfwrs -p 18080:18080 \
  -v "$PWD/models:/models:ro" -v "$PWD/data:/data" \
  -e NSFWRS_MODEL_TYPE=i3 -e NSFWRS_ONNX_MODEL=/models/i3model.onnx \
  ghcr.io/hg-ha/nsfwrs:cpu

# GPU 版（NVIDIA CUDA 13，amd64 / arm64）
docker pull ghcr.io/hg-ha/nsfwrs:cuda13
# 或使用仓库内编排：
# docker compose -f deploy/docker-compose.yml up -d
# docker compose -f deploy/docker-compose.cuda.yml up -d

# 启动后访问控制台：http://127.0.0.1:18080/ui
```

> 也可以直接从 [Releases](https://github.com/HG-ha/nsfwrs/releases) 下载 Linux / Windows 可执行文件；精简无 ASR 镜像标签为 `cpu-lite`，更多模型（`marqo` / `freepik`）、国内镜像加速与环境变量见 [部署与配置](docs/zh/deployment.md)。

## 文档导航

| 文档 | 内容 |
| --- | --- |
| [部署与配置](docs/zh/deployment.md) | Docker 多架构镜像标签、单机 CPU/CUDA/集群启动、模型目录、全部常用环境变量 |
| [接口与 CLI](docs/zh/api.md) | 四模态审核 API、策略与词库、复核策略、审计与鉴权接口、CLI 参数 |
| [性能基准](docs/zh/benchmarks.md) | `cpu`（20 vCPU / 4 vCPU 并发 QPS、延迟、内存）与 `cuda13` 实测对比及选型建议 |
| [源码构建与 CI](docs/zh/development.md) | 前后端编译、平台特性、模型导出（`marqo` / `freepik`）、测试、GHCR + Docker Hub 自动构建 |
| [集群部署说明](deploy/README.md) | PostgreSQL / MySQL + Redis + RustFS 多副本部署与同步机制 |
| [第三方声明](THIRD_PARTY_NOTICES.md) | 依赖组件与模型许可证来源 |

## 许可证

本项目采用 [MIT](LICENSE) 许可证。
