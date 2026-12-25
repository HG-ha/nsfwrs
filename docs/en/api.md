> [中文](../zh/api.md) · [English](api.md)

# API & CLI Reference

Interactive docs are served at `GET /docs` with the OpenAPI spec at `GET /openapi.json`.

## CLI

```bash
nsfwrs image.jpg
nsfwrs --v2 -t marqo image.jpg
nsfwrs video.mp4 --fps 1.0 -f 120 --scene-threshold 0.35
nsfwrs --offline --web --host 0.0.0.0 --port 18080
```

- Images require no external tools.
- **Video** (`mp4` / `mkv` / `webm` / `mov` / `avi` / `wmv` / `flv`) and **audio** require **`ffmpeg` / `ffprobe` on `PATH`**.
- When `--max-frames` is set and duration is known, sampling FPS automatically scales across the full video duration.

## UI & Health

- `GET /ui`: Embedded web console (zero external CDN, `gzip` + weak ETag `304`).
- `GET /docs`, `GET /openapi.json`: Interactive docs & OpenAPI JSON.
- `GET /health`: Returns only `status`, `auth_required`, and `version` when auth is enabled and the caller is unauthenticated; returns full diagnostics when authenticated or open.

## Moderation Endpoints

| Endpoint | Parameters |
| --- | --- |
| `POST /v2/classify` | Image (multipart): `image`, `profile?`, `trust_level?`, `review_policy?`, `audit_mode?`, `tile?`, `use_ocr?`, `use_qr?`, `use_l2?`, `use_cache?`, `use_cloud?` |
| `POST /v2/classify-text` | Text (JSON): `{ text, profile?, trust_level?, review_policy?, use_l2?, use_cloud? }` |
| `POST /v2/classify-audio` | Audio (multipart): `file`/`audio`, `profile?`, `language?`, `review_policy?`, `use_l2?`, `use_cloud?` |
| `POST /classify-video` | Video (multipart): `video`, `profile?`, `audit_mode?`, `use_ocr?`, `use_qr?`, `use_subtitles?`, `use_asr?`, `fps?`, `max_frames?`, `scene_threshold?`, `keyframes_only?`, `batch_size?`, `top_k?` |
| `POST /classify`, `POST /classify-many` | Legacy endpoints (`/classify-many` capped at 32 images) |

## Policies, Wordlists & Review Policy

- **Endpoints**: `GET/PUT/DELETE /v2/profiles`, `GET/PUT/DELETE /v2/wordlists`, `POST /v2/admin/reload`.
- **7 built-in profiles** (`config/profiles/*.json`): `default`, `all_in_one`, `ecommerce`, `anime`, `gaming`, `medical`, `strict_public`.
- **8 built-in sample packs** (`config/wordlists/*.txt`): `common`, `contraband`, `ecommerce`, `fraud`, `gaming`, `harassment`, `medical`, `politics`. Mount production/compliance wordlists via `NSFWRS_WORDLIST_DIR`.
- **`review_policy`**:
  - `flag_only` (default): Stateless; returns immediately with `review` flags for upstream apps.
  - `sync_pass` / `sync_block`: Synchronously collapses gray-zone decisions.
  - `allow_and_review` / `hold_and_review`: Enqueues items into the built-in review queue with SLA expiry.

## Operations & Platform

- **Lists**: `GET / POST /v2/lists`, `DELETE /v2/lists/:id` (exact SHA-256 + approximate dHash).
- **Review queue**: `GET /v2/review/queue`, `POST /v2/review/:id/resolve`.
- **Audit, jobs & stats**: `GET /v2/audit/logs`, `GET /v2/jobs`, `GET /v2/dashboard`, `GET /v2/stats`, `GET /v2/evidence/:audit_id`.
- **Auth & settings**: `/v2/auth/{me,setup,login,logout}`, `/v2/projects`, `/v2/users`, `GET/PUT /v2/settings` (optimistic locking via `expected_config_version`, HTTP `409` on conflict), `/v2/settings/test-{storage,l2,webhook}`.
