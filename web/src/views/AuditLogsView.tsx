import { useCallback, useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { AuditLogEntry, EvidenceAccessLog, StoreStats } from "../types/api";
import { fmtNum, fmtTime, fmtTimeCompact, shortHash } from "../lib/format";
import { IconActivity, IconRefresh, IconTrash } from "../components/Icons";
import { Pagination } from "../components/Pagination";
import { JobsView } from "./JobsView";

const PAGE_SIZE = 25;

type AuditSubTab = "audit" | "live" | "evidence";

const TIME_RANGES = [
  ["all", "全部时间", 0],
  ["1h", "近 1 小时", 3600],
  ["24h", "近 24 小时", 86400],
  ["7d", "近 7 天", 7 * 86400],
  ["30d", "近 30 天", 30 * 86400],
] as const;

const STAGE_OPTIONS = [
  ["all", "全部阶段"],
  ["l0-cache", "l0-cache"],
  ["l0-inflight", "l0-inflight"],
  ["l0-whitelist", "l0-whitelist"],
  ["l0-blacklist", "l0-blacklist"],
  ["l1-fast-pass", "l1-fast-pass"],
  ["l1-refine", "l1-refine"],
  ["l1-video", "l1-video"],
  ["l2-vlm", "l2-vlm"],
  ["ocr", "含 OCR"],
  ["asr", "含 ASR"],
  ["text-rule", "text-rule"],
] as const;

function parseJobId(summaryJson?: string): string | null {
  if (!summaryJson) return null;
  try {
    const obj = JSON.parse(summaryJson) as { job_id?: unknown };
    return typeof obj.job_id === "string" && obj.job_id ? obj.job_id : null;
  } catch {
    return null;
  }
}

export function AuditLogsView({ initialSubTab = "audit" }: { initialSubTab?: AuditSubTab }) {
  const {
    apiFetch,
    showToast,
    copyText,
    openEvidenceModal,
    refreshHealth,
    isAdmin,
    auditJump,
    versionBump,
    profiles,
    health,
  } = useApp();

  const [subTab, setSubTab] = useState<AuditSubTab>(initialSubTab);
  const [liveJumpQuery, setLiveJumpQuery] = useState("");

  // Audit filters
  const [search, setSearch] = useState("");
  const [profile, setProfile] = useState("all");
  const [media, setMedia] = useState("all");
  const [decision, setDecision] = useState("all");
  const [stage, setStage] = useState("all");
  const [timeRange, setTimeRange] = useState("all");
  const [evFilter, setEvFilter] = useState("all");
  const [offset, setOffset] = useState(0);
  const [total, setTotal] = useState(0);
  const [rows, setRows] = useState<AuditLogEntry[]>([]);
  const [stats, setStats] = useState<StoreStats | null>(null);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  // Evidence access logs
  const [evRows, setEvRows] = useState<EvidenceAccessLog[]>([]);
  const [evTotal, setEvTotal] = useState(0);
  const [evOffset, setEvOffset] = useState(0);

  useEffect(() => {
    setSubTab(initialSubTab);
  }, [initialSubTab]);

  useEffect(() => {
    if (auditJump) {
      setSubTab("audit");
      setMedia(auditJump.mediaType || "all");
      setDecision(auditJump.decision || "all");
      setOffset(0);
    }
  }, [auditJump]);

  const hasActiveFilters =
    search.trim() !== "" ||
    profile !== "all" ||
    media !== "all" ||
    decision !== "all" ||
    stage !== "all" ||
    timeRange !== "all" ||
    evFilter !== "all";

  const resetFilters = () => {
    setSearch("");
    setProfile("all");
    setMedia("all");
    setDecision("all");
    setStage("all");
    setTimeRange("all");
    setEvFilter("all");
    setOffset(0);
  };

  const reqIdRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);

  const load = useCallback(async () => {
    abortRef.current?.abort();
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    const reqId = ++reqIdRef.current;
    setLoading(true);
    setErr(null);
    try {
      const qs = new URLSearchParams({
        limit: String(PAGE_SIZE),
        offset: String(offset),
      });
      if (profile !== "all") qs.set("profile", profile);
      if (media !== "all") qs.set("media_type", media);
      if (decision !== "all") qs.set("decision", decision);
      if (stage !== "all") qs.set("stage", stage);
      if (search.trim()) qs.set("q", search.trim());
      if (evFilter === "yes") qs.set("has_evidence", "true");
      else if (evFilter === "no") qs.set("has_evidence", "false");
      const tr = TIME_RANGES.find(([k]) => k === timeRange);
      if (tr && tr[2] > 0) {
        qs.set("ts_from", String(Math.floor(Date.now() / 1000) - tr[2]));
      }

      const [sr, lr] = await Promise.all([
        apiFetch("/v2/stats", { signal: ctrl.signal }),
        apiFetch(`/v2/audit/logs?${qs.toString()}`, { signal: ctrl.signal }),
      ]);
      const st = (await sr.json().catch(() => ({}))) as StoreStats & { detail?: string };
      const lg = (await lr.json().catch(() => ({}))) as {
        items?: AuditLogEntry[];
        total?: number;
        detail?: string;
      };
      if (!sr.ok) throw new Error(st.detail || `HTTP ${sr.status}`);
      if (!lr.ok) throw new Error(lg.detail || `HTTP ${lr.status}`);
      if (reqId === reqIdRef.current) {
        setStats(st);
        setRows(lg.items || []);
        setTotal(Number(lg.total ?? (lg.items || []).length));
      }
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (reqId === reqIdRef.current) setErr(e instanceof Error ? e.message : String(e));
    } finally {
      if (reqId === reqIdRef.current) setLoading(false);
    }
  }, [apiFetch, profile, media, decision, stage, timeRange, evFilter, search, offset]);

  const loadEvLogs = useCallback(async () => {
    try {
      const r = await apiFetch(`/v2/evidence/logs?limit=25&offset=${evOffset}`);
      const d = (await r.json().catch(() => ({}))) as {
        items?: EvidenceAccessLog[];
        total?: number;
      };
      if (r.ok) {
        setEvRows(d.items || []);
        setEvTotal(Number(d.total ?? (d.items || []).length));
      }
    } catch {
      // ignore
    }
  }, [apiFetch, evOffset]);

  useEffect(() => {
    if (subTab === "audit") load();
    return () => {
      abortRef.current?.abort();
    };
  }, [subTab, load, versionBump]);

  useEffect(() => {
    if (subTab === "evidence") loadEvLogs();
  }, [subTab, loadEvLogs, versionBump]);

  const prune = async () => {
    try {
      const r = await apiFetch("/v2/admin/prune", { method: "POST" });
      const d = (await r.json().catch(() => ({}))) as Record<string, unknown>;
      if (!r.ok) throw new Error(String(d.detail || `HTTP ${r.status}`));
      showToast(
        `清理缓存 ${d.cache_deleted ?? 0} 条、日志 ${d.audit_deleted ?? 0} 条、SLA 结算 ${d.reviews_expired ?? 0} 条、证据 ${d.evidence_deleted ?? 0} 张`
      );
      load();
      refreshHealth();
    } catch (e) {
      showToast(`清理失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const activeJobs = health?.active_jobs ?? 0;

  return (
    <div className="panel-view panel-view-table">
      {subTab !== "live" && (
        <TopbarActions>
          <button type="button" className="btn" onClick={subTab === "audit" ? load : loadEvLogs}>
            <IconRefresh />
            刷新
          </button>
          {subTab === "audit" && isAdmin && (
            <button type="button" className="btn" onClick={prune}>
              <IconTrash />
              清理过期
            </button>
          )}
        </TopbarActions>
      )}

      <div className="panel-inner">
        <div className="panel-intro" style={{ gap: 10 }}>
          <div className="toolbar-row" style={{ justifyContent: "space-between", flexWrap: "wrap", gap: 8 }}>
            <div className="seg-control" style={{ gridTemplateColumns: "repeat(3,auto)", width: "auto" }}>
              <button
                type="button"
                className={`seg-btn ${subTab === "audit" ? "active" : ""}`}
                style={{ padding: "0 14px" }}
                onClick={() => setSubTab("audit")}
              >
                审计记录
              </button>
              <button
                type="button"
                className={`seg-btn ${subTab === "live" ? "active" : ""}`}
                style={{ padding: "0 14px" }}
                onClick={() => {
                  setLiveJumpQuery("");
                  setSubTab("live");
                }}
              >
                实时任务{activeJobs > 0 ? ` (${activeJobs})` : ""}
              </button>
              <button
                type="button"
                className={`seg-btn ${subTab === "evidence" ? "active" : ""}`}
                style={{ padding: "0 14px" }}
                onClick={() => setSubTab("evidence")}
              >
                证据访问记录
              </button>
            </div>
            {subTab === "audit" && (
              <span style={{ fontSize: 12, color: "var(--text-3)" }}>
                仅保存结构化元数据、哈希与按策略留存的压缩缩略图
              </span>
            )}
          </div>
        </div>

        {subTab === "live" ? (
          <JobsView
            embedded
            initialSearch={liveJumpQuery}
            onJumpAudit={(aid) => {
              setSearch(`#${aid}`);
              setProfile("all");
              setMedia("all");
              setDecision("all");
              setStage("all");
              setTimeRange("all");
              setEvFilter("all");
              setOffset(0);
              setSubTab("audit");
            }}
          />
        ) : subTab === "evidence" ? (
          <div className="table-card">
            <div className="card-head" style={{ padding: "12px 16px 8px" }}>
              <div>
                <div className="card-title">证据访问审计</div>
                <div className="card-sub">记录所有人工查看与删除分级缩略图的行为（GET /v2/evidence/logs）</div>
              </div>
            </div>
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>ID</th>
                    <th>时间</th>
                    <th>审计 ID</th>
                    <th>项目</th>
                    <th>操作者</th>
                    <th>动作</th>
                  </tr>
                </thead>
                <tbody>
                  {evRows.length === 0 ? (
                    <tr>
                      <td colSpan={6}>
                        <div className="table-empty">
                          <div>暂无证据访问记录</div>
                        </div>
                      </td>
                    </tr>
                  ) : (
                    evRows.map((e) => (
                      <tr key={e.id}>
                        <td className="mono tnum">#{e.id}</td>
                        <td className="mono tnum" style={{ fontSize: 11 }}>{fmtTime(e.ts)}</td>
                        <td className="mono tnum">#{e.audit_id}</td>
                        <td className="mono">#{e.project_id}</td>
                        <td className="mono">{e.actor}</td>
                        <td><span className={`badge ${e.action === "delete" ? "block" : "info"}`}>{e.action}</span></td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
            <div className="table-pager">
              <Pagination total={evTotal} limit={25} offset={evOffset} onChange={setEvOffset} />
            </div>
          </div>
        ) : (
          <>
            <div className="toolbar-row" style={{ flexWrap: "wrap", gap: 8 }}>
              <div className="search-box" style={{ flex: "0 0 230px" }}>
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75">
                  <circle cx="11" cy="11" r="8" />
                  <line x1="21" y1="21" x2="16.65" y2="16.65" />
                </svg>
                <input
                  type="search"
                  className="search-input"
                  style={{ height: 30 }}
                  placeholder="搜 #ID / 哈希 / 操作者 / Job…"
                  value={search}
                  onChange={(e) => {
                    setSearch(e.target.value);
                    setOffset(0);
                  }}
                />
              </div>
              <select
                className="sel"
                value={profile}
                onChange={(e) => {
                  setProfile(e.target.value);
                  setOffset(0);
                }}
              >
                <option value="all">全部策略</option>
                {profiles.map((p) => (
                  <option key={p.name} value={p.name}>
                    {p.name}
                  </option>
                ))}
              </select>
              <select
                className="sel"
                value={media}
                onChange={(e) => {
                  setMedia(e.target.value);
                  setOffset(0);
                }}
              >
                <option value="all">全部媒体</option>
                <option value="image">image</option>
                <option value="video">video</option>
                <option value="text">text</option>
                <option value="audio">audio</option>
              </select>
              <select
                className="sel"
                value={decision}
                onChange={(e) => {
                  setDecision(e.target.value);
                  setOffset(0);
                }}
              >
                <option value="all">全部判定</option>
                <option value="pass">pass</option>
                <option value="review">review</option>
                <option value="block">block</option>
              </select>
              <select
                className="sel"
                value={stage}
                onChange={(e) => {
                  setStage(e.target.value);
                  setOffset(0);
                }}
              >
                {STAGE_OPTIONS.map(([val, label]) => (
                  <option key={val} value={val}>
                    {label}
                  </option>
                ))}
              </select>
              <select
                className="sel"
                value={timeRange}
                onChange={(e) => {
                  setTimeRange(e.target.value);
                  setOffset(0);
                }}
              >
                {TIME_RANGES.map(([val, label]) => (
                  <option key={val} value={val}>
                    {label}
                  </option>
                ))}
              </select>
              <select
                className="sel"
                value={evFilter}
                onChange={(e) => {
                  setEvFilter(e.target.value);
                  setOffset(0);
                }}
              >
                <option value="all">全部证据</option>
                <option value="yes">仅看有图</option>
                <option value="no">无缩略图</option>
              </select>
              {hasActiveFilters && (
                <button type="button" className="btn ghost sm" onClick={resetFilters}>
                  重置筛选
                </button>
              )}
            </div>

            <div className="stat-row">
              <div className="stat-card">
                <div className="stat-k">总请求</div>
                <div className="stat-v">{stats ? fmtNum(stats.audit_total) : "-"}</div>
              </div>
              <div className="stat-card">
                <div className="stat-k">放行 (pass)</div>
                <div className="stat-v" style={{ color: "var(--pass)" }}>
                  {stats ? fmtNum(stats.pass_count) : "-"}
                </div>
              </div>
              <div className="stat-card">
                <div className="stat-k">复核 (review)</div>
                <div className="stat-v" style={{ color: "var(--review)" }}>
                  {stats ? fmtNum(stats.review_count) : "-"}
                </div>
              </div>
              <div className="stat-card">
                <div className="stat-k">拦截 (block)</div>
                <div className="stat-v" style={{ color: "var(--block)" }}>
                  {stats ? fmtNum(stats.block_count) : "-"}
                </div>
              </div>
              <div className="stat-card">
                <div className="stat-k">L0 缓存条数</div>
                <div className="stat-v">{stats ? fmtNum(stats.cache_count) : "-"}</div>
              </div>
            </div>

            <div className="table-card">
              <div className="table-scroll">
                <table className="data-table">
                  <thead>
                    <tr>
                      <th>ID</th>
                      <th>时间</th>
                      <th>媒体</th>
                      <th>策略 / 信任</th>
                      <th>判定 / 动作</th>
                      <th>风险分</th>
                      <th>证据</th>
                      <th>阶段</th>
                      <th>模型</th>
                      <th>SHA-256</th>
                      <th>关联 / ReqID</th>
                    </tr>
                  </thead>
                  <tbody>
                    {loading && rows.length === 0 ? (
                      <tr>
                        <td colSpan={11}><div className="table-empty"><span className="spinner" /><div>加载中…</div></div></td>
                      </tr>
                    ) : err ? (
                      <tr>
                        <td colSpan={11}><div className="err-box">{err}</div></td>
                      </tr>
                    ) : rows.length === 0 ? (
                      <tr>
                        <td colSpan={11}>
                          <div className="table-empty">
                            <IconActivity size={24} />
                            <div>当前筛选下暂无审计日志</div>
                          </div>
                        </td>
                      </tr>
                    ) : (
                      rows.map((x) => {
                        const jobId = parseJobId(x.summary_json);
                        return (
                          <tr key={x.id}>
                            <td className="mono tnum" style={{ color: "var(--text-3)" }}>#{x.id}</td>
                            <td className="mono tnum" style={{ fontSize: 11, whiteSpace: "nowrap", color: "var(--text-2)" }} title={fmtTime(x.ts)}>
                              {fmtTimeCompact(x.ts)}
                            </td>
                            <td style={{ whiteSpace: "nowrap" }}><span className="badge muted">{x.media_type}</span></td>
                            <td className="mono" style={{ fontSize: 11, color: "var(--text-2)", whiteSpace: "nowrap" }}>
                              <div>{x.profile}</div>
                              <div style={{ fontSize: 10, color: "var(--text-3)" }}>{x.trust_level}</div>
                            </td>
                            <td style={{ whiteSpace: "nowrap" }}><span className={`badge ${x.decision}`}>{x.decision} / {x.action}</span></td>
                            <td className="tnum" style={{ fontWeight: 600 }}>{((x.risk_score ?? 0) * 100).toFixed(1)}%</td>
                            <td>
                              {x.evidence_url ? (
                                <button
                                  type="button"
                                  className="btn xs"
                                  onClick={() =>
                                    openEvidenceModal(
                                      x.evidence_url!,
                                      x.id,
                                      `审计 #${x.id} · ${x.media_type} · ${x.profile} · ${x.decision}/${x.action}`
                                    )
                                  }
                                >
                                  查看
                                </button>
                              ) : (
                                <span style={{ color: "var(--text-3)" }}>-</span>
                              )}
                            </td>
                            <td className="mono" style={{ fontSize: 11, color: "var(--text-2)", whiteSpace: "nowrap" }}>{x.stage}</td>
                            <td className="mono" style={{ fontSize: 11, color: "var(--text-3)", whiteSpace: "nowrap" }}>{x.model || "-"}</td>
                            <td
                              className="mono"
                              style={{ fontSize: 11, cursor: "pointer", color: "var(--text-2)", whiteSpace: "nowrap" }}
                              title={x.sha256}
                              onClick={() => copyText(x.sha256, "SHA-256")}
                            >
                              {shortHash(x.sha256)}
                            </td>
                            <td className="mono" style={{ fontSize: 11, color: "var(--text-3)", whiteSpace: "nowrap" }}>
                              {jobId ? (
                                <button
                                  type="button"
                                  className="btn ghost xs"
                                  style={{ padding: "0 4px", height: 20, fontSize: 10.5, color: "var(--accent-text)" }}
                                  title={`在实时任务中查看 ${jobId}`}
                                  onClick={() => {
                                    setLiveJumpQuery(jobId);
                                    setSubTab("live");
                                  }}
                                >
                                  #{jobId.replace(/^job-\d+-/, "")}
                                </button>
                              ) : (
                                x.cloud_request_id || "-"
                              )}
                            </td>
                          </tr>
                        );
                      })
                    )}
                  </tbody>
                </table>
              </div>
              <div className="table-pager">
                <Pagination total={total} limit={PAGE_SIZE} offset={offset} onChange={setOffset} />
              </div>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
