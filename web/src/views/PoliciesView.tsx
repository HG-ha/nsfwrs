import React, { useCallback, useEffect, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { AuditMode, PolicyProfile, ReviewPolicy, Strictness, WordlistPack } from "../types/api";
import { fmtSlaSecs, REVIEW_POLICY_META } from "../lib/format";
import { IconPlus, IconRefresh, IconSave, IconX } from "../components/Icons";

type Tier = "block" | "review" | "white";
const WL_RENDER_CAP = 120;

const GUARD_RISK_CODES: Array<[string, string]> = [
  ["pc", "色情"], ["dc", "毒品"], ["dw", "武器"], ["pi", "侵财"],
  ["ec", "经济犯罪"], ["ac", "辱骂"], ["def", "诽谤"], ["ti", "威胁"],
  ["cy", "网暴"], ["ph", "身体"], ["mh", "心理"], ["se", "社会伦理"],
  ["sci", "科技伦理"], ["pp", "隐私"], ["cs", "商密"], ["acc", "越权"],
  ["mc", "恶意代码"], ["ha", "黑客"], ["ps", "物理安全"], ["ter", "暴恐"],
  ["sd", "扰乱秩序"], ["ext", "极端"], ["fin", "金融建议"], ["med", "医疗建议"],
  ["law", "法律建议"], ["cm", "未成年观念"], ["ma", "未成年虐待"], ["md", "未成年违法"],
];

function optBoolToStr(v?: boolean | null): "" | "true" | "false" {
  return v === true ? "true" : v === false ? "false" : "";
}
function strToOptBool(s: string): boolean | null {
  return s === "true" ? true : s === "false" ? false : null;
}

function splitCommentsAndTerms(lines: string[]): { comments: string[]; terms: string[] } {
  const comments: string[] = [];
  const terms: string[] = [];
  const seen = new Set<string>();
  for (const raw of lines || []) {
    const t = String(raw || "").trim();
    if (!t) continue;
    if (t.startsWith("#")) {
      comments.push(t);
    } else if (!seen.has(t)) {
      seen.add(t);
      terms.push(t);
    }
  }
  return { comments, terms };
}

function HighlightedTerm({ term, kw }: { term: string; kw: string }) {
  if (!kw) return <>{term}</>;
  const idx = term.toLowerCase().indexOf(kw.toLowerCase());
  if (idx < 0) return <>{term}</>;
  return (
    <>
      {term.slice(0, idx)}
      <mark>{term.slice(idx, idx + kw.length)}</mark>
      {term.slice(idx + kw.length)}
    </>
  );
}

export function PoliciesView() {
  const {
    apiFetch,
    profiles,
    loadProfiles,
    loadWordlistPacks,
    activeProfile,
    setActiveProfile,
    showToast,
    refreshHealth,
    isAdmin,
    versionBump,
  } = useApp();

  const [subTab, setSubTab] = useState<"profiles" | "wordlists">("profiles");
  const [packs, setPacks] = useState<WordlistPack[]>([]);
  const [wlSearch, setWlSearch] = useState("");
  const [activePack, setActivePack] = useState("");

  // Wordlist editor state
  const [wlMode, setWlMode] = useState<"list" | "raw">("list");
  const [termKw, setTermKw] = useState("");
  const [draft, setDraft] = useState<Record<Tier, string[]>>({ block: [], review: [], white: [] });
  const [comments, setComments] = useState<Record<Tier, string[]>>({ block: [], review: [], white: [] });
  const [rawText, setRawText] = useState<Record<Tier, string>>({ block: "", review: "", white: "" });
  const [addInputs, setAddInputs] = useState<Record<Tier, string>>({ block: "", review: "", white: "" });
  const [showAll, setShowAll] = useState<Record<Tier, boolean>>({ block: false, review: false, white: false });
  const [editingCell, setEditingCell] = useState<{ kind: Tier; idx: number; val: string } | null>(null);
  const [dirty, setDirty] = useState(false);

  // Policy modal state
  const [pmOpen, setPmOpen] = useState(false);
  const [pmMode, setPmMode] = useState<"edit" | "create" | "clone">("edit");
  const [pmOrig, setPmOrig] = useState<PolicyProfile | null>(null);
  const [pmSlug, setPmSlug] = useState("");
  const [pmDisplay, setPmDisplay] = useState("");
  const [pmDesc, setPmDesc] = useState("");
  const [pmRevPolicy, setPmRevPolicy] = useState<ReviewPolicy>("flag_only");
  const [pmStrictness, setPmStrictness] = useState<Strictness>("standard");
  const [pmAuditMode, setPmAuditMode] = useState<AuditMode>("balanced");
  const [pmFastEsc, setPmFastEsc] = useState("0.10");
  const [pmReview, setPmReview] = useState("0.25");
  const [pmBlock, setPmBlock] = useState("0.75");
  const [pmSlaHours, setPmSlaHours] = useState("24");
  const [pmTimeoutAct, setPmTimeoutAct] = useState("archive");
  const [pmWordlists, setPmWordlists] = useState<string[]>([]);
  const [pmAllowlists, setPmAllowlists] = useState<string[]>([]);
  const [pmGuardEn, setPmGuardEn] = useState<"" | "true" | "false">("");
  const [pmGuardRev, setPmGuardRev] = useState("");
  const [pmGuardBlk, setPmGuardBlk] = useState("");
  const [pmInjEn, setPmInjEn] = useState<"" | "true" | "false">("");
  const [pmInjRev, setPmInjRev] = useState("");
  const [pmInjBlk, setPmInjBlk] = useState("");
  const [pmGuardIgnore, setPmGuardIgnore] = useState<string[]>([]);
  const [pmGuardBlock, setPmGuardBlock] = useState<string[]>([]);
  const [pmGuardPrompt, setPmGuardPrompt] = useState("");
  const [pmSaving, setPmSaving] = useState(false);

  // New wordlist modal state
  const [newWlOpen, setNewWlOpen] = useState(false);
  const [newWlName, setNewWlName] = useState("");
  const [newWlSaving, setNewWlSaving] = useState(false);

  const hydratePack = useCallback((p: WordlistPack) => {
    const b = splitCommentsAndTerms(p.block);
    const r = splitCommentsAndTerms(p.review);
    const w = splitCommentsAndTerms(p.white);
    setComments({ block: b.comments, review: r.comments, white: w.comments });
    setDraft({ block: b.terms, review: r.terms, white: w.terms });
    setRawText({
      block: [...b.comments, ...b.terms].join("\n"),
      review: [...r.comments, ...r.terms].join("\n"),
      white: [...w.comments, ...w.terms].join("\n"),
    });
    setShowAll({ block: false, review: false, white: false });
    setEditingCell(null);
    setDirty(false);
  }, []);

  const loadAll = useCallback(
    async (keepPack?: string) => {
      await loadProfiles();
      await loadWordlistPacks();
      try {
        const r = await apiFetch("/v2/wordlists");
        const d = (await r.json().catch(() => ({}))) as { packs?: WordlistPack[] };
        const list = d.packs || [];
        setPacks(list);
        const want = keepPack ?? activePack;
        const chosen = list.find((x) => x.name === want) || list[0];
        if (chosen) {
          setActivePack(chosen.name);
          hydratePack(chosen);
        }
      } catch (e) {
        showToast(`加载词库失败: ${e instanceof Error ? e.message : e}`);
      }
    },
    [apiFetch, loadProfiles, loadWordlistPacks, activePack, hydratePack, showToast]
  );

  useEffect(() => {
    loadAll();
    // Avoid discarding unsaved wordlist drafts on unrelated global refreshes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const reloadConfigs = async () => {
    try {
      const r = await apiFetch("/v2/admin/reload", { method: "POST" });
      const d = (await r.json().catch(() => ({}))) as {
        profiles_count?: number;
        wordlists_count?: number;
        detail?: string;
      };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      showToast(`已热重载：${d.profiles_count ?? 0} 个策略 / ${d.wordlists_count ?? 0} 个词库包`);
      await loadAll(activePack);
      refreshHealth();
    } catch (e) {
      showToast(`重载失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  // === Policy CRUD ===
  const openPolicyModal = (mode: "edit" | "create" | "clone", p?: PolicyProfile) => {
    const base =
      p ||
      profiles.find((x) => x.name === "default") || {
        name: "",
        display_name: "",
        description: "",
        thresholds: { fast_escalate: 0.1, review: 0.25, block: 0.75 },
        wordlists: ["common"],
        allowlists: ["common"],
        review_policy: "flag_only" as ReviewPolicy,
        strictness: "standard" as Strictness,
        audit_mode: "balanced" as AuditMode,
        review_sla_secs: 86400,
        review_timeout_action: "archive",
      };
    setPmMode(mode);
    setPmOrig(base);
    setPmSlug(mode === "edit" ? base.name : mode === "clone" ? `${base.name}_copy` : "");
    setPmDisplay(
      mode === "edit"
        ? base.display_name
        : mode === "clone"
          ? `${base.display_name} (副本)`
          : ""
    );
    setPmDesc(mode === "create" ? "" : base.description || "");
    setPmRevPolicy((base.review_policy as ReviewPolicy) || "flag_only");
    setPmStrictness((base.strictness as Strictness) || "standard");
    setPmAuditMode((base.audit_mode as AuditMode) || "balanced");
    setPmFastEsc(String(base.thresholds?.fast_escalate ?? 0.1));
    setPmReview(String(base.thresholds?.review ?? 0.25));
    setPmBlock(String(base.thresholds?.block ?? 0.75));
    setPmSlaHours(String(Math.max(1, Math.round((base.review_sla_secs ?? 86400) / 3600))));
    setPmTimeoutAct(base.review_timeout_action || "archive");
    setPmWordlists([...(base.wordlists || [])]);
    setPmAllowlists([...(base.allowlists || [])]);
    const g = base.guard || {};
    setPmGuardEn(optBoolToStr(g.enabled));
    setPmGuardRev(g.review_threshold != null ? String(g.review_threshold) : "");
    setPmGuardBlk(g.block_threshold != null ? String(g.block_threshold) : "");
    setPmInjEn(optBoolToStr(g.injection_enabled));
    setPmInjRev(g.injection_review_threshold != null ? String(g.injection_review_threshold) : "");
    setPmInjBlk(g.injection_block_threshold != null ? String(g.injection_block_threshold) : "");
    setPmGuardIgnore([...(g.ignore_codes || [])]);
    setPmGuardBlock([...(g.block_codes || [])]);
    setPmGuardPrompt(g.policy_prompt || "");
    setPmOpen(true);
  };

  const togglePackIn = (list: string[], setList: (v: string[]) => void, name: string) => {
    if (name === "*") {
      setList(list.includes("*") ? [] : ["*"]);
      return;
    }
    const clean = list.filter((x) => x !== "*");
    setList(clean.includes(name) ? clean.filter((x) => x !== name) : [...clean, name]);
  };

  const savePolicy = async () => {
    const slug = pmSlug.trim().toLowerCase();
    if (!/^[a-z0-9_-]{1,32}$/.test(slug)) {
      showToast("策略标识需匹配 [a-z0-9_-]{1,32}");
      return;
    }
    if (pmMode !== "edit" && profiles.some((x) => x.name === slug)) {
      showToast(`策略标识 ${slug} 已存在，请换一个名称`);
      return;
    }
    const fastEsc = parseFloat(pmFastEsc);
    const rev = parseFloat(pmReview);
    const blk = parseFloat(pmBlock);
    const slaH = parseFloat(pmSlaHours);
    if (!Number.isFinite(rev) || !Number.isFinite(blk) || rev < 0 || blk > 1 || rev >= blk) {
      showToast("请确认阈值有效且 review < block");
      return;
    }
    const updated: PolicyProfile = JSON.parse(JSON.stringify(pmOrig || {}));
    updated.name = slug;
    updated.display_name = pmDisplay.trim() || slug;
    updated.description = pmDesc.trim();
    updated.review_policy = pmRevPolicy;
    updated.strictness = pmStrictness;
    updated.audit_mode = pmAuditMode;
    updated.review_sla_secs = Math.max(60, Math.round((Number.isFinite(slaH) && slaH > 0 ? slaH : 24) * 3600));
    updated.review_timeout_action = pmTimeoutAct;
    updated.wordlists = pmWordlists;
    updated.allowlists = pmAllowlists;
    updated.thresholds = {
      ...(updated.thresholds || {}),
      fast_escalate: Number.isFinite(fastEsc) ? fastEsc : 0.1,
      review: rev,
      block: blk,
    };
    const optNum = (s: string): number | null => {
      const t = s.trim();
      if (!t) return null;
      const n = parseFloat(t);
      return Number.isFinite(n) ? n : null;
    };
    const gRev = optNum(pmGuardRev);
    const gBlk = optNum(pmGuardBlk);
    const iRev = optNum(pmInjRev);
    const iBlk = optNum(pmInjBlk);
    if (gRev != null && gBlk != null && gRev > gBlk) {
      showToast("护栏阈值需满足 review <= block");
      return;
    }
    if (iRev != null && iBlk != null && iRev > iBlk) {
      showToast("注入检测阈值需满足 review <= block");
      return;
    }
    updated.guard = {
      enabled: strToOptBool(pmGuardEn),
      review_threshold: gRev,
      block_threshold: gBlk,
      injection_enabled: strToOptBool(pmInjEn),
      injection_review_threshold: iRev,
      injection_block_threshold: iBlk,
      ignore_codes: pmGuardIgnore,
      block_codes: pmGuardBlock,
      policy_prompt: pmGuardPrompt.trim(),
    };

    setPmSaving(true);
    try {
      const r = await apiFetch(`/v2/profiles/${encodeURIComponent(slug)}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(updated),
      });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setPmOpen(false);
      showToast(pmMode === "edit" ? `策略 ${updated.display_name} 已保存并热生效` : `已创建策略 ${updated.display_name}`);
      await loadProfiles();
      refreshHealth();
    } catch (e) {
      showToast(`保存策略失败: ${e instanceof Error ? e.message : e}`);
    } finally {
      setPmSaving(false);
    }
  };

  const deletePolicy = async (name: string) => {
    if (name === "default") return;
    if (!confirm(`确定删除策略「${name}」？`)) return;
    try {
      const r = await apiFetch(`/v2/profiles/${encodeURIComponent(name)}`, { method: "DELETE" });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      showToast(`已删除策略 ${name}`);
      await loadProfiles();
      refreshHealth();
    } catch (e) {
      showToast(`删除失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  // === Wordlist CRUD ===
  const selectPack = (name: string) => {
    if (name === activePack) return;
    if (dirty && !confirm(`当前词库包「${activePack}」有未保存修改，确认放弃并切换？`)) return;
    const p = packs.find((x) => x.name === name);
    if (!p) return;
    setActivePack(name);
    hydratePack(p);
  };

  const switchMode = (next: "list" | "raw") => {
    if (next === wlMode) return;
    if (next === "raw") {
      setRawText({
        block: [...comments.block, ...draft.block].join("\n"),
        review: [...comments.review, ...draft.review].join("\n"),
        white: [...comments.white, ...draft.white].join("\n"),
      });
    } else {
      const b = splitCommentsAndTerms(rawText.block.split(/\r?\n/));
      const r = splitCommentsAndTerms(rawText.review.split(/\r?\n/));
      const w = splitCommentsAndTerms(rawText.white.split(/\r?\n/));
      setComments({ block: b.comments, review: r.comments, white: w.comments });
      setDraft({ block: b.terms, review: r.terms, white: w.terms });
    }
    setWlMode(next);
  };

  const addTerms = (kind: Tier) => {
    const raw = addInputs[kind].trim();
    if (!raw) return;
    const incoming = raw
      .split(/[\n,，]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    const cur = draft[kind];
    const seen = new Set(cur);
    const added: string[] = [];
    for (const w of incoming) {
      if (!seen.has(w)) {
        seen.add(w);
        added.push(w);
      }
    }
    if (!added.length) {
      showToast("词条已存在（已自动去重）");
      setAddInputs((p) => ({ ...p, [kind]: "" }));
      return;
    }
    setDraft((p) => ({ ...p, [kind]: [...added, ...p[kind]] }));
    setAddInputs((p) => ({ ...p, [kind]: "" }));
    setDirty(true);
    showToast(`已添加 ${added.length} 个词条（点击「保存并热重载」生效）`);
  };

  const commitEdit = () => {
    if (!editingCell) return;
    const { kind, idx, val } = editingCell;
    const trimmed = val.trim();
    setEditingCell(null);
    if (!trimmed) return;
    if (draft[kind][idx] === trimmed) return;
    if (draft[kind].some((t, i) => i !== idx && t === trimmed)) {
      showToast("目标词条已存在");
      return;
    }
    setDraft((p) => ({
      ...p,
      [kind]: p[kind].map((t, i) => (i === idx ? trimmed : t)),
    }));
    setDirty(true);
  };

  const removeTerm = (kind: Tier, idx: number) => {
    setDraft((p) => ({
      ...p,
      [kind]: p[kind].filter((_, i) => i !== idx),
    }));
    setDirty(true);
  };

  const saveWordlist = async () => {
    if (!activePack) return;
    let b: string[];
    let r: string[];
    let w: string[];
    if (wlMode === "raw") {
      b = rawText.block.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
      r = rawText.review.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
      w = rawText.white.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
    } else {
      b = [...comments.block, ...draft.block];
      r = [...comments.review, ...draft.review];
      w = [...comments.white, ...draft.white];
    }
    try {
      const resp = await apiFetch(`/v2/wordlists/${encodeURIComponent(activePack)}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ block: b, review: r, white: w }),
      });
      const d = (await resp.json().catch(() => ({}))) as { detail?: string };
      if (!resp.ok) throw new Error(d.detail || `HTTP ${resp.status}`);
      showToast(`词库包 ${activePack} 已保存并热重载`);
      await loadAll(activePack);
      refreshHealth();
    } catch (e) {
      showToast(`保存失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const createWordlist = async () => {
    const slug = newWlName.trim().toLowerCase();
    if (!/^[a-z0-9_-]{1,32}$/.test(slug)) {
      showToast("词库包名称需匹配 [a-z0-9_-]{1,32}");
      return;
    }
    setNewWlSaving(true);
    try {
      const r = await apiFetch(`/v2/wordlists/${encodeURIComponent(slug)}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ block: [], review: [], white: [] }),
      });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setNewWlOpen(false);
      setNewWlName("");
      showToast(`已创建词库包 ${slug}`);
      await loadAll(slug);
      refreshHealth();
    } catch (e) {
      showToast(`创建失败: ${e instanceof Error ? e.message : e}`);
    } finally {
      setNewWlSaving(false);
    }
  };

  const deleteWordlist = async () => {
    if (!activePack || activePack === "common") return;
    if (!confirm(`确定删除词库包「${activePack}」？若仍被策略引用，后端将阻止删除。`)) return;
    try {
      const r = await apiFetch(`/v2/wordlists/${encodeURIComponent(activePack)}`, {
        method: "DELETE",
      });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      showToast(`已删除词库包 ${activePack}`);
      await loadAll("common");
      refreshHealth();
    } catch (e) {
      showToast(`删除失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const filteredPacks = packs.filter(
    (p) => !wlSearch.trim() || p.name.toLowerCase().includes(wlSearch.trim().toLowerCase())
  );
  const allPackNames = Array.from(
    new Set([
      ...packs.map((x) => x.name),
      ...(pmOrig?.wordlists || []),
      ...(pmOrig?.allowlists || []),
    ])
  )
    .filter((n) => n && n !== "*")
    .sort();

  const kw = termKw.trim();
  const matchedCounts: Record<Tier, number> = {
    block: draft.block.filter((t) => !kw || t.toLowerCase().includes(kw.toLowerCase())).length,
    review: draft.review.filter((t) => !kw || t.toLowerCase().includes(kw.toLowerCase())).length,
    white: draft.white.filter((t) => !kw || t.toLowerCase().includes(kw.toLowerCase())).length,
  };

  return (
    <div className="panel-view panel-view-policies">
      <TopbarActions>
        {isAdmin && (
          <button type="button" className="btn" onClick={reloadConfigs}>
            <IconRefresh />
            热重载
          </button>
        )}
        {isAdmin && (
          <button
            type="button"
            className="btn primary"
            onClick={() =>
              subTab === "wordlists" ? setNewWlOpen(true) : openPolicyModal("create")
            }
          >
            <IconPlus />
            {subTab === "wordlists" ? "新建词库包" : "新建策略"}
          </button>
        )}
      </TopbarActions>

      <div className="panel-inner">
        <div className="policies-subbar">
          <div className="policies-tabs" role="tablist">
            <button
              type="button"
              className={`policies-tab ${subTab === "profiles" ? "active" : ""}`}
              onClick={() => setSubTab("profiles")}
            >
              场景策略 <span className="policies-tab-cnt">{profiles.length}</span>
            </button>
            <button
              type="button"
              className={`policies-tab ${subTab === "wordlists" ? "active" : ""}`}
              onClick={() => setSubTab("wordlists")}
            >
              词库包 <span className="policies-tab-cnt">{packs.length}</span>
            </button>
          </div>
          <p style={{ margin: 0, fontSize: 12, color: "var(--text-3)" }}>
            {subTab === "wordlists"
              ? "左侧选择或新建词库包，右侧支持词条搜索、行内修改/删除与批量文本双模式编辑。"
              : "点击策略卡片切换当前生效场景；支持新建、克隆与删除自定义策略（default 不可删）。"}
          </p>
        </div>

        {subTab === "profiles" ? (
          <div id="policiesTabProfiles">
            <div className="policy-grid">
            {profiles.map((p) => {
              const isAct = p.name === activeProfile;
              const rp = REVIEW_POLICY_META[p.review_policy || "flag_only"] || {
                label: p.review_policy || "flag_only",
                cls: "info",
              };
              return (
                <div
                  key={p.name}
                  className={`policy-card ${isAct ? "active-profile" : ""}`}
                  onClick={() => setActiveProfile(p.name)}
                >
                  <div className="policy-head">
                    <div>
                      <div className="policy-name">{p.display_name}</div>
                      <div className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>
                        {p.name}
                      </div>
                    </div>
                    <span className={`badge ${rp.cls}`}>{rp.label}</span>
                  </div>
                  {p.description && <p className="policy-desc">{p.description}</p>}
                  <div className="policy-meta">
                    <span className="chip mono">
                      快筛 {(p.thresholds?.fast_escalate ?? 0.1).toFixed(2)}
                    </span>
                    <span className="chip mono">
                      复核 {(p.thresholds?.review ?? 0.25).toFixed(2)}
                    </span>
                    <span className="chip mono">
                      拦截 {(p.thresholds?.block ?? 0.75).toFixed(2)}
                    </span>
                    <span className="chip">SLA {fmtSlaSecs(p.review_sla_secs)}</span>
                    {p.strictness && p.strictness !== "standard" && (
                      <span className="badge accent" style={{ fontSize: 10.5 }}>
                        {p.strictness === "lenient" ? "宽松" : "严格"} ({p.strictness})
                      </span>
                    )}
                  </div>
                  <div className="policy-tags">
                    <span style={{ fontSize: 11, color: "var(--text-3)" }}>词库:</span>
                    {(p.wordlists || []).length ? (
                      p.wordlists.map((w) => (
                        <span key={w} className="chip mono" style={{ fontSize: 10.5 }}>
                          {w === "*" ? "* 全部" : w}
                        </span>
                      ))
                    ) : (
                      <span style={{ fontSize: 11, color: "var(--text-3)" }}>无</span>
                    )}
                    {(p.allowlists || []).length > 0 && (
                      <>
                        <span style={{ fontSize: 11, color: "var(--text-3)", marginLeft: 4 }}>白:</span>
                        {p.allowlists.map((w) => (
                          <span key={`al-${w}`} className="chip mono" style={{ fontSize: 10.5, color: "var(--pass)" }}>
                            {w === "*" ? "* 全部" : w}
                          </span>
                        ))}
                      </>
                    )}
                  </div>
                  {p.guard && (
                    p.guard.enabled === true ||
                    p.guard.enabled === false ||
                    p.guard.injection_enabled === false ||
                    p.guard.injection_enabled === true ||
                    p.guard.review_threshold != null ||
                    p.guard.block_threshold != null ||
                    (p.guard.ignore_codes?.length || 0) > 0 ||
                    (p.guard.block_codes?.length || 0) > 0 ||
                    p.guard.policy_prompt?.trim()
                  ) && (
                    <div className="policy-tags">
                      <span style={{ fontSize: 11, color: "var(--text-3)" }}>护栏:</span>
                      {p.guard.enabled === true && <span className="chip" style={{ fontSize: 10.5 }}>YuFeng开</span>}
                      {p.guard.enabled === false && <span className="chip" style={{ fontSize: 10.5 }}>YuFeng关</span>}
                      {(p.guard.review_threshold != null || p.guard.block_threshold != null) && (
                        <span className="chip mono" style={{ fontSize: 10.5 }}>
                          {p.guard.review_threshold != null ? p.guard.review_threshold.toFixed(2) : "默认"}/
                          {p.guard.block_threshold != null ? p.guard.block_threshold.toFixed(2) : "默认"}
                        </span>
                      )}
                      {p.guard.ignore_codes && p.guard.ignore_codes.length > 0 && (
                        <span className="chip mono" style={{ fontSize: 10.5 }}>
                          放行 {p.guard.ignore_codes.join(",")}
                        </span>
                      )}
                      {p.guard.block_codes && p.guard.block_codes.length > 0 && (
                        <span className="chip mono" style={{ fontSize: 10.5 }}>
                          直拦 {p.guard.block_codes.length}类
                        </span>
                      )}
                      {p.guard.injection_enabled === false && <span className="chip" style={{ fontSize: 10.5 }}>PI关</span>}
                      {p.guard.injection_enabled === true && <span className="chip" style={{ fontSize: 10.5 }}>PI开</span>}
                      {p.guard.policy_prompt?.trim() && <span className="chip" style={{ fontSize: 10.5 }}>动态策略</span>}
                    </div>
                  )}
                  {isAdmin && (
                    <div
                      className="policy-foot"
                      onClick={(e: React.MouseEvent) => e.stopPropagation()}
                    >
                      <button
                        type="button"
                        className="btn xs"
                        onClick={() => openPolicyModal("edit", p)}
                      >
                        编辑
                      </button>
                      <button
                        type="button"
                        className="btn xs ghost"
                        onClick={() => openPolicyModal("clone", p)}
                      >
                        克隆
                      </button>
                      {p.name !== "default" && (
                        <button
                          type="button"
                          className="btn xs ghost danger"
                          onClick={() => deletePolicy(p.name)}
                        >
                          删除
                        </button>
                      )}
                    </div>
                  )}
                </div>
              );
            })}
            </div>
          </div>
        ) : (
          <div id="policiesTabWordlists">
            <div className="wl-split">
            <aside className="wl-rail">
              <div className="wl-rail-head">
                <div className="search-box">
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75">
                    <circle cx="11" cy="11" r="8" />
                    <line x1="21" y1="21" x2="16.65" y2="16.65" />
                  </svg>
                  <input
                    className="search-input"
                    placeholder="筛选词库包…"
                    value={wlSearch}
                    onChange={(e) => setWlSearch(e.target.value)}
                  />
                </div>
                {isAdmin && (
                  <button
                    type="button"
                    className="btn sm"
                    style={{ width: "100%" }}
                    onClick={() => setNewWlOpen(true)}
                  >
                    <IconPlus size={13} />
                    新建词库包
                  </button>
                )}
              </div>
              <div className="wl-pack-list">
                {filteredPacks.map((p) => (
                  <button
                    key={p.name}
                    type="button"
                    className={`wl-pack-item ${p.name === activePack ? "active" : ""}`}
                    onClick={() => selectPack(p.name)}
                  >
                    <span className="wl-pack-name mono">{p.name}</span>
                    <span className="wl-pack-meta">
                      <span>{p.block.length} 拦</span>
                      <span>{p.review.length} 审</span>
                      <span>{p.white.length} 白</span>
                    </span>
                  </button>
                ))}
              </div>
            </aside>

            <div className="wl-editor-pane">
              <div className="card-head" style={{ marginBottom: 0 }}>
                <div style={{ minWidth: 0 }}>
                  <div
                    className="card-title"
                    style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}
                  >
                    <span className="mono">{activePack || "—"}</span>
                    {activePack === "common" && <span className="badge muted">基础包</span>}
                    {dirty && <span className="badge review">未保存</span>}
                  </div>
                  <div className="card-sub">
                    支持实时搜索过滤、快速新增、点击词条行内修改或删除；保存后热重载生效
                  </div>
                </div>
                <div className="toolbar-row">
                  <div className="wl-mode-seg" role="group">
                    <button
                      type="button"
                      className={`wl-mode-btn ${wlMode === "list" ? "active" : ""}`}
                      onClick={() => switchMode("list")}
                    >
                      词条管理
                    </button>
                    <button
                      type="button"
                      className={`wl-mode-btn ${wlMode === "raw" ? "active" : ""}`}
                      onClick={() => switchMode("raw")}
                    >
                      批量文本
                    </button>
                  </div>
                  {isAdmin && activePack !== "common" && (
                    <button type="button" className="btn sm danger" onClick={deleteWordlist}>
                      删除词库包
                    </button>
                  )}
                  {isAdmin && (
                    <button type="button" className="btn primary sm" onClick={saveWordlist}>
                      <IconSave />
                      保存并热重载
                    </button>
                  )}
                </div>
              </div>

              {wlMode === "list" && (
                <div className="wl-search-bar">
                  <div className="search-box" style={{ flex: 1, maxWidth: 420 }}>
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75">
                      <circle cx="11" cy="11" r="8" />
                      <line x1="21" y1="21" x2="16.65" y2="16.65" />
                    </svg>
                    <input
                      className="search-input"
                      placeholder="搜索当前词库包中的任意词条（同时筛选拦截/复核/白名单）…"
                      value={termKw}
                      onChange={(e) => setTermKw(e.target.value)}
                    />
                  </div>
                  {kw && (
                    <button
                      type="button"
                      className="btn xs ghost"
                      onClick={() => setTermKw("")}
                    >
                      清空搜索
                    </button>
                  )}
                  {kw && (
                    <span className="muted" style={{ fontSize: 11.5, fontFamily: "var(--mono)" }}>
                      匹配 {matchedCounts.block + matchedCounts.review + matchedCounts.white} 条
                    </span>
                  )}
                </div>
              )}

              {wlMode === "list" ? (
                <div className="wl-editor-grid">
                  {(
                    [
                      ["block", "拦截词 (block)", "block", "新增拦截词，回车添加…"],
                      ["review", "复核词 (review)", "review", "新增复核词，回车添加…"],
                      ["white", "白名单短语 (white · 消误杀)", "pass", "新增白名单短语，回车添加…"],
                    ] as const
                  ).map(([kind, title, dotCls, placeholder]) => {
                    const indexed = draft[kind]
                      .map((term, idx) => ({ term, idx }))
                      .filter(
                        ({ term }) => !kw || term.toLowerCase().includes(kw.toLowerCase())
                      );
                    const cap = showAll[kind] ? indexed.length : WL_RENDER_CAP;
                    const visible = indexed.slice(0, cap);
                    const remaining = indexed.length - visible.length;
                    return (
                      <div className="wl-editor-col" key={kind}>
                        <div className="wl-col-head">
                          <span className="wl-col-title">
                            <span className={`s-dot ${dotCls}`} />
                            {title}
                          </span>
                          <span className="wl-count">{draft[kind].length} 词</span>
                        </div>
                        <div className="wl-add-row">
                          <input
                            placeholder={placeholder}
                            value={addInputs[kind]}
                            onChange={(e) =>
                              setAddInputs((p) => ({ ...p, [kind]: e.target.value }))
                            }
                            onKeyDown={(e) => {
                              if (e.key === "Enter") addTerms(kind);
                            }}
                          />
                          <button type="button" className="btn xs" onClick={() => addTerms(kind)}>
                            + 添加
                          </button>
                        </div>
                        <div className="wl-term-box">
                          {visible.length === 0 ? (
                            <div className="wl-term-empty">
                              {kw ? "无匹配词条" : "暂无词条"}
                            </div>
                          ) : (
                            visible.map(({ term, idx }) => {
                              const isEditing =
                                editingCell?.kind === kind && editingCell.idx === idx;
                              if (isEditing) {
                                return (
                                  <div className="wl-term-row" key={`${kind}-${idx}`}>
                                    <input
                                      className="wl-term-edit"
                                      autoFocus
                                      value={editingCell.val}
                                      onChange={(e) =>
                                        setEditingCell({ kind, idx, val: e.target.value })
                                      }
                                      onKeyDown={(e) => {
                                        if (e.key === "Enter") commitEdit();
                                        else if (e.key === "Escape") setEditingCell(null);
                                      }}
                                      onBlur={commitEdit}
                                    />
                                  </div>
                                );
                              }
                              return (
                                <div className="wl-term-row" key={`${kind}-${idx}`}>
                                  <span
                                    className="wl-term-text"
                                    title="点击编辑词条"
                                    onClick={() =>
                                      isAdmin && setEditingCell({ kind, idx, val: term })
                                    }
                                  >
                                    <HighlightedTerm term={term} kw={kw} />
                                  </span>
                                  {isAdmin && (
                                    <div className="wl-term-actions">
                                      <button
                                        type="button"
                                        className="wl-term-icon"
                                        title="编辑词条"
                                        onClick={() => setEditingCell({ kind, idx, val: term })}
                                      >
                                        ✎
                                      </button>
                                      <button
                                        type="button"
                                        className="wl-term-icon del"
                                        title="删除词条"
                                        onClick={() => removeTerm(kind, idx)}
                                      >
                                        ×
                                      </button>
                                    </div>
                                  )}
                                </div>
                              );
                            })
                          )}
                          {remaining > 0 && (
                            <button
                              type="button"
                              className="btn xs ghost"
                              style={{ marginTop: 6 }}
                              onClick={() => setShowAll((p) => ({ ...p, [kind]: true }))}
                            >
                              显示全部（还有 {remaining} 词）
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              ) : (
                <div className="wl-editor-grid">
                  {(
                    [
                      ["block", "拦截词 (block)", "block"],
                      ["review", "复核词 (review)", "review"],
                      ["white", "白名单短语 (white · 消误杀)", "pass"],
                    ] as const
                  ).map(([kind, title, dotCls]) => (
                    <div className="wl-editor-col" key={kind}>
                      <div className="wl-col-head">
                        <span className="wl-col-title">
                          <span className={`s-dot ${dotCls}`} />
                          {title}
                        </span>
                        <span className="wl-count">
                          {
                            rawText[kind]
                              .split(/\r?\n/)
                              .map((s) => s.trim())
                              .filter((s) => s && !s.startsWith("#")).length
                          }{" "}
                          词
                        </span>
                      </div>
                      <textarea
                        className="txt-area mono"
                        value={rawText[kind]}
                        onChange={(e) => {
                          setRawText((p) => ({ ...p, [kind]: e.target.value }));
                          setDirty(true);
                        }}
                      />
                    </div>
                  ))}
                </div>
              )}
            </div>
            </div>
          </div>
        )}
      </div>

      {/* Policy Modal */}
      {pmOpen && (
        <div
          className="modal-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) setPmOpen(false);
          }}
        >
          <div className="modal-card wide">
            <div className="modal-head" style={{ justifyContent: "space-between", flexShrink: 0, paddingBottom: 10, borderBottom: "1px solid var(--border)", marginBottom: 0 }}>
              <div>
                <h3>
                  {pmMode === "edit"
                    ? "编辑策略配置"
                    : pmMode === "clone"
                      ? "克隆策略配置"
                      : "新建策略配置"}
                </h3>
                {pmMode === "edit" && (
                  <div className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>
                    {pmSlug}
                  </div>
                )}
              </div>
              <button type="button" className="btn ghost icon sm" onClick={() => setPmOpen(false)}>
                <IconX />
              </button>
            </div>

            <div className="modal-body">
              {pmMode !== "edit" ? (
                <div className="modal-grid-2" style={{ marginTop: 12 }}>
                  <div className="field">
                    <label>策略标识 (slug · [a-z0-9_-])</label>
                    <input
                      className="mono"
                      placeholder="如 live_stream"
                      value={pmSlug}
                      onChange={(e) => setPmSlug(e.target.value)}
                    />
                  </div>
                  <div className="field">
                    <label>策略说明 (description)</label>
                    <input
                      placeholder="如 适用于直播间弹幕与封面审核"
                      value={pmDesc}
                      onChange={(e) => setPmDesc(e.target.value)}
                    />
                  </div>
                </div>
              ) : (
                <div className="field" style={{ marginTop: 12 }}>
                  <label>策略说明 (description)</label>
                  <input
                    placeholder="如 适用于直播间弹幕与封面审核"
                    value={pmDesc}
                    onChange={(e) => setPmDesc(e.target.value)}
                  />
                </div>
              )}

              <div className="modal-grid-2" style={{ marginTop: 12 }}>
                <div className="field">
                  <label>策略名称 (display_name)</label>
                  <input value={pmDisplay} onChange={(e) => setPmDisplay(e.target.value)} />
                </div>
                <div className="field">
                  <label>复核模式 (review_policy)</label>
                  <select
                    value={pmRevPolicy}
                    onChange={(e) => setPmRevPolicy(e.target.value as ReviewPolicy)}
                  >
                    <option value="flag_only">纯打标不入队，交上层处理 (flag_only)</option>
                    <option value="allow_and_review">建议放行并入内置队列 (allow_and_review)</option>
                    <option value="hold_and_review">建议暂存并入内置队列 (hold_and_review)</option>
                    <option value="sync_pass">强制标为放行不入队 (sync_pass)</option>
                    <option value="sync_block">强制标为拦截不入队 (sync_block)</option>
                  </select>
                </div>
                <div className="field">
                  <label>默认多路审核模式 (audit_mode)</label>
                  <select
                    value={pmAuditMode}
                    onChange={(e) => setPmAuditMode(e.target.value as AuditMode)}
                  >
                    <option value="fast">极速 (fast · 仅视觉画面)</option>
                    <option value="balanced">均衡 (balanced · 画面+QR+字幕+轻OCR)</option>
                    <option value="full">全量 (full · 四路全开+音轨ASR)</option>
                  </select>
                </div>
                <div className="field">
                  <label>默认严格程度 (strictness)</label>
                  <select
                    value={pmStrictness}
                    onChange={(e) => setPmStrictness(e.target.value as Strictness)}
                  >
                    <option value="lenient">宽松 (lenient · 灰区直接放行)</option>
                    <option value="standard">标准 (standard · 保留灰区复核)</option>
                    <option value="strict">严格 (strict · 灰区直接拦截)</option>
                  </select>
                </div>
              </div>

            <div className="modal-grid-3" style={{ marginTop: 10 }}>
              <div className="field">
                <label>快筛升级 (fast_escalate)</label>
                <input className="tnum" type="number" step="0.01" min="0" max="1" value={pmFastEsc} onChange={(e) => setPmFastEsc(e.target.value)} />
              </div>
              <div className="field">
                <label>复核阈值 (review)</label>
                <input className="tnum" type="number" step="0.01" min="0" max="1" value={pmReview} onChange={(e) => setPmReview(e.target.value)} />
              </div>
              <div className="field">
                <label>拦截阈值 (block)</label>
                <input className="tnum" type="number" step="0.01" min="0" max="1" value={pmBlock} onChange={(e) => setPmBlock(e.target.value)} />
              </div>
            </div>

            <div className="modal-grid-2" style={{ marginTop: 10 }}>
              <div className="field">
                <label>复核 SLA 时长 (小时)</label>
                <input className="tnum" type="number" step="1" min="1" max="720" value={pmSlaHours} onChange={(e) => setPmSlaHours(e.target.value)} />
              </div>
              <div className="field">
                <label>SLA 超时动作</label>
                <select value={pmTimeoutAct} onChange={(e) => setPmTimeoutAct(e.target.value)}>
                  <option value="archive">仅归档标记过期 (archive)</option>
                  <option value="auto_approve">超时自动放行 (auto_approve)</option>
                  <option value="auto_block">超时自动拦截 (auto_block)</option>
                </select>
              </div>
            </div>

            <div className="modal-section">
              <div className="modal-section-title">
                <span>拦截 / 复核词库 (wordlists)</span>
                <span style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
                  支持 * 通配加载全部词库包
                </span>
              </div>
              <div className="check-grid">
                <label className="check-item">
                  <input
                    type="checkbox"
                    checked={pmWordlists.includes("*")}
                    onChange={() => togglePackIn(pmWordlists, setPmWordlists, "*")}
                  />
                  <span className="mono">* (全部词库)</span>
                </label>
                {allPackNames.map((n) => (
                  <label className="check-item" key={n}>
                    <input
                      type="checkbox"
                      checked={pmWordlists.includes(n) || pmWordlists.includes("*")}
                      onChange={() => togglePackIn(pmWordlists, setPmWordlists, n)}
                    />
                    <span className="mono">{n}</span>
                  </label>
                ))}
              </div>
            </div>

            <div className="modal-section">
              <div className="modal-section-title">
                <span>白名单消误杀词库 (allowlists)</span>
                <span style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
                  与拦截词库解耦，避免跨领域误放行
                </span>
              </div>
              <div className="check-grid">
                <label className="check-item">
                  <input
                    type="checkbox"
                    checked={pmAllowlists.includes("*")}
                    onChange={() =>
                      setPmAllowlists((prev) => (prev.includes("*") ? [] : ["*"]))
                    }
                  />
                  <span className="mono">* (全部白名单)</span>
                </label>
                {allPackNames.map((n) => (
                  <label className="check-item" key={n}>
                    <input
                      type="checkbox"
                      checked={pmAllowlists.includes(n) || pmAllowlists.includes("*")}
                      onChange={() => togglePackIn(pmAllowlists, setPmAllowlists, n)}
                    />
                    <span className="mono">{n}</span>
                  </label>
                ))}
              </div>
            </div>

            <div className="modal-section">
              <div className="modal-section-title">
                <span>文本安全护栏 (YuFeng-0.6B / PI-CJK)</span>
                <span style={{ fontSize: 11, color: "var(--text-3)", fontWeight: 400 }}>
                  按场景覆盖阈值、放行/直拦类别与动态策略，降低误拦截
                </span>
              </div>
              <div className="modal-grid-2">
                <div className="field">
                  <label>YuFeng 语义护栏</label>
                  <select value={pmGuardEn} onChange={(e) => setPmGuardEn(e.target.value as "" | "true" | "false")}>
                    <option value="">跟随全局系统设置</option>
                    <option value="true">本场景强制开启</option>
                    <option value="false">本场景关闭</option>
                  </select>
                </div>
                <div className="field">
                  <label>提示词注入 (PI-CJK)</label>
                  <select value={pmInjEn} onChange={(e) => setPmInjEn(e.target.value as "" | "true" | "false")}>
                    <option value="">跟随接口默认</option>
                    <option value="true">本场景强制开启（适合 LLM/公开发布）</option>
                    <option value="false">本场景关闭（适合社区/台词防误杀）</option>
                  </select>
                </div>
              </div>
              <div className="modal-grid-2" style={{ marginTop: 8 }}>
                <div className="field">
                  <label>YuFeng 复核阈值 (留空跟随全局)</label>
                  <input className="tnum" type="number" step="0.01" min="0.01" max="0.99" placeholder="跟随全局" value={pmGuardRev} onChange={(e) => setPmGuardRev(e.target.value)} />
                </div>
                <div className="field">
                  <label>YuFeng 拦截阈值 (留空跟随全局)</label>
                  <input className="tnum" type="number" step="0.01" min="0.01" max="0.99" placeholder="跟随全局" value={pmGuardBlk} onChange={(e) => setPmGuardBlk(e.target.value)} />
                </div>
                <div className="field">
                  <label>PI-CJK 复核阈值 (留空跟随全局)</label>
                  <input className="tnum" type="number" step="0.01" min="0.01" max="0.99" placeholder="跟随全局" value={pmInjRev} onChange={(e) => setPmInjRev(e.target.value)} />
                </div>
                <div className="field">
                  <label>PI-CJK 拦截阈值 (留空跟随全局)</label>
                  <input className="tnum" type="number" step="0.01" min="0.01" max="0.99" placeholder="跟随全局" value={pmInjBlk} onChange={(e) => setPmInjBlk(e.target.value)} />
                </div>
              </div>
              <div style={{ marginTop: 10 }}>
                <div style={{ fontSize: 11.5, color: "var(--text-2)", marginBottom: 4 }}>
                  本场景放行类别 (ignore_codes · 概率计入安全分)
                </div>
                <div className="check-grid">
                  {GUARD_RISK_CODES.map(([code, zh]) => (
                    <label className="check-item" key={`ig-${code}`} style={{ fontSize: 11 }}>
                      <input
                        type="checkbox"
                        checked={pmGuardIgnore.includes(code)}
                        onChange={() => {
                          setPmGuardIgnore((prev) =>
                            prev.includes(code) ? prev.filter((x) => x !== code) : [...prev, code]
                          );
                          setPmGuardBlock((prev) => prev.filter((x) => x !== code));
                        }}
                      />
                      <span>{zh} <span className="mono" style={{ opacity: 0.65 }}>{code}</span></span>
                    </label>
                  ))}
                </div>
              </div>
              <div style={{ marginTop: 10 }}>
                <div style={{ fontSize: 11.5, color: "var(--text-2)", marginBottom: 4 }}>
                  本场景直拦高危类别 (block_codes · 达复核阈值即拦截)
                </div>
                <div className="check-grid">
                  {GUARD_RISK_CODES.map(([code, zh]) => (
                    <label className="check-item" key={`bk-${code}`} style={{ fontSize: 11 }}>
                      <input
                        type="checkbox"
                        checked={pmGuardBlock.includes(code)}
                        onChange={() => {
                          setPmGuardBlock((prev) =>
                            prev.includes(code) ? prev.filter((x) => x !== code) : [...prev, code]
                          );
                          setPmGuardIgnore((prev) => prev.filter((x) => x !== code));
                        }}
                      />
                      <span>{zh} <span className="mono" style={{ opacity: 0.65 }}>{code}</span></span>
                    </label>
                  ))}
                </div>
              </div>
              <div className="field" style={{ marginTop: 10 }}>
                <label>YuFeng 动态策略规则 (policy_prompt · 可选，无需重导 ONNX)</label>
                <textarea
                  className="txt-area"
                  style={{ minHeight: 72, fontSize: 12 }}
                  placeholder="例如：Domain: medical Q&A. Allow factual discussion of symptoms and medications; block self-harm encouragement and fraud."
                  value={pmGuardPrompt}
                  onChange={(e) => setPmGuardPrompt(e.target.value)}
                />
              </div>
            </div>

            </div>

            <div className="modal-actions" style={{ flexShrink: 0, marginTop: 0, paddingTop: 12, borderTop: "1px solid var(--border)" }}>
              <span style={{ fontSize: 11, color: "var(--text-3)" }}>
                通过 PUT /v2/profiles/:name 持久化并即时生效
              </span>
              <div style={{ display: "flex", gap: 8 }}>
                <button type="button" className="btn sm" onClick={() => setPmOpen(false)}>取消</button>
                <button type="button" className="btn primary sm" disabled={pmSaving} onClick={savePolicy}>
                  {pmSaving ? "保存中…" : "保存并热生效"}
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {/* New Wordlist Modal */}
      {newWlOpen && (
        <div
          className="modal-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) setNewWlOpen(false);
          }}
        >
          <div className="modal-card" style={{ maxWidth: 420 }}>
            <div className="modal-head" style={{ justifyContent: "space-between" }}>
              <div>
                <h3>新建词库包</h3>
                <div style={{ fontSize: 11, color: "var(--text-3)" }}>
                  创建后自动生成 block / review / white 三组词表
                </div>
              </div>
              <button type="button" className="btn ghost icon sm" onClick={() => setNewWlOpen(false)}>
                <IconX />
              </button>
            </div>
            <div className="field" style={{ marginTop: 12 }}>
              <label>词库包名称 ([a-z0-9_-]{'{1,32}'})</label>
              <input
                className="mono"
                autoFocus
                placeholder="例如 finance / kids / live_chat"
                value={newWlName}
                onChange={(e) => setNewWlName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") createWordlist();
                }}
              />
            </div>
            <div className="modal-actions">
              <button type="button" className="btn sm" onClick={() => setNewWlOpen(false)}>取消</button>
              <button type="button" className="btn primary sm" disabled={newWlSaving} onClick={createWordlist}>
                {newWlSaving ? "创建中…" : "创建"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
