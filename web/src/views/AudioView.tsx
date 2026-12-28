import { useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { ClassifyResult } from "../types/api";
import { DECISION_TEXT, fmtBytes } from "../lib/format";
import { IconMic, IconPlay } from "../components/Icons";
import { ReviewMetaBadges, RiskGauge } from "../components/RiskGauge";
import { GuardResultCard, InjectionResultCard } from "../components/GuardPanel";
import { WordlistSelector } from "../components/WordlistSelector";

function isAudioLikeFile(f: File): boolean {
  return (
    f.type.startsWith("audio/") ||
    f.type.startsWith("video/") ||
    /\.(wav|mp3|m4a|ogg|opus|flac|aac|webm|mp4|mov|mkv)$/i.test(f.name)
  );
}

export function AudioView() {
  const { apiFetch, profiles, wordlistPacks, activeProfile, activeTrust, refreshHealth, showToast, copyText, switchTab } =
    useApp();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [file, setFile] = useState<File | null>(null);
  const [objUrl, setObjUrl] = useState<string | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const [language, setLanguage] = useState("auto");
  const [strictness, setStrictness] = useState("");
  const [reviewPolicy, setReviewPolicy] = useState("");
  const [wordlistsOverride, setWordlistsOverride] = useState<string[] | null>(null);
  const [allowlistsOverride, setAllowlistsOverride] = useState<string[] | null>(null);
  const [useL2, setUseL2] = useState(false);
  const [useGuard, setUseGuard] = useState(true);
  const [useInjection, setUseInjection] = useState(false);
  const [dryRun, setDryRun] = useState(true);
  const [loading, setLoading] = useState(false);
  const [result, setResult] = useState<ClassifyResult | null>(null);
  const [err, setErr] = useState<{ code?: number; msg: string } | null>(null);
  const reqIdRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);

  const curProf = profiles.find((p) => p.name === (activeProfile || "default"));
  const curGuardEnabled = curProf?.guard?.enabled;
  const curInjEnabled = curProf?.guard?.injection_enabled;
  useEffect(() => {
    setUseGuard(curGuardEnabled ?? true);
    setUseInjection(curInjEnabled ?? false);
  }, [activeProfile, curGuardEnabled, curInjEnabled]);

  useEffect(() => {
    return () => {
      abortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    return () => {
      if (objUrl) URL.revokeObjectURL(objUrl);
    };
  }, [objUrl]);

  const pickFile = (f?: File | null) => {
    if (!f) return;
    if (loading) {
      showToast("当前有音频正在审核，请稍候");
      return;
    }
    if (!isAudioLikeFile(f)) {
      showToast("请选择常见音频或含音轨视频文件（wav/mp3/m4a/ogg/opus/flac/aac/webm/mp4）");
      return;
    }
    if (f.size > 100 * 1024 * 1024) {
      showToast("音频文件超过 100 MB 上限");
      return;
    }
    if (objUrl) URL.revokeObjectURL(objUrl);
    setFile(f);
    setObjUrl(URL.createObjectURL(f));
    setResult(null);
    setErr(null);
  };

  const clearFile = () => {
    if (loading) return;
    abortRef.current?.abort();
    if (objUrl) URL.revokeObjectURL(objUrl);
    setObjUrl(null);
    setFile(null);
    setResult(null);
    setErr(null);
  };

  const runCheck = async () => {
    if (!file) {
      showToast("请先选择待审核的音频文件");
      return;
    }
    abortRef.current?.abort();
    const ctrl = new AbortController();
    abortRef.current = ctrl;
    const reqId = ++reqIdRef.current;
    setLoading(true);
    setErr(null);
    try {
      const fd = new FormData();
      fd.append("file", file);
      fd.append("profile", activeProfile || "default");
      fd.append("trust_level", activeTrust || "normal");
      if (strictness) fd.append("strictness", strictness);
      if (reviewPolicy) fd.append("review_policy", reviewPolicy);
      if (wordlistsOverride !== null) fd.append("wordlists", JSON.stringify(wordlistsOverride));
      if (allowlistsOverride !== null) fd.append("allowlists", JSON.stringify(allowlistsOverride));
      fd.append("language", language);
      fd.append("use_guard", String(useGuard));
      fd.append("use_injection", String(useInjection));
      fd.append("use_l2", String(useL2));
      fd.append("dry_run", String(dryRun));
      const r = await apiFetch("/v2/classify-audio", { method: "POST", body: fd, signal: ctrl.signal });
      const d = (await r.json().catch(() => ({}))) as ClassifyResult & { detail?: string };
      if (reqId !== reqIdRef.current) return;
      if (r.status === 503) {
        setErr({ code: 503, msg: d.detail || "ASR 已在系统设置中关闭或 Qwen3-ASR-0.6B 模型未就绪。" });
        return;
      }
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setResult(d);
      refreshHealth();
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") return;
      if (reqId === reqIdRef.current) setErr({ msg: e instanceof Error ? e.message : String(e) });
    } finally {
      if (reqId === reqIdRef.current) setLoading(false);
    }
  };

  const dec = result?.decision || "pass";
  const transcript = (result?.transcript || "").trim();

  return (
    <div className="panel-view">
      <TopbarActions>
        <button type="button" className="btn primary" disabled={loading} onClick={runCheck}>
          <IconPlay />
          执行音频审核
        </button>
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <p>离线 Qwen3-ASR-0.6B 语音转写（支持音频与视频音轨提取）→ 文本规范化、词库、正则与可选 L2 语义复判；不留存原始音频文件。</p>
        </div>

        <div className="text-split">
          <div className="card">
            <div className="card-head">
              <span className="card-title">待审核音频</span>
              <span className="card-sub tnum">
                {file ? `${file.name} · ${fmtBytes(file.size)}` : "未选择文件"}
              </span>
            </div>

            <input
              ref={inputRef}
              type="file"
              accept="audio/*,.wav,.mp3,.m4a,.ogg,.opus,.flac,.aac,.webm,.mp4"
              style={{ display: "none" }}
              onChange={(e) => {
                pickFile(e.target.files?.[0]);
                e.target.value = "";
              }}
            />

            {!file ? (
              <div
                className={`audio-dropzone ${dragOver ? "dragover" : ""}`}
                onClick={() => inputRef.current?.click()}
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragOver(true);
                }}
                onDragLeave={() => setDragOver(false)}
                onDrop={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  setDragOver(false);
                  pickFile(e.dataTransfer?.files?.[0]);
                }}
              >
                <div className="audio-drop-icon">
                  <IconMic size={20} />
                </div>
                <div className="audio-drop-title">点击选择或拖拽音频文件到此处</div>
                <div className="audio-drop-sub">
                  支持 WAV / MP3 / M4A / OGG / OPUS / FLAC / AAC / WebM / MP4 · 最大 100 MB
                </div>
              </div>
            ) : (
              <div className="audio-preview-box">
                <div className="audio-preview-head">
                  <span className="audio-preview-name">
                    {file.name} ({fmtBytes(file.size)})
                  </span>
                  <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
                    <button type="button" className="btn xs" disabled={loading} onClick={() => inputRef.current?.click()}>
                      更换文件
                    </button>
                    <button type="button" className="btn xs danger" disabled={loading} onClick={clearFile}>
                      清除
                    </button>
                  </div>
                </div>
                {objUrl && <audio src={objUrl} controls preload="metadata" />}
              </div>
            )}

            <div className="audio-controls-grid">
              <div className="field">
                <label>识别语种 (language)</label>
                <select value={language} onChange={(e) => setLanguage(e.target.value)}>
                  <option value="auto">自动检测 (auto)</option>
                  <option value="Chinese">中文 (Chinese)</option>
                  <option value="English">英文 (English)</option>
                  <option value="Japanese">日文 (Japanese)</option>
                  <option value="Cantonese">粤语 (Cantonese)</option>
                </select>
              </div>
              <div className="field">
                <label>严格程度 (strictness)</label>
                <select value={strictness} onChange={(e) => setStrictness(e.target.value)}>
                  <option value="">跟随 {curProf?.name || "default"} ({curProf?.strictness || "standard"})</option>
                  <option value="lenient">宽松 (lenient · 灰区直接放行)</option>
                  <option value="standard">标准 (standard · 保留灰区复核)</option>
                  <option value="strict">严格 (strict · 灰区直接拦截)</option>
                </select>
              </div>
              <div className="field">
                <label>复核策略覆盖 (review_policy)</label>
                <select value={reviewPolicy} onChange={(e) => setReviewPolicy(e.target.value)}>
                  <option value="">跟随 {curProf?.name || "default"}</option>
                  <option value="flag_only">纯打标不入队 (flag_only)</option>
                  <option value="allow_and_review">建议放行并入队 (allow_and_review)</option>
                  <option value="hold_and_review">建议暂存并入队 (hold_and_review)</option>
                  <option value="sync_pass">强制标为放行 (sync_pass)</option>
                  <option value="sync_block">强制标为拦截 (sync_block)</option>
                </select>
              </div>
            </div>

            <div style={{ marginTop: 10 }}>
              <WordlistSelector
                packs={wordlistPacks}
                profile={curProf}
                wordlists={wordlistsOverride}
                allowlists={allowlistsOverride}
                onChangeWordlists={setWordlistsOverride}
                onChangeAllowlists={setAllowlistsOverride}
                hint="用于 Qwen3-ASR 转写后的文本词库拦截 / 复核 / 白名单消误杀"
              />
            </div>

            <div className="composer-foot">
              <div className="toolbar-row" style={{ gap: 12 }}>
                <label className="switch-row" style={{ gap: 8 }}>
                  <span className="switch">
                    <input type="checkbox" checked={useGuard} onChange={(e) => setUseGuard(e.target.checked)} />
                    <span className="switch-slider" />
                  </span>
                  <span>YuFeng 语义护栏</span>
                </label>
                <label className="switch-row" style={{ gap: 8 }}>
                  <span className="switch">
                    <input type="checkbox" checked={useInjection} onChange={(e) => setUseInjection(e.target.checked)} />
                    <span className="switch-slider" />
                  </span>
                  <span>提示词注入 (PI-CJK)</span>
                </label>
                <label className="switch-row" style={{ gap: 8 }}>
                  <span className="switch">
                    <input type="checkbox" checked={useL2} onChange={(e) => setUseL2(e.target.checked)} />
                    <span className="switch-slider" />
                  </span>
                  <span>L2 语义复判</span>
                </label>
                <label className="switch-row" style={{ gap: 8 }} title="开启后不写入审计日志、不入复核队列，也不会触发刷屏计数">
                  <span className="switch">
                    <input type="checkbox" checked={dryRun} onChange={(e) => setDryRun(e.target.checked)} />
                    <span className="switch-slider" />
                  </span>
                  <span>试算（不计入刷屏/审计）</span>
                </label>
              </div>
              <button type="button" className="btn primary" disabled={loading} onClick={runCheck}>
                <IconPlay />
                执行音频审核
              </button>
            </div>
          </div>

          <div>
            {loading ? (
              <div className="card" style={{ textAlign: "center", padding: "44px 24px", color: "var(--text-2)" }}>
                <span className="spinner" style={{ marginRight: 8 }} />
                正在执行 Qwen3-ASR 离线转写与文本审核…
              </div>
            ) : err?.code === 503 ? (
              <div className="card" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                <div className="err-box" style={{ margin: 0 }}>
                  <strong>音频 ASR 暂不可用 (503)</strong>
                  <br />
                  {err.msg}
                </div>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                  <span style={{ fontSize: 12, color: "var(--text-2)" }}>
                    可在「系统设置 → 多模态识别」检查 ASR 开关与模型目录状态。
                  </span>
                  <button type="button" className="btn sm" onClick={() => switchTab("settings")}>
                    前往系统设置
                  </button>
                </div>
              </div>
            ) : err ? (
              <div className="err-box">音频审核失败：{err.msg}</div>
            ) : !result ? (
              <div className="card" style={{ textAlign: "center", padding: "56px 24px", color: "var(--text-3)" }}>
                <div style={{ opacity: 0.45, marginBottom: 8 }}>
                  <IconMic size={28} />
                </div>
                <div style={{ fontSize: 12.5 }}>
                  选择或拖入音频文件并点击「执行音频审核」
                  <br />
                  在此查看 Qwen3-ASR 离线转写、RTF 性能与命中规则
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
                      阶段 {result.stage || "-"} · 总耗时 {result.elapsed_ms ?? "-"}ms · 策略 {result.profile || "default"}
                    </div>
                    <div className="verdict-tags">
                      {result.list_match && <span className="badge accent">命中 L0 黑白名单</span>}
                      {result.has_audio === false && <span className="badge muted">无有效音轨</span>}
                      <ReviewMetaBadges data={result} />
                      {result.dry_run && <span className="badge accent">试算 · 未入库</span>}
                    </div>
                  </div>
                  <RiskGauge risk={result.risk_score ?? 0} decision={dec} />
                </div>

                {result.list_match ? (
                  <div className="settings-note">
                    命中 L0 黑白名单（<code>{result.list_match.entry?.kind}</code>），已跳过 ASR 离线转写与文本推理。
                  </div>
                ) : result.has_audio === false ? (
                  <div className="settings-note">
                    未在上传文件中检测到可解码音轨（<code>has_audio = false</code>），已按无音轨默认放行。
                  </div>
                ) : (
                  <>
                    <div className="meta-chips" style={{ marginTop: 0 }}>
                      {result.duration_secs != null && (
                        <span className="chip mono">时长 {result.duration_secs}s</span>
                      )}
                      {result.asr_elapsed_ms != null && (
                        <span className="chip mono">ASR {result.asr_elapsed_ms}ms</span>
                      )}
                      {result.asr_rtf != null && (
                        <span className="chip mono">RTF {result.asr_rtf}×</span>
                      )}
                      <span className="chip">语种 {result.language || "自动"}</span>
                      {result.asr_backend && <span className="chip mono">{result.asr_backend}</span>}
                      {(result.asr_optimizations || []).map((o, i) => (
                        <span className="chip mono" key={i}>{o}</span>
                      ))}
                    </div>

                    <div>
                      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 6 }}>
                        <span className="insp-label">转写文本</span>
                        {transcript && (
                          <button
                            type="button"
                            className="btn xs ghost"
                            onClick={() => copyText(transcript, "转写文本")}
                          >
                            复制转写
                          </button>
                        )}
                      </div>
                      {transcript ? (
                        <pre className="code-box" style={{ marginTop: 0, maxHeight: 170 }}>
                          {transcript}
                        </pre>
                      ) : (
                        <div className="settings-note">转写结果为空（静音或未识别到语音内容）</div>
                      )}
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

                    {result.guard_result && (
                      <div style={{ paddingTop: 10, borderTop: "1px solid var(--border)" }}>
                        <GuardResultCard guard={result.guard_result} />
                      </div>
                    )}

                    {result.injection_result && (
                      <div style={{ paddingTop: 10, borderTop: "1px solid var(--border)" }}>
                        <InjectionResultCard injection={result.injection_result} />
                      </div>
                    )}

                    {result.l2_review && (
                      <div className="l2-callout">
                        <div className="l2-callout-head">
                          <span>L2 复判 · {(result.l2_review.decision || "").toUpperCase()}</span>
                          <span className="mono tnum" style={{ fontSize: 11, fontWeight: 500, opacity: 0.85 }}>
                            {[
                              result.l2_review.category,
                              result.l2_review.confidence != null
                                ? `${Math.round(result.l2_review.confidence * 100)}%`
                                : null,
                              result.l2_review.elapsed_ms != null
                                ? `${Math.round(result.l2_review.elapsed_ms)}ms`
                                : null,
                            ]
                              .filter(Boolean)
                              .join(" · ")}
                          </span>
                        </div>
                        <div className="l2-callout-body">{result.l2_review.reason || ""}</div>
                      </div>
                    )}
                  </>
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
