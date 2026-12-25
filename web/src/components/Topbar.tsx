import { useApp } from "../context/AppContext";
import { TAB_META } from "../lib/format";
import type { TrustLevel } from "../types/api";
import { IconMenu } from "./Icons";

export function Topbar() {
  const {
    activeTab,
    setMobileSidebarOpen,
    projects,
    activeProjectId,
    setActiveProjectId,
    profiles,
    activeProfile,
    setActiveProfile,
    activeTrust,
    setActiveTrust,
    progressPct,
    setActionsSlotEl,
  } = useApp();

  const meta = TAB_META[activeTab];

  return (
    <>
      <header className="ctx-header">
        <div className="ctx-left">
          <button
            type="button"
            className="mobile-menu-btn"
            onClick={() => setMobileSidebarOpen(true)}
            title="打开导航"
          >
            <IconMenu size={16} />
          </button>
          <span className="ctx-title">{meta.title}</span>
          <span className="ctx-sep">/</span>
          <span className="ctx-sub">{meta.sub}</span>
        </div>

        <div className="ctx-right">
          {projects.length > 0 && (
            <div className="pill-select-wrap" title="当前所属项目 (X-Project-Id)">
              <span className="pill-select-label">项目</span>
              <select
                className="pill-select"
                style={{ maxWidth: 180 }}
                value={activeProjectId}
                onChange={(e) => setActiveProjectId(e.target.value)}
              >
                {projects.map((p) => (
                  <option key={p.id} value={String(p.id)}>
                    {p.name} ({p.slug})
                  </option>
                ))}
              </select>
            </div>
          )}

          <div className="pill-select-wrap" title="审核场景策略 (Policy Profile)">
            <span className="pill-select-label">策略</span>
            <select
              className="pill-select"
              value={activeProfile}
              onChange={(e) => setActiveProfile(e.target.value)}
            >
              {profiles.length === 0 ? (
                <option value="default">通用默认</option>
              ) : (
                profiles.map((p) => (
                  <option key={p.name} value={p.name}>
                    {p.display_name} ({p.name})
                  </option>
                ))
              )}
            </select>
          </div>

          <div className="pill-select-wrap" title="账号信任等级">
            <span className="pill-select-label">信任</span>
            <select
              className="pill-select"
              value={activeTrust}
              onChange={(e) => setActiveTrust(e.target.value as TrustLevel)}
            >
              <option value="normal">普通账号</option>
              <option value="new">新号 (严)</option>
              <option value="trusted">可信 (宽)</option>
            </select>
          </div>

          <div className="header-divider" />
          <div ref={setActionsSlotEl} style={{ display: "flex", alignItems: "center" }} />
        </div>
      </header>
      <div className="progress-track">
        <div
          className="progress-bar"
          style={{ width: `${Math.max(0, Math.min(100, progressPct))}%` }}
        />
      </div>
    </>
  );
}
