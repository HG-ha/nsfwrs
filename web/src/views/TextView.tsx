import { useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { ClassifyResult } from "../types/api";
import { DECISION_TEXT } from "../lib/format";
import { IconFileText, IconPlay } from "../components/Icons";
import { ReviewMetaBadges, RiskGauge } from "../components/RiskGauge";

const TEXT_PRESETS: Record<string, string> = {
  evasion: "想赚快钱？加\u200BＶ*Ｘ １３８-００１３-８０００，私聊领福利，點擊 https://t.cn/abc123",
  white: "提醒大家注意反诈骗！别信加微信的骗子，不要转钱，警惕刷单兼职！",
  gaming: "这把队友配合太牛了，直接杀疯了爆头团灭，我笑死了！",
  long: "这是一段完全正常的社区讨论内容。".repeat(120) + " 裸聊 " + "结尾正常句子。",
};

export function TextView() {
  const { apiFetch, activeProfile, activeTrust, refreshHealth, showToast, copyText } = useApp();
  const [text, setText] = useState("");
  const [useL2, setUseL2] = useState(false);
  const [dryRun, setDryRun] = useState(true);
  const [reviewPolicy, setReviewPolicy] = useState("");
  const [loading, setLoading] = useState(false);
  const [result, setResult] = useState<ClassifyResult | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const reqIdRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);

  useEffect(() => {
    return () => {
      abortRef.current?.abort();
    };
  }, []);

  const runCheck = async (overrideText?: string) => {
    const val = overrideText ?? text;
    if (!val.trim()) {
      showToast("请输入待审核文本");
      return;
    }
    abortRef.current?.abort();
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    const reqId = ++reqIdRef.current;
    setLoading(true);
    setErr(null);
    try {
      const payload: Record<string, unknown> = {
        text: val,
        profile: activeProfile || "default",
        trust_level: activeTrust || "normal",
        use_l2: useL2,
        dry_run: dryRun,
      };
      if (reviewPolicy) payload.review_policy = reviewPolicy;
      const r = await apiFetch("/v2/classify-text", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
        signal: ctrl.signal,
      });
      const d = (await r.json().catch(() => ({}))) as ClassifyResult & { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      if (reqId === reqIdRef.current) {
        setResult(d);
        refreshHealth();
      }
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (reqId === reqIdRef.current) setErr(e instanceof Error ? e.message : String(e));
    } finally {
      if (reqId === reqIdRef.current) setLoading(false);
    }
  };

  const fillPreset = (k: string) => {
    const val = TEXT_PRESETS[k] || "";
    setText(val);
    runCheck(val);
  };

  const dec = result?.decision || "pass";

  return (
    <div className="panel-view">
      <TopbarActions>
        <button type="button" className="btn primary" disabled={loading} onClick={() => runCheck()}>
          <IconPlay />
          执行审核
        </button>
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <p>规范化（去零宽/全半角/繁简/同形字）+ Aho-Corasick + 正则 + 白名单消误杀；不落盘敏感明文。</p>
        </div>

        <div className="text-split">
          <div className="card">
            <div className="card-head">
              <span className="card-title">待审核文本</span>
              <span className="card-sub tnum">{text.length} 字符</span>
            </div>
            <div className="preset-bar">
              <button type="button" className="preset-chip" disabled={loading} onClick={() => fillPreset("evasion")}>混淆引流样例</button>
              <button type="button" className="preset-chip" disabled={loading} onClick={() => fillPreset("white")}>反诈白名单样例</button>
              <button type="button" className="preset-chip" disabled={loading} onClick={() => fillPreset("gaming")}>游戏口语样例</button>
              <button type="button" className="preset-chip" disabled={loading} onClick={() => fillPreset("long")}>长文本滑窗样例</button>
            </div>
            <textarea
              className="txt-area"
              style={{ minHeight: 210 }}
              placeholder="输入或粘贴待审核文本（Ctrl/Cmd + Enter 快速执行）…"
              value={text}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key === "Enter" && !loading) {
                  e.preventDefault();
                  runCheck();
                }
              }}
            />
            <div className="composer-foot">
              <div className="toolbar-row" style={{ gap: 10 }}>
                <label className="switch-row" style={{ gap: 8 }}>
                  <span className="switch">
                    <input type="checkbox" checked={useL2} onChange={(e) => setUseL2(e.target.checked)} />
                    <span className="switch-slider" />
                  </span>
                  <span>灰区调用 L2 语义复判</span>
                </label>
                <label className="switch-row" style={{ gap: 8 }} title="开启后不写入审计日志、不入复核队列，也不会触发防刷屏重复计数">
                  <span className="switch">
                    <input type="checkbox" checked={dryRun} onChange={(e) => setDryRun(e.target.checked)} />
                    <span className="switch-slider" />
                  </span>
                  <span>试算（不计入刷屏/审计）</span>
                </label>
                <select
                  className="sel"
                  style={{ height: 28, fontSize: 12 }}
                  value={reviewPolicy}
                  onChange={(e) => setReviewPolicy(e.target.value)}
                >
                  <option value="">复核策略：跟随当前策略</option>
                  <option value="flag_only">纯打标不入队 (flag_only)</option>
                  <option value="allow_and_review">建议放行并入队 (allow_and_review)</option>
                  <option value="hold_and_review">建议暂存并入队 (hold_and_review)</option>
                  <option value="sync_pass">强制标为放行 (sync_pass)</option>
                  <option value="sync_block">强制标为拦截 (sync_block)</option>
                </select>
              </div>
              <button type="button" className="btn primary" disabled={loading} onClick={() => runCheck()}>
                <IconPlay />
                执行文字审核
                <kbd>⌘↵</kbd>
              </button>
            </div>
          </div>

          <div>
            {loading ? (
              <div className="card" style={{ textAlign: "center", padding: 40, color: "var(--text-2)" }}>
                <span className="spinner" style={{ marginRight: 6 }} />
                正在执行文字审核…
              </div>
            ) : err ? (
              <div className="err-box">{err}</div>
            ) : !result ? (
              <div className="card" style={{ textAlign: "center", padding: "56px 24px", color: "var(--text-3)" }}>
                <div style={{ opacity: 0.45, marginBottom: 8 }}>
                  <IconFileText size={28} />
                </div>
                <div style={{ fontSize: 12.5 }}>
                  点击上方预设样例或输入文本执行审核
                  <br />
                  在此查看风险仪表、规范化结果与命中规则
                </div>
              </div>
            ) : (
              <div className="card" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
                <div className="verdict-row">
                  <div className="verdict-left">
                    <span className={`verdict-pill ${dec}`}>
                      <span className={`s-dot ${dec}`} />
                      {DECISION_TEXT[dec] || dec}
                    </span>
                    <div className="verdict-sub">
                      阶段 {result.stage} · {result.elapsed_ms ?? "-"}ms · 策略 {result.profile || "default"}
                    </div>
                    <div className="verdict-tags">
                      <ReviewMetaBadges data={result} />
                      {result.dry_run && (
                        <span className="badge accent" title="未写入审计日志、未入复核队列、未计入刷屏计数">
                          试算 · 未入库
                        </span>
                      )}
                      <span className="chip">滑窗 {result.chunks_checked ?? 1}</span>
                      <span className="chip">近1h重复 {result.recent_dup_count ?? 0}</span>
                    </div>
                  </div>
                  <RiskGauge risk={result.risk_score ?? 0} decision={dec} />
                </div>

                <div>
                  <div className="insp-label" style={{ marginBottom: 6 }}>规范化文本</div>
                  <pre className="code-box" style={{ marginTop: 0, maxHeight: 110 }}>
                    {result.normalized_text || ""}
                  </pre>
                </div>

                <div>
                  <div className="insp-label" style={{ marginBottom: 4 }}>命中规则</div>
                  <div className="hit-list">
                    {(result.hits || []).length > 0 ? (
                      (result.hits || []).map((h, i) => (
                        <span className={`hit-chip ${h.kind}`} key={i}>
                          [{h.kind}] {h.pack}:{h.rule} → "{h.snippet}"
                        </span>
                      ))
                    ) : (
                      <span style={{ color: "var(--text-3)", fontSize: 12 }}>无命中规则</span>
                    )}
                  </div>
                </div>

                {(result.suppressed_hits || []).length > 0 && (
                  <div>
                    <div className="insp-label" style={{ color: "var(--pass)", marginBottom: 4 }}>
                      白名单消误杀
                    </div>
                    <div className="hit-list">
                      {(result.suppressed_hits || []).map((h, i) => (
                        <span className="hit-chip white" key={i}>
                          [{h.suppressed ? "已抑制" : "白名单"}] {h.rule}
                        </span>
                      ))}
                    </div>
                  </div>
                )}

                {result.l2_review && (
                  <div className="l2-callout">
                    <div className="l2-callout-head">
                      <span>L2 文本复判 · {(result.l2_review.decision || "").toUpperCase()}</span>
                    </div>
                    <div className="l2-callout-body">{result.l2_review.reason}</div>
                  </div>
                )}

                <details className="json-drawer" style={{ paddingTop: 8, borderTop: "1px solid var(--border)" }}>
                  <summary>
                    <span>完整 JSON 响应</span>
                    <svg className="drawer-chev" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                      <polyline points="9 18 15 12 9 6" />
                    </svg>
                  </summary>
                  <div style={{ marginTop: 8 }}>
                    <button
                      type="button"
                      className="btn xs"
                      onClick={() => copyText(JSON.stringify(result, null, 2), "JSON")}
                    >
                      复制 JSON
                    </button>
                  </div>
                  <pre className="code-box">{JSON.stringify(result, null, 2)}</pre>
                </details>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
