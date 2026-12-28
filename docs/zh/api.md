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
| `POST /v2/classify` | 图片审核（multipart）：`image`, `profile?`, `trust_level?`, `strictness?`, `review_policy?`, `wordlists?`, `allowlists?`, `audit_mode?`, `tile?`, `use_ocr?`, `use_qr?`, `use_guard?`, `use_l2?`, `use_cache?`, `use_cloud?` |
| `POST /v2/classify-text` | 文字审核（JSON）：`{ text, profile?, trust_level?, strictness?, review_policy?, wordlists?, allowlists?, use_guard?, use_injection?, use_l2?, use_cloud?, dry_run? }`（`use_l2` 未传时跟随策略 `l2_text_auto`，`aigc_gen` 默认开启并复判非硬红线 `non_pass`，其余策略默认关闭；确定性词库、`cm`/`md` 强拦、注入拦截及截断/故障回退不会被 L2 覆盖） |
| `POST /v2/classify-guard` | 语义安全与提示词注入护栏（JSON，请求体上限 `256 KB`）：`{ text, profile?, trust_level?, strictness?, review_policy?, use_guard?, use_injection?, dry_run? }`；显式同时传 `use_guard=false, use_injection=false` 时返回 `200`（`stage: "guard-skipped"`），全局关闭或引擎故障时按 fail-closed 返回 `503`（若另一路已判定 `block` 则优先返回拦截） |
| `POST /v2/classify-audio` | 音频审核（multipart）：`file`/`audio`, `profile?`, `trust_level?`, `strictness?`, `language?`, `review_policy?`, `wordlists?`, `allowlists?`, `use_guard?`, `use_injection?`, `use_l2?`, `use_cloud?`, `dry_run?` |
| `POST /classify-video` | 视频审核（multipart）：`video`, `profile?`, `trust_level?`, `strictness?`, `review_policy?`, `wordlists?`, `allowlists?`, `audit_mode?`, `use_ocr?`, `use_qr?`, `use_guard?`, `use_subtitles?`, `use_asr?`, `fps?`, `max_frames?`, `scene_threshold?`, `keyframes_only?`, `batch_size?`, `top_k?` |
| `POST /classify`、`POST /classify-many` | 兼容旧版接口（`/classify-many` 单次最多 32 张） |

- **严格度（`strictness`）**：全部 5 个审核接口均支持三档取值，直接收敛最终 `decision`（响应同时保留 `raw_decision` 与 `strictness`）：
  - `lenient`（宽松）：仅明确违规拦截，灰区 `review` 直接收敛为 `pass`。
  - `standard`（标准，默认）：按策略与 `review_policy` 正常输出 `pass` / `review` / `block`。
  - `strict`（严格）：灰区 `review` 直接收敛为 `block`，且禁用自动降级。
- **护栏 fail-closed 与不可降级**：全局关闭的护栏开关不可被调用方 `use_guard=true` 绕过；单引擎超长截断且判 `pass` 时自动升级为 `review`；命中场景 `block_codes` 强制拦截（`force_block_code`）后不会被 `trusted_block_to_review` 或 `lenient` 降级。

## 策略、词库与复核策略

- **接口**：`GET/PUT/DELETE /v2/profiles`、`GET/PUT/DELETE /v2/wordlists`、`POST /v2/admin/reload`。
- **内置 8 套策略**（`config/profiles/*.json`）：`default`、`all_in_one`、`ecommerce`、`anime`、`gaming`、`medical`、`strict_public`、`aigc_gen`（AIGC 生图/生视频提示词与成品双检，默认开启 `injection_enabled` 与高危 `block_codes`）。
- **内置 8 套示例词库包**（`config/wordlists/*.txt`）：`common`、`contraband`、`ecommerce`、`fraud`、`gaming`、`harassment`、`medical`、`politics`。生产合规词库请通过 `NSFWRS_WORDLIST_DIR` 外部挂载。
- **场景护栏配置（`profile.guard`）**：支持按场景覆盖 `enabled`、`review_threshold`、`block_threshold`、`injection_enabled`、`injection_review_threshold`、`injection_block_threshold`、`ignore_codes`（容忍风险码，概率并回安全类）、`block_codes`（强拦风险码，达到 review 阈值即 `block`）与 `policy_prompt`（动态政策提示词，上限 2000 字节；`ignore_codes` 与 `block_codes` 互斥且不允许 `"sec"`）。
- **复核策略（`review_policy`）**：
  - `flag_only`（默认）：无状态直接返回判定，灰区标记为 `review`，交由上层业务系统决定是否人工介入。
  - `sync_pass` / `sync_block`：同步收敛为放行或拦截。
  - `allow_and_review` / `hold_and_review`：写入内置复核队列（支持 SLA 过期处理）。

## 运营、留痕与平台管理

- **黑白名单**：`GET / POST /v2/lists`、`DELETE /v2/lists/:id`（支持 SHA-256 精确与 dHash 近似匹配）。
- **复核队列**：`GET /v2/review/queue`、`POST /v2/review/:id/resolve`。
- **审计、任务与统计**：`GET /v2/audit/logs`、`GET /v2/jobs`、`GET /v2/dashboard`、`GET /v2/stats`、`GET /v2/evidence/:audit_id`。
- **鉴权与系统设置**：`/v2/auth/{me,setup,login,logout}`、`/v2/projects`、`/v2/users`、`GET/PUT /v2/settings`（支持 `expected_config_version` 乐观锁，冲突返回 HTTP `409`）、`/v2/settings/test-{storage,l2,webhook}`。
