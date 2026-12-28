import React, { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type {
  AuthState,
  HealthResponse,
  PolicyProfile,
  ProjectRecord,
  TabId,
  TrustLevel,
} from "../types/api";
import { copyToClipboard } from "../lib/format";

export interface EvidenceTarget {
  url: string;
  auditId: number;
  metaLabel: string;
}

export interface SecretKeyDialogState {
  title: string;
  plainKey: string;
}

export interface AuditFilterJump {
  mediaType: string;
  decision: string;
  seq: number;
}

interface AppContextValue {
  theme: "dark" | "light";
  toggleTheme: () => void;
  sidebarCollapsed: boolean;
  toggleSidebarCollapse: () => void;
  mobileSidebarOpen: boolean;
  setMobileSidebarOpen: (open: boolean) => void;
  activeTab: TabId;
  switchTab: (tab: TabId) => void;
  auditJump: AuditFilterJump | null;
  openAuditFilter: (mediaType: string, decision: string) => void;

  health: HealthResponse | null;
  refreshHealth: () => Promise<HealthResponse | null>;
  profiles: PolicyProfile[];
  loadProfiles: () => Promise<PolicyProfile[]>;
  wordlistPacks: string[];
  loadWordlistPacks: () => Promise<string[]>;

  authState: AuthState;
  projects: ProjectRecord[];
  activeProjectId: string;
  setActiveProjectId: (id: string, announce?: boolean) => void;
  activeProfile: string;
  setActiveProfile: (name: string, silent?: boolean) => void;
  activeTrust: TrustLevel;
  setActiveTrust: (t: TrustLevel) => void;

  apiKey: string;
  saveApiKey: (key: string) => Promise<void>;
  clearApiKey: () => Promise<void>;
  isAdmin: boolean;
  canWrite: boolean;
  loadAuthMe: (autoPrompt?: boolean) => Promise<AuthState | null>;
  logout: () => Promise<void>;

  apiFetch: (url: string, opts?: RequestInit) => Promise<Response>;
  showToast: (msg: string) => void;
  copyText: (text: string, label?: string) => void;

  authModalOpen: boolean;
  authModalDismissible: boolean;
  authModalTab: "login" | "setup" | "apikey";
  openAuthModal: (dismissible?: boolean, tab?: "login" | "setup" | "apikey") => void;
  closeAuthModal: () => void;
  setAuthModalTab: (tab: "login" | "setup" | "apikey") => void;
  afterAuthChanged: (toastMsg?: string) => Promise<void>;

  evidenceTarget: EvidenceTarget | null;
  openEvidenceModal: (url: string, auditId: number, metaLabel?: string) => void;
  closeEvidenceModal: () => void;

  secretKeyModal: SecretKeyDialogState | null;
  openSecretKeyModal: (title: string, plainKey: string) => void;
  closeSecretKeyModal: () => void;

  dashDays: 1 | 7 | 30;
  setDashDays: (d: 1 | 7 | 30) => void;
  progressPct: number;
  setProgressPct: (p: number) => void;
  versionBump: number;
  triggerGlobalRefresh: () => void;
  actionsSlotEl: HTMLDivElement | null;
  setActionsSlotEl: (el: HTMLDivElement | null) => void;
}

const AppContext = createContext<AppContextValue | null>(null);

export function useApp(): AppContextValue {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error("useApp must be used inside AppProvider");
  return ctx;
}

export function TopbarActions({ children }: { children: React.ReactNode }) {
  const { actionsSlotEl } = useApp();
  if (!actionsSlotEl) return null;
  return createPortal(<div className="ctx-actions">{children}</div>, actionsSlotEl);
}

const DEFAULT_AUTH: AuthState = {
  auth_required: false,
  setup_needed: false,
  authenticated: true,
  mode: "open",
  user: null,
  project: null,
  projects: [],
};

export function AppProvider({ children }: { children: React.ReactNode }) {
  const [theme, setTheme] = useState<"dark" | "light">(() => {
    const saved = localStorage.getItem("nsfwrs_theme");
    return saved === "light" ? "light" : "dark";
  });
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(
    () => localStorage.getItem("nsfwrs_sidebar_collapsed") === "1"
  );
  const [mobileSidebarOpen, setMobileSidebarOpen] = useState(false);
  const [activeTab, setActiveTab] = useState<TabId>("dashboard");
  const [auditJump, setAuditJump] = useState<AuditFilterJump | null>(null);

  const [health, setHealth] = useState<HealthResponse | null>(null);
  const [profiles, setProfiles] = useState<PolicyProfile[]>([]);
  const [wordlistPacks, setWordlistPacks] = useState<string[]>([]);
  const [authState, setAuthState] = useState<AuthState>(DEFAULT_AUTH);
  const [projects, setProjects] = useState<ProjectRecord[]>([]);
  const [activeProjectId, setActiveProjectIdState] = useState<string>(
    () => localStorage.getItem("nsfwrs_project_id") || ""
  );
  const [activeProfile, setActiveProfileState] = useState<string>("default");
  const [activeTrust, setActiveTrust] = useState<TrustLevel>("normal");
  const [apiKey, setApiKey] = useState<string>(() => localStorage.getItem("nsfwrs_api_key") || "");

  const [authModalOpen, setAuthModalOpen] = useState(false);
  const [authModalDismissible, setAuthModalDismissible] = useState(true);
  const [authModalTab, setAuthModalTab] = useState<"login" | "setup" | "apikey">("login");

  const [evidenceTarget, setEvidenceTarget] = useState<EvidenceTarget | null>(null);
  const [secretKeyModal, setSecretKeyModal] = useState<SecretKeyDialogState | null>(null);

  const [dashDays, setDashDays] = useState<1 | 7 | 30>(7);
  const [progressPct, setProgressPct] = useState(0);
  const [versionBump, setVersionBump] = useState(0);
  const [actionsSlotEl, setActionsSlotEl] = useState<HTMLDivElement | null>(null);

  const [toastMsg, setToastMsg] = useState<string | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const healthInFlightRef = useRef(false);
  const healthReqIdRef = useRef(0);
  const apiKeyRef = useRef(apiKey);
  const projectIdRef = useRef(activeProjectId);
  const profilesRef = useRef(profiles);
  const projectsRef = useRef(projects);
  apiKeyRef.current = apiKey;
  projectIdRef.current = activeProjectId;
  profilesRef.current = profiles;
  projectsRef.current = projects;

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    document.documentElement.classList.toggle("theme-light", theme === "light");
    localStorage.setItem("nsfwrs_theme", theme);
  }, [theme]);

  useEffect(() => {
    localStorage.setItem("nsfwrs_sidebar_collapsed", sidebarCollapsed ? "1" : "0");
  }, [sidebarCollapsed]);

  const showToast = useCallback((msg: string) => {
    setToastMsg(msg);
    if (toastTimerRef.current) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToastMsg(null), 2300);
  }, []);

  const copyText = useCallback(
    (text: string, label = "内容") => {
      if (!text) return;
      copyToClipboard(text).then((ok) => {
        showToast(ok ? `${label}已复制` : `复制${label}失败`);
      });
    },
    [showToast]
  );

  const toggleTheme = useCallback(() => {
    setTheme((prev) => (prev === "dark" ? "light" : "dark"));
  }, []);

  const toggleSidebarCollapse = useCallback(() => {
    setSidebarCollapsed((prev) => !prev);
  }, []);

  const openAuthModal = useCallback(
    (dismissible = true, tab: "login" | "setup" | "apikey" = "login") => {
      setAuthModalDismissible(dismissible);
      setAuthModalTab(tab);
      setAuthModalOpen(true);
    },
    []
  );

  const closeAuthModal = useCallback(() => {
    setAuthModalOpen(false);
  }, []);

  const loadAuthMe = useCallback(
    async (autoPrompt = true): Promise<AuthState | null> => {
      try {
        const headers: Record<string, string> = {};
        if (apiKeyRef.current) headers["X-API-Key"] = apiKeyRef.current;
        const r = await fetch("/v2/auth/me", { credentials: "same-origin", headers });
        if (!r.ok) return null;
        const d = (await r.json()) as AuthState;
        setAuthState(d);
        const list = Array.isArray(d.projects)
          ? d.projects
          : d.project
            ? [d.project as ProjectRecord]
            : [];
        setProjects(list);
        if (list.length > 0) {
          const prev = projectIdRef.current;
          const nextId =
            prev && list.some((p) => String(p.id) === String(prev)) ? prev : String(list[0].id);
          setActiveProjectIdState(nextId);
          localStorage.setItem("nsfwrs_project_id", nextId);
        }
        if (autoPrompt && d.auth_required && !d.authenticated) {
          openAuthModal(false, d.setup_needed ? "setup" : "login");
        }
        return d;
      } catch {
        return null;
      }
    },
    [openAuthModal]
  );

  const apiFetch = useCallback(
    async (url: string, opts: RequestInit = {}): Promise<Response> => {
      const headers = new Headers(opts.headers || {});
      headers.set("X-Source", "ui");
      if (apiKeyRef.current) headers.set("X-API-Key", apiKeyRef.current);
      if (projectIdRef.current) headers.set("X-Project-Id", String(projectIdRef.current));
      const resp = await fetch(url, { credentials: "same-origin", ...opts, headers });
      if (resp.status === 401) {
        const me = await loadAuthMe(false);
        if (me?.auth_required && !me.setup_needed) {
          openAuthModal(false, "login");
        } else {
          openAuthModal(false, "apikey");
        }
        throw new Error("身份认证已失效或权限不足，请先登录或配置 API Key");
      }
      return resp;
    },
    [loadAuthMe, openAuthModal]
  );

  const refreshHealth = useCallback(async (): Promise<HealthResponse | null> => {
    if (healthInFlightRef.current) return null;
    healthInFlightRef.current = true;
    const reqId = ++healthReqIdRef.current;
    try {
      const headers: Record<string, string> = {};
      if (apiKeyRef.current) headers["X-API-Key"] = apiKeyRef.current;
      const r = await fetch("/health", { credentials: "same-origin", headers });
      if (!r.ok) return null;
      const h = (await r.json()) as HealthResponse;
      if (reqId === healthReqIdRef.current) {
        setHealth(h);
      }
      return h;
    } catch {
      return null;
    } finally {
      if (reqId === healthReqIdRef.current) {
        healthInFlightRef.current = false;
      }
    }
  }, []);

  const loadProfiles = useCallback(async (): Promise<PolicyProfile[]> => {
    try {
      const r = await apiFetch("/v2/profiles");
      if (!r.ok) return [];
      const d = (await r.json()) as { profiles?: PolicyProfile[] };
      const list = d.profiles || [];
      setProfiles(list);
      setActiveProfileState((prev) =>
        list.some((p) => p.name === prev) ? prev : list[0]?.name || "default"
      );
      return list;
    } catch {
      return [];
    }
  }, [apiFetch]);

  const loadWordlistPacks = useCallback(async (): Promise<string[]> => {
    try {
      const r = await apiFetch("/v2/wordlists");
      if (!r.ok) return [];
      const d = (await r.json()) as { packs?: Array<{ name: string }> };
      const names = (d.packs || []).map((x) => x.name).filter(Boolean).sort();
      setWordlistPacks(names);
      return names;
    } catch {
      return [];
    }
  }, [apiFetch]);

  const setActiveProfile = useCallback(
    (name: string, silent = false) => {
      setActiveProfileState(name);
      if (!silent) {
        const p = profilesRef.current.find((x) => x.name === name);
        if (p) showToast(`已切换策略：${p.display_name}`);
      }
    },
    [showToast]
  );

  const setActiveProjectId = useCallback(
    (id: string, announce = true) => {
      setActiveProjectIdState(id);
      if (id) localStorage.setItem("nsfwrs_project_id", id);
      const proj = projectsRef.current.find((p) => String(p.id) === String(id));
      if (proj?.default_profile && profilesRef.current.some((x) => x.name === proj.default_profile)) {
        setActiveProfileState(proj.default_profile);
      }
      if (announce && proj) {
        showToast(`当前项目：${proj.name} (${proj.slug})`);
      }
      setVersionBump((n) => n + 1);
    },
    [showToast]
  );

  const triggerGlobalRefresh = useCallback(() => {
    setVersionBump((n) => n + 1);
  }, []);

  const afterAuthChanged = useCallback(
    async (msg?: string) => {
      closeAuthModal();
      await loadAuthMe(false);
      await loadProfiles();
      await loadWordlistPacks();
      await refreshHealth();
      setVersionBump((n) => n + 1);
      if (msg) showToast(msg);
    },
    [closeAuthModal, loadAuthMe, loadProfiles, loadWordlistPacks, refreshHealth, showToast]
  );

  const saveApiKey = useCallback(
    async (key: string) => {
      const trimmed = key.trim();
      const prevKey = apiKeyRef.current;
      apiKeyRef.current = trimmed;
      if (trimmed) {
        try {
          const r = await fetch("/v2/auth/me", {
            credentials: "same-origin",
            headers: { "X-API-Key": trimmed },
          });
          const d = (await r.json().catch(() => ({}))) as AuthState;
          if (!r.ok || (d.auth_required && !d.authenticated)) {
            apiKeyRef.current = prevKey;
            throw new Error("API Key 无效或无权访问");
          }
        } catch (e) {
          apiKeyRef.current = prevKey;
          throw e instanceof Error ? e : new Error("API Key 校验失败");
        }
      }
      setApiKey(trimmed);
      if (trimmed) localStorage.setItem("nsfwrs_api_key", trimmed);
      else localStorage.removeItem("nsfwrs_api_key");
      await afterAuthChanged(trimmed ? "API Key 已保存并应用" : "API Key 已清除");
    },
    [afterAuthChanged]
  );

  const clearApiKey = useCallback(async () => {
    await saveApiKey("");
  }, [saveApiKey]);

  const logout = useCallback(async () => {
    try {
      await fetch("/v2/auth/logout", { method: "POST", credentials: "same-origin" });
    } catch {
      // ignore
    }
    setApiKey("");
    apiKeyRef.current = "";
    localStorage.removeItem("nsfwrs_api_key");
    await afterAuthChanged("已退出登录");
  }, [afterAuthChanged]);

  const switchTab = useCallback((tab: TabId) => {
    setActiveTab(tab);
    setMobileSidebarOpen(false);
  }, []);

  const openAuditFilter = useCallback((mediaType: string, decision: string) => {
    setAuditJump({ mediaType, decision, seq: Date.now() });
    setActiveTab("audit");
    setMobileSidebarOpen(false);
  }, []);

  const openEvidenceModal = useCallback((url: string, auditId: number, metaLabel = "") => {
    setEvidenceTarget({ url, auditId, metaLabel });
  }, []);

  const closeEvidenceModal = useCallback(() => {
    setEvidenceTarget(null);
  }, []);

  const openSecretKeyModal = useCallback((title: string, plainKey: string) => {
    setSecretKeyModal({ title, plainKey });
  }, []);

  const closeSecretKeyModal = useCallback(() => {
    setSecretKeyModal(null);
  }, []);

  useEffect(() => {
    (async () => {
      await loadAuthMe(true);
      await loadProfiles();
      await loadWordlistPacks();
      await refreshHealth();
    })();
    const id = window.setInterval(refreshHealth, 15000);
    return () => window.clearInterval(id);
  }, [loadAuthMe, loadProfiles, loadWordlistPacks, refreshHealth]);

  const isAdmin = !authState.auth_required || authState.user?.role === "admin";
  const canWrite =
    !authState.auth_required ||
    authState.mode === "project_key" ||
    authState.user?.role === "admin" ||
    authState.user?.role === "reviewer";

  return (
    <AppContext.Provider
      value={{
        theme,
        toggleTheme,
        sidebarCollapsed,
        toggleSidebarCollapse,
        mobileSidebarOpen,
        setMobileSidebarOpen,
        activeTab,
        switchTab,
        auditJump,
        openAuditFilter,
        health,
        refreshHealth,
        profiles,
        loadProfiles,
        wordlistPacks,
        loadWordlistPacks,
        authState,
        projects,
        activeProjectId,
        setActiveProjectId,
        activeProfile,
        setActiveProfile,
        activeTrust,
        setActiveTrust,
        apiKey,
        saveApiKey,
        clearApiKey,
        isAdmin,
        canWrite,
        loadAuthMe,
        logout,
        apiFetch,
        showToast,
        copyText,
        authModalOpen,
        authModalDismissible,
        authModalTab,
        openAuthModal,
        closeAuthModal,
        setAuthModalTab,
        afterAuthChanged,
        evidenceTarget,
        openEvidenceModal,
        closeEvidenceModal,
        secretKeyModal,
        openSecretKeyModal,
        closeSecretKeyModal,
        dashDays,
        setDashDays,
        progressPct,
        setProgressPct,
        versionBump,
        triggerGlobalRefresh,
        actionsSlotEl,
        setActionsSlotEl,
      }}
    >
      {children}
      {toastMsg && (
        <div className="toast">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
            <circle cx="12" cy="12" r="10" />
            <line x1="12" y1="16" x2="12" y2="12" />
            <line x1="12" y1="8" x2="12.01" y2="8" />
          </svg>
          <span>{toastMsg}</span>
        </div>
      )}
    </AppContext.Provider>
  );
}
