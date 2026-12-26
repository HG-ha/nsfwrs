import type { ClassifyResult } from "../types/api";
import { ACTION_META, AUDIT_MODE_LABELS, REVIEW_POLICY_META } from "../lib/format";

export function RiskGauge({ risk, decision }: { risk: number; decision: string }) {
  const pct = Math.max(0, Math.min(100, (Number(risk) || 0) * 100));
  const r = 27;
  const circ = 2 * Math.PI * r;
  const dash = (pct / 100) * circ;
  const stroke =
    decision === "block"
      ? "var(--block)"
      : decision === "review"
        ? "var(--review)"
        : "var(--pass)";
  return (
    <div className="gauge">
      <svg viewBox="0 0 68 68">
        <circle cx="34" cy="34" r={r} fill="none" stroke="var(--bg-muted)" strokeWidth="5.5" />
        <circle
          cx="34"
          cy="34"
          r={r}
          fill="none"
          stroke={stroke}
          strokeWidth="5.5"
          strokeLinecap="round"
          strokeDasharray={`${dash.toFixed(1)} ${circ.toFixed(1)}`}
        />
      </svg>
      <div className="gauge-center" style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 2 }}>
        <span className="gauge-val" style={{ color: stroke }}>
          {pct.toFixed(1)}%
        </span>
        <span className="gauge-lbl">RISK</span>
      </div>
    </div>
  );
}

export function ReviewMetaBadges({ data }: { data: ClassifyResult | null }) {
  if (!data) return null;
  const act = data.action || data.decision || "";
  const actMeta = ACTION_META[act] || { label: act || "-", cls: "muted" };
  const rp = data.review_policy;
  const rpMeta = rp ? REVIEW_POLICY_META[rp] || { label: rp, cls: "muted" } : null;
  return (
    <>
      {act && <span className={`badge ${actMeta.cls}`}>{actMeta.label}</span>}
      {data.audit_mode && (
        <span
          className={`badge ${data.audit_mode === "full" ? "accent" : "info"}`}
          title={`audit_mode: ${data.audit_mode}`}
        >
          {AUDIT_MODE_LABELS[data.audit_mode] || data.audit_mode}
        </span>
      )}
      {rpMeta && (
        <span className={`badge ${rpMeta.cls}`} title={`review_policy: ${rp}`}>
          {rpMeta.label}
        </span>
      )}
      {data.strictness && data.strictness !== "standard" ? (
        <span className="badge accent" title={`strictness: ${data.strictness}`}>
          {data.strictness === "lenient" ? "宽松" : "严格"} ({data.strictness})
          {data.raw_decision && data.raw_decision !== data.decision ? ` · 原判 ${data.raw_decision}` : ""}
        </span>
      ) : data.raw_decision && data.raw_decision !== data.decision ? (
        <span className="badge muted" title={`raw_decision: ${data.raw_decision}`}>
          原判 {data.raw_decision}
        </span>
      ) : null}
      {data.review_deduped === true ? (
        <span className="badge accent">复核队列已合并 ×{data.review_hit_count ?? 2}</span>
      ) : data.review_id != null ? (
        <span className="badge muted">复核单 #{data.review_id}</span>
      ) : rp === "flag_only" ? (
        <span className="badge muted">未入队 (交上层)</span>
      ) : rp === "sync_pass" || rp === "sync_block" ? (
        <span className="badge muted">未入队 (纯同步)</span>
      ) : null}
    </>
  );
}
