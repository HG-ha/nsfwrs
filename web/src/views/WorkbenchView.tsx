import { useCallback, useEffect, useRef, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type {
  ClassifyResult,
  OcrResult,
  SubtitleResult,
  AudioResult,
  VideoFrame,
  WorkbenchItem,
} from "../types/api";
import {
  barColor,
  DECISION_TEXT,
  downloadBlob,
  fmtBytes,
  shortHash,
} from "../lib/format";
import { IconCopy, IconFolder, IconTrash, IconUpload } from "../components/Icons";
import { ReviewMetaBadges, RiskGauge } from "../components/RiskGauge";
import { CompactGuardSummary } from "../components/GuardPanel";
import { WordlistSelector } from "../components/WordlistSelector";

function isVideoFile(f: File): boolean {
  return f.type.startsWith("video/") || /\.(mp4|mov|mkv|webm|avi|m4v|flv)$/i.test(f.name);
}

function isImageFile(f: File): boolean {
  return f.type.startsWith("image/") || /\.(jpe?g|png|webp|gif|bmp|tiff?|avif)$/i.test(f.name);
}

const MAX_THUMB_EDGE = 160;
const MAX_THUMB_CONCURRENCY = 4;
let thumbActive = 0;
const thumbQueue: Array<() => void> = [];

function revokeItemUrls(it: WorkbenchItem) {
  URL.revokeObjectURL(it.url);
  if (it.thumbUrl && it.thumbUrl !== it.url) URL.revokeObjectURL(it.thumbUrl);
}

function enqueueThumbTask(task: () => Promise<void>) {
  const run = () => {
    thumbActive += 1;
    task().finally(() => {
      thumbActive = Math.max(0, thumbActive - 1);
      const next = thumbQueue.shift();
      if (next) next();
    });
  };
  if (thumbActive < MAX_THUMB_CONCURRENCY) run();
  else thumbQueue.push(run);
}

async function generateImageThumb(srcUrl: string): Promise<string | null> {
  return new Promise((resolve) => {
    const img = new Image();
    img.decoding = "sync";
    const timer = window.setTimeout(() => resolve(null), 5000);
    img.onload = () => {
      window.clearTimeout(timer);
      try {
        const w = img.naturalWidth || 1;
        const h = img.naturalHeight || 1;
        if (Math.max(w, h) <= MAX_THUMB_EDGE) {
          resolve(null);
          return;
        }
        const scale = MAX_THUMB_EDGE / Math.max(w, h);
        const canvas = document.createElement("canvas");
        canvas.width = Math.max(1, Math.round(w * scale));
        canvas.height = Math.max(1, Math.round(h * scale));
        const ctx = canvas.getContext("2d");
        if (!ctx) {
          resolve(null);
          return;
        }
        ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
        canvas.toBlob(
          (blob) => resolve(blob ? URL.createObjectURL(blob) : null),
          "image/jpeg",
          0.78
        );
      } catch {
        resolve(null);
      } finally {
        img.src = "";
      }
    };
    img.onerror = () => {
      window.clearTimeout(timer);
      resolve(null);
    };
    img.src = srcUrl;
  });
}

function ProbBars({ labels }: { labels?: Record<string, number> }) {
  const entries = Object.entries(labels || {}).sort((a, b) => Number(b[1]) - Number(a[1]));
  if (!entries.length) {
    return <div style={{ fontSize: 11.5, color: "var(--text-3)" }}>无类别输出</div>;
  }
  return (
    <div className="prob-list">
      {entries.map(([k, v]) => {
        const val = Math.max(0, Math.min(1, Number(v) || 0));
        const pct = (val * 100).toFixed(1);
        return (
          <div className="prob-item" key={k}>
            <div className="prob-top" style={{ display: "flex", justifyContent: "space-between", gap: 8 }}>
              <span className="prob-name">{k}</span>
              <span className="prob-val">{pct}%</span>
            </div>
            <div className="prob-track">
              <div
                className="prob-fill"
                style={{ width: `${pct}%`, background: barColor(k, val) }}
              />
            </div>
          </div>
        );
      })}
    </div>
  );
}

function TimelineSvg({
  frames,
  duration,
  onSeek,
}: {
  frames: VideoFrame[];
  duration: number;
  onSeek: (sec: number) => void;
}) {
  if (!frames.length) return null;
  const W = 680;
  const H = 96;
  const padL = 28;
  const padR = 8;
  const padT = 8;
  const padB = 18;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;
  const dur = Math.max(duration || 1, Number(frames[frames.length - 1]?.time || 1));
  const riskOf = (f: VideoFrame) => {
    if (f.risk_score != null) return Math.max(0, Math.min(1, Number(f.risk_score)));
    const vals = Object.entries(f.labels || {})
      .filter(([k]) => !["safe", "neutral", "normal", "drawings"].includes(k.toLowerCase()))
      .map(([, v]) => Number(v) || 0);
    return Math.max(0, ...vals);
  };
  const pts = frames.map((f) => {
    const x = padL + ((Number(f.time) || 0) / dur) * plotW;
    const y = padT + (1 - riskOf(f)) * plotH;
    return { x, y, t: Number(f.time) || 0, r: riskOf(f) };
  });
  const line = pts.map((p, i) => `${i === 0 ? "M" : "L"}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ");
  const area = `${line} L${pts[pts.length - 1].x.toFixed(1)},${padT + plotH} L${pts[0].x.toFixed(1)},${padT + plotH} Z`;

  return (
    <div className="timeline-card">
      <div className="timeline-head">
        <span>风险时间轴 ({frames.length} 采样帧)</span>
        <span style={{ color: "var(--text-3)", fontSize: 11 }}>点击曲线定位视频</span>
      </div>
      <svg className="timeline-svg" viewBox={`0 0 ${W} ${H}`}>
        {[0, 0.5, 1].map((g) => {
          const y = padT + (1 - g) * plotH;
          return (
            <g key={g}>
              <line x1={padL} y1={y} x2={W - padR} y2={y} stroke="var(--border)" strokeWidth="1" />
              <text x={padL - 5} y={y + 3} fontSize="9" textAnchor="end" fill="var(--text-3)" fontFamily="var(--mono)">
                {Math.round(g * 100)}
              </text>
            </g>
          );
        })}
        <path d={area} fill="var(--accent)" fillOpacity="0.16" />
        <path d={line} fill="none" stroke="var(--accent)" strokeWidth="2" />
        {pts.map((p, i) => (
          <circle
            key={i}
            cx={p.x}
            cy={p.y}
            r={3.5}
            fill={p.r >= 0.7 ? "var(--block)" : p.r >= 0.35 ? "var(--review)" : "var(--pass)"}
            style={{ cursor: "pointer" }}
            onClick={() => onSeek(p.t)}
          >
            <title>{`${p.t.toFixed(2)}s · ${(p.r * 100).toFixed(1)}%`}</title>
          </circle>
        ))}
        <text x={padL} y={H - 4} fontSize="9" fill="var(--text-3)" fontFamily="var(--mono)">0s</text>
        <text x={W - padR} y={H - 4} fontSize="9" textAnchor="end" fill="var(--text-3)" fontFamily="var(--mono)">
          {dur.toFixed(1)}s
        </text>
      </svg>
    </div>
  );
}

function OcrQrBlock({
  ocr,
  isVideo,
  onSeek,
  copyText,
}: {
  ocr: OcrResult;
  isVideo: boolean;
  onSeek: (sec: number) => void;
  copyText: (text: string, label?: string) => void;
}) {
  const dec = ocr.text_decision || "pass";
  const qrs = Array.isArray(ocr.qr_contents) ? ocr.qr_contents : [];
  const ocrText = (ocr.ocr_full_text || "").trim();
  const hits = Array.isArray(ocr.hits) ? ocr.hits : [];
  const supHits = Array.isArray(ocr.suppressed_hits) ? ocr.suppressed_hits : [];
  const frameResults = (Array.isArray(ocr.frame_results) ? ocr.frame_results : []) as Array<{
    frame_time?: number;
    time?: number;
    qr_contents?: string[];
  }>;

  return (
    <div className="insp-section">
      <div className="insp-head" style={{ marginBottom: 8 }}>
        <span className="insp-label">
          {isVideo ? "多帧 OCR / 二维码" : "画面文字与二维码 (PP-OCRv5 / rqrr)"}
        </span>
        <span className={`badge ${dec}`}>{dec}</span>
      </div>
      <div className="meta-chips" style={{ marginTop: 0, marginBottom: 8 }}>
        {ocr.scan_ms != null && <span className="chip mono">扫描 {ocr.scan_ms}ms</span>}
        {isVideo && ocr.frames_scanned != null && (
          <span className="chip mono">
            扫{ocr.frames_scanned}帧{ocr.frames_skipped_dup ? `·去重${ocr.frames_skipped_dup}` : ""}
          </span>
        )}
        {isVideo && ocr.early_stopped && (
          <span className="badge block" style={{ fontSize: 10 }}>早停拦截</span>
        )}
        {isVideo && ocr.frame_time != null && (
          <button type="button" className="copy-chip" onClick={() => onSeek(Number(ocr.frame_time))}>
            定位 {Number(ocr.frame_time).toFixed(2)}s
          </button>
        )}
        {qrs.length > 0 && <span className="chip">QR {qrs.length}</span>}
      </div>

      {isVideo && frameResults.length > 1 && (
        <>
          <div className="mm-subhead"><span>检出文字/二维码帧 (点击跳转)</span></div>
          <div className="meta-chips" style={{ marginTop: 2, marginBottom: 6 }}>
            {frameResults.map((fr, idx) => {
              const t = Number(fr.frame_time ?? fr.time ?? 0);
              return (
                <button key={idx} type="button" className="copy-chip" onClick={() => onSeek(t)}>
                  {t.toFixed(2)}s{(fr.qr_contents || []).length ? " · QR" : ""}
                </button>
              );
            })}
          </div>
        </>
      )}

      {qrs.length > 0 && (
        <>
          <div className="mm-subhead">
            <span>二维码内容 ({qrs.length})</span>
            <span style={{ fontWeight: 400, color: "var(--text-3)" }}>点击复制</span>
          </div>
          <div className="qr-list">
            {qrs.map((q, i) => (
              <button
                key={i}
                type="button"
                className="qr-item"
                title={q}
                onClick={() => copyText(q, "二维码内容")}
              >
                <span className="qr-item-text">{q}</span>
                <span className="qr-item-copy">复制</span>
              </button>
            ))}
          </div>
        </>
      )}

      {ocrText && (
        <>
          <div className="mm-subhead">
            <span>OCR 识别文本</span>
            <button type="button" className="btn xs ghost" onClick={() => copyText(ocrText, "OCR 文本")}>
              复制
            </button>
          </div>
          <pre className="code-box" style={{ marginTop: 0, maxHeight: 126 }}>{ocrText}</pre>
        </>
      )}

      {hits.length > 0 && (
        <>
          <div className="mm-subhead"><span>命中规则 ({hits.length})</span></div>
          <div className="hit-list" style={{ marginTop: 2 }}>
            {hits.map((h, i) => (
              <span key={i} className={`hit-chip ${h.kind}`}>
                [{h.kind}] {h.pack}:{h.rule} → "{h.snippet}"
              </span>
            ))}
          </div>
        </>
      )}

      {supHits.length > 0 && (
        <>
          <div className="mm-subhead"><span style={{ color: "var(--pass)" }}>白名单消误杀 ({supHits.length})</span></div>
          <div className="hit-list" style={{ marginTop: 2 }}>
            {supHits.map((h, i) => (
              <span key={i} className="hit-chip white">
                [{h.suppressed ? "已抑制" : "白名单"}] {h.rule}
              </span>
            ))}
          </div>
        </>
      )}

      {!qrs.length && !ocrText && !hits.length && (
        <div style={{ fontSize: 11.5, color: "var(--text-3)" }}>未检出画面文字或二维码</div>
      )}

      {ocr.guard_result && <CompactGuardSummary guard={ocr.guard_result} />}
    </div>
  );
}

function SubtitleBlock({
  sub,
  onSeek,
  copyText,
}: {
  sub: SubtitleResult;
  onSeek: (sec: number) => void;
  copyText: (text: string, label?: string) => void;
}) {
  const dec = sub.text_decision || "pass";
  const fullText = (sub.full_text || "").trim();
  const hits = Array.isArray(sub.hits) ? sub.hits : [];
  const matched = Array.isArray(sub.matched_times) ? sub.matched_times : [];
  return (
    <div className="insp-section">
      <div className="insp-head" style={{ marginBottom: 8 }}>
        <span className="insp-label">内嵌软字幕轨 (SRT/ASS)</span>
        <span className={`badge ${dec}`}>{dec}</span>
      </div>
      <div className="meta-chips" style={{ marginTop: 0, marginBottom: 8 }}>
        <span className="chip mono">{sub.cue_count ?? 0} 条字幕</span>
        {sub.extract_ms != null && <span className="chip mono">提取 {sub.extract_ms}ms</span>}
      </div>
      {matched.length > 0 && (
        <>
          <div className="mm-subhead"><span>命中时间戳 (点击跳转)</span></div>
          <div className="meta-chips" style={{ marginTop: 2, marginBottom: 6 }}>
            {matched.map((m, i) => (
              <button key={i} type="button" className="copy-chip" onClick={() => onSeek(Number(m.time || 0))}>
                {Number(m.time || 0).toFixed(2)}s · {m.snippet || m.rule || ""}
              </button>
            ))}
          </div>
        </>
      )}
      {fullText && (
        <>
          <div className="mm-subhead" style={{ marginTop: 4 }}>
            <span>字幕文本</span>
            <button type="button" className="btn xs ghost" onClick={() => copyText(fullText, "字幕文本")}>
              复制
            </button>
          </div>
          <pre className="code-box" style={{ marginTop: 0, maxHeight: 110 }}>{fullText}</pre>
        </>
      )}
      {hits.length > 0 && (
        <>
          <div className="mm-subhead"><span>字幕命中规则 ({hits.length})</span></div>
          <div className="hit-list" style={{ marginTop: 2 }}>
            {hits.map((h, i) => (
              <span key={i} className={`hit-chip ${h.kind}`}>
                [{h.kind}] {h.pack}:{h.rule} → "{h.snippet}"
              </span>
            ))}
          </div>
        </>
      )}
      {sub.guard_result && <CompactGuardSummary guard={sub.guard_result} />}
    </div>
  );
}

function VideoAudioBlock({
  audio,
  copyText,
}: {
  audio: AudioResult;
  copyText: (text: string, label?: string) => void;
}) {
  const dec = audio.text_decision || "pass";
  if (audio.has_audio === false) {
    return (
      <div className="insp-section">
        <div className="insp-head" style={{ marginBottom: 6 }}>
          <span className="insp-label">音轨转写 (Qwen3-ASR)</span>
          <span className="badge muted">无音轨</span>
        </div>
        <div style={{ fontSize: 11.5, color: "var(--text-3)" }}>该视频未包含可解码音轨</div>
      </div>
    );
  }
  const transcript = (audio.transcript || "").trim();
  const hits = Array.isArray(audio.hits) ? audio.hits : [];
  return (
    <div className="insp-section">
      <div className="insp-head" style={{ marginBottom: 8 }}>
        <span className="insp-label">音轨转写 (Qwen3-ASR)</span>
        <span className={`badge ${dec}`}>{dec}</span>
      </div>
      <div className="meta-chips" style={{ marginTop: 0, marginBottom: 8 }}>
        {audio.language && <span className="chip">语种 {audio.language}</span>}
        {audio.duration_secs != null && <span className="chip mono">时长 {audio.duration_secs}s</span>}
        {audio.rtf != null && <span className="chip mono">RTF {audio.rtf}×</span>}
        {audio.elapsed_ms != null && <span className="chip mono">ASR {audio.elapsed_ms}ms</span>}
      </div>
      {transcript ? (
        <>
          <div className="mm-subhead" style={{ marginTop: 4 }}>
            <span>转写文本</span>
            <button type="button" className="btn xs ghost" onClick={() => copyText(transcript, "转写文本")}>
              复制
            </button>
          </div>
          <pre className="code-box" style={{ marginTop: 0, maxHeight: 130 }}>{transcript}</pre>
        </>
      ) : (
        <div style={{ fontSize: 11.5, color: "var(--text-3)" }}>（转写结果为空或静音片段）</div>
      )}
      {hits.length > 0 && (
        <>
          <div className="mm-subhead"><span>音轨命中规则 ({hits.length})</span></div>
          <div className="hit-list" style={{ marginTop: 2 }}>
            {hits.map((h, i) => (
              <span key={i} className={`hit-chip ${h.kind}`}>
                [{h.kind}] {h.pack}:{h.rule} → "{h.snippet}"
              </span>
            ))}
          </div>
        </>
      )}
      {audio.guard_result && <CompactGuardSummary guard={audio.guard_result} />}
    </div>
  );
}

export function WorkbenchView() {
  const {
    apiFetch,
    health,
    profiles,
    wordlistPacks,
    activeProfile,
    activeTrust,
    activeTab,
    showToast,
    copyText,
    refreshHealth,
    setProgressPct,
    canWrite,
  } = useApp();

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const folderInputRef = useRef<HTMLInputElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const nextIdRef = useRef(1);
  const runningRef = useRef(false);
  const pendingRef = useRef<number[]>([]);
  const itemsRef = useRef<WorkbenchItem[]>([]);

  const [items, setItems] = useState<WorkbenchItem[]>([]);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [filterMode, setFilterMode] = useState<"all" | "block" | "review" | "pass">("all");
  const [search, setSearch] = useState("");
  const [blurOn, setBlurOn] = useState(false);
  const [zoomed, setZoomed] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const [dropActive, setDropActive] = useState(false);
  const dragDepthRef = useRef(0);

  // Options
  const [optTile, setOptTile] = useState(true);
  const [optL2, setOptL2] = useState(true);
  const [optCache, setOptCache] = useState(true);
  const [auditMode, setAuditMode] = useState("");
  const [chOcr, setChOcr] = useState(true);
  const [chQr, setChQr] = useState(true);
  const [chGuard, setChGuard] = useState(true);
  const [chSub, setChSub] = useState(true);
  const [chAsr, setChAsr] = useState(false);
  const [strictness, setStrictness] = useState("");
  const [reviewPolicy, setReviewPolicy] = useState("");
  const [wordlistsOverride, setWordlistsOverride] = useState<string[] | null>(null);
  const [allowlistsOverride, setAllowlistsOverride] = useState<string[] | null>(null);
  const [vidFps, setVidFps] = useState("0.5");
  const [vidMaxFrames, setVidMaxFrames] = useState("40");
  const [vidScene, setVidScene] = useState("");
  const [vidTopK, setVidTopK] = useState("5");

  const currentProf = profiles.find((p) => p.name === activeProfile);
  const [slReview, setSlReview] = useState(0.25);
  const [slBlock, setSlBlock] = useState(0.75);
  const [slDirty, setSlDirty] = useState(false);

  itemsRef.current = items;

  useEffect(() => {
    if (currentProf) {
      setSlReview(currentProf.thresholds.review);
      setSlBlock(currentProf.thresholds.block);
      setSlDirty(false);
    }
  }, [currentProf?.name]);

  const effectiveDecision = useCallback(
    (it: WorkbenchItem): string => {
      if (!it.data) return "pass";
      if (!slDirty || it.data.l2_review || it.data.list_match) return it.data.decision || "pass";
      const r = Number(it.data.risk_score ?? 0);
      if (r >= slBlock) return "block";
      if (r >= slReview) return "review";
      return "pass";
    },
    [slDirty, slReview, slBlock]
  );

  const captureKeyframes = useCallback(async (id: number, url: string, topK: VideoFrame[]) => {
    const v = document.createElement("video");
    v.muted = true;
    v.playsInline = true;
    v.preload = "auto";
    v.src = url;
    try {
      await new Promise<void>((res, rej) => {
        const to = window.setTimeout(() => rej(new Error("timeout")), 5000);
        v.onloadeddata = () => {
          window.clearTimeout(to);
          res();
        };
        v.onerror = () => {
          window.clearTimeout(to);
          rej(new Error("err"));
        };
      });
      const canvas = document.createElement("canvas");
      const scale = Math.min(1, 240 / (v.videoWidth || 240));
      canvas.width = Math.max(1, Math.round((v.videoWidth || 240) * scale));
      canvas.height = Math.max(1, Math.round((v.videoHeight || 135) * scale));
      const ctx = canvas.getContext("2d");
      const thumbs: Record<string, string> = {};
      for (const f of topK) {
        const ts = Number(f.time) || 0;
        const key = ts.toFixed(2);
        await new Promise<void>((res) => {
          const to = window.setTimeout(res, 1800);
          v.onseeked = () => {
            window.clearTimeout(to);
            try {
              ctx?.drawImage(v, 0, 0, canvas.width, canvas.height);
              thumbs[key] = canvas.toDataURL("image/jpeg", 0.72);
            } catch {
              // ignore
            }
            res();
          };
          try {
            v.currentTime = Math.min(ts, Math.max(0, (v.duration || ts) - 0.05));
          } catch {
            window.clearTimeout(to);
            res();
          }
        });
      }
      setItems((prev) =>
        prev.map((x) => (x.id === id ? { ...x, kfThumbs: { ...x.kfThumbs, ...thumbs } } : x))
      );
    } catch {
      // ignore
    } finally {
      v.src = "";
    }
  }, []);

  const optsRef = useRef({
    activeProfile,
    activeTrust,
    optTile,
    optL2,
    optCache,
    auditMode,
    chOcr,
    chQr,
    chGuard,
    chSub,
    chAsr,
    strictness,
    reviewPolicy,
    wordlistsOverride,
    allowlistsOverride,
    vidFps,
    vidMaxFrames,
    vidScene,
    vidTopK,
  });
  optsRef.current = {
    activeProfile,
    activeTrust,
    optTile,
    optL2,
    optCache,
    auditMode,
    chOcr,
    chQr,
    chGuard,
    chSub,
    chAsr,
    strictness,
    reviewPolicy,
    wordlistsOverride,
    allowlistsOverride,
    vidFps,
    vidMaxFrames,
    vidScene,
    vidTopK,
  };

  const activeFetchRef = useRef<AbortController | null>(null);
  const batchDoneRef = useRef(0);
  const batchTotalRef = useRef(0);

  useEffect(() => {
    return () => {
      activeFetchRef.current?.abort();
      itemsRef.current.forEach(revokeItemUrls);
    };
  }, []);

  const runSingle = useCallback(
    async (id: number) => {
      const it = itemsRef.current.find((x) => x.id === id);
      if (!it) return;
      setItems((prev) => prev.map((x) => (x.id === id ? { ...x, status: "running", err: null } : x)));
      const o = optsRef.current;
      const fd = new FormData();
      fd.append("profile", o.activeProfile || "default");
      fd.append("trust_level", o.activeTrust || "normal");
      if (o.strictness) fd.append("strictness", o.strictness);
      if (o.reviewPolicy) fd.append("review_policy", o.reviewPolicy);
      if (o.wordlistsOverride !== null) fd.append("wordlists", JSON.stringify(o.wordlistsOverride));
      if (o.allowlistsOverride !== null) fd.append("allowlists", JSON.stringify(o.allowlistsOverride));
      if (o.auditMode) fd.append("audit_mode", o.auditMode);
      if (o.auditMode === "custom") {
        fd.append("use_ocr", String(o.chOcr));
        fd.append("use_qr", String(o.chQr));
        fd.append("use_guard", String(o.chGuard));
        if (it.kind === "vid") {
          fd.append("use_subtitles", String(o.chSub));
          fd.append("use_asr", String(o.chAsr));
        }
      }
      let url = "/v2/classify";
      if (it.kind === "img") {
        fd.append("image", it.file);
        fd.append("tile", String(o.optTile));
        fd.append("use_l2", String(o.optL2));
        fd.append("use_cache", String(o.optCache));
      } else {
        url = "/classify-video";
        fd.append("video", it.file);
        fd.append("fps", o.vidFps || "0.5");
        fd.append("max_frames", o.vidMaxFrames || "40");
        fd.append("top_k", o.vidTopK || "5");
        const sc = o.vidScene.trim();
        if (sc && Number(sc) > 0 && Number(sc) < 1) fd.append("scene_threshold", sc);
      }
      const ctrl = new AbortController();
      activeFetchRef.current = ctrl;
      const t0 = performance.now();
      try {
        const resp = await apiFetch(url, { method: "POST", body: fd, signal: ctrl.signal });
        const data = (await resp.json().catch(() => ({}))) as ClassifyResult & { detail?: string };
        const wallMs = Math.round((performance.now() - t0) * 10) / 10;
        if (!resp.ok) throw new Error(data.detail || `HTTP ${resp.status}`);
        if (!itemsRef.current.some((x) => x.id === id)) return;
        setItems((prev) =>
          prev.map((x) => (x.id === id ? { ...x, status: "done", data, wallMs, err: null } : x))
        );
        if (it.kind === "vid" && data.top_k?.length) {
          captureKeyframes(id, it.url, data.top_k);
        }
        refreshHealth();
      } catch (e) {
        if (e instanceof DOMException && e.name === "AbortError") return;
        setItems((prev) =>
          prev.map((x) =>
            x.id === id
              ? { ...x, status: "error", err: e instanceof Error ? e.message : String(e) }
              : x
          )
        );
      } finally {
        if (activeFetchRef.current === ctrl) activeFetchRef.current = null;
      }
    },
    [apiFetch, captureKeyframes, refreshHealth]
  );

  const processQueue = useCallback(async () => {
    if (runningRef.current) return;
    runningRef.current = true;
    try {
      batchDoneRef.current = 0;
      batchTotalRef.current = pendingRef.current.length;
      setProgressPct(batchTotalRef.current > 0 ? 5 : 0);
      while (pendingRef.current.length > 0) {
        const id = pendingRef.current.shift()!;
        await runSingle(id);
        batchDoneRef.current += 1;
        const pct = Math.min(100, Math.round((batchDoneRef.current / Math.max(1, batchTotalRef.current)) * 100));
        setProgressPct(pct);
      }
    } finally {
      runningRef.current = false;
      window.setTimeout(() => setProgressPct(0), 400);
    }
  }, [runSingle, setProgressPct]);

  const addFiles = useCallback(
    (fileList: FileList | File[]) => {
      const all = Array.from(fileList || []).filter((f) => isImageFile(f) || isVideoFile(f));
      if (!all.length) {
        showToast("未发现可识别的图片或视频文件");
        return;
      }
      const arr = all.filter((f) => {
        const limit = isVideoFile(f) ? 500 * 1024 * 1024 : 20 * 1024 * 1024;
        if (f.size > limit) {
          showToast(`已跳过超大文件 ${f.name}（超出 ${isVideoFile(f) ? "500MB" : "20MB"}）`);
          return false;
        }
        return true;
      });
      if (!arr.length) return;
      const created: WorkbenchItem[] = arr.map((f) => ({
        id: nextIdRef.current++,
        file: f,
        kind: isVideoFile(f) ? "vid" : "img",
        url: URL.createObjectURL(f),
        status: "queued",
        data: null,
        err: null,
        wallMs: 0,
        kfThumbs: {},
      }));
      // Prepend newest uploads to the top, switch preview to the new file, and ensure it's visible.
      itemsRef.current = [...created, ...itemsRef.current];
      setItems((prev) => [...created, ...prev]);
      setSelectedId(created[0].id);
      setFilterMode("all");
      created.forEach((item) => {
        if (item.kind !== "img") return;
        enqueueThumbTask(async () => {
          if (!itemsRef.current.some((x) => x.id === item.id)) return;
          const thumbUrl = await generateImageThumb(item.url);
          if (!thumbUrl) return;
          if (!itemsRef.current.some((x) => x.id === item.id)) {
            URL.revokeObjectURL(thumbUrl);
            return;
          }
          setItems((prev) =>
            prev.map((x) => (x.id === item.id ? { ...x, thumbUrl } : x))
          );
        });
      });
      pendingRef.current.push(...created.map((c) => c.id));
      if (runningRef.current) batchTotalRef.current += created.length;
      processQueue();
    },
    [processQueue, showToast]
  );

  const filtered = items.filter((it) => {
    if (filterMode !== "all") {
      if (it.status !== "done") return false;
      if (effectiveDecision(it) !== filterMode) return false;
    }
    if (search.trim() && !it.file.name.toLowerCase().includes(search.trim().toLowerCase())) {
      return false;
    }
    return true;
  });

  const selected = items.find((x) => x.id === selectedId) || null;
  const counts = {
    all: items.length,
    block: items.filter((x) => x.status === "done" && effectiveDecision(x) === "block").length,
    review: items.filter((x) => x.status === "done" && effectiveDecision(x) === "review").length,
    pass: items.filter((x) => x.status === "done" && effectiveDecision(x) === "pass").length,
  };

  const stepSelection = useCallback(
    (delta: number) => {
      if (!filtered.length) return;
      const idx = filtered.findIndex((x) => x.id === selectedId);
      const next =
        idx < 0
          ? 0
          : Math.max(0, Math.min(filtered.length - 1, idx + delta));
      setSelectedId(filtered[next].id);
    },
    [filtered, selectedId]
  );

  const removeSelected = useCallback(() => {
    if (selectedId == null) return;
    const victim = itemsRef.current.find((x) => x.id === selectedId);
    if (victim) revokeItemUrls(victim);
    const nextList = itemsRef.current.filter((x) => x.id !== selectedId);
    itemsRef.current = nextList;
    setItems(nextList);
    setSelectedId(nextList[0]?.id ?? null);
  }, [selectedId]);

  const clearAll = () => {
    if (!items.length) return;
    activeFetchRef.current?.abort();
    items.forEach(revokeItemUrls);
    pendingRef.current = [];
    batchDoneRef.current = 0;
    batchTotalRef.current = 0;
    runningRef.current = false;
    itemsRef.current = [];
    setItems([]);
    setSelectedId(null);
  };

  const rerunSelected = useCallback(() => {
    if (selectedId == null) return;
    if (!pendingRef.current.includes(selectedId)) {
      pendingRef.current.push(selectedId);
      if (runningRef.current) batchTotalRef.current += 1;
    }
    setItems((prev) =>
      prev.map((x) => (x.id === selectedId ? { ...x, status: "queued", err: null } : x))
    );
    processQueue();
  }, [selectedId, processQueue]);

  const rerunAll = () => {
    if (!items.length) return;
    pendingRef.current = items.map((x) => x.id);
    setItems((prev) => prev.map((x) => ({ ...x, status: "queued", err: null })));
    processQueue();
  };

  const quickAddList = async (kind: "white" | "block", sha256: string, dhash: string, mediaType: string) => {
    if (!canWrite) {
      showToast("只读角色无权修改黑白名单");
      return;
    }
    try {
      const r = await apiFetch("/v2/lists", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          kind,
          sha256,
          dhash: dhash || undefined,
          media_type: mediaType,
          profile: "*",
          reason: `工作台${kind === "white" ? "误杀加白" : "确认加黑"}`,
          source: "workbench",
        }),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      showToast(kind === "white" ? "已加入白名单（即时生效）" : "已加入黑名单（即时生效）");
      refreshHealth();
    } catch (e) {
      showToast(`操作失败：${e instanceof Error ? e.message : e}`);
    }
  };

  const exportReport = (fmt: "csv" | "json") => {
    const done = items.filter((x) => x.status === "done" && x.data);
    if (!done.length) return;
    const ts = new Date().toISOString().replace(/[:.]/g, "-").slice(0, 19);
    if (fmt === "json") {
      const payload = done.map((x) => ({
        filename: x.file.name,
        kind: x.kind,
        decision: x.data?.decision || "pass",
        wall_ms: x.wallMs,
        ...x.data,
      }));
      downloadBlob(`nsfwrs-report-${ts}.json`, JSON.stringify(payload, null, 2), "application/json");
    } else {
      const esc = (v: unknown) => {
        const s = String(v ?? "");
        const safe = /^[=+\-@\t\r]/.test(s) ? `'${s}` : s;
        return `"${safe.replace(/"/g, '""')}"`;
      };
      const rows = [
        ["filename", "kind", "decision", "action", "risk_score", "stage", "profile", "sha256", "elapsed_ms"].join(","),
        ...done.map((x) =>
          [
            esc(x.file.name),
            x.kind,
            x.data?.decision || "pass",
            esc(x.data?.action),
            Number(x.data?.risk_score ?? 0).toFixed(4),
            esc(x.data?.stage),
            esc(x.data?.profile),
            esc(x.data?.sha256),
            x.data?.elapsed_ms ?? x.wallMs,
          ].join(",")
        ),
      ];
      downloadBlob(`nsfwrs-report-${ts}.csv`, "\uFEFF" + rows.join("\n"), "text/csv;charset=utf-8");
    }
    showToast(`已导出 ${done.length} 条 ${fmt.toUpperCase()} 报告`);
  };

  const seekVideo = (sec: number) => {
    if (videoRef.current) {
      videoRef.current.currentTime = Math.max(0, sec);
      videoRef.current.play().catch(() => {});
    }
  };

  // Drag/drop + paste + keyboard shortcuts only when workbench active
  useEffect(() => {
    if (activeTab !== "workbench") return;
    const onDragEnter = (e: DragEvent) => {
      if (e.dataTransfer?.types?.includes("Files")) {
        dragDepthRef.current += 1;
        setDropActive(true);
      }
    };
    const onDragOver = (e: DragEvent) => e.preventDefault();
    const onDragLeave = () => {
      dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
      if (dragDepthRef.current === 0) setDropActive(false);
    };
    const onDrop = (e: DragEvent) => {
      e.preventDefault();
      dragDepthRef.current = 0;
      setDropActive(false);
      if (e.dataTransfer?.files?.length) addFiles(e.dataTransfer.files);
    };
    const onPaste = (e: ClipboardEvent) => {
      const files = Array.from(e.clipboardData?.files || []).filter(
        (f) => isImageFile(f) || isVideoFile(f)
      );
      if (files.length) addFiles(files);
    };
    const onKey = (e: KeyboardEvent) => {
      const tag = (e.target as HTMLElement | null)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.key === "ArrowDown" || e.key === "j") stepSelection(1);
      else if (e.key === "ArrowUp" || e.key === "k") stepSelection(-1);
      else if (e.key === "b" || e.key === "B") setBlurOn((v) => !v);
      else if (e.key === "r" || e.key === "R") rerunSelected();
      else if (e.key === "Delete" || e.key === "Backspace") removeSelected();
    };
    window.addEventListener("dragenter", onDragEnter);
    window.addEventListener("dragover", onDragOver);
    window.addEventListener("dragleave", onDragLeave);
    window.addEventListener("drop", onDrop);
    window.addEventListener("paste", onPaste);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("dragenter", onDragEnter);
      window.removeEventListener("dragover", onDragOver);
      window.removeEventListener("dragleave", onDragLeave);
      window.removeEventListener("drop", onDrop);
      window.removeEventListener("paste", onPaste);
      window.removeEventListener("keydown", onKey);
    };
  }, [activeTab, addFiles, stepSelection, rerunSelected, removeSelected]);

  const doneCount = items.filter((x) => x.status === "done").length;

  return (
    <div className={`workbench ${activeTab === "workbench" ? "" : "hidden"}`}>
      {activeTab === "workbench" && (
        <TopbarActions>
          <button type="button" className="btn primary" onClick={() => fileInputRef.current?.click()}>
            <IconUpload />
            上传文件
          </button>
          <button type="button" className="btn" onClick={() => folderInputRef.current?.click()}>
            <IconFolder />
            文件夹
          </button>
        </TopbarActions>
      )}

      <input
        ref={fileInputRef}
        type="file"
        accept="image/*,video/*"
        multiple
        style={{ display: "none" }}
        onChange={(e) => {
          if (e.target.files?.length) addFiles(e.target.files);
          e.target.value = "";
        }}
      />
      <input
        ref={folderInputRef}
        type="file"
        webkitdirectory=""
        multiple
        style={{ display: "none" }}
        onChange={(e) => {
          if (e.target.files?.length) addFiles(e.target.files);
          e.target.value = "";
        }}
      />

      {dropActive && (
        <div className="drop-overlay">
          <div className="drop-card">释放鼠标即可上传图片或视频队列</div>
        </div>
      )}

      {/* Queue Rail */}
      <aside className="queue-rail">
        <div className="queue-controls">
          <div className="seg-control">
            {(["all", "block", "review", "pass"] as const).map((m) => (
              <button
                key={m}
                type="button"
                className={`seg-btn ${m === "all" ? "" : m} ${filterMode === m ? "active" : ""}`}
                onClick={() => setFilterMode(m)}
              >
                {m === "all" ? "全部" : m === "block" ? "拦截" : m === "review" ? "复核" : "放行"}{" "}
                <span className="seg-cnt">{counts[m]}</span>
              </button>
            ))}
          </div>
          <div className="search-row">
            <div className="search-box">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75">
                <circle cx="11" cy="11" r="8" />
                <line x1="21" y1="21" x2="16.65" y2="16.65" />
              </svg>
              <input
                className="search-input"
                placeholder="搜索文件名…"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
              />
            </div>
            <button
              type="button"
              className="btn ghost icon sm danger"
              disabled={!items.length}
              title="清空队列"
              onClick={clearAll}
            >
              <IconTrash />
            </button>
          </div>
        </div>
        <div className="queue-list">
          {filtered.length === 0 ? (
            <div className="q-empty">
              {items.length ? "筛选条件无匹配项" : "队列为空\n拖入文件、选文件夹或粘贴截图"}
            </div>
          ) : (
            filtered.map((it) => {
              const dec = it.status === "done" ? effectiveDecision(it) : it.status;
              return (
                <button
                  key={it.id}
                  type="button"
                  className={`q-item ${it.id === selectedId ? "active" : ""}`}
                  onClick={() => setSelectedId(it.id)}
                >
                  <div className={`q-thumb ${blurOn ? "blur" : ""}`}>
                    {it.kind === "img" ? (
                      <img
                        src={it.thumbUrl || it.url}
                        alt=""
                        loading="lazy"
                        decoding="async"
                      />
                    ) : (
                      <span style={{ fontSize: 10, color: "var(--text-2)" }}>VIDEO</span>
                    )}
                  </div>
                  <div className="q-meta">
                    <div className="q-name">{it.file.name}</div>
                    <div className="q-sub">
                      <span>{fmtBytes(it.file.size)}</span>
                      {it.status === "running" && <span className="spinner" />}
                      {it.status === "done" && (
                        <span className={`badge ${dec}`} style={{ fontSize: 10, padding: "1px 5px" }}>
                          {dec} {((it.data?.risk_score ?? 0) * 100).toFixed(0)}%
                        </span>
                      )}
                      {it.status === "error" && (
                        <span className="badge block" style={{ fontSize: 10, padding: "1px 5px" }}>
                          错误
                        </span>
                      )}
                    </div>
                  </div>
                </button>
              );
            })
          )}
        </div>
      </aside>

      {/* Center Darkroom Stage */}
      <main className="stage-pane">
        <div className="stage-body">
          {!selected ? (
            <div className="stage-empty" onClick={() => fileInputRef.current?.click()}>
              <div className="drop-icon">
                <IconUpload size={22} />
              </div>
              <div style={{ fontSize: 14, fontWeight: 600, color: "var(--text)" }}>
                拖入图片 / 视频到此处开始离线审核
              </div>
              <div style={{ fontSize: 12, color: "var(--text-3)" }}>
                支持批量上传、选择整个文件夹或 Ctrl/Cmd + V 直接粘贴截图
              </div>
            </div>
          ) : selected.kind === "img" ? (
            <div className={`media-frame ${zoomed ? "zoomed" : ""} ${blurOn ? "blur" : ""}`}>
              <img
                src={selected.url}
                alt={selected.file.name}
                className="stage-media"
                onClick={() => setZoomed((z) => !z)}
              />
              {blurOn && (
                <div className="blur-pill">
                  <span>已遮罩预览 · 按 B 切换</span>
                </div>
              )}
            </div>
          ) : (
            <div style={{ width: "100%", maxWidth: 820, display: "flex", flexDirection: "column", gap: 12 }}>
              <div className={`media-frame ${blurOn ? "blur" : ""}`} style={{ width: "100%" }}>
                <video
                  ref={videoRef}
                  src={selected.url}
                  controls
                  className="stage-media"
                  style={{ width: "100%", maxHeight: "52vh", background: "#000" }}
                />
              </div>
              {selected.data?.frames && selected.data.frames.length > 0 && (
                <TimelineSvg
                  frames={selected.data.frames}
                  duration={Number(selected.data.metadata?.duration || 0)}
                  onSeek={seekVideo}
                />
              )}
              {selected.data?.top_k && selected.data.top_k.length > 0 && (
                <div className="kf-strip">
                  {selected.data.top_k.map((f, i) => {
                    const key = (Number(f.time) || 0).toFixed(2);
                    const thumb = selected.kfThumbs[key];
                    return (
                      <button
                        key={i}
                        type="button"
                        className="kf-card"
                        onClick={() => seekVideo(Number(f.time) || 0)}
                      >
                        <div className={`kf-img ${blurOn ? "blur" : ""}`}>
                          {thumb ? (
                            <img src={thumb} alt="" />
                          ) : (
                            <span style={{ fontSize: 10, color: "var(--text-3)" }}>{key}s</span>
                          )}
                        </div>
                        <div className="kf-cap">{key}s</div>
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          )}
        </div>

        {/* Floating Dock */}
        <div className="stage-dock-wrap">
          <div className="stage-dock">
            <button type="button" className="dock-btn icon" disabled={!filtered.length} onClick={() => stepSelection(-1)} title="上一项 (↑ / K)">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75"><polyline points="15 18 9 12 15 6" /></svg>
            </button>
            <button type="button" className="dock-btn icon" disabled={!filtered.length} onClick={() => stepSelection(1)} title="下一项 (↓ / J)">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75"><polyline points="9 18 15 12 9 6" /></svg>
            </button>
            <span className="dock-sep" />
            <button type="button" className="dock-btn" disabled={!selected || selected.kind !== "img"} onClick={() => setZoomed((z) => !z)}>
              <span className="dock-label">{zoomed ? "还原" : "放大"}</span>
            </button>
            <button type="button" className={`dock-btn ${blurOn ? "active" : ""}`} onClick={() => setBlurOn((b) => !b)}>
              <span className="dock-label">{blurOn ? "已遮罩" : "遮罩"}</span>
            </button>
            <button type="button" className="dock-btn" disabled={!selected} onClick={rerunSelected}>
              <span className="dock-label">重跑</span>
            </button>
            <button type="button" className="dock-btn danger" disabled={!selected} onClick={removeSelected}>
              <span className="dock-label">移除</span>
            </button>
            <span className="dock-sep" />
            <div className="popover-anchor">
              <button type="button" className="dock-btn" onClick={() => setExportOpen((o) => !o)}>
                <span className="dock-label">导出</span>
              </button>
              {exportOpen && (
                <div className="popover-menu">
                  <button type="button" className="popover-item" disabled={!doneCount} onClick={() => { setExportOpen(false); exportReport("csv"); }}>
                    导出 CSV 报告
                  </button>
                  <button type="button" className="popover-item" disabled={!doneCount} onClick={() => { setExportOpen(false); exportReport("json"); }}>
                    导出 JSON 报告
                  </button>
                  <div className="popover-div" />
                  <button type="button" className="popover-item danger" disabled={!items.length} onClick={() => { setExportOpen(false); clearAll(); }}>
                    清空整个队列
                  </button>
                </div>
              )}
            </div>
          </div>
        </div>
        <div className="stage-status-hint tnum">
          {health?.offline ? "100% 离线本地推理" : "在线/混合推理模式"} · 快捷键 ↑↓/JK · B 遮罩 · R 重跑 · Del 移除
        </div>
      </main>

      {/* Right Inspector Rail */}
      <aside className="inspector-rail">
        {!selected ? (
          <div className="insp-section">
            <div className="insp-empty">选中队列中的任意图片或视频<br />查看分级链路、风险仪表盘与 L2 理由</div>
          </div>
        ) : selected.status === "queued" || selected.status === "running" ? (
          <div className="insp-section">
            <div className="insp-empty">
              <span className="spinner" style={{ marginRight: 6 }} />
              正在审查 {selected.file.name}…
            </div>
          </div>
        ) : selected.status === "error" ? (
          <div className="insp-section">
            <div className="err-box">审查失败：{selected.err}</div>
          </div>
        ) : selected.data ? (
          <InspectorContent
            item={selected}
            decision={effectiveDecision(selected)}
            health={health}
            onSeek={seekVideo}
            copyText={copyText}
            quickAddList={quickAddList}
          />
        ) : null}

        {/* Detection Options */}
        <div className="insp-section">
          <div className="insp-head">
            <span className="insp-label">检测参数</span>
            <button type="button" className="btn ghost xs" disabled={!items.length} onClick={rerunAll}>
              全部重跑
            </button>
          </div>
          <div className="switch-list">
            <label className="switch-row">
              <span>自适应切片（长图 / 拼图）</span>
              <span className="switch">
                <input type="checkbox" checked={optTile} onChange={(e) => setOptTile(e.target.checked)} />
                <span className="switch-slider" />
              </span>
            </label>
            <label className="switch-row">
              <span>L2 灰区语义复判</span>
              <span className="switch">
                <input type="checkbox" checked={optL2} onChange={(e) => setOptL2(e.target.checked)} />
                <span className="switch-slider" />
              </span>
            </label>
            <label className="switch-row">
              <span>L0 Hash 缓存加速</span>
              <span className="switch">
                <input type="checkbox" checked={optCache} onChange={(e) => setOptCache(e.target.checked)} />
                <span className="switch-slider" />
              </span>
            </label>
          </div>

          <div className="field" style={{ marginTop: 10 }}>
            <label>多路审核模式 (audit_mode)</label>
            <select value={auditMode} onChange={(e) => setAuditMode(e.target.value)}>
              <option value="">跟随 {currentProf?.name || "default"}</option>
              <option value="fast">极速 (fast · 仅视觉画面)</option>
              <option value="balanced">均衡 (balanced · 画面+QR+字幕+轻OCR)</option>
              <option value="full">全量 (full · 四路全开+音轨ASR)</option>
              <option value="custom">自定义组合 (custom)</option>
            </select>
          </div>

          {auditMode === "custom" && (
            <div className="switch-list" style={{ marginTop: 8, padding: "8px 10px", borderRadius: 8, background: "var(--bg-sub)", border: "1px solid var(--border)" }}>
              <label className="switch-row"><span>画面 OCR</span><span className="switch"><input type="checkbox" checked={chOcr} onChange={(e) => setChOcr(e.target.checked)} /><span className="switch-slider" /></span></label>
              <label className="switch-row"><span>二维码解码 (QR)</span><span className="switch"><input type="checkbox" checked={chQr} onChange={(e) => setChQr(e.target.checked)} /><span className="switch-slider" /></span></label>
              <label className="switch-row"><span>语义护栏 (YuFeng)</span><span className="switch"><input type="checkbox" checked={chGuard} onChange={(e) => setChGuard(e.target.checked)} /><span className="switch-slider" /></span></label>
              <label className="switch-row"><span>内嵌软字幕 (视频)</span><span className="switch"><input type="checkbox" checked={chSub} onChange={(e) => setChSub(e.target.checked)} /><span className="switch-slider" /></span></label>
              <label className="switch-row"><span>音轨 ASR (视频)</span><span className="switch"><input type="checkbox" checked={chAsr} onChange={(e) => setChAsr(e.target.checked)} /><span className="switch-slider" /></span></label>
            </div>
          )}

          <div className="field" style={{ marginTop: 10 }}>
            <label>严格程度 (strictness)</label>
            <select value={strictness} onChange={(e) => setStrictness(e.target.value)}>
              <option value="">跟随 {currentProf?.name || "default"} ({currentProf?.strictness || "standard"})</option>
              <option value="lenient">宽松 (lenient · 灰区直接放行)</option>
              <option value="standard">标准 (standard · 保留灰区复核)</option>
              <option value="strict">严格 (strict · 灰区直接拦截)</option>
            </select>
          </div>

          <div className="field" style={{ marginTop: 10 }}>
            <label>复核策略覆盖 (review_policy)</label>
            <select value={reviewPolicy} onChange={(e) => setReviewPolicy(e.target.value)}>
              <option value="">跟随 {currentProf?.name || "default"}</option>
              <option value="flag_only">纯打标不入队 (flag_only)</option>
              <option value="allow_and_review">建议放行并入队 (allow_and_review)</option>
              <option value="hold_and_review">建议暂存并入队 (hold_and_review)</option>
              <option value="sync_pass">强制标为放行 (sync_pass)</option>
              <option value="sync_block">强制标为拦截 (sync_block)</option>
            </select>
          </div>

          <div style={{ marginTop: 10 }}>
            <WordlistSelector
              packs={wordlistPacks}
              profile={currentProf}
              wordlists={wordlistsOverride}
              allowlists={allowlistsOverride}
              onChangeWordlists={setWordlistsOverride}
              onChangeAllowlists={setAllowlistsOverride}
              hint="用于图片 OCR/QR 与视频多帧 OCR/软字幕/音轨 ASR"
            />
          </div>

          <div className="param-grid">
            <div className="field"><label>视频 FPS</label><input className="tnum" type="number" step="0.1" min="0.1" max="5" value={vidFps} onChange={(e) => setVidFps(e.target.value)} /></div>
            <div className="field"><label>最大帧数</label><input className="tnum" type="number" min="4" max="300" value={vidMaxFrames} onChange={(e) => setVidMaxFrames(e.target.value)} /></div>
            <div className="field"><label>切变阈值 (可选)</label><input className="tnum" type="number" step="0.05" min="0" max="0.95" placeholder="0.35" value={vidScene} onChange={(e) => setVidScene(e.target.value)} /></div>
            <div className="field"><label>Top-K 关键帧</label><input className="tnum" type="number" min="1" max="20" value={vidTopK} onChange={(e) => setVidTopK(e.target.value)} /></div>
          </div>
        </div>

        {/* Threshold Sliders */}
        <div className="insp-section">
          <div className="insp-head">
            <span className="insp-label" style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
              实时阈值预览
              {slDirty && <span className="badge review" style={{ fontSize: 10 }}>模拟预览</span>}
            </span>
            <button
              type="button"
              className="btn ghost xs"
              onClick={() => {
                setSlReview(currentProf?.thresholds.review ?? 0.25);
                setSlBlock(currentProf?.thresholds.block ?? 0.75);
                setSlDirty(false);
              }}
            >
              重置
            </button>
          </div>
          <div className="slider-group">
            <div className="slider-item">
              <div className="slider-top">
                <span>Review 复核阈值</span>
                <span className="slider-val review">{slReview.toFixed(2)}</span>
              </div>
              <input
                type="range"
                className="range"
                min="0.05"
                max="0.90"
                step="0.01"
                value={slReview}
                style={{ ["--range-color" as string]: "var(--review)" }}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setSlReview(Math.min(v, slBlock - 0.01));
                  setSlDirty(true);
                }}
              />
            </div>
            <div className="slider-item">
              <div className="slider-top">
                <span>Block 拦截阈值</span>
                <span className="slider-val block">{slBlock.toFixed(2)}</span>
              </div>
              <input
                type="range"
                className="range"
                min="0.10"
                max="0.99"
                step="0.01"
                value={slBlock}
                style={{ ["--range-color" as string]: "var(--block)" }}
                onChange={(e) => {
                  const v = Number(e.target.value);
                  setSlBlock(Math.max(v, slReview + 0.01));
                  setSlDirty(true);
                }}
              />
            </div>
          </div>
          <div className="hint-note">默认显示服务端真实判定（含 strictness/review_policy）；拖动滑块仅做模拟预览（不影响导出结果）。</div>
        </div>
      </aside>
    </div>
  );
}

function InspectorContent({
  item,
  decision,
  health,
  onSeek,
  copyText,
  quickAddList,
}: {
  item: WorkbenchItem;
  decision: string;
  health: ReturnType<typeof useApp>["health"];
  onSeek: (sec: number) => void;
  copyText: (text: string, label?: string) => void;
  quickAddList: (kind: "white" | "block", sha: string, dhash: string, mediaType: string) => void;
}) {
  const d = item.data!;
  const risk = Number(d.risk_score ?? 0);

  if (item.kind === "vid") {
    const m = (d.metadata || {}) as Record<string, unknown>;
    return (
      <>
        <div className="insp-section">
          <div className="verdict-row">
            <div className="verdict-left">
              <span className={`verdict-pill ${decision}`}>
                <span className={`s-dot ${decision}`} />
                {DECISION_TEXT[decision] || decision}
              </span>
              <div className="verdict-sub">
                峰值驱动判定 · {m.full_coverage ? "全片已覆盖" : "部分采样"}
              </div>
              <div className="verdict-tags">
                <ReviewMetaBadges data={d} />
                <span className="chip">时长 {Number(m.duration || 0).toFixed(1)}s</span>
                <span className="chip">帧 {String(m.processed_frames ?? 0)}/{String(m.total_frames ?? 0)}</span>
              </div>
            </div>
            <RiskGauge risk={risk} decision={decision} />
          </div>
        </div>
        <div className="insp-section">
          <div className="insp-head">
            <span className="insp-label">逐帧最大值 (Max)</span>
            <span className="insp-meta">防闪帧稀释</span>
          </div>
          <ProbBars labels={d.max} />
          <div className="meta-chips">
            <span className="chip">FPS {Number(m.effective_fps || 0).toFixed(3)}</span>
            <span className="chip">往返 {item.wallMs}ms</span>
          </div>
        </div>
        {d.ocr_result && <OcrQrBlock ocr={d.ocr_result} isVideo onSeek={onSeek} copyText={copyText} />}
        {d.subtitle_result && <SubtitleBlock sub={d.subtitle_result} onSeek={onSeek} copyText={copyText} />}
        {d.audio_result && <VideoAudioBlock audio={d.audio_result} copyText={copyText} />}
        <div className="insp-section">
          <details className="json-drawer">
            <summary>
              <span>原始 JSON 输出</span>
              <svg className="drawer-chev" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
                <polyline points="9 18 15 12 9 6" />
              </svg>
            </summary>
            <div style={{ marginTop: 8 }}>
              <button type="button" className="btn xs" onClick={() => copyText(JSON.stringify(d, null, 2), "JSON")}>
                复制 JSON
              </button>
            </div>
            <pre className="code-box">{JSON.stringify(d, null, 2)}</pre>
          </details>
        </div>
      </>
    );
  }

  const fast = d.fast_result as { model?: string; risk_score?: number; elapsed_ms?: number } | undefined;
  const refine = d.refine_result as { model?: string; risk_score?: number; elapsed_ms?: number } | undefined;
  const l2 = d.l2_review as { decision: string; category?: string; confidence?: number; reason?: string; elapsed_ms?: number } | undefined;
  const l0Hit = Boolean(d.list_match || d.cache_hit);
  const l0Status = d.list_match
    ? {
        cls: d.list_match.entry?.kind === "block" ? "block" : "pass",
        text: `${d.list_match.entry?.kind === "block" ? "黑名单" : "白名单"} (${d.list_match.match_mode} d=${d.list_match.distance})`,
      }
    : d.cache_hit
      ? { cls: "hit", text: "缓存命中" }
      : { cls: "skip", text: "未命中" };

  return (
    <>
      <div className="insp-section">
        <div className="verdict-row">
          <div className="verdict-left">
            <span className={`verdict-pill ${decision}`}>
              <span className={`s-dot ${decision}`} />
              {DECISION_TEXT[decision] || decision}
            </span>
            <div className="verdict-sub">
              策略 {d.profile || "default"} · 信任 {d.trust_level || "normal"}
            </div>
            <div className="verdict-tags">
              <ReviewMetaBadges data={d} />
              {d.cache_hit && <span className="badge info">CACHE HIT</span>}
              {d.list_match && (
                <span className={`badge ${d.list_match.entry?.kind === "block" ? "block" : "info"}`}>
                  L0 {d.list_match.match_mode}
                </span>
              )}
            </div>
          </div>
          <RiskGauge risk={risk} decision={decision} />
        </div>
      </div>

      {d.sha256 && (
        <div className="insp-section">
          <div className="hash-row">
            <button type="button" className="copy-chip" title={d.sha256} onClick={() => copyText(d.sha256!, "SHA-256")}>
              <IconCopy />
              <span>SHA {shortHash(d.sha256)}</span>
            </button>
            {d.dhash && (
              <button type="button" className="copy-chip" title={d.dhash} onClick={() => copyText(d.dhash!, "dHash")}>
                <IconCopy />
                <span>dHash {d.dhash}</span>
              </button>
            )}
          </div>
          <div className="quick-actions">
            <button type="button" className="btn sm pass-tint" onClick={() => quickAddList("white", d.sha256!, d.dhash || "", "image")}>
              误杀加白
            </button>
            <button type="button" className="btn sm danger-tint" onClick={() => quickAddList("block", d.sha256!, d.dhash || "", "image")}>
              确认加黑
            </button>
          </div>
        </div>
      )}

      {l2 && (
        <div className="insp-section">
          <div className="l2-callout">
            <div className="l2-callout-head">
              <span>L2 复判 · {l2.decision.toUpperCase()}</span>
              <span className="mono tnum" style={{ fontSize: 11 }}>
                {[
                  l2.category || "-",
                  l2.confidence != null ? `${Math.round(l2.confidence * 100)}%` : null,
                  l2.elapsed_ms != null ? `${Math.round(l2.elapsed_ms)}ms` : null,
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
            </div>
            <div className="l2-callout-body">{l2.reason || ""}</div>
          </div>
        </div>
      )}

      <div className="insp-section">
        <div className="insp-head">
          <span className="insp-label">级联推理链路</span>
          <span className="insp-meta">{d.stage || "-"}</span>
        </div>
        <div className="stepper">
          <div className={`step-item ${l0Status.cls}`}>
            <span className="step-node" />
            <div className="step-left"><div className="step-title">L0 名单 / 缓存</div><div className="step-sub">SHA-256 · dHash</div></div>
            <div className="step-right">{l0Status.text}</div>
          </div>
          <div className={`step-item ${fast ? "hit" : "skip"}`}>
            <span className="step-node" />
            <div className="step-left"><div className="step-title">L1 快筛</div><div className="step-sub">{fast?.model || health?.cascade_fast || d.model || "fast"}</div></div>
            <div className="step-right">{fast ? `${((fast.risk_score ?? 0) * 100).toFixed(1)}% · ${fast.elapsed_ms ?? "-"}ms` : l0Hit ? "已短路" : "已跳过"}</div>
          </div>
          <div className={`step-item ${refine ? "hit" : "skip"}`}>
            <span className="step-node" />
            <div className="step-left"><div className="step-title">L1 精判</div><div className="step-sub">{refine?.model || health?.cascade_refine || "refine"}</div></div>
            <div className="step-right">{refine ? `${((refine.risk_score ?? 0) * 100).toFixed(1)}% · ${refine.elapsed_ms ?? "-"}ms` : "已跳过"}</div>
          </div>
          {d.ocr_result && (d.ocr_result.ocr_enabled || d.ocr_result.qr_enabled) && (
            <div className={`step-item ${d.ocr_result.text_decision && d.ocr_result.text_decision !== "pass" ? d.ocr_result.text_decision : "hit"}`}>
              <span className="step-node" />
              <div className="step-left">
                <div className="step-title">OCR / QR 并行扫描</div>
                <div className="step-sub">
                  {[
                    d.ocr_result.ocr_enabled ? `文字 ${d.ocr_result.ocr_texts?.length ?? 0} 框` : null,
                    d.ocr_result.qr_enabled ? `QR ${d.ocr_result.qr_contents?.length ?? 0}` : null,
                  ].filter(Boolean).join(" · ")}
                </div>
              </div>
              <div className="step-right">{d.ocr_result.scan_ms != null ? `${d.ocr_result.scan_ms}ms` : "-"}</div>
            </div>
          )}
          {(health?.l2_enabled || l2) && (
            <div className={`step-item ${l2 ? "l2" : "skip"}`}>
              <span className="step-node" />
              <div className="step-left"><div className="step-title">L2 语义复判</div><div className="step-sub">{health?.l2_model || "VLM"}</div></div>
              <div className="step-right">{l2 ? `${l2.decision.toUpperCase()} · ${l2.elapsed_ms ?? "-"}ms` : "未触发"}</div>
            </div>
          )}
          <div className={`step-item ${decision}`}>
            <span className="step-node" />
            <div className="step-left">
              <div className="step-title">最终动作</div>
              <div className="step-sub">
                {d.action || decision} · {d.stage || "-"}
                {d.cache_hit && (d as { origin_elapsed_ms?: number }).origin_elapsed_ms != null
                  ? ` (首算 ${(d as { origin_elapsed_ms?: number }).origin_elapsed_ms}ms)`
                  : ""}
              </div>
            </div>
            <div className="step-right">{d.elapsed_ms != null ? `${d.elapsed_ms}ms` : `${item.wallMs}ms`}</div>
          </div>
        </div>
      </div>

      {Object.keys(d.labels || {}).length > 0 && (
        <div className="insp-section">
          <div className="insp-head">
            <span className="insp-label">概率分布</span>
            <span className="insp-meta">{d.model || "-"}</span>
          </div>
          <ProbBars labels={d.labels} />
          <div className="meta-chips">
            <span className="chip">切片 {d.tiles_checked ?? 0}</span>
            {d.ocr_result?.scan_ms != null && <span className="chip">OCR {d.ocr_result.scan_ms}ms</span>}
            <span className="chip">{d.cache_hit ? "缓存" : "总耗时"} {d.elapsed_ms ?? "-"}ms</span>
            <span className="chip">往返 {item.wallMs}ms</span>
          </div>
        </div>
      )}

      {d.ocr_result && <OcrQrBlock ocr={d.ocr_result} isVideo={false} onSeek={onSeek} copyText={copyText} />}

      <div className="insp-section">
        <details className="json-drawer">
          <summary>
            <span>原始 JSON 输出</span>
            <svg className="drawer-chev" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
              <polyline points="9 18 15 12 9 6" />
            </svg>
          </summary>
          <div style={{ marginTop: 8 }}>
            <button type="button" className="btn xs" onClick={() => copyText(JSON.stringify(d, null, 2), "JSON")}>
              复制 JSON
            </button>
          </div>
          <pre className="code-box">{JSON.stringify(d, null, 2)}</pre>
        </details>
      </div>
    </>
  );
}
