import { useCallback, useEffect, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { SettingsResponse, SettingsSystemInfo, SystemSettings } from "../types/api";
import { IconRefresh, IconSave, IconTrash } from "../components/Icons";

interface ProbeMsg {
  cls: "" | "ok" | "err";
  text: string;
}

export function SettingsView() {
  const { apiFetch, showToast, refreshHealth, versionBump } = useApp();
  const [forbidden, setForbidden] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [sys, setSys] = useState<SettingsSystemInfo | null>(null);
  const [meta, setMeta] = useState<SystemSettings | null>(null);

  // Editable fields
  const [backend, setBackend] = useState<"local" | "s3">("local");
  const [localDir, setLocalDir] = useState("");
  const [evScope, setEvScope] = useState<"all" | "flagged">("all");
  const [passRetDays, setPassRetDays] = useState("30");
  const [ossEndpoint, setOssEndpoint] = useState("");
  const [ossBucket, setOssBucket] = useState("");
  const [ossRegion, setOssRegion] = useState("us-east-1");
  const [ossPrefix, setOssPrefix] = useState("");
  const [ossAccessKey, setOssAccessKey] = useState("");
  const [ossSecretKey, setOssSecretKey] = useState("");
  const [clearOssSecret, setClearOssSecret] = useState(false);

  const [l2Enabled, setL2Enabled] = useState(false);
  const [l2Mode, setL2Mode] = useState("ollama");
  const [l2Trigger, setL2Trigger] = useState("review");
  const [l2Url, setL2Url] = useState("");
  const [l2Model, setL2Model] = useState("");

  const [ocrEnabled, setOcrEnabled] = useState(true);
  const [qrEnabled, setQrEnabled] = useState(true);
  const [asrEnabled, setAsrEnabled] = useState(true);
  const [ocrDir, setOcrDir] = useState("");
  const [asrDir, setAsrDir] = useState("");
  const [asrThreads, setAsrThreads] = useState("4");

  const [guardEnabled, setGuardEnabled] = useState(true);
  const [guardDir, setGuardDir] = useState("");
  const [guardRevTh, setGuardRevTh] = useState("0.30");
  const [guardBlkTh, setGuardBlkTh] = useState("0.75");
  const [injEnabled, setInjEnabled] = useState(true);
  const [injDir, setInjDir] = useState("");
  const [injRevTh, setInjRevTh] = useState("0.55");
  const [injBlkTh, setInjBlkTh] = useState("0.90");

  const [revCbUrl, setRevCbUrl] = useState("");
  const [revCbToken, setRevCbToken] = useState("");
  const [clearRevCbToken, setClearRevCbToken] = useState(false);

  const [cloudUrl, setCloudUrl] = useState("");
  const [cloudToken, setCloudToken] = useState("");
  const [clearCloudToken, setClearCloudToken] = useState(false);

  const [retentionDays, setRetentionDays] = useState("180");
  const [requireAuth, setRequireAuth] = useState(false);
  const [configVersion, setConfigVersion] = useState<number | undefined>(undefined);
  const [saving, setSaving] = useState(false);

  const [probeStorage, setProbeStorage] = useState<ProbeMsg>({ cls: "", text: "点击执行 PUT → GET → DELETE 存储探针" });
  const [probeL2, setProbeL2] = useState<ProbeMsg>({ cls: "", text: "检测服务可达性与模型响应延迟" });
  const [probeRevCb, setProbeRevCb] = useState<ProbeMsg>({ cls: "", text: "" });
  const [probeCloud, setProbeCloud] = useState<ProbeMsg>({ cls: "", text: "" });

  const hydrate = useCallback((s: SystemSettings, system: SettingsSystemInfo) => {
    setMeta(s);
    setSys(system);
    setBackend(s.evidence_backend === "s3" ? "s3" : "local");
    setLocalDir(s.evidence_local_dir || "");
    setEvScope(s.evidence_scope === "flagged" ? "flagged" : "all");
    setPassRetDays(String(s.evidence_pass_retention_days ?? 30));
    setOssEndpoint(s.oss_endpoint || "");
    setOssBucket(s.oss_bucket || "");
    setOssRegion(s.oss_region || "us-east-1");
    setOssPrefix(s.oss_prefix || "");
    setOssAccessKey(s.oss_access_key || "");
    setOssSecretKey("");
    setClearOssSecret(false);

    setL2Enabled(Boolean(s.l2_enabled));
    setL2Mode(s.l2_mode || "ollama");
    setL2Trigger(s.l2_trigger || "review");
    setL2Url(s.l2_url || "");
    setL2Model(s.l2_model || "");

    setOcrEnabled(s.ocr_enabled ?? true);
    setQrEnabled(s.qr_enabled ?? true);
    setAsrEnabled(s.asr_enabled ?? true);
    setOcrDir(s.ocr_model_dir || "");
    setAsrDir(s.asr_model_dir || "");
    setAsrThreads(String(s.asr_threads ?? 4));
    setGuardEnabled(s.guard_enabled ?? true);
    setGuardDir(s.guard_model_dir || "");
    setGuardRevTh(String(s.guard_review_threshold ?? 0.3));
    setGuardBlkTh(String(s.guard_block_threshold ?? 0.75));
    setInjEnabled(s.injection_enabled ?? true);
    setInjDir(s.injection_model_dir || "");
    setInjRevTh(String(s.injection_review_threshold ?? 0.55));
    setInjBlkTh(String(s.injection_block_threshold ?? 0.9));

    setRevCbUrl(s.review_callback_url || "");
    setRevCbToken("");
    setClearRevCbToken(false);

    setCloudUrl(s.cloud_webhook_url || "");
    setCloudToken("");
    setClearCloudToken(false);

    setRetentionDays(String(s.audit_retention_days ?? 180));
    setRequireAuth(Boolean(s.require_auth));
    setConfigVersion(system.config_version);
  }, []);

  const load = useCallback(async () => {
    setErr(null);
    setForbidden(null);
    try {
      const r = await apiFetch("/v2/settings");
      const d = (await r.json().catch(() => ({}))) as SettingsResponse & { detail?: string };
      if (r.status === 403) {
        setForbidden(d.detail || "当前账号非管理员角色，无权查看或修改系统设置。");
        return;
      }
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      hydrate(d.settings, d.system);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }, [apiFetch, hydrate]);

  useEffect(() => {
    load();
    // Only load on mount; avoid wiping unsaved settings drafts on project switcher refresh.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const save = async () => {
    setSaving(true);
    try {
      const r = await apiFetch("/v2/settings", {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          evidence_backend: backend,
          evidence_local_dir: localDir,
          evidence_scope: evScope,
          evidence_pass_retention_days: Math.max(1, Math.min(3650, Number(passRetDays) || 30)),
          oss_endpoint: ossEndpoint,
          oss_bucket: ossBucket,
          oss_region: ossRegion,
          oss_prefix: ossPrefix,
          oss_access_key: ossAccessKey,
          oss_secret_key: ossSecretKey || undefined,
          clear_oss_secret: clearOssSecret,
          l2_enabled: l2Enabled,
          l2_mode: l2Mode,
          l2_trigger: l2Trigger,
          l2_url: l2Url,
          l2_model: l2Model,
          ocr_enabled: ocrEnabled,
          qr_enabled: qrEnabled,
          ocr_model_dir: ocrDir,
          asr_enabled: asrEnabled,
          asr_model_dir: asrDir,
          asr_threads: Math.max(1, Math.min(32, Number(asrThreads) || 4)),
          guard_enabled: guardEnabled,
          guard_model_dir: guardDir,
          guard_review_threshold: Math.max(0.01, Math.min(0.99, Number(guardRevTh) || 0.3)),
          guard_block_threshold: Math.max(0.01, Math.min(0.99, Number(guardBlkTh) || 0.75)),
          injection_enabled: injEnabled,
          injection_model_dir: injDir,
          injection_review_threshold: Math.max(0.01, Math.min(0.99, Number(injRevTh) || 0.55)),
          injection_block_threshold: Math.max(0.01, Math.min(0.99, Number(injBlkTh) || 0.9)),
          review_callback_url: revCbUrl,
          review_callback_token: revCbToken || undefined,
          clear_review_callback_token: clearRevCbToken,
          cloud_webhook_url: cloudUrl,
          cloud_webhook_token: cloudToken || undefined,
          clear_cloud_webhook_token: clearCloudToken,
          audit_retention_days: Math.max(1, Math.min(3650, Number(retentionDays) || 180)),
          require_auth: requireAuth,
          expected_config_version: configVersion,
        }),
      });
      const d = (await r.json().catch(() => ({}))) as { detail?: string; config_version?: number };
      if (r.status === 409) {
        throw new Error(d.detail || "配置已被其他管理员更新，请先点击刷新获取最新配置");
      }
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      if (typeof d.config_version === "number") setConfigVersion(d.config_version);
      showToast("系统设置已保存并热生效");
      await load();
      refreshHealth();
    } catch (e) {
      showToast(`保存失败: ${e instanceof Error ? e.message : e}`);
    } finally {
      setSaving(false);
    }
  };

  const testStorage = async () => {
    setProbeStorage({ cls: "", text: "探针执行中…" });
    try {
      const r = await apiFetch("/v2/settings/test-storage", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          evidence_backend: backend,
          evidence_local_dir: localDir,
          evidence_scope: evScope,
          evidence_pass_retention_days: Math.max(1, Math.min(3650, Number(passRetDays) || 30)),
          oss_endpoint: ossEndpoint,
          oss_bucket: ossBucket,
          oss_region: ossRegion,
          oss_prefix: ossPrefix,
          oss_access_key: ossAccessKey,
          oss_secret_key: ossSecretKey || undefined,
        }),
      });
      const d = (await r.json().catch(() => ({}))) as { message?: string; detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setProbeStorage({ cls: "ok", text: d.message || "探针通过" });
    } catch (e) {
      setProbeStorage({ cls: "err", text: e instanceof Error ? e.message : String(e) });
    }
  };

  const testL2 = async () => {
    setProbeL2({ cls: "", text: "探测中…" });
    try {
      const r = await apiFetch("/v2/settings/test-l2", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ l2_url: l2Url, l2_model: l2Model, l2_mode: l2Mode }),
      });
      const d = (await r.json().catch(() => ({}))) as { message?: string; elapsed_ms?: number; detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setProbeL2({ cls: "ok", text: `${d.message || "连通正常"} (${d.elapsed_ms ?? "-"}ms)` });
    } catch (e) {
      setProbeL2({ cls: "err", text: e instanceof Error ? e.message : String(e) });
    }
  };

  const testWebhook = async (target: "review_callback" | "cloud_webhook") => {
    const setter = target === "review_callback" ? setProbeRevCb : setProbeCloud;
    setter({ cls: "", text: "推送测试中…" });
    try {
      const r = await apiFetch("/v2/settings/test-webhook", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          target,
          url: target === "review_callback" ? revCbUrl : cloudUrl,
          token: (target === "review_callback" ? revCbToken : cloudToken) || undefined,
        }),
      });
      const d = (await r.json().catch(() => ({}))) as { message?: string; detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setter({ cls: "ok", text: d.message || "推送成功" });
    } catch (e) {
      setter({ cls: "err", text: e instanceof Error ? e.message : String(e) });
    }
  };

  const reloadConfigs = async () => {
    try {
      const r = await apiFetch("/v2/admin/reload", { method: "POST" });
      const d = (await r.json().catch(() => ({}))) as { profiles_count?: number; wordlists_count?: number; detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      showToast(`已热重载 ${d.profiles_count ?? 0} 策略 / ${d.wordlists_count ?? 0} 词库`);
      refreshHealth();
    } catch (e) {
      showToast(`重载失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const prune = async () => {
    try {
      const r = await apiFetch("/v2/admin/prune", { method: "POST" });
      const d = (await r.json().catch(() => ({}))) as Record<string, unknown>;
      if (!r.ok) throw new Error(String(d.detail || `HTTP ${r.status}`));
      showToast(`已清理缓存 ${d.cache_deleted ?? 0}、日志 ${d.audit_deleted ?? 0}、证据 ${d.evidence_deleted ?? 0}`);
      refreshHealth();
    } catch (e) {
      showToast(`清理失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const lockRisk = Number(sys?.users_count ?? 0) === 0 && !sys?.env_api_key_set;
  const cascadeStr = sys?.cascade_enabled
    ? `${sys.cascade_fast || "-"} → ${sys.cascade_refine || "-"} (th=${sys.cascade_threshold ?? "-"})`
    : "未启用级联";
  const kvItems: Array<[string, string]> = sys
    ? [
        ["服务版本", `v${sys.version || "0.2"}`],
        ["离线锁 (OFFLINE)", sys.offline ? "已开启 (仅内网)" : "关闭"],
        ["推理设备", sys.device || "-"],
        ["执行 Provider", (sys.providers || []).join(", ") || "-"],
        ["主模型", sys.model_name || "-"],
        ["级联链路", cascadeStr],
        ["OCR 引擎", sys.ocr_ready ? `PP-OCRv5 · ${sys.ocr_dict_len} 字 (${(sys.ocr_providers || []).join(", ") || "CPU"})` : "未就绪"],
        ["ASR 引擎", sys.asr_ready ? `${sys.asr_backend} · ${sys.asr_threads} 线程${sys.asr_optimizations?.length ? " · " + sys.asr_optimizations.join("/") : ""}` : "未就绪"],
        ["YuFeng 护栏", sys.guard_ready ? `${sys.guard_model || "YuFeng-0.6B"} (${sys.guard_device || "-"} · ${(sys.guard_providers || []).join(", ") || "CPU"})` : "未就绪"],
        ["PI 注入检测", sys.injection_ready ? `${sys.injection_model || "PI-CJK"} (${sys.injection_device || "cpu"} · ${(sys.injection_providers || []).join(", ") || "CPU"})` : "未就绪"],
        ["账号 / 项目数", `${sys.users_count} 账号 · ${sys.projects_count} 项目`],
        ["环境 API Key", sys.env_api_key_set ? "已设置 (NSFWRS_API_KEY)" : "未设置"],
        ["数据库后端", `${sys.db_backend || "sqlite"}${sys.db_clustered ? " · 集群模式" : " · 单机模式"}`],
        ["Redis 共享缓存", sys.redis_enabled ? (sys.redis_connected ? "已连接 (缓存/计数/PubSub)" : "已配置但未连接") : "未启用 (本地模式)"],
        ["配置同步模式", `${sys.config_sync_mode || "disk-local"} · v${sys.config_version ?? 1}`],
        ["数据库连接", sys.db_path || "-"],
        ["策略目录", sys.policy_dir || "-"],
        ["词库目录", sys.wordlist_dir || "-"],
      ]
    : [];

  return (
    <div className="panel-view">
      <TopbarActions>
        <button type="button" className="btn" onClick={load}>
          <IconRefresh />
          刷新
        </button>
        {!forbidden && (
          <button type="button" className="btn primary" disabled={saving} onClick={save}>
            <IconSave />
            保存并热生效
          </button>
        )}
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <p>在线热配置分级证据存储（本地磁盘 / RustFS・MinIO・S3）、L2 语义复判、Webhook 回调与系统留存安全参数。</p>
        </div>

        {forbidden ? (
          <div className="card">
            <div className="card-head" style={{ marginBottom: 6 }}>
              <span className="card-title">权限受限 (403)</span>
              <span className="badge block">仅管理员可用</span>
            </div>
            <p style={{ margin: 0, fontSize: 12.5, color: "var(--text-2)" }}>{forbidden}</p>
          </div>
        ) : err ? (
          <div className="err-box">加载系统设置失败：{err}</div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
            {/* Card 1: Storage */}
            <div className="card">
              <div className="card-head">
                <div>
                  <div className="card-title">1. 证据存储后端（本地磁盘 / RustFS · MinIO · S3）</div>
                  <div className="card-sub">仅保存压缩缩略图或视频峰值帧，绝不留存原始图片或视频文件</div>
                </div>
                <div className="seg-control" style={{ gridTemplateColumns: "repeat(2,auto)", width: "auto" }}>
                  <button type="button" className={`seg-btn ${backend === "local" ? "active" : ""}`} style={{ padding: "0 12px" }} onClick={() => setBackend("local")}>
                    本地目录 (local)
                  </button>
                  <button type="button" className={`seg-btn ${backend === "s3" ? "active" : ""}`} style={{ padding: "0 12px" }} onClick={() => setBackend("s3")}>
                    S3 对象存储 (s3)
                  </button>
                </div>
              </div>

              {backend === "local" ? (
                <div className="field">
                  <label>本地存储目录 (evidence_local_dir)</label>
                  <input className="mono" value={localDir} onChange={(e) => setLocalDir(e.target.value)} placeholder="/data/evidence" />
                </div>
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                  <div className="settings-grid-2">
                    <div className="field"><label>S3 / RustFS Endpoint</label><input className="mono" value={ossEndpoint} onChange={(e) => setOssEndpoint(e.target.value)} placeholder="http://10.202.20.203:9000" /></div>
                    <div className="field"><label>Bucket 名称</label><input className="mono" value={ossBucket} onChange={(e) => setOssBucket(e.target.value)} placeholder="nsfwrs-evidence" /></div>
                    <div className="field"><label>区域</label><input className="mono" value={ossRegion} onChange={(e) => setOssRegion(e.target.value)} /></div>
                    <div className="field"><label>对象前缀</label><input className="mono" value={ossPrefix} onChange={(e) => setOssPrefix(e.target.value)} /></div>
                    <div className="field"><label>Access Key</label><input className="mono" value={ossAccessKey} onChange={(e) => setOssAccessKey(e.target.value)} /></div>
                    <div className="field">
                      <label>Secret Key</label>
                      <div className="secret-field-row">
                        <input
                          className="mono"
                          type="password"
                          value={ossSecretKey}
                          placeholder={meta?.has_oss_secret ? "已设置（留空保持不变）" : "输入 Secret Key"}
                          onChange={(e) => {
                            setOssSecretKey(e.target.value);
                            if (e.target.value) setClearOssSecret(false);
                          }}
                        />
                        {meta?.has_oss_secret && (
                          <label className="clear-secret-pill">
                            <input type="checkbox" checked={clearOssSecret} onChange={(e) => setClearOssSecret(e.target.checked)} />
                            <span>清除密钥</span>
                          </label>
                        )}
                      </div>
                    </div>
                  </div>
                  <div className="settings-note">
                    兼容 <strong>RustFS</strong>（Apache 2.0，path-style，`us-east-1`）、MinIO 与标准 S3；请提前在控制台创建同名 Bucket。
                  </div>
                </div>
              )}
              <div className="settings-grid-2" style={{ marginTop: 12 }}>
                <div className="field">
                  <label>缩略图留底范围</label>
                  <select value={evScope} onChange={(e) => setEvScope(e.target.value === "flagged" ? "flagged" : "all")}>
                    <option value="all">全量留底（含 pass / review / block，便于复盘漏放）</option>
                    <option value="flagged">仅留存异常（review / block，节省存储）</option>
                  </select>
                </div>
                <div className="field">
                  <label>放行（pass）缩略图保留天数</label>
                  <input
                    className="tnum"
                    type="number"
                    min="1"
                    max="3650"
                    disabled={evScope !== "all"}
                    value={passRetDays}
                    onChange={(e) => setPassRetDays(e.target.value)}
                  />
                </div>
              </div>
              <div className="probe-row">
                <button type="button" className="btn sm" onClick={testStorage}>测试读写连接</button>
                <span className={`probe-res ${probeStorage.cls}`}>{probeStorage.text}</span>
              </div>
            </div>

            {/* Card 2: L2 */}
            <div className="card">
              <div className="card-head">
                <div>
                  <div className="card-title">2. L2 语义复判（VLM）</div>
                  <div className="card-sub">灰区或拦截样本二次多模态语义理解，支持本地 Ollama 与 OpenAI 兼容接口</div>
                </div>
                <label className="switch-row" style={{ gap: 8 }}>
                  <span>启用 L2 复判</span>
                  <span className="switch"><input type="checkbox" checked={l2Enabled} onChange={(e) => setL2Enabled(e.target.checked)} /><span className="switch-slider" /></span>
                </label>
              </div>
              <div className="settings-grid-2">
                <div className="field"><label>协议模式</label><select value={l2Mode} onChange={(e) => setL2Mode(e.target.value)}><option value="ollama">Ollama 原生接口</option><option value="openai">OpenAI 兼容接口</option></select></div>
                <div className="field"><label>全局触发时机</label><select value={l2Trigger} onChange={(e) => setL2Trigger(e.target.value)}><option value="review">仅灰区复核触发 (review)</option><option value="non_pass">灰区与拦截均复判 (non_pass)</option></select></div>
                <div className="field"><label>服务地址</label><input className="mono" value={l2Url} onChange={(e) => setL2Url(e.target.value)} placeholder="http://127.0.0.1:11434" /></div>
                <div className="field"><label>模型名称</label><input className="mono" value={l2Model} onChange={(e) => setL2Model(e.target.value)} placeholder="qwen4:35b-a3b" /></div>
              </div>
              <div className="probe-row">
                <button type="button" className="btn sm" onClick={testL2}>测试 L2 连通</button>
                <span className={`probe-res ${probeL2.cls}`}>{probeL2.text}</span>
              </div>
            </div>

            {/* Card 3: Multimodal */}
            <div className="card">
              <div className="card-head">
                <div>
                  <div className="card-title">3. 多模态识别（OCR / 二维码 / 音频 ASR）</div>
                  <div className="card-sub">离线 PP-OCRv5 画面文字识别、纯 Rust rqrr 二维码解码与 Qwen3-ASR-0.6B 语音转写</div>
                </div>
              </div>
              <div className="mm-toggle-grid">
                <div className="mm-toggle-card">
                  <div className="mm-toggle-top">
                    <span className="mm-toggle-title">画面文字 OCR</span>
                    <span className="switch"><input type="checkbox" checked={ocrEnabled} onChange={(e) => setOcrEnabled(e.target.checked)} /><span className="switch-slider" /></span>
                  </div>
                  <span className={`badge ${sys?.ocr_ready ? "pass" : "muted"}`}>
                    {sys?.ocr_ready ? `就绪 (${sys.ocr_dict_len} 字)` : "未就绪"}
                  </span>
                  <div className="mm-toggle-desc">PP-OCRv5 离线文字识别，自动融合文本词库审核</div>
                </div>
                <div className="mm-toggle-card">
                  <div className="mm-toggle-top">
                    <span className="mm-toggle-title">二维码解码 (QR)</span>
                    <span className="switch"><input type="checkbox" checked={qrEnabled} onChange={(e) => setQrEnabled(e.target.checked)} /><span className="switch-slider" /></span>
                  </div>
                  <span className="badge info">纯 Rust rqrr · 零模型依赖</span>
                  <div className="mm-toggle-desc">毫秒级提取画面引流二维码并交由文本规则复核</div>
                </div>
                <div className="mm-toggle-card">
                  <div className="mm-toggle-top">
                    <span className="mm-toggle-title">音频转写 ASR</span>
                    <span className="switch"><input type="checkbox" checked={asrEnabled} onChange={(e) => setAsrEnabled(e.target.checked)} /><span className="switch-slider" /></span>
                  </div>
                  <span className={`badge ${sys?.asr_ready ? "pass" : "muted"}`}>
                    {sys?.asr_ready ? `就绪 (${sys.asr_backend} · ${sys.asr_threads}线程)` : "未就绪"}
                  </span>
                  <div className="mm-toggle-desc">Qwen3-ASR-0.6B 离线音频与视频音轨转写</div>
                </div>
              </div>
              <div className="settings-grid-2">
                <div className="field"><label>OCR 模型目录</label><input className="mono" value={ocrDir} onChange={(e) => setOcrDir(e.target.value)} /></div>
                <div className="field"><label>ASR 模型目录</label><input className="mono" value={asrDir} onChange={(e) => setAsrDir(e.target.value)} /></div>
                <div className="field"><label>ASR CPU 线程数 (1–32)</label><input className="tnum" type="number" min="1" max="32" value={asrThreads} onChange={(e) => setAsrThreads(e.target.value)} /></div>
                <div className="settings-note" style={{ alignSelf: "end" }}>
                  <strong>生效说明：</strong>开关立即热生效；模型目录与线程数重启服务后生效。
                </div>
              </div>
            </div>

            {/* Card 4: Text Security Guards */}
            <div className="card">
              <div className="card-head">
                <div>
                  <div className="card-title">4. 文本安全护栏（YuFeng-0.6B / 提示词注入）</div>
                  <div className="card-sub">单次前向 ONNX 语义内容安全分类（29 类风险）与中英提示词注入检测，可用于 LLM 输入/输出与 OCR/ASR 文本</div>
                </div>
              </div>
              <div className="mm-toggle-grid" style={{ gridTemplateColumns: "repeat(2, minmax(0, 1fr))" }}>
                <div className="mm-toggle-card">
                  <div className="mm-toggle-top">
                    <span className="mm-toggle-title">YuFeng-XGuard-0.6B</span>
                    <span className="switch"><input type="checkbox" checked={guardEnabled} onChange={(e) => setGuardEnabled(e.target.checked)} /><span className="switch-slider" /></span>
                  </div>
                  <span className={`badge ${sys?.guard_ready ? "pass" : "muted"}`}>
                    {sys?.guard_ready ? `就绪 · ${sys.guard_device || "-"} (${(sys.guard_providers || []).map((p) => p.replace("ExecutionProvider", "")).join("/") || "CPU"})` : "未就绪"}
                  </span>
                  <div className="mm-toggle-desc">29 类语义安全评分（sec + 28 风险类），自动介入文本/OCR/字幕/ASR</div>
                </div>
                <div className="mm-toggle-card">
                  <div className="mm-toggle-top">
                    <span className="mm-toggle-title">提示词注入 (PI-CJK)</span>
                    <span className="switch"><input type="checkbox" checked={injEnabled} onChange={(e) => setInjEnabled(e.target.checked)} /><span className="switch-slider" /></span>
                  </div>
                  <span className={`badge ${sys?.injection_ready ? "pass" : "muted"}`}>
                    {sys?.injection_ready ? `就绪 · ${sys.injection_device || "cpu"} (${sys.injection_model || "PI-CJK"})` : "未就绪"}
                  </span>
                  <div className="mm-toggle-desc">ModernBERT 中英间接/直接提示词注入拦截（默认用于 /v2/classify-guard）</div>
                </div>
              </div>
              <div className="settings-grid-2">
                <div className="field"><label>YuFeng 模型目录</label><input className="mono" value={guardDir} onChange={(e) => setGuardDir(e.target.value)} /></div>
                <div className="field"><label>PI-CJK 模型目录</label><input className="mono" value={injDir} onChange={(e) => setInjDir(e.target.value)} /></div>
                <div className="field"><label>YuFeng 复核阈值 (0.01–0.99)</label><input className="tnum" type="number" step="0.01" min="0.01" max="0.99" value={guardRevTh} onChange={(e) => setGuardRevTh(e.target.value)} /></div>
                <div className="field"><label>YuFeng 拦截阈值 (0.01–0.99)</label><input className="tnum" type="number" step="0.01" min="0.01" max="0.99" value={guardBlkTh} onChange={(e) => setGuardBlkTh(e.target.value)} /></div>
                <div className="field"><label>PI-CJK 复核阈值 (0.01–0.99)</label><input className="tnum" type="number" step="0.01" min="0.01" max="0.99" value={injRevTh} onChange={(e) => setInjRevTh(e.target.value)} /></div>
                <div className="field"><label>PI-CJK 拦截阈值 (0.01–0.99)</label><input className="tnum" type="number" step="0.01" min="0.01" max="0.99" value={injBlkTh} onChange={(e) => setInjBlkTh(e.target.value)} /></div>
              </div>
              <div className="settings-note" style={{ marginTop: 10 }}>
                <strong>生效说明：</strong>开关与阈值立即热生效；模型目录变更需重启服务后生效。
              </div>
            </div>

            {/* Card 5: Webhooks */}
            <div className="card">
              <div className="card-head">
                <div>
                  <div className="card-title">5. Webhook 回调与云端兜底</div>
                  <div className="card-sub">人工结单异步回调业务系统，以及可选的云端兜底审核推送</div>
                </div>
              </div>
              {sys?.offline && (
                <div className="settings-warn">
                  NSFWRS_OFFLINE=1 已开启，系统物理拦截一切公网 URL（仅允许 localhost / 内网私网地址）
                </div>
              )}
              <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <div className="webhook-block">
                  <div className="webhook-block-head">
                    <span style={{ fontSize: 12.5, fontWeight: 600 }}>复核结单回调 (review_callback)</span>
                    <button type="button" className="btn xs" onClick={() => testWebhook("review_callback")}>测试回调</button>
                  </div>
                  <div className="settings-grid-2">
                    <div className="field"><label>回调 URL</label><input className="mono" value={revCbUrl} onChange={(e) => setRevCbUrl(e.target.value)} placeholder="http://127.0.0.1:9001/hooks/review" /></div>
                    <div className="field">
                      <label>Bearer 令牌</label>
                      <div className="secret-field-row">
                        <input className="mono" type="password" value={revCbToken} placeholder={meta?.has_review_callback_token ? "已设置（留空不变）" : "可选"} onChange={(e) => { setRevCbToken(e.target.value); if (e.target.value) setClearRevCbToken(false); }} />
                        {meta?.has_review_callback_token && (
                          <label className="clear-secret-pill"><input type="checkbox" checked={clearRevCbToken} onChange={(e) => setClearRevCbToken(e.target.checked)} /><span>清除</span></label>
                        )}
                      </div>
                    </div>
                  </div>
                  {probeRevCb.text && <div className={`probe-res ${probeRevCb.cls}`}>{probeRevCb.text}</div>}
                </div>

                <div className="webhook-block">
                  <div className="webhook-block-head">
                    <span style={{ fontSize: 12.5, fontWeight: 600 }}>云端兜底 Webhook (cloud_webhook)</span>
                    <button type="button" className="btn xs" onClick={() => testWebhook("cloud_webhook")}>测试推送</button>
                  </div>
                  <div className="settings-grid-2">
                    <div className="field"><label>云端兜底 URL</label><input className="mono" value={cloudUrl} onChange={(e) => setCloudUrl(e.target.value)} placeholder="http://10.0.0.10:8080/moderate" /></div>
                    <div className="field">
                      <label>Bearer 令牌</label>
                      <div className="secret-field-row">
                        <input className="mono" type="password" value={cloudToken} placeholder={meta?.has_cloud_webhook_token ? "已设置（留空不变）" : "可选"} onChange={(e) => { setCloudToken(e.target.value); if (e.target.value) setClearCloudToken(false); }} />
                        {meta?.has_cloud_webhook_token && (
                          <label className="clear-secret-pill"><input type="checkbox" checked={clearCloudToken} onChange={(e) => setClearCloudToken(e.target.checked)} /><span>清除</span></label>
                        )}
                      </div>
                    </div>
                  </div>
                  {probeCloud.text && <div className={`probe-res ${probeCloud.cls}`}>{probeCloud.text}</div>}
                </div>
              </div>
            </div>

            {/* Card 6: Retention & System Info */}
            <div className="card">
              <div className="card-head">
                <div>
                  <div className="card-title">6. 数据留存、安全与系统信息</div>
                  <div className="card-sub">全局留存周期、登录强制开关以及当前实例与集群只读状态</div>
                </div>
              </div>
              <div className="settings-grid-2" style={{ alignItems: "center" }}>
                <div className="field">
                  <label>全局审计与缓存留存天数 (1–3650 天)</label>
                  <input className="tnum" type="number" min="1" max="3650" value={retentionDays} onChange={(e) => setRetentionDays(e.target.value)} />
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <label className="switch-row" style={{ paddingTop: 12 }}>
                    <span>强制登录与 API 鉴权 (require_auth)</span>
                    <span className="switch"><input type="checkbox" checked={requireAuth} onChange={(e) => setRequireAuth(e.target.checked)} /><span className="switch-slider" /></span>
                  </label>
                  {lockRisk && (
                    <div style={{ fontSize: 11, color: "var(--review)" }}>
                      需先在「项目与账号」创建管理员账号后再开启强制登录，避免锁死自己。
                    </div>
                  )}
                </div>
              </div>
              <div className="sys-info-grid">
                {kvItems.map(([k, v]) => (
                  <div className="sys-kv" key={k} title={v}>
                    <span className="sys-kv-k">{k}</span>
                    <span className="sys-kv-v">{v}</span>
                  </div>
                ))}
              </div>
            </div>

            <div className="settings-save-bar">
              <div className="toolbar-row">
                <button type="button" className="btn sm" onClick={reloadConfigs}>
                  <IconRefresh />
                  热重载策略词库
                </button>
                <button type="button" className="btn sm" onClick={prune}>
                  <IconTrash />
                  清理过期数据
                </button>
              </div>
              <div className="toolbar-row">
                <span className="card-sub">保存后即时热生效（集群自动同步）</span>
                <button type="button" className="btn primary" disabled={saving} onClick={save}>
                  <IconSave />
                  保存并热生效
                </button>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
