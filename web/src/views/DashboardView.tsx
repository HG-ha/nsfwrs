import { useCallback, useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { DashboardBucket, DashboardResponse } from "../types/api";
import { fmtNum } from "../lib/format";
import { IconFileText, IconImage, IconMic, IconRefresh, IconUpload } from "../components/Icons";

const MODALITY_LABELS: Record<string, string> = {
  image: "图片",
  video: "视频",
  text: "文本",
  audio: "音频",
};

function StackedTrendChart({ series, days }: { series: DashboardBucket[]; days: number }) {
  if (!series.length) {
    return <div className="dash-chart-empty">当前时间窗暂无趋势数据</div>;
  }
  const W = 680;
  const H = 220;
  const padL = 36;
  const padR = 10;
  const padT = 12;
  const padB = 26;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const maxVal = Math.max(1, ...series.map((b) => Number(b.total || 0)));
  const niceMax = maxVal <= 4 ? 4 : Math.ceil(maxVal / 4) * 4;
  const step = plotW / series.length;
  const barW = Math.max(4, Math.min(28, step * 0.62));
  const hasData = series.some((b) => Number(b.total || 0) > 0);
  const labelEvery = days === 1 ? 4 : days <= 10 ? 1 : 5;

  return (
    <>
      <svg className="dash-chart-svg" viewBox={`0 0 ${W} ${H}`}>
        {[0, 0.25, 0.5, 0.75, 1].map((f) => {
          const y = padT + plotH * (1 - f);
          const val = Math.round(niceMax * f);
          return (
            <g key={f}>
              <line x1={padL} y1={y} x2={W - padR} y2={y} stroke="var(--border)" strokeWidth="1" />
              <text
                x={padL - 8}
                y={y + 3.5}
                textAnchor="end"
                fontSize="10"
                fill="var(--text-3)"
                fontFamily="var(--mono)"
              >
                {val}
              </text>
            </g>
          );
        })}
        {series.map((b, i) => {
          const dt = new Date((b.ts || 0) * 1000);
          const lbl =
            days === 1
              ? `${String(dt.getHours()).padStart(2, "0")}:00`
              : `${dt.getMonth() + 1}/${dt.getDate()}`;
          const cx = padL + step * i + step / 2;
          const x = cx - barW / 2;
          const p = Number(b.pass || 0);
          const r = Number(b.review || 0);
          const bl = Number(b.block || 0);
          const tot = p + r + bl;
          const hP = (p / niceMax) * plotH;
          const hR = (r / niceMax) * plotH;
          const hB = (bl / niceMax) * plotH;
          let yCur = padT + plotH;
          const pY = p > 0 ? (yCur -= hP) : 0;
          const rY = r > 0 ? (yCur -= hR) : 0;
          const bY = bl > 0 ? (yCur -= hB) : 0;
          const showLbl = i % labelEvery === 0 || i === series.length - 1;
          return (
            <g key={i}>
              <title>{`${lbl} · 总计 ${tot}（放行 ${p} / 复核 ${r} / 拦截 ${bl}）`}</title>
              <rect x={padL + step * i} y={padT} width={step} height={plotH} fill="transparent" />
              {p > 0 && (
                <rect x={x} y={pY} width={barW} height={hP} rx="1.5" fill="var(--pass)" fillOpacity="0.88" />
              )}
              {r > 0 && (
                <rect x={x} y={rY} width={barW} height={hR} rx="1.5" fill="var(--review)" fillOpacity="0.9" />
              )}
              {bl > 0 && (
                <rect x={x} y={bY} width={barW} height={hB} rx="1.5" fill="var(--block)" fillOpacity="0.92" />
              )}
              {showLbl && (
                <text x={cx} y={H - 6} textAnchor="middle" fontSize="10" fill="var(--text-3)" fontFamily="var(--mono)">
                  {lbl}
                </text>
              )}
            </g>
          );
        })}
      </svg>
      {!hasData && <div className="dash-chart-empty">当前时间窗暂无审核记录</div>}
    </>
  );
}

export function DashboardView() {
  const {
    apiFetch,
    health,
    dashDays,
    setDashDays,
    activeProjectId,
    switchTab,
    openAuditFilter,
    versionBump,
  } = useApp();
  const [data, setData] = useState<DashboardResponse | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const reqIdRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);

  const load = useCallback(async () => {
    abortRef.current?.abort();
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    const reqId = ++reqIdRef.current;
    setErr(null);
    try {
      const tzOff = -new Date().getTimezoneOffset();
      const qs = new URLSearchParams({ days: String(dashDays), tz_offset_min: String(tzOff) });
      if (activeProjectId) qs.set("project_id", String(activeProjectId));
      const r = await apiFetch(`/v2/dashboard?${qs.toString()}`, { signal: ctrl.signal });
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      const d = (await r.json()) as DashboardResponse;
      if (reqId === reqIdRef.current) setData(d);
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (reqId === reqIdRef.current) setErr(e instanceof Error ? e.message : "请求错误");
    }
  }, [apiFetch, dashDays, activeProjectId]);

  useEffect(() => {
    load();
    return () => {
      abortRef.current?.abort();
    };
  }, [load, versionBump]);

  const t = data?.totals;
  const m = data?.metrics;
  const wt = Number(m?.window_total ?? 0);
  const wp = Number(m?.window_pass ?? 0);
  const wb = Number(m?.window_block ?? 0);
  const wr = Number(m?.window_review ?? 0);
  const blockRate = wt > 0 ? `${((wb / wt) * 100).toFixed(1)}%` : "0.0%";
  const passRate = wt > 0 ? `${((wp / wt) * 100).toFixed(1)}%` : "0.0%";
  const avgRisk = wt > 0 ? `${(Number(m?.avg_risk ?? 0) * 100).toFixed(1)}%` : "—";

  const mods = m?.by_modality || [];
  const modMax = Math.max(1, ...mods.map((x) => Number(x.count || 0)));
  const stages = m?.by_stage || [];
  const stMax = Math.max(1, ...stages.map((x) => Number(x.count || 0)));
  const alerts = m?.recent_alerts || [];

  const h = health;
  const stats = t || h?.store_stats;
  const ep = ((h?.providers || [])[0] || "—").replace("ExecutionProvider", "");
  const capItems: Array<[string, string, string, boolean]> = [
    ["视觉级联", h?.cascade_enabled ? `${h.cascade_fast} → ${h.cascade_refine}` : h?.model_name || "—", ep, Boolean(h?.status)],
    ["L2 语义复判", h?.l2_enabled ? h.l2_model || "已启用" : "未启用", h?.l2_enabled ? "ON" : "OFF", Boolean(h?.l2_enabled)],
    ["OCR / 二维码", h?.ocr_ready ? "PP-OCRv5 + rqrr" : "未加载", h?.ocr_enabled ? "ON" : "OFF", Boolean(h?.ocr_enabled && h?.ocr_ready)],
    ["音频 ASR", h?.asr_ready ? `Qwen3-0.6B · ${h.asr_threads || 0}T` : "未加载", h?.asr_enabled ? "ON" : "OFF", Boolean(h?.asr_enabled && h?.asr_ready)],
    ["语义护栏", h?.guard_ready ? `YuFeng-0.6B · ${(h.guard_device || "—").toUpperCase()}` : "未加载", h?.guard_enabled ? "ON" : "OFF", Boolean(h?.guard_enabled && h?.guard_ready)],
    ["提示词注入", h?.injection_ready ? `PI-CJK · ${(h.injection_device || "cpu").toUpperCase()}` : "未加载", h?.injection_enabled ? "ON" : "OFF", Boolean(h?.injection_enabled && h?.injection_ready)],
    ["证据存储", `${h?.evidence_backend || "local"} · ${fmtNum(stats?.evidence_count ?? 0)} 条`, h?.offline ? "OFFLINE" : "ONLINE", true],
    ["规则与缓存", `策略 ${h?.profiles_count ?? 0} · 词库 ${h?.wordlists_count ?? 0}`, `黑${stats?.blacklist_count ?? 0}/白${stats?.whitelist_count ?? 0}`, true],
  ];

  return (
    <div className="panel-view">
      <TopbarActions>
        <div className="dash-range-seg" role="group" aria-label="统计时间窗">
          {([1, 7, 30] as const).map((d) => (
            <button
              key={d}
              type="button"
              className={`dash-range-btn ${dashDays === d ? "active" : ""}`}
              onClick={() => setDashDays(d)}
            >
              {d === 1 ? "24H" : `${d}天`}
            </button>
          ))}
        </div>
        <button type="button" className="btn" onClick={load} title="刷新仪表盘">
          <IconRefresh />
          刷新
        </button>
        <button type="button" className="btn primary" onClick={() => switchTab("workbench")}>
          <IconUpload />
          上传审核
        </button>
      </TopbarActions>

      <div className="dash-inner">
        <div className="dash-kpi-grid">
          <div className="dash-kpi">
            <div className="dash-kpi-top">
              <span>审核总量</span>
              <span className="dash-dot neutral" />
            </div>
            <div className="dash-kpi-val">{data ? fmtNum(wt) : "—"}</div>
            <div className="dash-kpi-sub">
              {data ? `累计 ${fmtNum(t?.audit_total ?? 0)} 条 · 均分风险 ${avgRisk}` : "加载中…"}
            </div>
          </div>

          <button
            type="button"
            className="dash-kpi clickable"
            onClick={() => openAuditFilter("all", "block")}
          >
            <div className="dash-kpi-top">
              <span>拦截率</span>
              <span className="dash-dot block" />
            </div>
            <div className="dash-kpi-val">{data ? blockRate : "—"}</div>
            <div className="dash-kpi-sub">
              窗口拦截 {data ? fmtNum(wb) : "—"} · 累计 {data ? fmtNum(t?.block_count ?? 0) : "—"}
            </div>
          </button>

          <button
            type="button"
            className="dash-kpi clickable"
            onClick={() => switchTab("review")}
          >
            <div className="dash-kpi-top">
              <span>待复核队列</span>
              <span className="dash-dot review" />
            </div>
            <div className="dash-kpi-val">{data ? fmtNum(t?.pending_reviews ?? 0) : "—"}</div>
            <div className="dash-kpi-sub">
              窗口复核 {data ? fmtNum(wr) : "—"} · 已过期 {data ? fmtNum(m?.expired_reviews ?? 0) : "—"}
            </div>
          </button>

          <div className="dash-kpi">
            <div className="dash-kpi-top">
              <span>自动放行率</span>
              <span className="dash-dot pass" />
            </div>
            <div className="dash-kpi-val">{data ? passRate : "—"}</div>
            <div className="dash-kpi-sub">
              活跃任务 {data ? fmtNum(t?.active_jobs ?? 0) : "—"} · 证据存证 {data ? fmtNum(t?.evidence_count ?? 0) : "—"}
            </div>
          </div>
        </div>

        <div className="dash-main-grid">
          <div className="card">
            <div className="card-head">
              <div className="dash-card-title">
                <span>审核趋势</span>
                <span className="muted" style={{ fontSize: 11.5, fontWeight: 400 }}>
                  {dashDays === 1 ? "近 24 小时" : `近 ${dashDays} 天`}
                </span>
              </div>
              <div className="dash-legend">
                <span className="dash-legend-item"><span className="dash-dot pass" />放行</span>
                <span className="dash-legend-item"><span className="dash-dot review" />复核</span>
                <span className="dash-legend-item"><span className="dash-dot block" />拦截</span>
              </div>
            </div>
            <div className="dash-chart-wrap">
              {err ? (
                <div className="dash-chart-empty">仪表盘加载失败：{err}</div>
              ) : !data ? (
                <div className="dash-chart-empty">加载趋势数据…</div>
              ) : (
                <StackedTrendChart series={m?.series || []} days={m?.days || dashDays} />
              )}
            </div>
          </div>

          <div className="card">
            <div className="dash-subhead">模态分布</div>
            <div className="dash-bars">
              {mods.length > 0 ? (
                mods.map((x) => {
                  const cnt = Number(x.count || 0);
                  const pct = wt > 0 ? ((cnt / wt) * 100).toFixed(0) : "0";
                  const lbl = MODALITY_LABELS[x.key] ? `${MODALITY_LABELS[x.key]} · ${x.key}` : x.key;
                  return (
                    <button
                      key={x.key}
                      type="button"
                      className="dash-bar-row clickable"
                      onClick={() => openAuditFilter(x.key, "all")}
                      title="筛选该模态的审计日志"
                    >
                      <span className="dash-bar-lbl">{lbl}</span>
                      <span className="dash-bar-track">
                        <span
                          className="dash-bar-fill"
                          style={{ width: `${Math.max(2, (cnt / modMax) * 100).toFixed(1)}%` }}
                        />
                      </span>
                      <span className="dash-bar-num">
                        {fmtNum(cnt)} · {pct}%
                      </span>
                    </button>
                  );
                })
              ) : (
                <div className="muted" style={{ fontSize: 12 }}>当前时间窗暂无审核记录</div>
              )}
            </div>

            <div className="dash-subhead">判定阶段分布</div>
            <div className="dash-bars">
              {stages.length > 0 ? (
                stages.map((x) => {
                  const cnt = Number(x.count || 0);
                  const pct = wt > 0 ? ((cnt / wt) * 100).toFixed(0) : "0";
                  return (
                    <div className="dash-bar-row" key={x.key}>
                      <span className="dash-bar-lbl mono" title={x.key}>{x.key}</span>
                      <span className="dash-bar-track">
                        <span
                          className="dash-bar-fill"
                          style={{
                            width: `${Math.max(2, (cnt / stMax) * 100).toFixed(1)}%`,
                            opacity: 0.5,
                          }}
                        />
                      </span>
                      <span className="dash-bar-num">
                        {fmtNum(cnt)} · {pct}%
                      </span>
                    </div>
                  );
                })
              ) : (
                <div className="muted" style={{ fontSize: 12 }}>当前时间窗暂无判定数据</div>
              )}
            </div>
          </div>
        </div>

        <div className="dash-bottom-grid">
          <div className="card" style={{ padding: 0, overflow: "hidden" }}>
            <div
              className="card-head"
              style={{ padding: "14px 16px 10px", marginBottom: 0, borderBottom: "1px solid var(--border)" }}
            >
              <span className="dash-card-title">最新风险记录</span>
              <button type="button" className="btn ghost sm" onClick={() => switchTab("audit")}>
                查看全部审计 →
              </button>
            </div>
            <div style={{ overflowX: "auto" }}>
              <table className="dash-table">
                <thead>
                  <tr>
                    <th>时间</th>
                    <th>模态</th>
                    <th>策略</th>
                    <th>风险</th>
                    <th>阶段</th>
                    <th>结论</th>
                  </tr>
                </thead>
                <tbody>
                  {!data ? (
                    <tr>
                      <td colSpan={6} style={{ textAlign: "center", padding: 28, color: "var(--text-3)" }}>
                        加载中…
                      </td>
                    </tr>
                  ) : alerts.length === 0 ? (
                    <tr>
                      <td colSpan={6} style={{ textAlign: "center", padding: 28, color: "var(--text-3)" }}>
                        暂无拦截或复核记录
                      </td>
                    </tr>
                  ) : (
                    alerts.map((a) => {
                      const dt = new Date((a.ts || 0) * 1000);
                      const tsStr = `${String(dt.getMonth() + 1).padStart(2, "0")}-${String(dt.getDate()).padStart(2, "0")} ${String(dt.getHours()).padStart(2, "0")}:${String(dt.getMinutes()).padStart(2, "0")}`;
                      return (
                        <tr
                          key={a.id}
                          style={{ cursor: "pointer" }}
                          onClick={() => openAuditFilter(a.media_type, a.decision)}
                        >
                          <td style={{ fontFamily: "var(--mono)", fontSize: 11 }}>{tsStr}</td>
                          <td>{MODALITY_LABELS[a.media_type] || a.media_type}</td>
                          <td style={{ fontFamily: "var(--mono)", fontSize: 11 }}>{a.profile || "default"}</td>
                          <td style={{ fontFamily: "var(--mono)" }}>{(Number(a.risk_score || 0) * 100).toFixed(1)}%</td>
                          <td style={{ fontFamily: "var(--mono)", fontSize: 11 }}>{a.stage || "—"}</td>
                          <td>
                            <span className={`badge ${a.decision === "block" ? "block" : "review"}`}>
                              {a.decision === "block" ? "拦截" : "复核"}
                            </span>
                          </td>
                        </tr>
                      );
                    })
                  )}
                </tbody>
              </table>
            </div>
          </div>

          <div className="card">
            <div className="card-head">
              <span className="dash-card-title">引擎能力与资源</span>
              <button type="button" className="btn ghost sm" onClick={() => switchTab("settings")}>
                系统设置 →
              </button>
            </div>
            <div className="dash-cap-grid">
              {capItems.map(([k, v, tag, ok]) => (
                <div className="dash-cap-item" key={k}>
                  <div className="dash-cap-k">
                    <span>{k}</span>
                    <span
                      style={{
                        fontFamily: "var(--mono)",
                        fontSize: 10,
                        color: ok ? "var(--text-2)" : "var(--text-3)",
                      }}
                    >
                      {tag}
                    </span>
                  </div>
                  <div className="dash-cap-v" title={v}>
                    {v}
                  </div>
                </div>
              ))}
            </div>
            <div className="dash-quick-grid">
              <button type="button" className="dash-quick-btn" onClick={() => switchTab("workbench")}>
                <IconImage />
                媒体审核
              </button>
              <button type="button" className="dash-quick-btn" onClick={() => switchTab("text")}>
                <IconFileText />
                文字审核
              </button>
              <button type="button" className="dash-quick-btn" onClick={() => switchTab("audio")}>
                <IconMic />
                音频审核
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
