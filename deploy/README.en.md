> [中文](README.md) · [English](README.en.md)

# nsfwrs Cluster Deployment

`nsfwrs` runs in zero-dependency **SQLite single-node mode** by default. When compiled with the `cluster` (or `postgres` / `mysql` / `redis-cache`) Cargo feature, switch to stateless multi-replica mode via environment variables.

## Environment Variables

| Variable | Description | Default / Example |
| --- | --- | --- |
| `NSFWRS_DB_URL` | Database DSN (`sqlite://`, `postgres://`, `postgresql://`, `mysql://`, `mariadb://`) | Empty (falls back to `NSFWRS_DB_PATH` SQLite) |
| `NSFWRS_REDIS_URL` | Optional Redis DSN (enables shared L0 cache, O(1) `nsfwrs:list_gen` invalidation, spam counters, and Pub/Sub config sync) | Empty (DB cache + 5s version polling) |
| `NSFWRS_DB_CONFIG_SYNC` | Force DB config sync under SQLite (auto-enabled on PG/MySQL) | `0` |
| `NSFWRS_OSS_ENDPOINT` | Shared S3-compatible evidence endpoint (RustFS / MinIO / Aliyun OSS) | Empty (local disk) |
| `NSFWRS_OSS_BUCKET` | S3 bucket name | `nsfwrs-evidence` |
| `NSFWRS_OSS_ACCESS_KEY` / `NSFWRS_OSS_SECRET_KEY` | S3 credentials | — |
| `NSFWRS_ADMIN_USER` / `NSFWRS_ADMIN_PASSWORD` | Bootstrap admin user on first startup | — |

## Multi-Replica Behavior

- **Shared state**: Projects, users, sessions, block/allow lists, review queue, audit logs, evidence metadata, and system settings are persisted in the shared DB (schema auto-created idempotently with default project `id=1`).
- **Policy & wordlist sync**: The first node seeds `policy_profiles` and `wordlist_packs` from `/etc/nsfwrs/config` when empty. Edits made in the console update the DB and bump `config_meta.version`:
  - **With Redis**: Publishes `nsfwrs:config:reload` via Pub/Sub for immediate hot reload across replicas.
  - **Without Redis**: Replicas poll `config_meta.version` every 5 seconds.
- **Cache invalidation**: With Redis enabled, visual cache keys are prefixed with `nsfwrs:c:<list_gen>:<key>`. Any list mutation executes `INCR nsfwrs:list_gen` for O(1) cluster-wide invalidation.

## Quick Start

```bash
export NSFWRS_MODELS_DIR=/path/to/models
export NSFWRS_CONFIG_DIR=/path/to/config
export POSTGRES_PASSWORD=your_strong_pg_password
export RUSTFS_SECRET_KEY=your_strong_s3_secret
export NSFWRS_ADMIN_PASSWORD=your_strong_admin_password

docker compose -f deploy/docker-compose.cluster.yml up -d
```

Check `http://<host>:18080/health` to confirm `db_backend`, `db_clustered`, `redis_enabled`, `redis_connected`, `config_sync_mode`, and `config_version`.
