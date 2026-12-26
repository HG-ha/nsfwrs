import type { GuardResult, InjectionResult } from "../types/api";

const DEC_ZH: Record<string, string> = {
  pass: "放行",
  review: "复核",
  block: "拦截",
};

function barTone(code: string, prob: number, decision?: string): string {
  if (code === "sec") return "safe";
  if (decision === "block" || prob >= 0.75) return "danger";
  if (decision === "review" || prob >= 0.25) return "warn";
  return "safe";
}

export function GuardResultCard({ guard }: { guard: GuardResult }) {
  const dec = guard.decision || "pass";
  const pct = (v: number) => `${(Math.max(0, Math.min(1, v)) * 100).toFixed(1)}%`;

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <span className="insp-label">YuFeng 语义安全护栏</span>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <span className={`badge ${dec}`}>
            {DEC_ZH[dec] || dec} · {guard.top_label_zh || guard.top_code}
          </span>
          <span className="chip mono">风险 {pct(guard.unsafe_prob)}</span>
          {guard.policy_applied && <span className="chip">动态策略</span>}
          {guard.ignored_codes && guard.ignored_codes.length > 0 && (
            <span className="chip mono" title={`已按当前场景策略忽略: ${guard.ignored_codes.join(", ")}`}>
              放行 {guard.ignored_codes.join(",")}
            </span>
          )}
          {guard.elapsed_ms != null && <span className="chip mono">{guard.elapsed_ms}ms</span>}
          {guard.token_count ? <span className="chip mono">{guard.token_count} tok</span> : null}
          {guard.truncated && <span className="badge review">已截断</span>}
        </div>
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
        {(guard.top_risks || []).map((item) => {
          const w = Math.max(0, Math.min(100, item.prob * 100));
          const tone = item.ignored ? "safe" : barTone(item.code, item.prob);
          return (
            <div
              className="bar-row"
              style={{
                gridTemplateColumns: "136px 1fr 52px",
                opacity: item.ignored ? 0.55 : 1,
              }}
              key={item.code}
              title={`${item.code}: ${item.label}${item.ignored ? " (当前场景已放行)" : ""}`}
            >
              <span className="bar-name" style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                {item.label_zh}{" "}
                <span className="mono" style={{ opacity: 0.65 }}>
                  {item.ignored ? `${item.code}·放行` : item.code}
                </span>
              </span>
              <div className="bar-track">
                <div className={`bar-fill ${tone}`} style={{ width: `${w.toFixed(1)}%` }} />
              </div>
              <span className="bar-val tnum">{w.toFixed(1)}%</span>
            </div>
          );
        })}
      </div>
    </div>
  );
}

export function InjectionResultCard({ injection }: { injection: InjectionResult }) {
  const dec = injection.decision || "pass";
  const pct = Math.max(0, Math.min(100, injection.injection_prob * 100));
  const tone = dec === "block" ? "danger" : dec === "review" ? "warn" : "safe";

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <span className="insp-label">提示词注入检测 (PI-CJK)</span>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <span className={`badge ${dec}`}>
            {injection.label} · {DEC_ZH[dec] || dec}
          </span>
          {injection.elapsed_ms != null && <span className="chip mono">{injection.elapsed_ms}ms</span>}
          {injection.token_count ? <span className="chip mono">{injection.token_count} tok</span> : null}
          {injection.truncated && <span className="badge review">已截断</span>}
        </div>
      </div>
      <div className="bar-row" style={{ gridTemplateColumns: "118px 1fr 52px" }}>
        <span className="bar-name">注入概率</span>
        <div className="bar-track">
          <div className={`bar-fill ${tone}`} style={{ width: `${pct.toFixed(1)}%` }} />
        </div>
        <span className="bar-val tnum">{pct.toFixed(1)}%</span>
      </div>
    </div>
  );
}

export function CompactGuardSummary({ guard }: { guard: GuardResult }) {
  const dec = guard.decision || "pass";
  const safePct = Number.isFinite(guard.unsafe_prob)
    ? (Math.max(0, Math.min(1, guard.unsafe_prob)) * 100).toFixed(1)
    : "0.0";
  return (
    <div
      style={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 8,
        marginTop: 6,
        padding: "6px 8px",
        borderRadius: 6,
        background: "var(--bg-sub)",
        border: "1px solid var(--border)",
        fontSize: 11.5,
      }}
      title={(guard.top_risks || []).map((r) => `${r.label_zh}(${r.code}): ${(Math.max(0, Math.min(1, Number(r.prob) || 0)) * 100).toFixed(1)}%`).join(" · ")}
    >
      <span style={{ color: "var(--text-2)" }}>
        YuFeng 护栏 · <strong style={{ color: "var(--text)" }}>{guard.top_label_zh || guard.top_code}</strong>
      </span>
      <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
        <span className="mono tnum" style={{ color: "var(--text-2)" }}>
          {safePct}%
        </span>
        {guard.elapsed_ms != null && (
          <span className="mono" style={{ color: "var(--text-3)" }}>
            {guard.elapsed_ms}ms
          </span>
        )}
        <span className={`badge ${dec}`} style={{ fontSize: 10 }}>
          {DEC_ZH[dec] || dec}
        </span>
      </span>
    </div>
  );
}
