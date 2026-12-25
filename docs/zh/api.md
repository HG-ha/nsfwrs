> [中文](api.md) · [English](../en/api.md)

# 接口与 CLI 说明

服务启动后内置交互式文档 `GET /docs` 与 OpenAPI 描述 `GET /openapi.json`。

## 命令行（CLI）

```bash
nsfwrs image.jpg
nsfwrs --v2 -t marqo image.jpg
nsfwrs video.mp4 --fps 1.0 -f 120 --scene-threshold 0.35
nsfwrs --offline --web --host 0.0.0.0 --port 18080
```

- 纯图片无需额外系统工具。
- **视频**（`mp4` / `mkv` / `webm` / `mov` / `avi` / `wmv` / `flv`）与**音频**依赖 `PATH` 中的 `ffmpeg` / `ffprobe`。
- 指定 `--max-frames` 且视频时长已知时，会自动按全时长缩放采样帧率，不会只截前几秒。

## Web 与健康检查

- `GET /ui`：内嵌控制台（零外部 CDN，支持 `gzip` 与弱 ETag `304`）。
- `GET /docs`、`GET /openapi.json`：API 文档与 OpenAPI JSON。
- `GET /health`：开启鉴权且未登录时仅返回最小字段 `status`、`auth_required`、`version`；带有效凭证或未开启鉴权时返回完整状态与统计。

## 审核接口

| 接口 | 说明与主要参数 |
| --- | --- |
| `POST /v2/classify` | 图片审核（multipart）：`image`, `profile?`, `trust_level?`, `review_policy?`, `audit_mode?`, `tile?`, `use_ocr?`, `use_qr?`, `use_l2?`, `use_cache?`, `use_cloud?` |
| `POST /v2/classify-text` | 文字审核（JSON）：`{ text, profile?, trust_level?, review_policy?, use_l2?, use_cloud? }` |
| `POST /v2/classify-audio` | 音频审核（multipart）：`file`/`audio`, `profile?`, `language?`, `review_policy?`, `use_l2?`, `use_cloud?` |
| `POST /classify-video` | 视频审核（multipart）：`video`, `profile?`, `audit_mode?`, `use_ocr?`, `use_qr?`, `use_subtitles?`, `use_asr?`, `fps?`, `max_frames?`, `scene_threshold?`, `keyframes_only?`, `batch_size?`, `top_k?` |
| `POST /classify`、`POST /classify-many` | 兼容旧版接口（`/classify-many` 单次最多 32 张） |

## 策略、词库与复核策略

- **接口**：`GET/PUT/DELETE /v2/profiles`、`GET/PUT/DELETE /v2/wordlists`、`POST /v2/admin/reload`。
- **内置 7 套策略**（`config/profiles/*.json`）：`default`、`all_in_one`、`ecommerce`、`anime`、`gaming`、`medical`、`strict_public`。
- **内置 8 套示例词库包**（`config/wordlists/*.txt`）：`common`、`contraband`、`ecommerce`、`fraud`、`gaming`、`harassment`、`medical`、`politics`。生产合规词库请通过 `NSFWRS_WORDLIST_DIR` 外部挂载。
- **复核策略（`review_policy`）**：
  - `flag_only`（默认）：无状态直接返回判定，灰区标记为 `review`，交由上层业务系统决定是否人工介入。
  - `sync_pass` / `sync_block`：同步收敛为放行或拦截。
  - `allow_and_review` / `hold_and_review`：写入内置复核队列（支持 SLA 过期处理）。

## 运营、留痕与平台管理

- **黑白名单**：`GET / POST /v2/lists`、`DELETE /v2/lists/:id`（支持 SHA-256 精确与 dHash 近似匹配）。
- **复核队列**：`GET /v2/review/queue`、`POST /v2/review/:id/resolve`。
- **审计、任务与统计**：`GET /v2/audit/logs`、`GET /v2/jobs`、`GET /v2/dashboard`、`GET /v2/stats`、`GET /v2/evidence/:audit_id`。
- **鉴权与系统设置**：`/v2/auth/{me,setup,login,logout}`、`/v2/projects`、`/v2/users`、`GET/PUT /v2/settings`（支持 `expected_config_version` 乐观锁，冲突返回 HTTP `409`）、`/v2/settings/test-{storage,l2,webhook}`。
