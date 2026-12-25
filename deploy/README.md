> [中文](README.md) · [English](README.en.md)

# nsfwrs 集群部署说明

`nsfwrs` 默认以 **SQLite 单机模式** 零依赖启动；当启用 `cluster`（或 `postgres` / `mysql` / `redis-cache`）Cargo 特性后，可通过环境变量无缝切换为多副本无状态集群。

## 环境变量一览

| 变量 | 说明 | 默认值 / 示例 |
| --- | --- | --- |
| `NSFWRS_DB_URL` | 数据库连接串（支持 `sqlite://`、`postgres://`、`postgresql://`、`mysql://`、`mariadb://`） | 空（回退到 `NSFWRS_DB_PATH` SQLite） |
| `NSFWRS_REDIS_URL` | 可选 Redis 连接串（启用 L0 共享缓存、`nsfwrs:list_gen` O(1) 失效、文本重复计数与 Pub/Sub 配置热同步） | 空（仅使用 DB 缓存与 5s 版本轮询） |
| `NSFWRS_DB_CONFIG_SYNC` | 单机 SQLite 下强制开启 DB 配置同步（集群数据库自动开启） | `0` |
| `NSFWRS_OSS_ENDPOINT` | 共享 S3 证据存储端点（RustFS / MinIO / 阿里云 OSS 等） | 空（本地磁盘留痕） |
| `NSFWRS_OSS_BUCKET` | S3 Bucket 名称 | `nsfwrs-evidence` |
| `NSFWRS_OSS_ACCESS_KEY` / `NSFWRS_OSS_SECRET_KEY` | S3 访问密钥 | — |
| `NSFWRS_ADMIN_USER` / `NSFWRS_ADMIN_PASSWORD` | 首次启动自动播种管理员账号 | — |

## 多副本行为

- **数据共享**：项目、账号、会话、黑白名单、复核队列、审计日志、证据元信息、系统设置全部统一落库（PostgreSQL / MySQL / MariaDB 自动建表并幂等初始化默认项目 `id=1`）。
- **策略与词库同步**：首个节点在 DB 表为空时自动从 `/etc/nsfwrs/config` 播种 `policy_profiles` 与 `wordlist_packs`；任意副本在控制台修改策略、词库或系统设置时，会自动写入 DB 并递增 `config_meta.version`：
  - **已启用 Redis**：通过 `nsfwrs:config:reload` Pub/Sub 通道毫秒级通知所有副本热更新。
  - **未启用 Redis**：所有副本每 5 秒轮询 `config_meta.version` 自动热更新。
- **缓存与失效**：启用 Redis 后，L0 视觉结果缓存使用 `nsfwrs:c:<list_gen>:<key>`；任意副本新增/删除黑白名单或复核加白/加黑时执行 `INCR nsfwrs:list_gen` 实现 O(1) 全集群失效。

## 快速启动

```bash
export NSFWRS_MODELS_DIR=/path/to/models
export NSFWRS_CONFIG_DIR=/path/to/config
export POSTGRES_PASSWORD=your_strong_pg_password
export RUSTFS_SECRET_KEY=your_strong_s3_secret
export NSFWRS_ADMIN_PASSWORD=your_strong_admin_password

docker compose -f deploy/docker-compose.cluster.yml up -d
```

启动后访问 `http://<host>:18080/health` 可确认 `db_backend`、`db_clustered`、`redis_enabled`、`redis_connected`、`config_sync_mode` 与 `config_version`。
