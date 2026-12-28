import { useState } from "react";
import { useApp } from "../context/AppContext";
import type { PolicyProfile } from "../types/api";

interface WordlistSelectorProps {
  packs: string[];
  profile?: PolicyProfile | null;
  wordlists: string[] | null;
  allowlists: string[] | null;
  onChangeWordlists: (next: string[] | null) => void;
  onChangeAllowlists: (next: string[] | null) => void;
  hint?: string;
  defaultOpen?: boolean;
}

function togglePack(
  current: string[] | null,
  fallback: string[],
  pack: string,
): string[] {
  const base = current !== null ? [...current] : [...fallback];
  if (pack === "*") {
    return base.includes("*") ? [] : ["*"];
  }
  const clean = base.filter((x) => x !== "*");
  const idx = clean.indexOf(pack);
  if (idx >= 0) clean.splice(idx, 1);
  else clean.push(pack);
  return clean;
}

function fmtPackList(list: string[]): string {
  if (list.length === 0) return "无";
  if (list.includes("*")) return "全部 (*)";
  return list.join(", ");
}

export function WordlistSelector({
  packs,
  profile,
  wordlists,
  allowlists,
  onChangeWordlists,
  onChangeAllowlists,
  hint = "作用于文本、图片 OCR、视频 OCR/字幕/ASR 与音频 ASR",
  defaultOpen = false,
}: WordlistSelectorProps) {
  const { profiles, activeProfile, setActiveProfile } = useApp();
  const [open, setOpen] = useState(defaultOpen);
  const profName = profile?.name || activeProfile || "default";
  const profLabel = profile ? `${profile.display_name} (${profile.name})` : profName;
  const profWl = profile?.wordlists || [];
  const profAl = profile?.allowlists || [];
  const effWl = wordlists ?? profWl;
  const effAl = allowlists ?? profAl;
  const overridden = wordlists !== null || allowlists !== null;

  const allNames = Array.from(new Set([...packs, ...profWl, ...profAl, ...(wordlists || []), ...(allowlists || [])]))
    .filter((x) => x && x !== "*")
    .sort();

  const summary = overridden
    ? `覆盖 ${profName} · 词库: ${fmtPackList(effWl)} · 白: ${fmtPackList(effAl)}`
    : `跟随 ${profName} · 词库: ${fmtPackList(profWl)}`;

  return (
    <div
      style={{
        border: `1px solid ${overridden ? "var(--accent)" : "var(--border)"}`,
        borderRadius: 8,
        background: "var(--bg-sub)",
        padding: "7px 10px",
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          cursor: "pointer",
          userSelect: "none",
        }}
        onClick={() => setOpen((v) => !v)}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0, flexWrap: "wrap" }}>
          <span style={{ fontSize: 12, fontWeight: 500, color: "var(--text)" }}>策略与词库</span>
          <span
            className="chip mono"
            style={{
              fontSize: 10.5,
              maxWidth: "100%",
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              borderColor: overridden ? "var(--accent)" : undefined,
              color: overridden ? "var(--accent)" : undefined,
            }}
            title={`${profLabel} | ${summary}`}
          >
            {summary}
          </span>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
          {overridden && (
            <button
              type="button"
              className="btn ghost xs"
              style={{ fontSize: 10.5, height: 22, padding: "0 6px" }}
              onClick={(e) => {
                e.stopPropagation();
                onChangeWordlists(null);
                onChangeAllowlists(null);
              }}
            >
              重置
            </button>
          )}
          <span style={{ fontSize: 11, color: "var(--text-3)" }}>{open ? "收起 ▴" : "选择 ▾"}</span>
        </div>
      </div>

      {open && (
        <div style={{ marginTop: 8, paddingTop: 8, borderTop: "1px solid var(--border)", display: "flex", flexDirection: "column", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span style={{ fontSize: 11, color: "var(--text-2)", whiteSpace: "nowrap" }}>当前场景策略</span>
            <select
              className="sel"
              style={{ height: 28, fontSize: 12, flex: "1 1 180px", maxWidth: 280 }}
              value={activeProfile || "default"}
              onChange={(e) => setActiveProfile(e.target.value)}
            >
              {profiles.length === 0 ? (
                <option value="default">通用默认 (default)</option>
              ) : (
                profiles.map((p) => (
                  <option key={p.name} value={p.name}>
                    {p.display_name} ({p.name})
                  </option>
                ))
              )}
            </select>
            <span style={{ fontSize: 10.5, color: "var(--text-3)" }}>与顶部策略栏同步</span>
          </div>

          <div style={{ fontSize: 11, color: "var(--text-3)" }}>{hint}</div>

          <div>
            <div style={{ fontSize: 11, color: "var(--text-2)", marginBottom: 4, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <span>拦截 / 复核词库 (wordlists)</span>
              {wordlists !== null && (
                <button type="button" className="btn ghost xs" style={{ height: 20, fontSize: 10.5, padding: "0 5px" }} onClick={() => onChangeWordlists(null)}>
                  跟随策略
                </button>
              )}
            </div>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 5 }}>
              <button
                type="button"
                className="preset-chip mono"
                style={{
                  fontSize: 11,
                  padding: "3px 8px",
                  background: effWl.includes("*") ? "var(--accent)" : undefined,
                  color: effWl.includes("*") ? "#fff" : undefined,
                  borderColor: effWl.includes("*") ? "var(--accent)" : undefined,
                }}
                onClick={() => onChangeWordlists(togglePack(wordlists, profWl, "*"))}
              >
                * 全部
              </button>
              {allNames.map((n) => {
                const active = effWl.includes("*") || effWl.includes(n);
                return (
                  <button
                    key={n}
                    type="button"
                    className="preset-chip mono"
                    style={{
                      fontSize: 11,
                      padding: "3px 8px",
                      background: active ? "var(--accent-soft, rgba(59,130,246,0.14))" : undefined,
                      color: active ? "var(--accent)" : undefined,
                      borderColor: active ? "var(--accent)" : undefined,
                    }}
                    onClick={() => onChangeWordlists(togglePack(wordlists, profWl, n))}
                  >
                    {n}
                  </button>
                );
              })}
              <button
                type="button"
                className="preset-chip"
                style={{
                  fontSize: 11,
                  padding: "3px 8px",
                  color: effWl.length === 0 ? "var(--accent)" : "var(--text-3)",
                  borderColor: effWl.length === 0 ? "var(--accent)" : undefined,
                }}
                onClick={() => onChangeWordlists([])}
              >
                不启用
              </button>
            </div>
          </div>

          <div>
            <div style={{ fontSize: 11, color: "var(--text-2)", marginBottom: 4, display: "flex", justifyContent: "space-between", alignItems: "center" }}>
              <span>白名单消误杀 (allowlists)</span>
              {allowlists !== null && (
                <button type="button" className="btn ghost xs" style={{ height: 20, fontSize: 10.5, padding: "0 5px" }} onClick={() => onChangeAllowlists(null)}>
                  跟随策略
                </button>
              )}
            </div>
            <div style={{ display: "flex", flexWrap: "wrap", gap: 5 }}>
              <button
                type="button"
                className="preset-chip mono"
                style={{
                  fontSize: 11,
                  padding: "3px 8px",
                  background: effAl.includes("*") ? "var(--pass)" : undefined,
                  color: effAl.includes("*") ? "#fff" : undefined,
                  borderColor: effAl.includes("*") ? "var(--pass)" : undefined,
                }}
                onClick={() => onChangeAllowlists(togglePack(allowlists, profAl, "*"))}
              >
                * 全部
              </button>
              {allNames.map((n) => {
                const active = effAl.includes("*") || effAl.includes(n);
                return (
                  <button
                    key={n}
                    type="button"
                    className="preset-chip mono"
                    style={{
                      fontSize: 11,
                      padding: "3px 8px",
                      background: active ? "rgba(16,185,129,0.14)" : undefined,
                      color: active ? "var(--pass)" : undefined,
                      borderColor: active ? "var(--pass)" : undefined,
                    }}
                    onClick={() => onChangeAllowlists(togglePack(allowlists, profAl, n))}
                  >
                    {n}
                  </button>
                );
              })}
              <button
                type="button"
                className="preset-chip"
                style={{
                  fontSize: 11,
                  padding: "3px 8px",
                  color: effAl.length === 0 ? "var(--pass)" : "var(--text-3)",
                  borderColor: effAl.length === 0 ? "var(--pass)" : undefined,
                }}
                onClick={() => onChangeAllowlists([])}
              >
                不启用
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
