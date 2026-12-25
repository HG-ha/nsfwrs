import { useCallback, useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { ReviewQueueItem } from "../types/api";
import { fmtSlaRemain, fmtTime, shortHash } from "../lib/format";
import { IconInbox, IconRefresh } from "../components/Icons";
import { Pagination } from "../components/Pagination";

const PAGE_SIZE = 20;

export function ReviewQueueView() {
  const { apiFetch, showToast, copyText, canWrite, openEvidenceModal, refreshHealth, versionBump } =
    useApp();
  const [status, setStatus] = useState("pending");
  const [addToList, setAddToList] = useState(false);
  const [offset, setOffset] = useState(0);
  const [total, setTotal] = useState(0);
  const [rows, setRows] = useState<ReviewQueueItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);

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
      const qs = new URLSearchParams({ limit: String(PAGE_SIZE), offset: String(offset) });
      if (status && status !== "all") qs.set("status", status);
      const r = await apiFetch(`/v2/review/queue?${qs.toString()}`, { signal: ctrl.signal });
      const d = (await r.json().catch(() => ({}))) as {
        items?: ReviewQueueItem[];
        total?: number;
        detail?: string;
      };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      if (reqId === reqIdRef.current) {
        setRows(d.items || []);
        setTotal(Number(d.total ?? (d.items || []).length));
      }
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (reqId === reqIdRef.current) setErr(e instanceof Error ? e.message : String(e));
    } finally {
      if (reqId === reqIdRef.current) setLoading(false);
    }
  }, [apiFetch, status, offset]);

  useEffect(() => {
    load();
    return () => {
      abortRef.current?.abort();
    };
  }, [load, versionBump]);

  const resolve = async (id: number, action: "approve" | "block") => {
    try {
      const r = await apiFetch(`/v2/review/${id}/resolve`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ action, add_to_list: addToList }),
      });
      const d = (await r.json().catch(() => ({}))) as {
        detail?: string;
        callback?: { sent?: boolean; status_code?: number; error?: string };
      };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      let msg =
        action === "approve"
          ? addToList
            ? "已放行并写入白名单"
            : "已仅放行结单（未加白）"
          : addToList
            ? "已拦截并写入黑名单"
            : "已仅拦截结单（未加黑）";
      if (d.callback) {
        msg += d.callback.sent
          ? ` · 回调已送达 (${d.callback.status_code ?? 200})`
          : ` · 回调失败 (${d.callback.status_code ?? d.callback.error ?? "error"})`;
      }
      showToast(msg);
      load();
      refreshHealth();
    } catch (e) {
      showToast(`失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  return (
    <div className="panel-view panel-view-table">
      <TopbarActions>
        <button type="button" className="btn" onClick={load}>
          <IconRefresh />
          刷新队列
        </button>
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <p>灰区与待复核条目自动入队；默认仅结单，勾选右侧开关可同步写入黑白名单。</p>
          <div className="toolbar-row" style={{ gap: 12 }}>
            <label className="switch-row" style={{ gap: 8, whiteSpace: "nowrap" }}>
              <span className="switch">
                <input
                  type="checkbox"
                  checked={addToList}
                  onChange={(e) => setAddToList(e.target.checked)}
                />
                <span className="switch-slider" />
              </span>
              <span style={{ fontSize: 12 }}>同时加入黑白名单</span>
            </label>
            <div className="seg-control" style={{ gridTemplateColumns: "repeat(5,auto)", width: "auto" }}>
              {[
                ["pending", "待处理"],
                ["approved", "已放行"],
                ["blocked", "已拦截"],
                ["expired", "已过期"],
                ["all", "全部"],
              ].map(([val, lbl]) => (
                <button
                  key={val}
                  type="button"
                  className={`seg-btn ${status === val ? "active" : ""}`}
                  style={{ padding: "0 10px" }}
                  onClick={() => {
                    setStatus(val);
                    setOffset(0);
                  }}
                >
                  {lbl}
                </button>
              ))}
            </div>
          </div>
        </div>

        <div className="table-card">
          <div className="table-scroll">
            <table className="data-table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>时间</th>
                  <th>类型</th>
                  <th>策略 / 信任</th>
                  <th>风险分</th>
                  <th>证据</th>
                  <th>哈希 (点击复制)</th>
                  <th>原因</th>
                  <th>SLA / 命中</th>
                  <th>状态</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {loading && rows.length === 0 ? (
                  <tr>
                    <td colSpan={11}>
                      <div className="table-empty"><span className="spinner" /><div>加载中…</div></div>
                    </td>
                  </tr>
                ) : err ? (
                  <tr>
                    <td colSpan={11}><div className="err-box">{err}</div></td>
                  </tr>
                ) : rows.length === 0 ? (
                  <tr>
                    <td colSpan={11}>
                      <div className="table-empty">
                        <IconInbox size={24} />
                        <div>当前状态下暂无复核记录</div>
                      </div>
                    </td>
                  </tr>
                ) : (
                  rows.map((x) => {
                    const sla = fmtSlaRemain(x.expires_at, x.status);
                    const evMeta = `复核 #${x.id} · ${x.media_type} · ${x.profile}`;
                    return (
                      <tr key={x.id}>
                        <td className="mono tnum" style={{ color: "var(--text-3)" }}>#{x.id}</td>
                        <td className="mono tnum" style={{ fontSize: 11, whiteSpace: "nowrap", color: "var(--text-2)" }}>
                          {fmtTime(x.ts ?? x.created_at)}
                        </td>
                        <td><span className="badge muted">{x.media_type}</span></td>
                        <td className="mono" style={{ fontSize: 11, color: "var(--text-2)" }}>
                          {x.profile} / {x.trust_level}
                        </td>
                        <td className="tnum" style={{ fontWeight: 600 }}>
                          {((x.risk_score ?? 0) * 100).toFixed(1)}%
                        </td>
                        <td>
                          {x.evidence_url && x.audit_id ? (
                            <button
                              type="button"
                              className="btn xs"
                              onClick={() => openEvidenceModal(x.evidence_url!, x.audit_id!, evMeta)}
                            >
                              查看
                            </button>
                          ) : (
                            <span style={{ color: "var(--text-3)" }}>-</span>
                          )}
                        </td>
                        <td
                          className="mono"
                          style={{ fontSize: 11, cursor: "pointer", color: "var(--text-2)" }}
                          title={x.sha256}
                          onClick={() => copyText(x.sha256, "SHA-256")}
                        >
                          {shortHash(x.sha256)}
                        </td>
                        <td style={{ maxWidth: 220, color: "var(--text-2)" }} title={x.reason}>
                          {x.reason || "-"}
                        </td>
                        <td style={{ whiteSpace: "nowrap" }}>
                          <span className={`badge ${sla.cls}`}>{sla.text}</span>
                          {(x.hit_count ?? 1) > 1 && (
                            <span className="badge accent" style={{ marginLeft: 4 }}>
                              ×{x.hit_count}
                            </span>
                          )}
                        </td>
                        <td><span className={`badge ${x.status}`}>{x.status}</span></td>
                        <td style={{ whiteSpace: "nowrap" }}>
                          {x.status === "pending" && canWrite ? (
                            <div style={{ display: "flex", gap: 6 }}>
                              <button type="button" className="btn xs pass-tint" onClick={() => resolve(x.id, "approve")}>
                                {addToList ? "放行+加白" : "放行"}
                              </button>
                              <button type="button" className="btn xs danger-tint" onClick={() => resolve(x.id, "block")}>
                                {addToList ? "拦截+加黑" : "拦截"}
                              </button>
                            </div>
                          ) : (
                            <span style={{ color: "var(--text-3)", fontSize: 11 }}>
                              {x.resolved_by || "-"}
                            </span>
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
      </div>
    </div>
  );
}
