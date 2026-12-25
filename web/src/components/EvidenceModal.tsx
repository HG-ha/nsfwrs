import { useEffect, useState } from "react";
import { useApp } from "../context/AppContext";
import { IconX } from "./Icons";

export function EvidenceModal() {
  const { evidenceTarget, closeEvidenceModal, apiFetch, showToast, canWrite, triggerGlobalRefresh } =
    useApp();
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [blurred, setBlurred] = useState(true);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    if (!evidenceTarget) {
      setBlobUrl(null);
      setErr(null);
      setBlurred(true);
      return;
    }
    let alive = true;
    let localUrl: string | null = null;
    const ctrl = new AbortController();
    setLoading(true);
    setErr(null);
    setBlurred(true);
    (async () => {
      try {
        const r = await apiFetch(evidenceTarget.url, { signal: ctrl.signal });
        if (!r.ok) {
          const d = await r.json().catch(() => ({}));
          throw new Error(d.detail || `HTTP ${r.status}`);
        }
        const blob = await r.blob();
        if (!alive) return;
        const url = URL.createObjectURL(blob);
        if (!alive) {
          URL.revokeObjectURL(url);
          return;
        }
        localUrl = url;
        setBlobUrl(url);
      } catch (e) {
        if (alive && !(e instanceof DOMException && e.name === "AbortError")) {
          setErr(e instanceof Error ? e.message : "加载证据失败");
        }
      } finally {
        if (alive) setLoading(false);
      }
    })();
    return () => {
      alive = false;
      ctrl.abort();
      if (localUrl) URL.revokeObjectURL(localUrl);
    };
  }, [evidenceTarget, apiFetch]);

  if (!evidenceTarget) return null;

  const delEvidence = async () => {
    if (!confirm(`确定删除审计 #${evidenceTarget.auditId} 的留痕证据图片？此操作不可撤销。`)) return;
    try {
      const r = await apiFetch(`/v2/evidence/${evidenceTarget.auditId}`, { method: "DELETE" });
      if (!r.ok) {
        const d = await r.json().catch(() => ({}));
        throw new Error(d.detail || `HTTP ${r.status}`);
      }
      showToast(`已删除审计 #${evidenceTarget.auditId} 证据`);
      closeEvidenceModal();
      triggerGlobalRefresh();
    } catch (e) {
      showToast(`删除失败：${e instanceof Error ? e.message : e}`);
    }
  };

  return (
    <div
      className="modal-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget) closeEvidenceModal();
      }}
    >
      <div className="modal-card wide" style={{ maxWidth: 680 }}>
        <div className="modal-head" style={{ justifyContent: "space-between" }}>
          <div>
            <h3>留痕证据预览 · 审计 #{evidenceTarget.auditId}</h3>
            {evidenceTarget.metaLabel && (
              <div style={{ fontSize: 11, color: "var(--text-3)", marginTop: 2 }}>
                {evidenceTarget.metaLabel}
              </div>
            )}
          </div>
          <button type="button" className="btn ghost icon sm" onClick={closeEvidenceModal}>
            <IconX />
          </button>
        </div>

        <div className={`ev-preview-frame ${blurred ? "blurred" : ""}`}>
          {loading && <span style={{ color: "var(--text-3)" }}>加载证据中…</span>}
          {!loading && err && <span style={{ color: "var(--block)" }}>{err}</span>}
          {!loading && !err && blobUrl && (
            <>
              <img
                src={blobUrl}
                alt={`evidence-${evidenceTarget.auditId}`}
                style={{ borderRadius: 8 }}
              />
              {blurred && (
                <div className="blur-pill">
                  <span>已打码预览</span>
                </div>
              )}
            </>
          )}
        </div>

        <div className="modal-actions">
          <div style={{ display: "flex", gap: 8 }}>
            <button type="button" className="btn sm" onClick={() => setBlurred((b) => !b)}>
              {blurred ? "取消打码查看" : "恢复打码"}
            </button>
            {canWrite && (
              <button type="button" className="btn sm danger" onClick={delEvidence}>
                删除证据
              </button>
            )}
          </div>
          <button type="button" className="btn primary sm" onClick={closeEvidenceModal}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}
