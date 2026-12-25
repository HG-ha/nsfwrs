import type { ReactNode } from "react";
import type { TabId } from "../types/api";
import { useApp } from "../context/AppContext";
import { LogoMark } from "./Logo";
import {
  IconActivity,
  IconCode,
  IconDashboard,
  IconFileText,
  IconHash,
  IconImage,
  IconInbox,
  IconKey,
  IconMic,
  IconMonitor,
  IconMoon,
  IconSettings,
  IconSidebarToggle,
  IconSliders,
  IconSun,
  IconUsers,
} from "./Icons";

interface NavDef {
  id: TabId;
  label: string;
  icon: ReactNode;
}

const NAV_GROUPS: Array<{ label: string; items: NavDef[] }> = [
  {
    label: "总览",
    items: [{ id: "dashboard", label: "总览仪表盘", icon: <IconDashboard /> }],
  },
  {
    label: "审核",
    items: [
      { id: "workbench", label: "媒体工作台", icon: <IconImage /> },
      { id: "text", label: "文字审核", icon: <IconFileText /> },
      { id: "audio", label: "音频审核", icon: <IconMic /> },
    ],
  },
  {
    label: "运营",
    items: [
      { id: "review", label: "复核队列", icon: <IconInbox /> },
      { id: "lists", label: "黑白名单", icon: <IconHash /> },
      { id: "policies", label: "策略与词库", icon: <IconSliders /> },
      { id: "audit", label: "审计日志", icon: <IconActivity /> },
      { id: "jobs", label: "任务中心", icon: <IconMonitor /> },
    ],
  },
  {
    label: "系统",
    items: [
      { id: "admin", label: "项目与账号", icon: <IconUsers /> },
      { id: "settings", label: "系统设置", icon: <IconSettings /> },
      { id: "apidocs", label: "API 文档", icon: <IconCode /> },
    ],
  },
];

export function Sidebar() {
  const {
    theme,
    toggleTheme,
    sidebarCollapsed,
    toggleSidebarCollapse,
    mobileSidebarOpen,
    setMobileSidebarOpen,
    activeTab,
    switchTab,
    health,
    authState,
    apiKey,
    openAuthModal,
    logout,
  } = useApp();

  const pendingReviews = health?.store_stats?.pending_reviews ?? 0;
  const activeJobs = health?.active_jobs ?? 0;

  let accName = "未登录";
  let accRole = "需要认证";
  let accBtn = "登录";
  let accBtnCls = "btn xs primary";
  if (authState.mode === "session" && authState.user) {
    accName = authState.user.display_name || authState.user.username;
    accRole = `${authState.user.username} · ${authState.user.role}`;
    accBtn = "退出";
    accBtnCls = "btn xs danger";
  } else if (authState.mode === "env_key") {
    accName = "环境密钥管理员";
    accRole = "env_key · admin";
    accBtn = "切换";
    accBtnCls = "btn xs";
  } else if (authState.mode === "project_key" && authState.project) {
    accName = authState.project.name || authState.project.slug || "项目密钥";
    accRole = "project_key";
    accBtn = "切换";
    accBtnCls = "btn xs";
  } else if (!authState.auth_required) {
    accName = "本地免密";
    accRole = authState.setup_needed ? "open · 未初始化账号" : "open";
    accBtn = authState.setup_needed ? "初始化" : "登录";
    accBtnCls = "btn xs";
  }

  const onAccountClick = () => {
    if (authState.mode === "session") {
      logout();
    } else if (authState.setup_needed) {
      openAuthModal(true, "setup");
    } else {
      openAuthModal(true, "login");
    }
  };

  return (
    <>
      {mobileSidebarOpen && (
        <div className="sidebar-scrim" onClick={() => setMobileSidebarOpen(false)} />
      )}
      <aside
        className={`sidebar ${sidebarCollapsed ? "collapsed" : ""} ${mobileSidebarOpen ? "open" : ""}`}
        id="appSidebar"
      >
        <div className="sidebar-brand">
          <button
            type="button"
            className="brand-lockup"
            onClick={() => switchTab("dashboard")}
            title="nsfwrs · 返回总览仪表盘"
          >
            <div className="brand-mark">
              <LogoMark />
            </div>
            <span className="brand-title">nsfwrs</span>
          </button>
          <div className="brand-right">
            <span className="brand-ver">{health?.version ? `v${health.version}` : "v0.2"}</span>
            <button
              type="button"
              className="sidebar-collapse-btn"
              onClick={toggleSidebarCollapse}
              title={sidebarCollapsed ? "展开侧栏" : "收起侧栏"}
              aria-label={sidebarCollapsed ? "展开侧栏" : "收起侧栏"}
            >
              <IconSidebarToggle collapsed={sidebarCollapsed} />
            </button>
          </div>
        </div>

        <nav className="sidebar-nav">
          {NAV_GROUPS.map((group) => (
            <div className="nav-group" key={group.label}>
              <div className="nav-group-label">{group.label}</div>
              {group.items.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className={`nav-item ${activeTab === item.id ? "active" : ""}`}
                  onClick={() => switchTab(item.id)}
                  title={sidebarCollapsed ? item.label : undefined}
                >
                  {item.icon}
                  <span className="nav-label">{item.label}</span>
                  {item.id === "review" && pendingReviews > 0 && (
                    <span className="nav-badge">{pendingReviews}</span>
                  )}
                  {item.id === "jobs" && activeJobs > 0 && (
                    <span className="nav-badge live">{activeJobs}</span>
                  )}
                </button>
              ))}
            </div>
          ))}
        </nav>

        <div className="sidebar-foot">
          <button
            type="button"
            className="engine-pill"
            onClick={() => switchTab("settings")}
            title="查看引擎与多模态配置"
          >
            <div className="engine-status">
              <span className={`pulse-dot ${health ? "" : "err"}`} />
              <span className="engine-ep">
                {health ? (health.device || "online").toUpperCase() : "连接中…"}
              </span>
            </div>
            {health?.offline && <span className="mini-pill">OFFLINE</span>}
          </button>

          <div className="account-bar">
            <div className="account-info">
              <span className="account-name">{accName}</span>
              <span className="account-role">{accRole}</span>
            </div>
            <button type="button" className={accBtnCls} onClick={onAccountClick}>
              {accBtn}
            </button>
          </div>

          <div className="util-row">
            <button
              type="button"
              className="util-btn"
              onClick={toggleTheme}
              title="切换深色/浅色主题"
            >
              {theme === "dark" ? <IconSun /> : <IconMoon />}
              <span>{theme === "dark" ? "浅色" : "深色"}</span>
            </button>
            <button
              type="button"
              className={`util-btn ${apiKey ? "key-active" : ""}`}
              onClick={() => openAuthModal(true, "apikey")}
              title="账号登录 / API Key"
            >
              <IconKey />
              <span>密钥</span>
            </button>
          </div>
        </div>
      </aside>
    </>
  );
}
