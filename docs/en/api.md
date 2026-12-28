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
| `POST /v2/classify` | Image (multipart): `image`, `profile?`, `trust_level?`, `strictness?`, `review_policy?`, `wordlists?`, `allowlists?`, `audit_mode?`, `tile?`, `use_ocr?`, `use_qr?`, `use_guard?`, `use_l2?`, `use_cache?`, `use_cloud?` |
| `POST /v2/classify-text` | Text (JSON): `{ text, profile?, trust_level?, strictness?, review_policy?, wordlists?, allowlists?, use_guard?, use_injection?, use_l2?, use_cloud?, dry_run? }` (`use_l2` defaults to the profile's `l2_text_auto` — `true` with `l2_trigger: "non_pass"` for `aigc_gen`, `false` elsewhere; deterministic hits, `cm`/`md` hard blocks, injection blocks, and truncated/fallback L2 results are never overturned) |
| `POST /v2/classify-guard` | Semantic safety & prompt injection guard (JSON, `256 KB` body limit): `{ text, profile?, trust_level?, strictness?, review_policy?, use_guard?, use_injection?, dry_run? }`; explicit `use_guard=false, use_injection=false` returns `200` (`stage: "guard-skipped"`), while globally disabled or failing engines fail closed with `503` (unless the other engine already returned `block`) |
| `POST /v2/classify-audio` | Audio (multipart): `file`/`audio`, `profile?`, `trust_level?`, `strictness?`, `language?`, `review_policy?`, `wordlists?`, `allowlists?`, `use_guard?`, `use_injection?`, `use_l2?`, `use_cloud?`, `dry_run?` |
| `POST /classify-video` | Video (multipart): `video`, `profile?`, `trust_level?`, `strictness?`, `review_policy?`, `wordlists?`, `allowlists?`, `audit_mode?`, `use_ocr?`, `use_qr?`, `use_guard?`, `use_subtitles?`, `use_asr?`, `fps?`, `max_frames?`, `scene_threshold?`, `keyframes_only?`, `batch_size?`, `top_k?` |
| `POST /classify`, `POST /classify-many` | Legacy endpoints (`/classify-many` capped at 32 images) |

- **`strictness` (unified across all 5 moderation endpoints)**: Controls the final `decision` (responses also preserve `raw_decision` and `strictness`):
  - `lenient`: Only explicit violations block; gray-zone `review` resolves to `pass`.
  - `standard` (default): Preserves `pass` / `review` / `block` per profile and `review_policy`.
  - `strict`: Gray-zone `review` resolves to `block`, and auto-downgrades are disabled.
- **Guard fail-closed & non-downgrade**: Global kill-switches cannot be bypassed via `use_guard=true`; truncated inputs that evaluate to `pass` escalate to `review`; `block_codes` hits (`force_block_code`) cannot be downgraded by `trusted_block_to_review` or `lenient`.

## Policies, Wordlists & Review Policy

- **Endpoints**: `GET/PUT/DELETE /v2/profiles`, `GET/PUT/DELETE /v2/wordlists`, `POST /v2/admin/reload`.
- **8 built-in profiles** (`config/profiles/*.json`): `default`, `all_in_one`, `ecommerce`, `anime`, `gaming`, `medical`, `strict_public`, `aigc_gen` (AIGC image/video generation prompts & outputs, with `injection_enabled` and strict `block_codes`).
- **8 built-in sample packs** (`config/wordlists/*.txt`): `common`, `contraband`, `ecommerce`, `fraud`, `gaming`, `harassment`, `medical`, `politics`. Mount production/compliance wordlists via `NSFWRS_WORDLIST_DIR`.
- **Per-profile guard config (`profile.guard`)**: Override `enabled`, `review_threshold`, `block_threshold`, `injection_enabled`, `injection_review_threshold`, `injection_block_threshold`, `ignore_codes` (tolerated risk codes folded back into safe probability), `block_codes` (escalated to `block` at the review threshold), and `policy_prompt` (dynamic policy text, max 2000 bytes; `ignore_codes` and `block_codes` must be disjoint and exclude `"sec"`).
- **`review_policy`**:
  - `flag_only` (default): Stateless; returns immediately with `review` flags for upstream apps.
  - `sync_pass` / `sync_block`: Synchronously collapses gray-zone decisions.
  - `allow_and_review` / `hold_and_review`: Enqueues items into the built-in review queue with SLA expiry.

## Operations & Platform

- **Lists**: `GET / POST /v2/lists`, `DELETE /v2/lists/:id` (exact SHA-256 + approximate dHash).
- **Review queue**: `GET /v2/review/queue`, `POST /v2/review/:id/resolve`.
- **Audit, jobs & stats**: `GET /v2/audit/logs`, `GET /v2/jobs`, `GET /v2/dashboard`, `GET /v2/stats`, `GET /v2/evidence/:audit_id`.
- **Auth & settings**: `/v2/auth/{me,setup,login,logout}`, `/v2/projects`, `/v2/users`, `GET/PUT /v2/settings` (optimistic locking via `expected_config_version`, HTTP `409` on conflict), `/v2/settings/test-{storage,l2,webhook}`.
