import type { TabId } from "../types/api";

export const DECISION_TEXT: Record<string, string> = {
  pass: "放行 PASS",
  review: "待复核 REVIEW",
  block: "拦截 BLOCK",
};

export const REVIEW_POLICY_META: Record<string, { label: string; cls: string }> = {
  flag_only: { label: "纯打标", cls: "info" },
  allow_and_review: { label: "建议放行+入队", cls: "info" },
  hold_and_review: { label: "建议暂存+入队", cls: "review" },
  sync_pass: { label: "强制放行", cls: "pass" },
  sync_block: { label: "强制拦截", cls: "block" },
};

export const ACTION_META: Record<string, { label: string; cls: string }> = {
  pass: { label: "pass", cls: "pass" },
  demote: { label: "demote", cls: "demote" },
  mask: { label: "mask", cls: "mask" },
  review: { label: "review", cls: "review" },
  hold: { label: "hold 暂存", cls: "hold" },
  allow_with_audit: { label: "allow_with_audit", cls: "allow_with_audit" },
  block: { label: "block", cls: "block" },
};

export const AUDIT_MODE_LABELS: Record<string, string> = {
  fast: "极速 fast",
  balanced: "均衡 balanced",
  full: "全量 full",
  custom: "自定义 custom",
};

export const TAB_META: Record<TabId, { title: string; sub: string }> = {
  dashboard: { title: "总览仪表盘", sub: "内容安全态势与审核运营总览" },
  workbench: { title: "媒体工作台", sub: "离线图片与视频多级推理" },
  text: { title: "文字审核", sub: "规范化 · 词库 · 正则 · 白名单消误杀" },
  audio: { title: "音频审核", sub: "Qwen3-ASR-0.6B 离线转写 · 词库与语义复判" },
  review: { title: "复核队列", sub: "误杀加白与确认加黑人工闭环" },
  lists: { title: "黑白名单", sub: "L0 SHA-256 精确与 dHash 近似规则" },
  policies: { title: "策略与词库", sub: "多领域阈值矩阵与在线热更新" },
  audit: { title: "审计日志", sub: "历史留痕检索、证据抽检与实时并发监控" },
  jobs: { title: "审计日志", sub: "实时并发队列与阶段耗时监控" },
  admin: { title: "项目与账号", sub: "多项目隔离、分级留痕与角色权限管理" },
  settings: { title: "系统设置", sub: "证据存储 · L2 复判 · Webhook 回调 · 安全与运维" },
  apidocs: { title: "API 文档", sub: "离线 OpenAPI 3.1 规范与多语言调用样例" },
};

export function fmtTime(ts?: number | null): string {
  if (ts == null || !Number.isFinite(ts)) return "-";
  return new Date(ts * 1000).toLocaleString("zh-CN", { hour12: false });
}

export function fmtTimeCompact(ts?: number | null): string {
  if (ts == null || !Number.isFinite(ts)) return "-";
  const d = new Date(ts * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export function shortHash(h?: string | null): string {
  return h ? `${h.slice(0, 12)}…` : "-";
}

export function fmtBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1048576).toFixed(1)} MB`;
}

export function fmtNum(n?: number | null): string {
  const v = Number(n);
  return Number.isFinite(v) ? v.toLocaleString("en-US") : "--";
}

export function fmtSlaSecs(secs?: number | null): string {
  const s = Number(secs);
  if (!Number.isFinite(s) || s <= 0) return "-";
  if (s >= 3600) {
    const h = s / 3600;
    return `${Number.isInteger(h) ? h : h.toFixed(1)}h`;
  }
  return `${Math.max(1, Math.round(s / 60))}m`;
}

export function fmtSlaRemain(expiresAt?: number | null, status?: string): { text: string; cls: string } {
  if (!expiresAt) return { text: "-", cls: "muted" };
  if (status === "expired") return { text: "已过期", cls: "expired" };
  if (status !== "pending") return { text: "-", cls: "muted" };
  const diff = Number(expiresAt) - Math.floor(Date.now() / 1000);
  if (diff <= 0) return { text: "已超时", cls: "block" };
  if (diff >= 86400) return { text: `剩 ${Math.floor(diff / 86400)}d ${Math.floor((diff % 86400) / 3600)}h`, cls: "muted" };
  if (diff >= 3600) return { text: `剩 ${Math.floor(diff / 3600)}h`, cls: diff < 7200 ? "review" : "muted" };
  return { text: `剩 ${Math.max(1, Math.floor(diff / 60))}m`, cls: "review" };
}

export function barColor(label: string, val: number): string {
  const l = label.toLowerCase();
  if (l === "safe" || l === "neutral" || l === "normal" || l === "drawings") return "var(--pass)";
  if (val >= 0.7) return "var(--block)";
  if (val >= 0.35) return "var(--review)";
  return "var(--accent)";
}

export async function copyToClipboard(text: string): Promise<boolean> {
  if (!text) return false;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fallback below
  }
  try {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

export function downloadBlob(filename: string, content: string | Blob, mime = "text/plain;charset=utf-8"): void {
  const blob = content instanceof Blob ? content : new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

export function escapeHtml(s: unknown): string {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#39;",
  }[c] || c));
}
