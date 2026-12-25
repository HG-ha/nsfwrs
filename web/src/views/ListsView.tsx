import { useCallback, useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { HashListEntry } from "../types/api";
import { shortHash } from "../lib/format";
import { IconHash, IconPlus, IconRefresh } from "../components/Icons";
import { Pagination } from "../components/Pagination";

const PAGE_SIZE = 20;

export function ListsView() {
  const { apiFetch, showToast, copyText, refreshHealth, canWrite, versionBump } = useApp();
  const [kindFilter, setKindFilter] = useState("");
  const [offset, setOffset] = useState(0);
  const [total, setTotal] = useState(0);
  const [rows, setRows] = useState<HashListEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  const [addKind, setAddKind] = useState("white");
  const [addMedia, setAddMedia] = useState("any");
  const [addSha, setAddSha] = useState("");
  const [addDhash, setAddDhash] = useState("");
  const [addReason, setAddReason] = useState("");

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
      if (kindFilter) qs.set("kind", kindFilter);
      const r = await apiFetch(`/v2/lists?${qs.toString()}`, { signal: ctrl.signal });
      const d = (await r.json().catch(() => ({}))) as {
        items?: HashListEntry[];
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
  }, [apiFetch, kindFilter, offset]);

  useEffect(() => {
    load();
    return () => {
      abortRef.current?.abort();
    };
  }, [load, versionBump]);

  const addEntry = async () => {
    const sha256 = addSha.trim() || null;
    const dhash = addDhash.trim() || null;
    if (!sha256 && !dhash) {
      showToast("至少填写 SHA-256 或 dHash");
      return;
    }
    try {
      const r = await apiFetch("/v2/lists", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          kind: addKind,
          media_type: addMedia,
          sha256,
          dhash,
          profile: "*",
          reason: addReason.trim(),
          source: "manual",
        }),
      });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setAddSha("");
      setAddDhash("");
      setAddReason("");
      showToast("已添加名单规则");
      load();
      refreshHealth();
    } catch (e) {
      showToast(`失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const delEntry = async (id: number) => {
    try {
      const r = await apiFetch(`/v2/lists/${id}`, { method: "DELETE" });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      showToast("已删除规则");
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
          刷新名单
        </button>
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <p>SHA-256 精确匹配 + dHash 感知近似匹配；命中即刻拦截或放行，增删自动失效关联缓存。</p>
          <div className="toolbar-row">
            <div className="seg-control" style={{ gridTemplateColumns: "repeat(3,auto)", width: "auto" }}>
              {[
                ["", "全部"],
                ["block", "黑名单"],
                ["white", "白名单"],
              ].map(([val, lbl]) => (
                <button
                  key={val}
                  type="button"
                  className={`seg-btn ${kindFilter === val ? "active" : ""}`}
                  style={{ padding: "0 10px" }}
                  onClick={() => {
                    setKindFilter(val);
                    setOffset(0);
                  }}
                >
                  {lbl}
                </button>
              ))}
            </div>
          </div>
        </div>

        <div className="card">
          <div className="card-head" style={{ marginBottom: 10 }}>
            <span className="card-title">新增 L0 哈希规则</span>
            <span className="card-sub">至少填写 SHA-256 或 dHash 之一</span>
          </div>
          <div className="form-grid">
            <div className="field">
              <label>名单类型</label>
              <select value={addKind} onChange={(e) => setAddKind(e.target.value)}>
                <option value="white">白名单 white</option>
                <option value="block">黑名单 block</option>
              </select>
            </div>
            <div className="field">
              <label>媒体类型</label>
              <select value={addMedia} onChange={(e) => setAddMedia(e.target.value)}>
                <option value="any">any</option>
                <option value="image">image</option>
                <option value="video">video</option>
                <option value="text">text</option>
                <option value="audio">audio</option>
              </select>
            </div>
            <div className="field">
              <label>SHA-256 (64位 hex)</label>
              <input className="mono" placeholder="输入完整 SHA-256 哈希" value={addSha} onChange={(e) => setAddSha(e.target.value)} />
            </div>
            <div className="field">
              <label>dHash (16位 hex, 可选)</label>
              <input className="mono" placeholder="如 8f3a1c0b…" value={addDhash} onChange={(e) => setAddDhash(e.target.value)} />
            </div>
            <div className="field">
              <label>备注原因</label>
              <input placeholder="如 运营素材白名单" value={addReason} onChange={(e) => setAddReason(e.target.value)} />
            </div>
            <button type="button" className="btn primary" style={{ height: 29 }} disabled={!canWrite} onClick={addEntry}>
              <IconPlus />
              添加
            </button>
          </div>
        </div>

        <div className="table-card">
          <div className="table-scroll">
            <table className="data-table">
              <thead>
                <tr>
                  <th>ID</th>
                  <th>类型</th>
                  <th>媒体</th>
                  <th>策略</th>
                  <th>SHA-256</th>
                  <th>dHash</th>
                  <th>原因</th>
                  <th>来源</th>
                  <th>操作</th>
                </tr>
              </thead>
              <tbody>
                {loading && rows.length === 0 ? (
                  <tr>
                    <td colSpan={9}><div className="table-empty"><span className="spinner" /><div>加载中…</div></div></td>
                  </tr>
                ) : err ? (
                  <tr>
                    <td colSpan={9}><div className="err-box">{err}</div></td>
                  </tr>
                ) : rows.length === 0 ? (
                  <tr>
                    <td colSpan={9}>
                      <div className="table-empty">
                        <IconHash size={24} />
                        <div>暂无黑白名单规则</div>
                      </div>
                    </td>
                  </tr>
                ) : (
                  rows.map((x) => (
                    <tr key={x.id}>
                      <td className="mono tnum" style={{ color: "var(--text-3)" }}>#{x.id}</td>
                      <td>
                        <span className={`badge ${x.kind === "block" ? "block" : "white"}`}>{x.kind}</span>
                      </td>
                      <td className="mono" style={{ fontSize: 11.5, color: "var(--text-2)" }}>{x.media_type}</td>
                      <td className="mono" style={{ fontSize: 11.5, color: "var(--text-2)" }}>{x.profile}</td>
                      <td
                        className="mono"
                        style={{ fontSize: 11, cursor: x.sha256 ? "pointer" : "default", color: "var(--text-2)" }}
                        title={x.sha256 || ""}
                        onClick={() => x.sha256 && copyText(x.sha256, "SHA-256")}
                      >
                        {shortHash(x.sha256)}
                      </td>
                      <td
                        className="mono"
                        style={{ fontSize: 11, cursor: x.dhash ? "pointer" : "default", color: "var(--text-2)" }}
                        onClick={() => x.dhash && copyText(x.dhash, "dHash")}
                      >
                        {x.dhash || "-"}
                      </td>
                      <td style={{ color: "var(--text-2)" }}>{x.reason || "-"}</td>
                      <td className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>{x.source}</td>
                      <td>
                        <button type="button" className="btn xs danger" disabled={!canWrite} onClick={() => delEntry(x.id)}>
                          删除
                        </button>
                      </td>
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
