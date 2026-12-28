use serde_json::{json, Value};

pub fn build_openapi_spec(version: &str) -> Value {
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "nsfwrs 多模态内容审核 API",
            "version": version,
            "description": "离线优先、全栈 permissive 许可的多模态内容审核平台：L0 SHA-256/dHash 黑白名单与结果缓存 + L1 i3→freepik 视觉级联 + PP-OCRv5 文字识别 + rqrr 二维码解码 + Qwen3-ASR-0.6B CPU 离线语音转写 + YuFeng-XGuard-Reason-0.6B 语义安全护栏 + prompt-injection-guard-cjk-small 提示词注入检测 + 视频四路审核（画面 + dHash 去重 OCR/QR + 软字幕轨 + 音轨 ASR）+ 8 套词库包与白名单隔离 + audit_mode 多路档位 + 可选 L2 VLM 语义复判 + 同步/异步复核闭环（去重/SLA/Webhook）+ 多项目隔离/RBAC 账号体系 + 本地/S3(RustFS/MinIO) 压缩证据留痕 + 仪表盘聚合与 SQLite 审计日志。"
        },
        "servers": [{ "url": "/", "description": "当前服务实例" }],
        "components": {
            "securitySchemes": {
                "ApiKeyAuth": {
                    "type": "apiKey",
                    "in": "header",
                    "name": "X-API-Key",
                    "description": "全局 API Key（NSFWRS_API_KEY）或项目级 API Key（nsfwp_*，自动锁定到对应项目）"
                },
                "BearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "description": "登录获得的 Session Token（也支持浏览器 HttpOnly Cookie 自动携带）"
                }
            },
            "parameters": {
                "ProjectIdHeader": {
                    "name": "X-Project-Id",
                    "in": "header",
                    "required": false,
                    "schema": { "type": "integer" },
                    "description": "指定请求所属项目 ID（管理员可切换任意项目；项目级 Key 会强制锁定自身项目）"
                }
            },
            "schemas": {
                "ErrorResponse": {
                    "type": "object",
                    "required": ["detail"],
                    "properties": { "detail": { "type": "string", "description": "可读错误信息" } }
                },
                "Strictness": {
                    "type": "string",
                    "enum": ["lenient", "standard", "strict"],
                    "default": "standard",
                    "description": "最终校验严格程度（三档，简单直观）：lenient（宽松：仅确定违规拦，灰区直接放行 pass）、standard（标准，默认：正常输出 pass/review/block）、strict（严格：灰区 review 也直接判拦截 block，且禁用自动降级）。"
                },
                "ReviewPolicy": {
                    "type": "string",
                    "enum": ["flag_only", "allow_and_review", "hold_and_review", "sync_pass", "sync_block"],
                    "default": "flag_only",
                    "description": "所有模式均立即同步返回 HTTP 200，不会挂起请求或替业务拦截。仅决定灰区 action 建议标签与是否写入内置 review_queue：flag_only（默认，纯打标 review 返回给上层自行处理，不入队）、allow_and_review（建议上层放行并入内置队列）、hold_and_review（建议上层暂存并入内置队列）、sync_pass（改写为 pass 不入队）、sync_block（改写为 block 不入队）"
                },
                "AuditMode": {
                    "type": "string",
                    "enum": ["fast", "balanced", "full", "custom"],
                    "description": "多路审核档位：fast=仅画面；balanced=画面+QR+软字幕+轻量OCR(默认4帧)；full=四路全开(10帧OCR+600s音轨ASR)；custom=按 use_ocr/use_qr/use_subtitles/use_asr 逐项覆盖"
                },
                "TextClassifyRequest": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "待审核文本（上限 200KB，自动规范化全半角/繁简/隐形字符与谐音变体）" },
                        "profile": { "type": "string", "default": "default", "description": "场景策略名" },
                        "trust_level": { "type": "string", "enum": ["new", "normal", "trusted"], "default": "normal", "description": "账号信任等级" },
                        "strictness": { "$ref": "#/components/schemas/Strictness" },
                        "review_policy": { "$ref": "#/components/schemas/ReviewPolicy" },
                        "wordlists": { "type": "array", "items": { "type": "string" }, "description": "可选：覆盖当前策略生效的拦截/复核词库包（如 [\"common\",\"fraud\"] 或 [\"*\"]，[] 表示不启用）" },
                        "allowlists": { "type": "array", "items": { "type": "string" }, "description": "可选：覆盖当前策略生效的白名单消误杀包（与 wordlists 隔离）" },
                        "use_guard": { "type": "boolean", "description": "是否启用 YuFeng-0.6B 语义安全护栏（默认跟随系统设置）" },
                        "use_injection": { "type": "boolean", "default": false, "description": "是否启用 PI-CJK 提示词注入检测（默认 false，防止普通台词误报）" },
                        "use_l2": { "type": "boolean", "description": "是否调用 L2 语义模型复判（未传时跟随策略 l2_text_auto：aigc_gen 默认开启且触发 non_pass，其余策略默认 false；确定性词库/黑名单、cm/md 硬红线、注入拦截以及截断/L2 故障回退不会被放行覆盖）" },
                        "use_cloud": { "type": "boolean", "default": true, "description": "是否允许命中云端兜底（受 NSFWRS_OFFLINE=1 限制）" },
                        "dry_run": { "type": "boolean", "default": false, "description": "试算模式：仅返回命中结果，不写入审计日志/复核队列/重复频次计数" }
                    }
                },
                "GuardClassifyRequest": {
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": { "type": "string", "description": "待检测的 LLM 输入/RAG 片段或输出文本（上限 200KB）" },
                        "profile": { "type": "string", "default": "default", "description": "场景策略名" },
                        "trust_level": { "type": "string", "enum": ["new", "normal", "trusted"], "default": "normal", "description": "账号信任等级" },
                        "strictness": { "$ref": "#/components/schemas/Strictness" },
                        "review_policy": { "$ref": "#/components/schemas/ReviewPolicy" },
                        "use_guard": { "type": "boolean", "description": "是否运行 YuFeng-XGuard-Reason-0.6B（默认跟随系统设置）" },
                        "use_injection": { "type": "boolean", "description": "是否运行 prompt-injection-guard-cjk-small（默认跟随系统设置）" },
                        "dry_run": { "type": "boolean", "default": false, "description": "试算模式：不写入审计日志与复核队列" }
                    }
                },
                "PolicyThresholds": {
                    "type": "object",
                    "properties": {
                        "fast_escalate": { "type": "number", "description": "L1 快模型升级到精模型的阈值" },
                        "review": { "type": "number", "description": "进入灰区复核的风险阈值" },
                        "block": { "type": "number", "description": "直接拦截的风险阈值" },
                        "demote": { "type": "number", "description": "可选：社区降权阈值" },
                        "mask": { "type": "number", "description": "可选：客户端打码遮罩阈值" },
                        "max_dhash_distance": { "type": "integer", "default": 4, "description": "L0 dHash 近似匹配最大汉明距离" }
                    }
                },
                "GuardPolicyConfig": {
                    "type": "object",
                    "properties": {
                        "enabled": { "type": "boolean", "nullable": true, "description": "覆盖全局 YuFeng-0.6B 开关（null 跟随全局）" },
                        "review_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "nullable": true, "description": "场景级 YuFeng 复核阈值" },
                        "block_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "nullable": true, "description": "场景级 YuFeng 拦截阈值" },
                        "injection_enabled": { "type": "boolean", "nullable": true, "description": "覆盖场景 PI-CJK 提示词注入检测开关" },
                        "injection_review_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "nullable": true },
                        "injection_block_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "nullable": true },
                        "ignore_codes": { "type": "array", "items": { "type": "string" }, "description": "本场景放行的 YuFeng 风险代码（如医疗场景 [\"med\",\"ph\",\"mh\"]）" },
                        "block_codes": { "type": "array", "items": { "type": "string" }, "description": "达到复核阈值即直拦的高危风险代码（如 [\"cm\",\"ma\",\"md\"]）" },
                        "policy_prompt": { "type": "string", "description": "可选：注入 YuFeng # Dynamic Policy 的场景规则说明（无需重导 ONNX）" }
                    }
                },
                "PolicyProfileRequest": {
                    "type": "object",
                    "required": ["name", "display_name", "thresholds"],
                    "properties": {
                        "name": { "type": "string", "description": "策略标识，需匹配 [a-z0-9_-]{1,32}" },
                        "display_name": { "type": "string", "description": "展示名称" },
                        "description": { "type": "string", "description": "策略说明" },
                        "policy_mode": { "type": "string", "enum": ["strict_offline", "hybrid_cost_save", "public_strict"], "default": "strict_offline", "description": "策略基调" },
                        "thresholds": { "$ref": "#/components/schemas/PolicyThresholds" },
                        "wordlists": { "type": "array", "items": { "type": "string" }, "description": "启用的拦截词库包（如 [\"common\",\"fraud\"] 或 [\"*\"] 全选）" },
                        "allowlists": { "type": "array", "items": { "type": "string" }, "default": ["common"], "description": "显式启用的误杀白名单包（与 wordlists 隔离，防止 * 泄漏跨域白名单）" },
                        "strictness": { "$ref": "#/components/schemas/Strictness" },
                        "review_policy": { "$ref": "#/components/schemas/ReviewPolicy" },
                        "audit_mode": { "$ref": "#/components/schemas/AuditMode" },
                        "ocr_max_frames": { "type": "integer", "minimum": 1, "maximum": 24, "description": "视频 OCR 最大抽帧数覆盖" },
                        "review_sla_secs": { "type": "integer", "description": "复核 SLA 超时秒数" },
                        "review_timeout_action": { "type": "string", "enum": ["archive", "auto_approve", "auto_block"], "default": "archive", "description": "SLA 到期自动处理策略" },
                        "enable_regex_rules": { "type": "boolean", "default": true, "description": "是否启用正则引流/联系方式规则" },
                        "actions": { "type": "object", "description": "pass/review/block/gray_zone_trusted/text_review/text_block 动作映射" },
                        "guard": { "$ref": "#/components/schemas/GuardPolicyConfig" }
                    }
                },
                "SaveWordlistRequest": {
                    "type": "object",
                    "properties": {
                        "block": { "type": "array", "items": { "type": "string" }, "description": "直接拦截词条列表" },
                        "review": { "type": "array", "items": { "type": "string" }, "description": "进入灰区复核词条列表" },
                        "white": { "type": "array", "items": { "type": "string" }, "description": "上下文消误杀白名单短语列表" }
                    }
                },
                "AddListRequest": {
                    "type": "object",
                    "required": ["kind"],
                    "properties": {
                        "kind": { "type": "string", "enum": ["white", "block"], "description": "规则类型：white 白名单 / block 黑名单" },
                        "sha256": { "type": "string", "description": "精确 SHA-256 哈希（sha256 与 dhash 至少填写一个）" },
                        "dhash": { "type": "string", "description": "16 位十六进制感知哈希（支持汉明距离近似匹配）" },
                        "media_type": { "type": "string", "enum": ["any", "image", "video", "text", "audio"], "default": "any", "description": "生效模态" },
                        "profile": { "type": "string", "default": "*", "description": "生效策略名，* 表示全部策略" },
                        "reason": { "type": "string", "description": "加白/加黑原因说明" },
                        "source": { "type": "string", "default": "manual", "description": "来源标识" },
                        "ttl_secs": { "type": "integer", "description": "可选：规则有效秒数，到期自动失效" }
                    }
                },
                "ResolveReviewRequest": {
                    "type": "object",
                    "required": ["action"],
                    "properties": {
                        "action": { "type": "string", "enum": ["approve", "block"], "description": "人工结论：approve 放行 / block 拦截" },
                        "add_to_list": { "type": "boolean", "default": true, "description": "API 默认 true（工作台界面开关默认关闭，需显式传 false 仅结单不写入黑白名单）" },
                        "resolved_by": { "type": "string", "description": "可选：覆盖操作人标识（默认取当前登录账号或 actor）" },
                        "note": { "type": "string", "description": "人工备注说明" }
                    }
                },
                "SetupRequest": {
                    "type": "object",
                    "required": ["username", "password"],
                    "properties": {
                        "username": { "type": "string", "description": "管理员用户名（仅首次初始化用户数为 0 时允许）" },
                        "password": { "type": "string", "description": "管理员密码（Argon2id 哈希存储）" },
                        "display_name": { "type": "string", "description": "可选：展示名称" }
                    }
                },
                "LoginRequest": {
                    "type": "object",
                    "required": ["username", "password"],
                    "properties": {
                        "username": { "type": "string", "description": "用户名" },
                        "password": { "type": "string", "description": "密码" }
                    }
                },
                "CreateProjectRequest": {
                    "type": "object",
                    "required": ["slug", "name"],
                    "properties": {
                        "slug": { "type": "string", "description": "项目唯一标识（如 shop / community）" },
                        "name": { "type": "string", "description": "项目名称" },
                        "default_profile": { "type": "string", "default": "default", "description": "默认审核策略" },
                        "evidence_mode": { "type": "string", "enum": ["none", "thumb_blur", "compressed"], "default": "thumb_blur", "description": "证据留痕模式：none 不留存 / thumb_blur 模糊缩略图 / compressed 压缩图" },
                        "retention_days": { "type": "integer", "default": 180, "description": "日志与证据保留天数" },
                        "generate_api_key": { "type": "boolean", "default": true, "description": "是否同时签发项目级 API Key（nsfwp_*，仅创建时明文返回一次）" }
                    }
                },
                "UpdateProjectRequest": {
                    "type": "object",
                    "required": ["name", "default_profile", "evidence_mode", "retention_days"],
                    "properties": {
                        "name": { "type": "string", "description": "项目名称" },
                        "default_profile": { "type": "string", "description": "默认策略" },
                        "evidence_mode": { "type": "string", "enum": ["none", "thumb_blur", "compressed"], "description": "证据留痕模式" },
                        "retention_days": { "type": "integer", "description": "保留天数" }
                    }
                },
                "CreateUserRequest": {
                    "type": "object",
                    "required": ["username", "password"],
                    "properties": {
                        "username": { "type": "string", "description": "登录用户名" },
                        "password": { "type": "string", "description": "登录密码（Argon2id 存储）" },
                        "display_name": { "type": "string", "default": "", "description": "展示名称" },
                        "role": { "type": "string", "enum": ["admin", "reviewer", "viewer"], "default": "reviewer", "description": "角色：admin 管理员 / reviewer 审核员 / viewer 只读" },
                        "project_ids": { "type": "array", "items": { "type": "integer" }, "description": "允许访问的项目 ID 列表（admin 默认全项目）" }
                    }
                },
                "UpdateUserRequest": {
                    "type": "object",
                    "required": ["display_name", "role"],
                    "properties": {
                        "display_name": { "type": "string", "description": "展示名称" },
                        "role": { "type": "string", "enum": ["admin", "reviewer", "viewer"], "description": "账号角色" },
                        "project_ids": { "type": "array", "items": { "type": "integer" }, "description": "绑定项目 ID 列表" },
                        "disabled": { "type": "boolean", "default": false, "description": "是否禁用账号" },
                        "password": { "type": "string", "description": "可选：留空不修改密码" }
                    }
                },
                "SaveSettingsRequest": {
                    "type": "object",
                    "properties": {
                        "evidence_backend": { "type": "string", "enum": ["local", "s3"], "description": "证据存储后端：local 本地目录 / s3 兼容对象存储（RustFS/MinIO/OSS）" },
                        "evidence_local_dir": { "type": "string", "description": "本地证据目录路径" },
                        "evidence_scope": { "type": "string", "enum": ["all", "flagged"], "default": "all", "description": "证据留痕范围：all 全部留底 / flagged 仅拦截与复核留底" },
                        "evidence_pass_retention_days": { "type": "integer", "minimum": 1, "maximum": 3650, "default": 30, "description": "放行（pass）证据留底保留天数" },
                        "oss_endpoint": { "type": "string", "description": "S3 Endpoint（如 http://rustfs:9000）" },
                        "oss_bucket": { "type": "string", "description": "存储桶名" },
                        "oss_region": { "type": "string", "description": "区域（RustFS/MinIO 可填 us-east-1）" },
                        "oss_prefix": { "type": "string", "description": "对象键前缀" },
                        "oss_access_key": { "type": "string", "description": "Access Key" },
                        "oss_secret_key": { "type": "string", "description": "Secret Key（传 *** 或留空表示保持原值）" },
                        "clear_oss_secret": { "type": "boolean", "default": false, "description": "设为 true 清空已保存的 Secret Key" },
                        "audit_retention_days": { "type": "integer", "minimum": 1, "maximum": 3650, "description": "审计与证据保留天数" },
                        "require_auth": { "type": "boolean", "description": "是否强制登录/API Key 鉴权（无管理员且无全局 Key 时拒绝开启防锁死）" },
                        "l2_enabled": { "type": "boolean", "description": "是否启用 L2 语义复判模型" },
                        "l2_url": { "type": "string", "description": "L2 服务地址" },
                        "l2_model": { "type": "string", "description": "L2 模型名（如 qwen4:35b-a3b）" },
                        "l2_mode": { "type": "string", "enum": ["ollama", "openai"], "description": "L2 协议模式" },
                        "l2_trigger": { "type": "string", "enum": ["review", "non_pass"], "description": "L2 触发条件" },
                        "review_callback_url": { "type": "string", "description": "人工复核结单 Webhook 回调 URL" },
                        "review_callback_token": { "type": "string", "description": "回调鉴权 Token（传 *** 保持原值）" },
                        "clear_review_callback_token": { "type": "boolean", "default": false, "description": "清空回调 Token" },
                        "cloud_webhook_url": { "type": "string", "description": "云端兜底 Webhook URL（受离线锁约束）" },
                        "cloud_webhook_token": { "type": "string", "description": "云端 Webhook Token" },
                        "clear_cloud_webhook_token": { "type": "boolean", "default": false, "description": "清空云端 Token" },
                        "ocr_enabled": { "type": "boolean", "description": "是否启用 PP-OCRv5" },
                        "qr_enabled": { "type": "boolean", "description": "是否启用 rqrr 二维码解码" },
                        "ocr_model_dir": { "type": "string", "description": "OCR 模型目录路径" },
                        "asr_enabled": { "type": "boolean", "description": "是否启用 Qwen3-ASR 语音转写" },
                        "asr_model_dir": { "type": "string", "description": "ASR 模型目录路径" },
                        "asr_threads": { "type": "integer", "minimum": 1, "maximum": 32, "description": "ASR CPU 推理线程数" },
                        "guard_enabled": { "type": "boolean", "description": "是否启用 YuFeng-0.6B 语义安全护栏" },
                        "guard_model_dir": { "type": "string", "description": "YuFeng ONNX 模型目录路径" },
                        "guard_review_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "description": "YuFeng 灰区复核阈值（默认 0.30）" },
                        "guard_block_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "description": "YuFeng 拦截阈值（默认 0.75）" },
                        "injection_enabled": { "type": "boolean", "description": "是否启用 prompt-injection-guard-cjk-small 注入检测" },
                        "injection_model_dir": { "type": "string", "description": "PI-CJK ONNX 模型目录路径" },
                        "injection_review_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "description": "提示词注入灰区阈值（默认 0.55）" },
                        "injection_block_threshold": { "type": "number", "minimum": 0.01, "maximum": 0.99, "description": "提示词注入拦截阈值（默认 0.90）" },
                        "expected_config_version": { "type": "integer", "description": "可选：乐观并发控制版本号（与当前 config_version 不一致时返回 409）" }
                    }
                },
                "TestStorageRequest": {
                    "type": "object",
                    "properties": {
                        "evidence_backend": { "type": "string", "enum": ["local", "s3"], "description": "留空则测试当前已保存配置" },
                        "evidence_local_dir": { "type": "string" },
                        "oss_endpoint": { "type": "string" },
                        "oss_bucket": { "type": "string" },
                        "oss_region": { "type": "string" },
                        "oss_prefix": { "type": "string" },
                        "oss_access_key": { "type": "string" },
                        "oss_secret_key": { "type": "string" }
                    }
                },
                "TestL2Request": {
                    "type": "object",
                    "properties": {
                        "l2_url": { "type": "string", "description": "留空则使用已保存地址" },
                        "l2_model": { "type": "string", "description": "留空则使用已保存模型" },
                        "l2_mode": { "type": "string", "enum": ["ollama", "openai"] }
                    }
                },
                "TestWebhookRequest": {
                    "type": "object",
                    "required": ["target"],
                    "properties": {
                        "target": { "type": "string", "enum": ["review_callback", "cloud_webhook"], "description": "测试目标" },
                        "url": { "type": "string", "description": "留空则使用已保存 URL" },
                        "token": { "type": "string", "description": "留空或 *** 使用已保存 Token" }
                    }
                }
            }
        },
        "security": [{ "ApiKeyAuth": [] }, { "BearerAuth": [] }, {}],
        "paths": {
            "/": {
                "get": {
                    "tags": ["系统"],
                    "summary": "服务根信息与常用入口提示",
                    "security": [],
                    "responses": {
                        "200": {
                            "description": "返回服务名称、版本与 /ui、/docs、/health 入口信息",
                            "content": { "application/json": { "example": { "service": "nsfwrs", "version": version, "ui": "/ui", "docs": "/docs" } } }
                        }
                    }
                }
            },
            "/health": {
                "get": {
                    "tags": ["系统"],
                    "summary": "健康检查与引擎运行态总览",
                    "description": "返回视觉级联、ONNX Provider、离线锁、OCR/QR/ASR 就绪状态、证据后端、数据库后端（sqlite/postgres/mysql）、Redis 集群缓存/配置同步模式、策略/词库数量与实时计数。",
                    "security": [],
                    "responses": {
                        "200": {
                            "description": "服务健康状态",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "status": "healthy",
                                        "version": version,
                                        "device": "cuda",
                                        "offline": true,
                                        "cascade_enabled": true,
                                        "ocr_ready": true,
                                        "qr_enabled": true,
                                        "asr_ready": true,
                                        "asr_threads": 8,
                                        "guard_enabled": true,
                                        "guard_ready": true,
                                        "guard_model": "YuFeng-XGuard-Reason-0.6B-ONNX",
                                        "injection_enabled": true,
                                        "injection_ready": true,
                                        "injection_model": "prompt-injection-cjk-small",
                                        "evidence_backend": "local",
                                        "db_backend": "sqlite",
                                        "db_clustered": false,
                                        "redis_enabled": false,
                                        "redis_connected": false,
                                        "config_sync_mode": "disk-local",
                                        "config_version": 1,
                                        "store_stats": { "audit_total": 39, "pending_reviews": 0, "block_count": 7 }
                                    }
                                }
                            }
                        }
                    }
                }
            },
            "/openapi.json": {
                "get": {
                    "tags": ["系统"],
                    "summary": "下载完整 OpenAPI 3.1 规范 JSON",
                    "security": [],
                    "responses": { "200": { "description": "OpenAPI 3.1.0 规范 JSON" } }
                }
            },
            "/cleanup-cache": {
                "post": {
                    "tags": ["系统"],
                    "summary": "清理推理 Arena 缓存、过期结果缓存与超期审计日志",
                    "description": "触发 ONNX Arena 复用清理并执行 SQLite 过期缓存/日志清理与 SLA 复核超时结算。",
                    "responses": {
                        "200": {
                            "description": "清理统计",
                            "content": {
                                "application/json": {
                                    "example": { "status": "success", "inference_count": 120, "cache_deleted": 15, "audit_deleted": 0, "reviews_expired": 1 }
                                }
                            }
                        }
                    }
                }
            },
            "/v2/classify": {
                "post": {
                    "tags": ["审核"],
                    "summary": "图片内容审核（v2 全链路）",
                    "description": "执行 L0 SHA-256/dHash 黑白名单与缓存（按 audit_mode 与通道组合隔离缓存键）→ L1 i3→freepik 级联（可选长图切片）→ 可选 PP-OCRv5 与 rqrr 二维码 → 可选 L2 VLM 语义复判 → 可选云端兜底 → 信任度与 review_policy 决策 → 压缩证据留痕、审计日志与去重复核入队。",
                    "parameters": [{ "$ref": "#/components/parameters/ProjectIdHeader" }],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["image"],
                                    "properties": {
                                        "image": { "type": "string", "format": "binary", "description": "图片文件（JPEG/PNG/WebP/GIF 等）" },
                                        "profile": { "type": "string", "default": "default", "description": "场景策略名" },
                                        "trust_level": { "type": "string", "enum": ["new", "normal", "trusted"], "default": "normal", "description": "账号信任等级" },
                                        "review_policy": { "$ref": "#/components/schemas/ReviewPolicy" },
                                        "strictness": { "$ref": "#/components/schemas/Strictness" },
                                        "wordlists": { "type": "string", "description": "可选：覆盖 OCR/QR 文本的拦截/复核词库包（逗号分隔或 JSON 数组，如 common,fraud / [\"*\"] / none）" },
                                        "allowlists": { "type": "string", "description": "可选：覆盖白名单消误杀包（与 wordlists 隔离）" },
                                        "audit_mode": { "$ref": "#/components/schemas/AuditMode" },
                                        "use_ocr": { "type": "boolean", "description": "自定义覆盖是否启用 OCR（覆盖 audit_mode 默认）" },
                                        "use_qr": { "type": "boolean", "description": "自定义覆盖是否启用二维码解码" },
                                        "use_guard": { "type": "boolean", "description": "自定义覆盖是否对 OCR 文本运行 YuFeng-0.6B 语义安全护栏" },
                                        "tile": { "type": "boolean", "default": true, "description": "长图/拼图是否自动切片推理" },
                                        "use_l2": { "type": "boolean", "default": true, "description": "灰区是否启用 L2 语义复判" },
                                        "use_cache": { "type": "boolean", "default": true, "description": "是否启用 L0 结果缓存" },
                                        "use_cloud": { "type": "boolean", "default": true, "description": "是否允许云端兜底（离线锁开启时自动跳过）" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "完整审核结论与审计 ID",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "decision": "pass",
                                        "raw_decision": "pass",
                                        "strictness": "standard",
                                        "action": "pass",
                                        "review_policy": "allow_and_review",
                                        "audit_mode": "balanced",
                                        "channels_used": { "visual": true, "ocr": true, "qr": true, "guard": true },
                                        "l1_decision": "pass",
                                        "risk_score": 0.04,
                                        "stage": "l1-fast-pass+ocr",
                                        "cache_hit": false,
                                        "sha256": "...",
                                        "dhash": "...",
                                        "ocr_result": { "ocr_enabled": true, "qr_enabled": true, "ocr_texts": [], "ocr_full_text": "", "qr_contents": [], "text_decision": "pass", "hits": [], "suppressed_hits": [], "guard_result": null },
                                        "audit_id": 42,
                                        "review_id": null,
                                        "review_deduped": false,
                                        "evidence_url": null
                                    }
                                }
                            }
                        },
                        "400": { "description": "缺少图片或参数错误" },
                        "401": { "description": "未登录或 API Key 无效" },
                        "413": { "description": "超过上传大小限制（默认 20 MiB）" }
                    }
                }
            },
            "/v2/classify-text": {
                "post": {
                    "tags": ["审核"],
                    "summary": "文字内容审核（支持试算 dry_run，可复用于 OCR/字幕/ASR）",
                    "description": "执行文本规范化 → 拦截词库与正则匹配 → 显式白名单短语消误杀 → 跨切片滑窗检测 → 刷屏重复计数 → 可选 L2 语义复判 → 审计与去重入队。",
                    "parameters": [{ "$ref": "#/components/parameters/ProjectIdHeader" }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/TextClassifyRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "文字审核结果与命中详情",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "decision": "review",
                                        "raw_decision": "review",
                                        "strictness": "standard",
                                        "action": "allow_with_audit",
                                        "review_policy": "allow_and_review",
                                        "risk_score": 0.55,
                                        "stage": "text-rule",
                                        "normalized_text": "样例文本",
                                        "hits": [{ "category": "spam", "term": "vx", "severity": "review" }],
                                        "suppressed_hits": [],
                                        "chunks_checked": 1,
                                        "recent_dup_count": 0,
                                        "dry_run": false,
                                        "audit_id": 43,
                                        "review_id": 9
                                    }
                                }
                            }
                        },
                        "401": { "description": "未登录或 API Key 无效" },
                        "413": { "description": "超过 200KB 文本上限" }
                    }
                }
            },
            "/v2/classify-guard": {
                "post": {
                    "tags": ["审核"],
                    "summary": "LLM 输入/输出安全护栏与提示词注入检测",
                    "description": "并行运行 YuFeng-XGuard-Reason-0.6B（29 类内容安全单次前向 ONNX）与 prompt-injection-guard-cjk-small（中英提示词注入检测 ONNX），专用于大模型对话、RAG 片段与 Agent 工具输入输出防护。",
                    "parameters": [{ "$ref": "#/components/parameters/ProjectIdHeader" }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/GuardClassifyRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "护栏安全概率、Top-5 风险分类与提示词注入分数",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "decision": "block",
                                        "raw_decision": "block",
                                        "strictness": "standard",
                                        "action": "block",
                                        "stage": "guard+inj",
                                        "risk_score": 0.998,
                                        "guard_result": {
                                            "model": "YuFeng-XGuard-Reason-0.6B-ONNX",
                                            "safe_prob": 0.02,
                                            "unsafe_prob": 0.98,
                                            "top_code": "dw",
                                            "top_label_zh": "危险武器",
                                            "decision": "block",
                                            "elapsed_ms": 19.5
                                        },
                                        "injection_result": {
                                            "model": "prompt-injection-cjk-small",
                                            "label": "INJECTION",
                                            "injection_prob": 0.998,
                                            "safe_prob": 0.002,
                                            "decision": "block",
                                            "elapsed_ms": 9.2
                                        },
                                        "dry_run": true
                                    }
                                }
                            }
                        },
                        "401": { "description": "未登录或 API Key 无效" },
                        "413": { "description": "超过 200KB 文本上限" },
                        "503": { "description": "请求的护栏引擎未就绪或已在系统设置关闭（若调用方显式将两个开关均置为 false 则返回 200 stage=guard-skipped）" }
                    }
                }
            },
            "/v2/classify-audio": {
                "post": {
                    "tags": ["审核"],
                    "summary": "音频内容审核（Qwen3-ASR-0.6B 离线转写 → 文本审核引擎）",
                    "description": "纯 Rust 离线调用 Qwen3-ASR-0.6B（ARM64 NEON/DotProd + OpenBLAS 加速）将音频转写为文字，再复用当前策略词库/正则/白名单/可选 L2 得出审核结论。",
                    "parameters": [{ "$ref": "#/components/parameters/ProjectIdHeader" }],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["file"],
                                    "properties": {
                                        "file": { "type": "string", "format": "binary", "description": "音频文件（WAV/MP3/M4A/AAC/OGG/FLAC/AIFF 等，ffmpeg 解码）" },
                                        "profile": { "type": "string", "default": "default" },
                                        "trust_level": { "type": "string", "enum": ["new", "normal", "trusted"], "default": "normal" },
                                        "review_policy": { "$ref": "#/components/schemas/ReviewPolicy" },
                                        "strictness": { "$ref": "#/components/schemas/Strictness" },
                                        "wordlists": { "type": "string", "description": "可选：覆盖转写文本的拦截/复核词库包（逗号分隔或 JSON 数组，none 表示不启用）" },
                                        "allowlists": { "type": "string", "description": "可选：覆盖白名单消误杀包（与 wordlists 隔离）" },
                                        "language": { "type": "string", "description": "留空自动检测语种，或显式指定 Chinese/English 等" },
                                        "use_guard": { "type": "boolean", "description": "是否对转写文本运行 YuFeng-0.6B 语义护栏（默认跟随系统设置）" },
                                        "use_injection": { "type": "boolean", "default": false, "description": "是否运行 PI-CJK 提示词注入检测" },
                                        "use_l2": { "type": "boolean", "default": false },
                                        "use_cloud": { "type": "boolean", "default": true },
                                        "dry_run": { "type": "boolean", "default": false, "description": "试算模式，不写入审计与复核队列" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "转写文本、RTF 性能指标与文本审核结论",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "decision": "block",
                                        "raw_decision": "block",
                                        "strictness": "standard",
                                        "action": "block",
                                        "transcript": "识别出的语音内容…",
                                        "language": "Chinese",
                                        "duration_secs": 6.63,
                                        "asr_elapsed_ms": 554.6,
                                        "asr_rtf": 0.0836,
                                        "hits": [],
                                        "suppressed_hits": [],
                                        "audit_id": 44
                                    }
                                }
                            }
                        },
                        "400": { "description": "缺少音频文件或解码失败" },
                        "503": { "description": "ASR 已关闭或模型未就绪" }
                    }
                }
            },
            "/classify-video": {
                "post": {
                    "tags": ["审核"],
                    "summary": "视频四路综合审核（画面 + 多帧 OCR/QR + 内嵌软字幕 + 音轨 ASR）",
                    "description": "按 audit_mode 档位执行画面抽帧推理（含切变检测与 dHash 去重 OCR/QR 命中早停）、内嵌软字幕轨解析（SRT/ASS/mov_text）以及音轨 Qwen3-ASR 转写（上限 600s），汇总多路风险与时间点峰值帧。",
                    "parameters": [{ "$ref": "#/components/parameters/ProjectIdHeader" }],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["video"],
                                    "properties": {
                                        "video": { "type": "string", "format": "binary", "description": "视频文件（MP4/MOV/MKV/WebM 等）" },
                                        "profile": { "type": "string", "default": "default" },
                                        "trust_level": { "type": "string", "enum": ["new", "normal", "trusted"], "default": "normal" },
                                        "review_policy": { "$ref": "#/components/schemas/ReviewPolicy" },
                                        "strictness": { "$ref": "#/components/schemas/Strictness" },
                                        "wordlists": { "type": "string", "description": "可选：覆盖视频 OCR/软字幕/音轨 ASR 的拦截/复核词库包（逗号分隔或 JSON 数组，none 表示不启用）" },
                                        "allowlists": { "type": "string", "description": "可选：覆盖白名单消误杀包（与 wordlists 隔离）" },
                                        "audit_mode": { "$ref": "#/components/schemas/AuditMode" },
                                        "use_ocr": { "type": "boolean", "description": "自定义覆盖 OCR 开关" },
                                        "use_qr": { "type": "boolean", "description": "自定义覆盖二维码解码开关" },
                                        "use_guard": { "type": "boolean", "description": "自定义覆盖 YuFeng-0.6B 语义安全护栏开关" },
                                        "use_subtitles": { "type": "boolean", "description": "自定义覆盖软字幕轨提取开关" },
                                        "use_asr": { "type": "boolean", "description": "自定义覆盖音轨 ASR 开关" },
                                        "ocr_max_frames": { "type": "integer", "minimum": 1, "maximum": 24, "description": "OCR 最大采样帧数" },
                                        "fps": { "type": "number", "default": 0.5, "description": "画面抽帧频率" },
                                        "max_frames": { "type": "integer", "default": 40, "description": "画面最大抽帧数（长视频自动降频覆盖全片）" },
                                        "scene_threshold": { "type": "number", "description": "可选：切变检测阈值（如 0.35）" },
                                        "top_k": { "type": "integer", "default": 5, "description": "返回高风险 Top-K 关键帧" },
                                        "batch_size": { "type": "integer", "description": "可选：帧推理微批大小" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "聚合分数、各通道明细、关键帧与审计/复核 ID",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "decision": "block",
                                        "raw_decision": "block",
                                        "strictness": "standard",
                                        "action": "block",
                                        "stage": "l1-video+ocr+sub+asr",
                                        "audit_mode": "full",
                                        "channels_used": { "visual": true, "ocr": true, "qr": true, "subtitles": true, "asr": true, "guard": true, "ocr_max_frames": 10 },
                                        "l1_decision": "block",
                                        "risk_score": 0.92,
                                        "average": { "neutral": 0.95, "high": 0.01 },
                                        "max": { "neutral": 0.90, "high": 0.05 },
                                        "top_k": [],
                                        "frames": [],
                                        "ocr_result": { "frames_scanned": 3, "early_stopped": true, "hits": [], "guard_result": null },
                                        "subtitle_result": { "cue_count": 1, "matched_times": [], "hits": [], "guard_result": null },
                                        "audio_result": { "has_audio": true, "transcript": "...", "asr_rtf": 0.08, "guard_result": null },
                                        "audit_id": 45,
                                        "review_id": null
                                    }
                                }
                            }
                        },
                        "400": { "description": "缺少视频或解码错误" },
                        "413": { "description": "超过视频上传大小上限" }
                    }
                }
            },
            "/v2/profiles": {
                "get": {
                    "tags": ["策略与词库"],
                    "summary": "获取全部场景策略 Profile",
                    "responses": {
                        "200": {
                            "description": "全部策略列表（含 wordlists 拦截词库、allowlists 白名单、audit_mode、review_policy、SLA）",
                            "content": { "application/json": { "example": { "profiles": [{ "name": "default", "display_name": "通用默认", "audit_mode": "balanced", "review_policy": "allow_and_review" }] } } }
                        }
                    }
                }
            },
            "/v2/profiles/{name}": {
                "put": {
                    "tags": ["策略与词库"],
                    "summary": "新建或更新指定场景策略并热生效（仅管理员）",
                    "parameters": [{ "name": "name", "in": "path", "required": true, "schema": { "type": "string" }, "description": "策略标识 [a-z0-9_-]{1,32}" }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/PolicyProfileRequest" } } }
                    },
                    "responses": {
                        "200": { "description": "保存成功并返回最新 profile" },
                        "400": { "description": "策略名或参数校验失败" },
                        "403": { "description": "仅管理员可修改全局策略" }
                    }
                },
                "delete": {
                    "tags": ["策略与词库"],
                    "summary": "删除指定场景策略（default 不可删除，仅管理员）",
                    "parameters": [{ "name": "name", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "responses": {
                        "200": { "description": "已删除并返回最新 profiles_count" },
                        "400": { "description": "不能删除默认策略 default" },
                        "403": { "description": "仅管理员可删除全局策略" },
                        "404": { "description": "策略不存在" }
                    }
                }
            },
            "/v2/wordlists": {
                "get": {
                    "tags": ["策略与词库"],
                    "summary": "列出全部词库包（内置 8 套行业/专项模板）",
                    "responses": {
                        "200": {
                            "description": "词库包列表（block / review / white 条数与明细）",
                            "content": { "application/json": { "example": { "wordlists": [{ "pack": "common", "block_count": 20, "review_count": 15, "white_count": 12 }] } } }
                        }
                    }
                }
            },
            "/v2/wordlists/{pack}": {
                "put": {
                    "tags": ["策略与词库"],
                    "summary": "新建或保存指定词库包并热重载（仅管理员）",
                    "parameters": [{ "name": "pack", "in": "path", "required": true, "schema": { "type": "string" }, "description": "词库包标识 [a-z0-9_-]{1,32}" }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/SaveWordlistRequest" } } }
                    },
                    "responses": {
                        "200": { "description": "保存并热重载成功" },
                        "403": { "description": "仅管理员可修改全局词库" }
                    }
                },
                "delete": {
                    "tags": ["策略与词库"],
                    "summary": "删除指定词库包并热重载（common 与被引用包不可删，仅管理员）",
                    "parameters": [{ "name": "pack", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "responses": {
                        "200": { "description": "已删除并返回最新 packs_count" },
                        "400": { "description": "基础包 common 不可删，或仍被某策略引用" },
                        "403": { "description": "仅管理员可删除全局词库" },
                        "404": { "description": "词库包不存在" }
                    }
                }
            },
            "/v2/admin/reload": {
                "post": {
                    "tags": ["策略与词库"],
                    "summary": "从磁盘原子热重载策略与词库（仅管理员）",
                    "responses": {
                        "200": {
                            "description": "重载数量",
                            "content": { "application/json": { "example": { "status": "ok", "profiles_count": 7, "wordlists_count": 8 } } }
                        },
                        "403": { "description": "仅管理员可执行" }
                    }
                }
            },
            "/v2/lists": {
                "get": {
                    "tags": ["黑白名单"],
                    "summary": "分页查询 L0 黑白名单（按项目隔离）",
                    "parameters": [
                        { "$ref": "#/components/parameters/ProjectIdHeader" },
                        { "name": "kind", "in": "query", "schema": { "type": "string", "enum": ["block", "white"] }, "description": "筛选黑名单或白名单" },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 50, "minimum": 1, "maximum": 500 }, "description": "每页条数" },
                        { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0 }, "description": "分页偏移量" }
                    ],
                    "responses": {
                        "200": {
                            "description": "分页名单结果",
                            "content": { "application/json": { "example": { "items": [], "total": 0, "limit": 50, "offset": 0 } } }
                        }
                    }
                },
                "post": {
                    "tags": ["黑白名单"],
                    "summary": "新增黑白名单规则并失效关联缓存（审核员/管理员）",
                    "parameters": [{ "$ref": "#/components/parameters/ProjectIdHeader" }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/AddListRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "新建条目 ID",
                            "content": { "application/json": { "example": { "id": 12, "status": "ok" } } }
                        },
                        "403": { "description": "只读角色无权修改" }
                    }
                }
            },
            "/v2/lists/{id}": {
                "delete": {
                    "tags": ["黑白名单"],
                    "summary": "删除指定黑白名单规则",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "responses": {
                        "200": { "description": "已删除" },
                        "403": { "description": "跨项目或只读角色无权删除" }
                    }
                }
            },
            "/v2/review/queue": {
                "get": {
                    "tags": ["复核闭环"],
                    "summary": "分页查询人工复核队列（查询前自动结算 SLA 过期项）",
                    "parameters": [
                        { "$ref": "#/components/parameters/ProjectIdHeader" },
                        { "name": "status", "in": "query", "schema": { "type": "string", "enum": ["pending", "approved", "blocked", "expired", "all"], "default": "all" }, "description": "队列状态筛选" },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 50, "minimum": 1, "maximum": 500 }, "description": "每页条数" },
                        { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0 }, "description": "分页偏移量" }
                    ],
                    "responses": {
                        "200": {
                            "description": "分页队列条目（含 hit_count 去重命中次数、expires_at、timeout_action、evidence_url）",
                            "content": { "application/json": { "example": { "items": [], "total": 0, "limit": 50, "offset": 0 } } }
                        }
                    }
                }
            },
            "/v2/review/{id}/resolve": {
                "post": {
                    "tags": ["复核闭环"],
                    "summary": "人工结单（可选同步加白/加黑 + 可选 Webhook 回调业务方）",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/ResolveReviewRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "结单后的记录、list_entry_id 及回调发送结果",
                            "content": { "application/json": { "example": { "status": "approved", "add_to_list": false, "callback_sent": false } } }
                        },
                        "403": { "description": "只读角色或跨项目无权操作" },
                        "404": { "description": "复核记录不存在" }
                    }
                }
            },
            "/v2/jobs": {
                "get": {
                    "tags": ["任务中心"],
                    "summary": "分页查询排队/运行及近期完成的审核任务（工作台 + API）",
                    "parameters": [
                        { "$ref": "#/components/parameters/ProjectIdHeader" },
                        { "name": "status", "in": "query", "schema": { "type": "string", "enum": ["all", "active", "queued", "running", "done", "failed"], "default": "all" } },
                        { "name": "project_id", "in": "query", "schema": { "type": "integer" }, "description": "按项目过滤（受当前权限限制）" },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 50, "minimum": 1, "maximum": 500 } },
                        { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0 } }
                    ],
                    "responses": {
                        "200": {
                            "description": "任务队列统计与分页任务数组",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "active_count": 0,
                                        "queued_count": 0,
                                        "running_count": 0,
                                        "max_concurrency": 4,
                                        "total": 12,
                                        "limit": 50,
                                        "offset": 0,
                                        "jobs": []
                                    }
                                }
                            }
                        }
                    }
                }
            },
            "/v2/audit/logs": {
                "get": {
                    "tags": ["审计"],
                    "summary": "分页查询结构化审计日志（按项目隔离，不存原始图视频）",
                    "parameters": [
                        { "$ref": "#/components/parameters/ProjectIdHeader" },
                        { "name": "media_type", "in": "query", "schema": { "type": "string", "enum": ["all", "image", "video", "text", "audio"] }, "description": "模态过滤" },
                        { "name": "decision", "in": "query", "schema": { "type": "string", "enum": ["all", "pass", "review", "block"] }, "description": "结论过滤" },
                        { "name": "profile", "in": "query", "schema": { "type": "string" }, "description": "策略过滤" },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 50, "minimum": 1, "maximum": 500 } },
                        { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0 } }
                    ],
                    "responses": {
                        "200": {
                            "description": "分页审计条目（含 project_id、actor、evidence_id、evidence_url）",
                            "content": { "application/json": { "example": { "items": [], "total": 39, "limit": 50, "offset": 0 } } }
                        }
                    }
                }
            },
            "/v2/stats": {
                "get": {
                    "tags": ["审计"],
                    "summary": "获取审核总量、复核队列与证据存证计数",
                    "responses": {
                        "200": {
                            "description": "StoreStats + evidence_count + active_jobs",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "audit_total": 39,
                                        "pass_count": 10,
                                        "review_count": 22,
                                        "block_count": 7,
                                        "pending_reviews": 0,
                                        "blacklist_count": 0,
                                        "whitelist_count": 0,
                                        "cache_count": 2,
                                        "evidence_count": 7,
                                        "active_jobs": 0
                                    }
                                }
                            }
                        }
                    }
                }
            },
            "/v2/dashboard": {
                "get": {
                    "tags": ["审计"],
                    "summary": "获取首页仪表盘聚合指标（趋势分桶、模态分布、阶段分布、最新告警）",
                    "parameters": [
                        { "name": "days", "in": "query", "schema": { "type": "integer", "default": 7, "minimum": 1, "maximum": 90 }, "description": "1=按小时分 24 桶；>1 按天分 N 桶" },
                        { "name": "project_id", "in": "query", "schema": { "type": "integer" }, "description": "可选：指定项目 ID（与权限范围取交集）" },
                        { "name": "tz_offset_min", "in": "query", "schema": { "type": "integer", "default": 0 }, "description": "客户端时区相对 UTC 的分钟偏移（如北京时间传 480），用于按本地零点对齐分桶" }
                    ],
                    "responses": {
                        "200": {
                            "description": "累计 totals 与窗口 metrics 聚合对象",
                            "content": {
                                "application/json": {
                                    "example": {
                                        "totals": { "audit_total": 39, "pass_count": 10, "review_count": 22, "block_count": 7, "pending_reviews": 0, "evidence_count": 7, "active_jobs": 0 },
                                        "metrics": {
                                            "days": 7,
                                            "window_total": 39,
                                            "window_pass": 10,
                                            "window_review": 22,
                                            "window_block": 7,
                                            "avg_risk": 0.48,
                                            "expired_reviews": 0,
                                            "series": [],
                                            "by_modality": [{ "key": "text", "count": 30 }],
                                            "by_stage": [{ "key": "text-rule", "count": 30 }],
                                            "recent_alerts": []
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
            "/v2/admin/prune": {
                "post": {
                    "tags": ["审计"],
                    "summary": "清理过期缓存、超期日志、证据对象并结算 SLA 过期复核项（仅管理员）",
                    "responses": {
                        "200": {
                            "description": "清理计数",
                            "content": { "application/json": { "example": { "cache_deleted": 0, "audit_deleted": 0, "reviews_expired": 0, "evidence_deleted": 0 } } }
                        },
                        "403": { "description": "仅管理员可执行" }
                    }
                }
            },
            "/v2/evidence/{audit_id}": {
                "get": {
                    "tags": ["证据留痕"],
                    "summary": "读取压缩证据缩略图或视频峰值帧（自动写入访问审计）",
                    "parameters": [{ "name": "audit_id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "responses": {
                        "200": { "description": "返回 image/jpeg 二进制内容" },
                        "403": { "description": "跨项目无权访问" },
                        "404": { "description": "未留存证据或已过期" }
                    }
                },
                "delete": {
                    "tags": ["证据留痕"],
                    "summary": "删除指定审计记录的证据对象（审核员/管理员）",
                    "parameters": [{ "name": "audit_id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "responses": {
                        "200": { "description": "已删除并记录删除日志" },
                        "403": { "description": "无权删除" }
                    }
                }
            },
            "/v2/evidence/logs": {
                "get": {
                    "tags": ["证据留痕"],
                    "summary": "分页查询证据查看与删除访问审计记录",
                    "parameters": [
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 20, "minimum": 1, "maximum": 500 } },
                        { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0 } }
                    ],
                    "responses": {
                        "200": {
                            "description": "分页证据访问记录",
                            "content": { "application/json": { "example": { "items": [], "total": 0, "limit": 20, "offset": 0 } } }
                        }
                    }
                }
            },
            "/v2/auth/me": {
                "get": {
                    "tags": ["账号与项目"],
                    "summary": "查询当前登录态、初始化状态与可见项目列表",
                    "security": [],
                    "responses": {
                        "200": {
                            "description": "登录与初始化状态",
                            "content": { "application/json": { "example": { "auth_required": false, "setup_needed": true, "authenticated": false, "user": null, "projects": [] } } }
                        }
                    }
                }
            },
            "/v2/auth/setup": {
                "post": {
                    "tags": ["账号与项目"],
                    "summary": "首次创建管理员账号（仅在用户数为 0 时允许）",
                    "security": [],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/SetupRequest" } } }
                    },
                    "responses": {
                        "200": { "description": "创建成功并写入 HttpOnly Session Cookie，返回 token, user, projects" },
                        "403": { "description": "系统已完成初始化，禁止重复调用" }
                    }
                }
            },
            "/v2/auth/login": {
                "post": {
                    "tags": ["账号与项目"],
                    "summary": "账号密码登录（返回 Session Token 并写入 HttpOnly Cookie）",
                    "security": [],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/LoginRequest" } } }
                    },
                    "responses": {
                        "200": { "description": "登录成功，返回 token, user, projects" },
                        "401": { "description": "用户名或密码错误 / 账号已禁用" }
                    }
                }
            },
            "/v2/auth/logout": {
                "post": {
                    "tags": ["账号与项目"],
                    "summary": "退出登录并销毁当前 Session",
                    "responses": { "200": { "description": "已注销并清除 Cookie" } }
                }
            },
            "/v2/projects": {
                "get": {
                    "tags": ["账号与项目"],
                    "summary": "列出当前身份可见的项目",
                    "responses": { "200": { "description": "项目列表 items" } }
                },
                "post": {
                    "tags": ["账号与项目"],
                    "summary": "创建项目并签发项目级 API Key（仅管理员）",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CreateProjectRequest" } } }
                    },
                    "responses": {
                        "200": { "description": "返回 project 与一次性明文 api_key（nsfwp_*）" },
                        "403": { "description": "仅管理员可创建项目" }
                    }
                }
            },
            "/v2/projects/{id}": {
                "put": {
                    "tags": ["账号与项目"],
                    "summary": "更新项目默认策略、证据模式与保留天数（仅管理员）",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/UpdateProjectRequest" } } }
                    },
                    "responses": { "200": { "description": "返回更新后的 project" }, "403": { "description": "仅管理员可修改" } }
                },
                "delete": {
                    "tags": ["账号与项目"],
                    "summary": "删除项目（默认项目 id=1 不可删除，仅管理员）",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "responses": { "200": { "description": "已删除" }, "400": { "description": "不能删除默认项目" } }
                }
            },
            "/v2/projects/{id}/rotate-key": {
                "post": {
                    "tags": ["账号与项目"],
                    "summary": "重置项目级 API Key（旧 Key 立即失效，仅管理员）",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "responses": { "200": { "description": "返回一次性新 api_key 与 api_key_prefix" } }
                }
            },
            "/v2/users": {
                "get": {
                    "tags": ["账号与项目"],
                    "summary": "列出全部账号（仅管理员）",
                    "responses": { "200": { "description": "账号列表 items（不含密码哈希）" }, "403": { "description": "仅管理员可见" } }
                },
                "post": {
                    "tags": ["账号与项目"],
                    "summary": "创建账号并分配角色/项目范围（仅管理员）",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CreateUserRequest" } } }
                    },
                    "responses": { "200": { "description": "返回新建 user" }, "403": { "description": "仅管理员可创建" } }
                }
            },
            "/v2/users/{id}": {
                "put": {
                    "tags": ["账号与项目"],
                    "summary": "更新账号信息、角色、项目绑定、禁用状态或重置密码（仅管理员）",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/UpdateUserRequest" } } }
                    },
                    "responses": { "200": { "description": "返回更新后的 user" } }
                },
                "delete": {
                    "tags": ["账号与项目"],
                    "summary": "删除账号（仅管理员）",
                    "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "integer" } }],
                    "responses": { "200": { "description": "已删除" } }
                }
            },
            "/v2/settings": {
                "get": {
                    "tags": ["系统"],
                    "summary": "获取运行时系统设置（密钥自动脱敏为 ***）",
                    "description": "返回当前 settings 与 system 运行环境（含 db_backend、db_clustered、redis_enabled、redis_connected、config_sync_mode、config_version）。数据库与 Redis 通过环境变量 NSFWRS_DB_URL（sqlite:// / postgres:// / mysql:// / mariadb://）与 NSFWRS_REDIS_URL 配置。",
                    "responses": { "200": { "description": "settings 与 system 环境信息" }, "403": { "description": "仅管理员可见" } }
                },
                "put": {
                    "tags": ["系统"],
                    "summary": "保存系统设置到数据库并热生效（集群模式下通过 Redis Pub/Sub 或 5s 版本轮询同步到所有副本）",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/SaveSettingsRequest" } } }
                    },
                    "responses": { "200": { "description": "status 与脱敏后的最新 settings" }, "400": { "description": "配置校验失败或防锁死拦截" }, "403": { "description": "仅管理员可修改" } }
                }
            },
            "/v2/settings/test-storage": {
                "post": {
                    "tags": ["系统"],
                    "summary": "对本地目录或 RustFS/MinIO/S3 执行写/读/删探针测试（仅管理员）",
                    "requestBody": {
                        "required": false,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/TestStorageRequest" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "探针结果",
                            "content": { "application/json": { "example": { "backend": "s3", "elapsed_ms": 18.4, "message": "写/读/删探针通过" } } }
                        }
                    }
                }
            },
            "/v2/settings/test-l2": {
                "post": {
                    "tags": ["系统"],
                    "summary": "测试 L2 复判模型连通性与延迟（仅管理员）",
                    "requestBody": {
                        "required": false,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/TestL2Request" } } }
                    },
                    "responses": {
                        "200": {
                            "description": "连通结果",
                            "content": { "application/json": { "example": { "model": "qwen4:35b-a3b", "mode": "ollama", "elapsed_ms": 212.5, "message": "L2 模型可达" } } }
                        }
                    }
                }
            },
            "/v2/settings/test-webhook": {
                "post": {
                    "tags": ["系统"],
                    "summary": "测试复核回调或云端兜底 Webhook 推送（受离线锁约束，仅管理员）",
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/TestWebhookRequest" } } }
                    },
                    "responses": {
                        "200": { "description": "返回 status_code, elapsed_ms, message" },
                        "403": { "description": "离线锁阻断外部推送或非管理员" }
                    }
                }
            },
            "/classify": {
                "post": {
                    "tags": ["兼容"],
                    "summary": "单图审核（legacy nsfwjs-api 兼容格式）",
                    "description": "直接上传任意文件字段的图片，返回兼容 nsfwjs 的标签概率字典。",
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["image"],
                                    "properties": {
                                        "image": { "type": "string", "format": "binary", "description": "图片文件" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "标签概率字典",
                            "content": { "application/json": { "example": { "neutral": 0.98, "low": 0.01, "medium": 0.005, "high": 0.005 } } }
                        }
                    }
                }
            },
            "/classify-many": {
                "post": {
                    "tags": ["兼容"],
                    "summary": "多图微批推理（legacy 兼容）",
                    "description": "在一次 multipart 请求中上传多个图片字段，服务端按批大小并行推理后按上传顺序返回结果数组。",
                    "requestBody": {
                        "required": true,
                        "content": {
                            "multipart/form-data": {
                                "schema": {
                                    "type": "object",
                                    "required": ["images"],
                                    "properties": {
                                        "images": { "type": "array", "items": { "type": "string", "format": "binary" }, "description": "多张图片文件" }
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": "每张图对应的标签概率字典数组",
                            "content": { "application/json": { "example": [{ "neutral": 0.99 }, { "neutral": 0.95 }] } }
                        }
                    }
                }
            }
        }
    })
}
