import { useCallback, useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { JobsResponse } from "../types/api";
import { fmtNum, fmtTime, fmtTimeCompact } from "../lib/format";
import { IconMonitor, IconRefresh } from "../components/Icons";
import { Pagination } from "../components/Pagination";

const PAGE_SIZE = 25;

interface JobsViewProps {
  embedded?: boolean;
  initialSearch?: string;
  onJumpAudit?: (auditId: number) => void;
}

export function JobsView({ embedded = false, initialSearch = "", onJumpAudit }: JobsViewProps) {
  const { apiFetch, versionBump } = useApp();
  const [filter, setFilter] = useState("all");
  const [sourceFilter, setSourceFilter] = useState("all");
  const [mediaFilter, setMediaFilter] = useState("all");
  const [decisionFilter, setDecisionFilter] = useState("all");
  const [search, setSearch] = useState(initialSearch);
  const [offset, setOffset] = useState(0);

  useEffect(() => {
    if (initialSearch) {
      setSearch(initialSearch);
      setFilter("all");
      setOffset(0);
    }
  }, [initialSearch]);
  const [autoPoll, setAutoPoll] = useState(true);
  const [data, setData] = useState<JobsResponse | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const reqIdRef = useRef(0);
  const inFlightRef = useRef(false);
  const abortRef = useRef<AbortController | null>(null);

  const load = useCallback(async (fromPoll = false) => {
    if (fromPoll && inFlightRef.current) return;
    abortRef.current?.abort();
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    const reqId = ++reqIdRef.current;
    inFlightRef.current = true;
    if (!fromPoll) setErr(null);
    try {
      const qs = new URLSearchParams({
        status: filter,
        limit: String(PAGE_SIZE),
        offset: String(offset),
      });
      if (sourceFilter !== "all") qs.set("source", sourceFilter);
      if (mediaFilter !== "all") qs.set("media_type", mediaFilter);
      if (decisionFilter !== "all") qs.set("decision", decisionFilter);
      if (search.trim()) qs.set("q", search.trim());
      const r = await apiFetch(`/v2/jobs?${qs.toString()}`, { signal: ctrl.signal });
      const d = (await r.json().catch(() => ({}))) as JobsResponse & { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      if (reqId === reqIdRef.current) setData(d);
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (reqId === reqIdRef.current) setErr(e instanceof Error ? e.message : String(e));
    } finally {
      if (reqId === reqIdRef.current) inFlightRef.current = false;
    }
  }, [apiFetch, filter, sourceFilter, mediaFilter, decisionFilter, search, offset]);

  useEffect(() => {
    load(false);
    return () => {
      abortRef.current?.abort();
    };
  }, [load, versionBump]);

  useEffect(() => {
    if (!autoPoll) return;
    const id = window.setInterval(() => load(true), 2500);
    return () => window.clearInterval(id);
  }, [autoPoll, load]);

  const rows = data?.jobs || [];

  const body = (
    <>
      <TopbarActions>
        <button type="button" className="btn" onClick={() => setAutoPoll((p) => !p)}>
          {autoPoll ? "暂停刷新" : "恢复刷新"}
        </button>
        <button type="button" className="btn primary" onClick={() => load(false)}>
          <IconRefresh />
          刷新
        </button>
      </TopbarActions>

      <div className="panel-intro">
        <p>实时观测并发槽位、排队等待与报错中断的任务（纯内存队列，最多保留最近 200 条；持久化历史请查看「审计记录」）。</p>
          <div className="toolbar-row" style={{ flexWrap: "wrap", gap: 8 }}>
            <span className="live-pill">
              <span
                className={`pulse-dot ${autoPoll ? "ok" : ""}`}
                style={{ width: 6, height: 6 }}
              />
              {autoPoll ? "每 2.5s 自动刷新" : "已暂停自动刷新"}
            </span>
            <div className="search-box" style={{ flex: "0 0 220px" }}>
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75">
                <circle cx="11" cy="11" r="8" />
                <line x1="21" y1="21" x2="16.65" y2="16.65" />
              </svg>
              <input
                type="search"
                className="search-input"
                style={{ height: 30 }}
                placeholder="搜索文件名 / ID / 操作者 / 阶段…"
                value={search}
                onChange={(e) => {
                  setSearch(e.target.value);
                  setOffset(0);
                }}
              />
            </div>
            <select
              className="sel"
              value={sourceFilter}
              onChange={(e) => {
                setSourceFilter(e.target.value);
                setOffset(0);
              }}
            >
              <option value="all">全部来源</option>
              <option value="ui">ui</option>
              <option value="api">api</option>
            </select>
            <select
              className="sel"
              value={mediaFilter}
              onChange={(e) => {
                setMediaFilter(e.target.value);
                setOffset(0);
              }}
            >
              <option value="all">全部类型</option>
              <option value="image">image</option>
              <option value="video">video</option>
              <option value="audio">audio</option>
              <option value="text">text</option>
            </select>
            <select
              className="sel"
              value={decisionFilter}
              onChange={(e) => {
                setDecisionFilter(e.target.value);
                setOffset(0);
              }}
            >
              <option value="all">全部结果</option>
              <option value="pass">pass</option>
              <option value="review">review</option>
              <option value="block">block</option>
            </select>
            <div className="seg-control" style={{ gridTemplateColumns: "repeat(6,auto)", width: "auto" }}>
              {[
                ["all", "全部"],
                ["active", "活跃"],
                ["running", "运行中"],
                ["queued", "排队中"],
                ["done", "已完成"],
                ["failed", "失败"],
              ].map(([val, lbl]) => (
                <button
                  key={val}
                  type="button"
                  className={`seg-btn ${filter === val ? "active" : ""}`}
                  style={{ padding: "0 9px" }}
                  onClick={() => {
                    setFilter(val);
                    setOffset(0);
                  }}
                >
                  {lbl}
                </button>
              ))}
            </div>
          </div>
        </div>

        <div className="stat-row-4">
          <div className="stat-card">
            <div className="stat-k"><span className="s-dot pass" />运行中</div>
            <div className="stat-v" style={{ color: "var(--pass)" }}>
              {data ? fmtNum(data.running_count) : "-"}
            </div>
          </div>
          <div className="stat-card">
            <div className="stat-k"><span className="s-dot review" />排队等待</div>
            <div className="stat-v" style={{ color: "var(--review)" }}>
              {data ? fmtNum(data.queued_count) : "-"}
            </div>
          </div>
          <div className="stat-card">
            <div className="stat-k">并发上限</div>
            <div className="stat-v">{data ? fmtNum(data.max_concurrency) : "-"}</div>
          </div>
          <div className="stat-card">
            <div className="stat-k">总活跃</div>
            <div
              className="stat-v"
              style={{ color: (data?.active_count ?? 0) > 0 ? "var(--accent-text)" : undefined }}
            >
              {data ? fmtNum(data.active_count) : "-"}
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
                  <th>来源</th>
                  <th>项目 / 操作者</th>
                  <th>类型</th>
                  <th>对象</th>
                  <th>策略</th>
                  <th>阶段</th>
                  <th>耗时</th>
                  <th>结果</th>
                  <th>状态</th>
                </tr>
              </thead>
              <tbody>
                {!data && !err ? (
                  <tr>
                    <td colSpan={11}><div className="table-empty"><span className="spinner" /><div>加载任务列表…</div></div></td>
                  </tr>
                ) : err ? (
                  <tr>
                    <td colSpan={11}><div className="err-box">{err}</div></td>
                  </tr>
                ) : rows.length === 0 ? (
                  <tr>
                    <td colSpan={11}>
                      <div className="table-empty">
                        <IconMonitor size={24} />
                        <div>当前筛选下暂无推理任务</div>
                      </div>
                    </td>
                  </tr>
                ) : (
                  rows.map((j) => {
                    const stCls =
                      j.status === "running"
                        ? "accent"
                        : j.status === "queued"
                          ? "review"
                          : j.status === "done"
                            ? "pass"
                            : "block";
                    const elapsed =
                      (j.elapsed_ms ?? 0) >= 1000
                        ? `${((j.elapsed_ms ?? 0) / 1000).toFixed(2)}s`
                        : `${Math.round(j.elapsed_ms || 0)}ms`;
                    return (
                      <tr key={j.id}>
                        <td className="mono tnum" style={{ fontSize: 11, color: "var(--text-3)", whiteSpace: "nowrap" }} title={j.id}>
                          <div>#{j.id.replace(/^job-\d+-/, "")}</div>
                          {j.audit_id != null && onJumpAudit && (
                            <button
                              type="button"
                              className="btn ghost xs"
                              style={{ padding: "0 3px", height: 16, fontSize: 10, color: "var(--accent-text)" }}
                              onClick={() => onJumpAudit(j.audit_id!)}
                              title={`跳到审计日志 #${j.audit_id}`}
                            >
                              审计#{j.audit_id}
                            </button>
                          )}
                        </td>
                        <td className="mono tnum" style={{ fontSize: 11, whiteSpace: "nowrap", color: "var(--text-2)" }} title={fmtTime(j.started_at)}>
                          {fmtTimeCompact(j.started_at)}
                        </td>
                        <td style={{ whiteSpace: "nowrap" }}>
                          <span className={`badge ${j.source === "ui" ? "accent" : "info"}`}>
                            {j.source}
                          </span>
                        </td>
                        <td className="mono" style={{ fontSize: 11, color: "var(--text-2)", whiteSpace: "nowrap" }}>
                          <div>{j.project_slug || `#${j.project_id}`}</div>
                          <div style={{ fontSize: 10, color: "var(--text-3)" }}>{j.actor || "-"}</div>
                        </td>
                        <td style={{ whiteSpace: "nowrap" }}><span className="badge muted">{j.media_type}</span></td>
                        <td
                          style={{
                            maxWidth: 150,
                            overflow: "hidden",
                            textOverflow: "ellipsis",
                            whiteSpace: "nowrap",
                          }}
                          title={j.label}
                        >
                          {j.label || "-"}
                        </td>
                        <td className="mono" style={{ fontSize: 11, color: "var(--text-2)", whiteSpace: "nowrap" }}>
                          {j.profile}
                        </td>
                        <td style={{ whiteSpace: "nowrap" }}><span className="chip mono" style={{ fontSize: 10.5 }}>{j.stage || "-"}</span></td>
                        <td className="mono tnum" style={{ fontSize: 11.5, whiteSpace: "nowrap" }}>{elapsed}</td>
                        <td style={{ whiteSpace: "nowrap" }}>
                          {j.error ? (
                            <span style={{ color: "var(--block)", fontSize: 11 }} title={j.error}>
                              {j.error.slice(0, 36)}
                            </span>
                          ) : j.decision ? (
                            <>
                              <span className={`badge ${j.decision}`}>
                                {j.decision}/{j.action || j.decision}
                              </span>
                              {j.risk_score != null && (
                                <span className="tnum" style={{ fontSize: 11, color: "var(--text-2)", marginLeft: 4 }}>
                                  {(j.risk_score * 100).toFixed(1)}%
                                </span>
                              )}
                            </>
                          ) : (
                            <span style={{ color: "var(--text-3)" }}>-</span>
                          )}
                        </td>
                        <td>
                          <span className={`badge ${stCls}`}>
                            {j.status === "running" && (
                              <span
                                className="spinner"
                                style={{ width: 9, height: 9, borderWidth: 1.5, marginRight: 3 }}
                              />
                            )}
                            {j.status}
                          </span>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
          <div className="table-pager">
            <Pagination total={data?.total ?? 0} limit={PAGE_SIZE} offset={offset} onChange={setOffset} />
          </div>
        </div>
    </>
  );

  if (embedded) return body;
  return (
    <div className="panel-view panel-view-table">
      <div className="panel-inner">{body}</div>
    </div>
  );
}
