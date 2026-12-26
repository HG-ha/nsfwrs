import { useCallback, useEffect, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { OpenApiOperation, OpenApiSpec } from "../types/api";
import { downloadBlob } from "../lib/format";
import { IconCopy, IconDownload } from "../components/Icons";

function resolveRef(spec: OpenApiSpec, ref?: string): Record<string, unknown> {
  if (!ref || !ref.startsWith("#/")) return {};
  return ref
    .slice(2)
    .split("/")
    .reduce<unknown>((acc, k) => (acc && typeof acc === "object" ? (acc as Record<string, unknown>)[k] : undefined), spec) as Record<string, unknown> || {};
}

function resolveSchema(spec: OpenApiSpec, schema?: Record<string, unknown>): Record<string, unknown> {
  if (!schema) return {};
  if (typeof schema.$ref === "string") return resolveRef(spec, schema.$ref);
  return schema;
}

function formatSchemaType(spec: OpenApiSpec, prop?: Record<string, unknown>): string {
  const s = resolveSchema(spec, prop);
  if (Array.isArray(s.enum)) return `enum(${s.enum.join("|")})`;
  if (s.type === "array" && s.items) {
    return `array<${formatSchemaType(spec, s.items as Record<string, unknown>)}>`;
  }
  if (s.format) return `${String(s.type || "string")} (${String(s.format)})`;
  return String(s.type || "object");
}

function generateSnippet(
  origin: string,
  method: string,
  path: string,
  op: OpenApiOperation,
  lang: "curl" | "python" | "js",
  spec: OpenApiSpec
): string {
  const url = `${origin}${path}`;
  const m = method.toUpperCase();
  const ct = Object.keys(op.requestBody?.content || {})[0] || "";
  const isMultipart = ct.includes("multipart");
  const isJson = ct.includes("application/json");
  const bodySchema = ct ? resolveSchema(spec, op.requestBody?.content?.[ct]?.schema) : {};
  const sampleObj: Record<string, unknown> = {};
  if (isJson && bodySchema.properties && typeof bodySchema.properties === "object") {
    for (const [k, v] of Object.entries(bodySchema.properties as Record<string, Record<string, unknown>>)) {
      const s = resolveSchema(spec, v);
      sampleObj[k] =
        s.example !== undefined
          ? s.example
          : s.default !== undefined
            ? s.default
            : s.type === "boolean"
              ? false
              : s.type === "integer" || s.type === "number"
                ? 1
                : "string";
    }
  }
  const jsonStr = JSON.stringify(sampleObj, null, 2);

  const fileField =
    path === "/v2/classify-audio"
      ? "file"
      : path === "/classify-video"
        ? "video"
        : path === "/classify-many"
          ? "images"
          : "image";
  const sampleFile =
    path === "/v2/classify-audio"
      ? "sample.wav"
      : path === "/classify-video"
        ? "sample.mp4"
        : "sample.jpg";
  const includeProfile =
    path === "/v2/classify" || path === "/v2/classify-audio" || path === "/classify-video";

  if (lang === "curl") {
    const lines = [`curl -X ${m} "${url}"`];
    if (!(Array.isArray(op.security) && op.security.length === 0)) {
      lines.push(`  -H "X-API-Key: $NSFWRS_API_KEY"`);
    }
    if (isMultipart) {
      lines.push(
        `  -F "${fileField}=@${sampleFile}"${includeProfile ? ` -F "profile=default"` : ""}`
      );
    } else if (isJson) {
      lines.push(`  -H "Content-Type: application/json"`);
      lines.push(`  -d '${JSON.stringify(sampleObj)}'`);
    }
    return lines.join(" \\\n");
  }
  if (lang === "python") {
    const hdr =
      Array.isArray(op.security) && op.security.length === 0
        ? "{}"
        : '{"X-API-Key": os.environ["NSFWRS_API_KEY"]}';
    if (isMultipart) {
      const dataArg = includeProfile ? `,\n    data={"profile": "default"}` : "";
      return `import os, requests\nresp = requests.${method.toLowerCase()}(\n    "${url}",\n    headers=${hdr},\n    files={"${fileField}": open("${sampleFile}", "rb")}${dataArg},\n)\nprint(resp.json())`;
    }
    if (isJson) {
      return `import os, requests\nresp = requests.${method.toLowerCase()}(\n    "${url}",\n    headers=${hdr},\n    json=${jsonStr},\n)\nprint(resp.json())`;
    }
    return `import os, requests\nresp = requests.${method.toLowerCase()}("${url}", headers=${hdr})\nprint(resp.json())`;
  }
  const hdr =
    Array.isArray(op.security) && op.security.length === 0
      ? "{}"
      : `{ "X-API-Key": process.env.NSFWRS_API_KEY }`;
  if (isJson) {
    return `const res = await fetch("${url}", {\n  method: "${m}",\n  headers: { ...${hdr}, "Content-Type": "application/json" },\n  body: JSON.stringify(${jsonStr}),\n});\nconsole.log(await res.json());`;
  }
  if (isMultipart) {
    const profileLine = includeProfile ? `\nfd.append("profile", "default");` : "";
    return `const fd = new FormData();\nfd.append("${fileField}", file);${profileLine}\nconst res = await fetch("${url}", { method: "${m}", headers: ${hdr}, body: fd });\nconsole.log(await res.json());`;
  }
  return `const res = await fetch("${url}", { method: "${m}", headers: ${hdr} });\nconsole.log(await res.json());`;
}

const TAG_ORDER = ["审核", "策略与词库", "黑白名单", "复核闭环", "任务中心", "审计", "证据留痕", "账号与项目", "兼容", "系统"];

export function ApiDocsView() {
  const { health, apiKey, openAuthModal, copyText, showToast } = useApp();
  const [spec, setSpec] = useState<OpenApiSpec | null>(null);
  const [lang, setLang] = useState<"curl" | "python" | "js">("curl");
  const [search, setSearch] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [openAllSeq, setOpenAllSeq] = useState<{ open: boolean; seq: number } | null>(null);

  const origin = window.location.origin;

  const load = useCallback(async () => {
    try {
      const r = await fetch("/openapi.json");
      if (!r.ok) throw new Error(`HTTP ${r.status}`);
      setSpec((await r.json()) as OpenApiSpec);
      setErr(null);
    } catch (e) {
      setErr(e instanceof Error ? e.message : "加载 /openapi.json 失败");
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  const downloadSpec = async () => {
    try {
      const r = await fetch("/openapi.json");
      const text = await r.text();
      downloadBlob("nsfwrs-openapi.json", text, "application/json");
      showToast("已下载 openapi.json");
    } catch {
      showToast("下载失败");
    }
  };

  const groups = new Map<string, Array<{ method: string; path: string; op: OpenApiOperation }>>();
  if (spec) {
    const kw = search.trim().toLowerCase();
    for (const [path, item] of Object.entries(spec.paths || {})) {
      for (const m of ["get", "post", "put", "delete", "patch"]) {
        const op = item[m];
        if (!op) continue;
        const hay = `${m} ${path} ${op.summary || ""} ${op.description || ""} ${(op.tags || []).join(" ")}`.toLowerCase();
        if (kw && !hay.includes(kw)) continue;
        const tag = op.tags?.[0] || "其他";
        if (!groups.has(tag)) groups.set(tag, []);
        groups.get(tag)!.push({ method: m.toUpperCase(), path, op });
      }
    }
  }
  const sortedTags = Array.from(groups.keys()).sort((a, b) => {
    const ia = TAG_ORDER.indexOf(a);
    const ib = TAG_ORDER.indexOf(b);
    return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib);
  });

  return (
    <div className="panel-view">
      <TopbarActions>
        <button type="button" className="btn" onClick={() => copyText(`${origin}/openapi.json`, "Spec URL")}>
          <IconCopy />
          复制 Spec URL
        </button>
        <button type="button" className="btn primary" onClick={downloadSpec}>
          <IconDownload />
          下载 openapi.json
        </button>
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <div>
            <p style={{ margin: 0 }}>
              {spec
                ? `${spec.info.title} · v${spec.info.version} · 已实时同步 /openapi.json`
                : "正在加载离线 OpenAPI 3.1 规范…"}
            </p>
            <div style={{ fontSize: 11.5, color: "var(--text-3)", marginTop: 4 }}>
              Base URL: <code className="mono">{origin}</code>
            </div>
          </div>
          <div className="toolbar-row">
            <div className="search-box">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75">
                <circle cx="11" cy="11" r="8" />
                <line x1="21" y1="21" x2="16.65" y2="16.65" />
              </svg>
              <input
                className="search-input"
                placeholder="筛选接口路径或说明…"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
              />
            </div>
            <div className="seg-control" style={{ gridTemplateColumns: "repeat(3,auto)", width: "auto" }}>
              {(["curl", "python", "js"] as const).map((l) => (
                <button
                  key={l}
                  type="button"
                  className={`seg-btn ${lang === l ? "active" : ""}`}
                  style={{ padding: "0 10px" }}
                  onClick={() => setLang(l)}
                >
                  {l === "curl" ? "cURL" : l === "python" ? "Python" : "JS"}
                </button>
              ))}
            </div>
            <button type="button" className="btn sm" onClick={() => setOpenAllSeq({ open: true, seq: Date.now() })}>展开全部</button>
            <button type="button" className="btn sm ghost" onClick={() => setOpenAllSeq({ open: false, seq: Date.now() })}>收起</button>
          </div>
        </div>

        <div className={`docs-auth-bar ${health?.auth_required ? "locked" : ""}`}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span className={`badge ${health?.auth_required ? "review" : "pass"}`}>
              {health?.auth_required ? "鉴权已启用" : "未启用鉴权 (本地直连)"}
            </span>
            <span>
              请求头支持 <code>X-API-Key: {apiKey ? `••••${apiKey.slice(-4)}` : "<key>"}</code> 或{" "}
              <code>Authorization: Bearer &lt;key&gt;</code>
            </span>
          </div>
          <button type="button" className="btn xs" onClick={() => openAuthModal(true, "apikey")}>
            {apiKey ? "更新密钥" : "配置密钥"}
          </button>
        </div>

        {err && <div className="err-box">{err}</div>}

        <div className="docs-endpoints">
          {spec && sortedTags.length === 0 && (
            <div className="card"><div className="table-empty"><div>未匹配到相关接口端点</div></div></div>
          )}
          {spec &&
            sortedTags.map((tag) => {
              const eps = groups.get(tag) || [];
              return (
                <div className="docs-group" key={tag}>
                  <div className="docs-group-head">
                    <span>{tag}</span>
                    <span className="docs-group-cnt">{eps.length}</span>
                  </div>
                  {eps.map(({ method, path, op }) => {
                    const rows: Array<{ name: string; loc: string; type: string; req: boolean; desc: string }> = [];
                    for (const rawP of op.parameters || []) {
                      const p = typeof rawP.$ref === "string" ? resolveRef(spec, rawP.$ref) : rawP;
                      const s = resolveSchema(spec, p.schema as Record<string, unknown>);
                      rows.push({
                        name: String(p.name || ""),
                        loc: String(p.in || "query"),
                        type: formatSchemaType(spec, p.schema as Record<string, unknown>),
                        req: Boolean(p.required),
                        desc: String(p.description || (s.default != null ? `默认: ${s.default}` : s.description || "-")),
                      });
                    }
                    const ct = Object.keys(op.requestBody?.content || {})[0];
                    if (ct) {
                      const bodySchema = resolveSchema(spec, op.requestBody?.content?.[ct]?.schema);
                      const reqSet = new Set(Array.isArray(bodySchema.required) ? bodySchema.required.map(String) : []);
                      const props = (bodySchema.properties || {}) as Record<string, Record<string, unknown>>;
                      for (const [pname, pschema] of Object.entries(props)) {
                        const rs = resolveSchema(spec, pschema);
                        rows.push({
                          name: pname,
                          loc: ct.includes("multipart") ? "form" : "json",
                          type: formatSchemaType(spec, pschema),
                          req: reqSet.has(pname),
                          desc: String(rs.description || (rs.default != null ? `默认: ${rs.default}` : "-")),
                        });
                      }
                    }
                    const resExample = op.responses?.["200"]?.content?.["application/json"]?.example;
                    const snippet = generateSnippet(origin, method, path, op, lang, spec);
                    const noAuth = Array.isArray(op.security) && op.security.length === 0;
                    const defaultOpen = openAllSeq ? openAllSeq.open : path === "/v2/classify" || path === "/v2/classify-text";
                    return (
                      <details
                        className="ep-card"
                        key={`${method}-${path}-${openAllSeq?.seq ?? 0}`}
                        open={defaultOpen}
                      >
                        <summary className="ep-head">
                          <span className={`ep-method ${method}`}>{method}</span>
                          <span className="ep-path">{path}</span>
                          <span className="ep-summary">{op.summary || ""}</span>
                          {noAuth && (
                            <span className="chip" style={{ fontSize: 10, color: "var(--text-3)" }}>
                              无需鉴权
                            </span>
                          )}
                          <svg className="ep-chev" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                            <polyline points="9 18 15 12 9 6" />
                          </svg>
                        </summary>
                        <div className="ep-body">
                          {op.description && <p className="ep-desc">{op.description}</p>}
                          {rows.length > 0 && (
                            <div>
                              <div className="ep-sub-title">请求参数 / Schema{ct ? ` (${ct})` : ""}</div>
                              <table className="ep-table">
                                <thead>
                                  <tr><th>字段</th><th>位置</th><th>类型</th><th>必填</th><th>说明</th></tr>
                                </thead>
                                <tbody>
                                  {rows.map((r, i) => (
                                    <tr key={i}>
                                      <td className="mono" style={{ fontWeight: 580 }}>{r.name}</td>
                                      <td><span className="chip mono" style={{ fontSize: 10 }}>{r.loc}</span></td>
                                      <td className="mono" style={{ color: "var(--text-2)" }}>{r.type}</td>
                                      <td>{r.req ? <span className="badge block" style={{ fontSize: 10, padding: "1px 6px" }}>必填</span> : <span style={{ color: "var(--text-3)" }}>可选</span>}</td>
                                      <td style={{ color: "var(--text-2)" }}>{r.desc}</td>
                                    </tr>
                                  ))}
                                </tbody>
                              </table>
                            </div>
                          )}
                          {op.responses && (
                            <div>
                              <div className="ep-sub-title">响应状态码</div>
                              <div className="ep-status-list">
                                {Object.entries(op.responses).map(([code, res]) => (
                                  <div className="ep-status-row" key={code}>
                                    <span className={`status-pill ${code.startsWith("2") ? "s2" : code.startsWith("4") ? "s4" : "s5"}`}>{code}</span>
                                    <span>{res.description || ""}</span>
                                  </div>
                                ))}
                              </div>
                              {resExample !== undefined && (
                                <div className="ep-code-wrap" style={{ marginTop: 8 }}>
                                  <div className="ep-code-head"><span>响应示例 (200 JSON)</span></div>
                                  <pre className="ep-code">{JSON.stringify(resExample, null, 2)}</pre>
                                </div>
                              )}
                            </div>
                          )}
                          <div className="ep-code-wrap">
                            <div className="ep-code-head">
                              <span>{lang === "curl" ? "cURL" : lang === "python" ? "Python (requests)" : "JavaScript (fetch)"}</span>
                              <button type="button" className="btn xs ghost" onClick={() => copyText(snippet, "代码片段")}>
                                复制代码
                              </button>
                            </div>
                            <pre className="ep-code">{snippet}</pre>
                          </div>
                        </div>
                      </details>
                    );
                  })}
                </div>
              );
            })}
        </div>
      </div>
    </div>
  );
}
