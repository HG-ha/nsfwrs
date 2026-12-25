import { useCallback, useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { AuditLogEntry, EvidenceAccessLog, StoreStats } from "../types/api";
import { fmtNum, fmtTime, fmtTimeCompact, shortHash } from "../lib/format";
import { IconActivity, IconRefresh, IconTrash } from "../components/Icons";
import { Pagination } from "../components/Pagination";

const PAGE_SIZE = 25;

export function AuditLogsView() {
  const {
    apiFetch,
    showToast,
    copyText,
    openEvidenceModal,
    refreshHealth,
    isAdmin,
    auditJump,
    versionBump,
  } = useApp();

  const [media, setMedia] = useState("all");
  const [decision, setDecision] = useState("all");
  const [offset, setOffset] = useState(0);
  const [total, setTotal] = useState(0);
  const [rows, setRows] = useState<AuditLogEntry[]>([]);
  const [stats, setStats] = useState<StoreStats | null>(null);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const [evOpen, setEvOpen] = useState(false);
  const [evRows, setEvRows] = useState<EvidenceAccessLog[]>([]);
  const [evTotal, setEvTotal] = useState(0);
  const [evOffset, setEvOffset] = useState(0);

  useEffect(() => {
    if (auditJump) {
      setMedia(auditJump.mediaType || "all");
      setDecision(auditJump.decision || "all");
      setOffset(0);
    }
  }, [auditJump]);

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
      const [sr, lr] = await Promise.all([
        apiFetch("/v2/stats", { signal: ctrl.signal }),
        apiFetch(
          `/v2/audit/logs?media_type=${encodeURIComponent(media)}&decision=${encodeURIComponent(decision)}&limit=${PAGE_SIZE}&offset=${offset}`,
          { signal: ctrl.signal }
        ),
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
  }, [apiFetch, media, decision, offset]);

  const loadEvLogs = useCallback(async () => {
    try {
      const r = await apiFetch(`/v2/evidence/logs?limit=15&offset=${evOffset}`);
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
    load();
    return () => {
      abortRef.current?.abort();
    };
  }, [load, versionBump]);

  useEffect(() => {
    if (evOpen) loadEvLogs();
  }, [evOpen, loadEvLogs]);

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

  return (
    <div className="panel-view panel-view-table">
      <TopbarActions>
        <button type="button" className="btn" onClick={load}>
          <IconRefresh />
          刷新
        </button>
        {isAdmin && (
          <button type="button" className="btn" onClick={prune}>
            <IconTrash />
            清理过期
          </button>
        )}
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <p>仅记录结构化元数据与规范化哈希，不留存原始图片、视频或敏感明文。</p>
          <div className="toolbar-row">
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
            <button type="button" className="btn sm" onClick={() => setEvOpen((o) => !o)}>
              证据访问记录
            </button>
          </div>
        </div>

        <div className="stat-row">
          <div className="stat-card">
            <div className="stat-k">总请求</div>
            <div className="stat-v">{stats ? fmtNum(stats.audit_total) : "-"}</div>
          </div>
          <div className="stat-card">
            <div className="stat-k"><span className="s-dot pass" />放行</div>
            <div className="stat-v" style={{ color: "var(--pass)" }}>{stats ? fmtNum(stats.pass_count) : "-"}</div>
          </div>
          <div className="stat-card">
            <div className="stat-k"><span className="s-dot review" />复核</div>
            <div className="stat-v" style={{ color: "var(--review)" }}>{stats ? fmtNum(stats.review_count) : "-"}</div>
          </div>
          <div className="stat-card">
            <div className="stat-k"><span className="s-dot block" />拦截</div>
            <div className="stat-v" style={{ color: "var(--block)" }}>{stats ? fmtNum(stats.block_count) : "-"}</div>
          </div>
          <div className="stat-card">
            <div className="stat-k"><span className="s-dot review" />待复核队列</div>
            <div className="stat-v" style={{ color: "var(--review)" }}>{stats ? fmtNum(stats.pending_reviews) : "-"}</div>
          </div>
          <div className="stat-card">
            <div className="stat-k">黑/白 · 缓存</div>
            <div className="stat-v">
              {stats ? `${stats.blacklist_count}/${stats.whitelist_count} · ${stats.cache_count}` : "-"}
            </div>
          </div>
        </div>

        {evOpen && (
          <div className="card" style={{ flexShrink: 0, paddingBottom: 0, overflow: "hidden" }}>
            <div className="card-head">
              <div>
                <div className="card-title">证据访问审计记录</div>
                <div className="card-sub">记录所有人工查看与删除分级证据的行为（GET /v2/evidence/logs）</div>
              </div>
              <div className="toolbar-row">
                <button type="button" className="btn xs" onClick={loadEvLogs}>刷新</button>
                <button type="button" className="btn xs ghost" onClick={() => setEvOpen(false)}>收起</button>
              </div>
            </div>
            <div className="table-scroll" style={{ maxHeight: 220, flex: "none" }}>
              <table className="data-table">
                <thead>
                  <tr><th>ID</th><th>时间</th><th>Audit ID</th><th>项目</th><th>操作者</th><th>行为</th></tr>
                </thead>
                <tbody>
                  {evRows.length === 0 ? (
                    <tr>
                      <td colSpan={6}>
                        <div className="table-empty" style={{ padding: 22, minHeight: 90 }}>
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
            <div className="table-pager" style={{ margin: "0 -16px" }}>
              <Pagination total={evTotal} limit={15} offset={evOffset} onChange={setEvOffset} />
            </div>
          </div>
        )}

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
                  <th>云端 req_id</th>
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
                  rows.map((x) => (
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
                      <td><span className={`badge ${x.decision}`}>{x.decision} / {x.action}</span></td>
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
                      <td className="mono" style={{ fontSize: 11, color: "var(--text-2)" }}>{x.stage}</td>
                      <td className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>{x.model || "-"}</td>
                      <td
                        className="mono"
                        style={{ fontSize: 11, cursor: "pointer", color: "var(--text-2)" }}
                        title={x.sha256}
                        onClick={() => copyText(x.sha256, "SHA-256")}
                      >
                        {shortHash(x.sha256)}
                      </td>
                      <td className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>{x.cloud_request_id || "-"}</td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </div>
          <div className="table-pager">
            <Pagination total={total} limit={PAGE_SIZE} offset={offset} onChange={setOffset} />
          </div>
        </div>
      </div>
    </div>
  );
}
