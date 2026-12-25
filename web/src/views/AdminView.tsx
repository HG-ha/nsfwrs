import { useCallback, useEffect, useState } from "react";
import { TopbarActions, useApp } from "../context/AppContext";
import type { ProjectRecord, UserRecord } from "../types/api";
import { fmtTime } from "../lib/format";
import { IconPlus, IconRefresh, IconX } from "../components/Icons";

export function AdminView() {
  const {
    apiFetch,
    authState,
    profiles,
    isAdmin,
    activeProjectId,
    setActiveProjectId,
    triggerGlobalRefresh,
    loadAuthMe,
    afterAuthChanged,
    openSecretKeyModal,
    showToast,
    versionBump,
  } = useApp();

  const [subTab, setSubTab] = useState<"projects" | "users">("projects");
  const [projects, setProjects] = useState<ProjectRecord[]>([]);
  const [users, setUsers] = useState<UserRecord[]>([]);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // Inline setup
  const [setupUser, setSetupUser] = useState("admin");
  const [setupName, setSetupName] = useState("管理员");
  const [setupPw, setSetupPw] = useState("");

  // Project modal
  const [projModalOpen, setProjModalOpen] = useState(false);
  const [editingProj, setEditingProj] = useState<ProjectRecord | null>(null);
  const [pSlug, setPSlug] = useState("");
  const [pName, setPName] = useState("");
  const [pProfile, setPProfile] = useState("default");
  const [pEvMode, setPEvMode] = useState("thumb_blur");
  const [pRetention, setPRetention] = useState("180");
  const [pGenKey, setPGenKey] = useState(true);

  // User modal
  const [userModalOpen, setUserModalOpen] = useState(false);
  const [editingUser, setEditingUser] = useState<UserRecord | null>(null);
  const [uUsername, setUUsername] = useState("");
  const [uDisplay, setUDisplay] = useState("");
  const [uRole, setURole] = useState("reviewer");
  const [uPassword, setUPassword] = useState("");
  const [uProjectIds, setUProjectIds] = useState<number[]>([]);
  const [uDisabled, setUDisabled] = useState(false);

  const loadProjects = useCallback(async () => {
    setErr(null);
    try {
      const r = await apiFetch("/v2/projects");
      const d = (await r.json().catch(() => ({}))) as { items?: ProjectRecord[]; detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setProjects(d.items || []);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }, [apiFetch]);

  const loadUsers = useCallback(async () => {
    if (!isAdmin || authState.setup_needed) return;
    try {
      const r = await apiFetch("/v2/users");
      const d = (await r.json().catch(() => ({}))) as { items?: UserRecord[]; detail?: string };
      if (!r.ok) {
        setErr(d.detail || `加载账号失败 (HTTP ${r.status})`);
        return;
      }
      setUsers(d.items || []);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    }
  }, [apiFetch, isAdmin, authState.setup_needed]);

  const loadAll = useCallback(async () => {
    await loadAuthMe(false);
    await loadProjects();
    await loadUsers();
  }, [loadAuthMe, loadProjects, loadUsers]);

  useEffect(() => {
    loadProjects();
    if (subTab === "users") loadUsers();
  }, [loadProjects, loadUsers, subTab, versionBump]);

  const openProjectModal = (p: ProjectRecord | null) => {
    setEditingProj(p);
    setPSlug(p?.slug || "");
    setPName(p?.name || "");
    setPProfile(p?.default_profile || "default");
    setPEvMode(p?.evidence_mode || "thumb_blur");
    setPRetention(String(p?.retention_days ?? 180));
    setPGenKey(true);
    setProjModalOpen(true);
  };

  const saveProject = async () => {
    if (busy) return;
    if (!pName.trim()) {
      showToast("请填写项目名称");
      return;
    }
    setBusy(true);
    try {
      if (!editingProj) {
        if (!pSlug.trim()) {
          showToast("请填写项目标识 Slug");
          return;
        }
        const r = await apiFetch("/v2/projects", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            slug: pSlug.trim(),
            name: pName.trim(),
            default_profile: pProfile,
            evidence_mode: pEvMode,
            retention_days: Math.max(1, Number(pRetention) || 180),
            generate_api_key: pGenKey,
          }),
        });
        const d = (await r.json().catch(() => ({}))) as { api_key?: string; detail?: string };
        if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
        setProjModalOpen(false);
        showToast("项目已创建");
        if (d.api_key) openSecretKeyModal(`项目 ${pName.trim()} API Key 已生成`, d.api_key);
      } else {
        const r = await apiFetch(`/v2/projects/${editingProj.id}`, {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            name: pName.trim(),
            default_profile: pProfile,
            evidence_mode: pEvMode,
            retention_days: Math.max(1, Number(pRetention) || 180),
          }),
        });
        const d = (await r.json().catch(() => ({}))) as { detail?: string };
        if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
        setProjModalOpen(false);
        showToast("项目已更新");
      }
      await loadAuthMe(false);
      await loadProjects();
    } catch (e) {
      showToast(`失败: ${e instanceof Error ? e.message : e}`);
    } finally {
      setBusy(false);
    }
  };

  const rotateKey = async (p: ProjectRecord) => {
    if (!confirm(`重置项目「${p.name}」的 API Key？旧密钥将立即失效。`)) return;
    try {
      const r = await apiFetch(`/v2/projects/${p.id}/rotate-key`, { method: "POST" });
      const d = (await r.json().catch(() => ({}))) as { api_key?: string; detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      if (d.api_key) openSecretKeyModal(`项目 ${p.name} 新 API Key`, d.api_key);
      loadProjects();
    } catch (e) {
      showToast(`重置失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const delProject = async (p: ProjectRecord) => {
    if (!confirm(`确认删除项目「${p.name}」？`)) return;
    try {
      const r = await apiFetch(`/v2/projects/${p.id}`, { method: "DELETE" });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      const wasActive = String(activeProjectId) === String(p.id);
      const remaining = projects.filter((x) => x.id !== p.id);
      showToast("项目已删除");
      await loadAuthMe(false);
      await loadProjects();
      if (wasActive) {
        setActiveProjectId(remaining[0] ? String(remaining[0].id) : "", false);
      } else {
        triggerGlobalRefresh();
      }
    } catch (e) {
      showToast(`删除失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  const submitInlineSetup = async () => {
    if (busy) return;
    if (!setupUser.trim()) {
      showToast("请填写管理员用户名");
      return;
    }
    if (setupPw.trim().length < 6) {
      showToast("密码至少需要 6 位");
      return;
    }
    setBusy(true);
    try {
      const r = await fetch("/v2/auth/setup", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          username: setupUser.trim(),
          display_name: setupName.trim() || "管理员",
          password: setupPw.trim(),
        }),
      });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      setSetupPw("");
      await afterAuthChanged("管理员账号创建成功并已登录");
    } catch (e) {
      showToast(`初始化失败: ${e instanceof Error ? e.message : e}`);
    } finally {
      setBusy(false);
    }
  };

  const openUserModal = (u: UserRecord | null) => {
    setEditingUser(u);
    setUUsername(u?.username || "");
    setUDisplay(u?.display_name || "");
    setURole(u?.role || "reviewer");
    setUPassword("");
    setUProjectIds(u?.project_ids || []);
    setUDisabled(Boolean(u?.disabled));
    setUserModalOpen(true);
  };

  const saveUser = async () => {
    if (busy) return;
    setBusy(true);
    try {
      if (!editingUser) {
        const pw = uPassword.trim();
        if (!uUsername.trim() || pw.length < 6) {
          showToast("请填写用户名和至少 6 位密码");
          return;
        }
        const r = await apiFetch("/v2/users", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            username: uUsername.trim(),
            display_name: uDisplay.trim() || uUsername.trim(),
            role: uRole,
            password: pw,
            project_ids: uRole === "admin" ? [] : uProjectIds,
          }),
        });
        const d = (await r.json().catch(() => ({}))) as { detail?: string };
        if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
        showToast("账号已创建");
      } else {
        const r = await apiFetch(`/v2/users/${editingUser.id}`, {
          method: "PUT",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            display_name: uDisplay.trim() || editingUser.username,
            role: uRole,
            project_ids: uRole === "admin" ? [] : uProjectIds,
            disabled: uDisabled,
            password: uPassword.trim() || undefined,
          }),
        });
        const d = (await r.json().catch(() => ({}))) as { detail?: string };
        if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
        showToast("账号已更新");
      }
      setUserModalOpen(false);
      loadUsers();
    } catch (e) {
      showToast(`失败: ${e instanceof Error ? e.message : e}`);
    } finally {
      setBusy(false);
    }
  };

  const delUser = async (u: UserRecord) => {
    if (!confirm(`确认删除账号「${u.username}」？`)) return;
    try {
      const r = await apiFetch(`/v2/users/${u.id}`, { method: "DELETE" });
      const d = (await r.json().catch(() => ({}))) as { detail?: string };
      if (!r.ok) throw new Error(d.detail || `HTTP ${r.status}`);
      showToast("账号已删除");
      loadUsers();
    } catch (e) {
      showToast(`删除失败: ${e instanceof Error ? e.message : e}`);
    }
  };

  return (
    <div className="panel-view panel-view-table">
      <TopbarActions>
        <button type="button" className="btn" onClick={loadAll}>
          <IconRefresh />
          刷新
        </button>
        {isAdmin && subTab === "projects" && (
          <button type="button" className="btn primary" onClick={() => openProjectModal(null)}>
            <IconPlus />
            新建项目
          </button>
        )}
        {isAdmin && subTab === "users" && !authState.setup_needed && (
          <button type="button" className="btn primary" onClick={() => openUserModal(null)}>
            <IconPlus />
            新增账号
          </button>
        )}
      </TopbarActions>

      <div className="panel-inner">
        <div className="panel-intro">
          <p>按项目隔离默认策略、证据留痕级别与独立 API Key，支持轻量多角色账号体系（admin / reviewer / viewer）。</p>
          <div className="toolbar-row">
            <div className="seg-control" style={{ gridTemplateColumns: "repeat(2,auto)", width: "auto" }}>
              <button
                type="button"
                className={`seg-btn ${subTab === "projects" ? "active" : ""}`}
                style={{ padding: "0 14px" }}
                onClick={() => setSubTab("projects")}
              >
                项目管理
              </button>
              <button
                type="button"
                className={`seg-btn ${subTab === "users" ? "active" : ""}`}
                style={{ padding: "0 14px" }}
                onClick={() => setSubTab("users")}
              >
                账号与角色
              </button>
            </div>
          </div>
        </div>

        {subTab === "projects" ? (
          <div className="table-card">
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>ID</th>
                    <th>Slug</th>
                    <th>名称</th>
                    <th>默认策略</th>
                    <th>证据留痕</th>
                    <th>API Key 前缀</th>
                    <th>留存天数</th>
                    <th>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {err ? (
                    <tr><td colSpan={8}><div className="err-box">{err}</div></td></tr>
                  ) : projects.length === 0 ? (
                    <tr><td colSpan={8}><div className="table-empty"><div>暂无项目</div></div></td></tr>
                  ) : (
                    projects.map((p) => (
                      <tr key={p.id}>
                        <td className="mono tnum" style={{ color: "var(--text-3)" }}>#{p.id}</td>
                        <td className="mono">{p.slug}</td>
                        <td>{p.name}</td>
                        <td className="mono" style={{ fontSize: 11.5 }}>{p.default_profile}</td>
                        <td><span className="badge muted">{p.evidence_mode}</span></td>
                        <td className="mono" style={{ fontSize: 11.5, color: "var(--text-2)" }}>
                          {p.api_key_prefix || "-"}
                        </td>
                        <td className="tnum">{p.retention_days} 天</td>
                        <td style={{ whiteSpace: "nowrap" }}>
                          {isAdmin ? (
                            <div style={{ display: "flex", gap: 6 }}>
                              <button type="button" className="btn xs" onClick={() => openProjectModal(p)}>编辑</button>
                              <button type="button" className="btn xs" onClick={() => rotateKey(p)}>重置密钥</button>
                              {p.id !== 1 && (
                                <button type="button" className="btn xs danger" onClick={() => delProject(p)}>删除</button>
                              )}
                            </div>
                          ) : (
                            <span style={{ color: "var(--text-3)", fontSize: 11 }}>只读</span>
                          )}
                        </td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
          </div>
        ) : authState.setup_needed ? (
          <div className="setup-banner">
            <div>
              <div className="card-title" style={{ marginBottom: 4 }}>开启多账号与项目权限隔离</div>
              <div className="card-sub">
                当前处于免密开放模式（0 个账号）。创建首个管理员账号后，将自动启用 HttpOnly 会话登录与基于角色/项目的访问控制。
              </div>
            </div>
            <div className="modal-grid-3">
              <div className="field">
                <label>管理员用户名</label>
                <input value={setupUser} onChange={(e) => setSetupUser(e.target.value)} />
              </div>
              <div className="field">
                <label>显示名称</label>
                <input value={setupName} onChange={(e) => setSetupName(e.target.value)} />
              </div>
              <div className="field">
                <label>登录密码 (至少6位)</label>
                <input type="password" value={setupPw} placeholder="设置管理员密码" onChange={(e) => setSetupPw(e.target.value)} />
              </div>
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end" }}>
              <button type="button" className="btn primary" onClick={submitInlineSetup}>
                创建管理员并开启登录
              </button>
            </div>
          </div>
        ) : !isAdmin ? (
          <div className="card">
            <div className="card-title">权限受限</div>
            <p className="card-sub" style={{ margin: "6px 0 0" }}>仅管理员角色可查看与管理账号。</p>
          </div>
        ) : (
          <div className="table-card">
            <div className="table-scroll">
              <table className="data-table">
                <thead>
                  <tr>
                    <th>用户名</th>
                    <th>显示名</th>
                    <th>角色</th>
                    <th>可见项目</th>
                    <th>状态</th>
                    <th>上次登录</th>
                    <th>操作</th>
                  </tr>
                </thead>
                <tbody>
                  {users.length === 0 ? (
                    <tr><td colSpan={7}><div className="table-empty"><div>暂无账号</div></div></td></tr>
                  ) : (
                    users.map((u) => (
                      <tr key={u.id}>
                        <td className="mono">{u.username}</td>
                        <td>{u.display_name}</td>
                        <td><span className={`badge ${u.role === "admin" ? "accent" : "info"}`}>{u.role}</span></td>
                        <td className="mono" style={{ fontSize: 11.5 }}>
                          {u.role === "admin"
                            ? "全部项目"
                            : u.project_ids.length
                              ? u.project_ids.map((id) => projects.find((p) => p.id === id)?.slug || `#${id}`).join(", ")
                              : "无"}
                        </td>
                        <td>
                          <span className={`badge ${u.disabled ? "block" : "pass"}`}>
                            {u.disabled ? "已禁用" : "正常"}
                          </span>
                        </td>
                        <td className="mono tnum" style={{ fontSize: 11, color: "var(--text-2)" }}>
                          {fmtTime(u.last_login_at)}
                        </td>
                        <td style={{ whiteSpace: "nowrap" }}>
                          <div style={{ display: "flex", gap: 6 }}>
                            <button type="button" className="btn xs" onClick={() => openUserModal(u)}>编辑</button>
                            {authState.user?.id !== u.id && (
                              <button type="button" className="btn xs danger" onClick={() => delUser(u)}>删除</button>
                            )}
                          </div>
                        </td>
                      </tr>
                    ))
                  )}
                </tbody>
              </table>
            </div>
          </div>
        )}
      </div>

      {/* Project Modal */}
      {projModalOpen && (
        <div
          className="modal-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) setProjModalOpen(false);
          }}
        >
          <div className="modal-card">
            <div className="modal-head" style={{ justifyContent: "space-between" }}>
              <h3>{editingProj ? "编辑项目" : "新建项目"}</h3>
              <button type="button" className="btn ghost icon sm" onClick={() => setProjModalOpen(false)}><IconX /></button>
            </div>
            <div className="modal-grid-2" style={{ marginTop: 12 }}>
              <div className="field">
                <label>项目 Slug</label>
                <input className="mono" disabled={Boolean(editingProj)} value={pSlug} onChange={(e) => setPSlug(e.target.value)} placeholder="如 mall" />
              </div>
              <div className="field">
                <label>项目名称</label>
                <input value={pName} onChange={(e) => setPName(e.target.value)} placeholder="如 电商商城" />
              </div>
              <div className="field">
                <label>默认策略</label>
                <select value={pProfile} onChange={(e) => setPProfile(e.target.value)}>
                  {profiles.map((p) => (
                    <option key={p.name} value={p.name}>{p.display_name} ({p.name})</option>
                  ))}
                </select>
              </div>
              <div className="field">
                <label>证据留痕级别</label>
                <select value={pEvMode} onChange={(e) => setPEvMode(e.target.value)}>
                  <option value="thumb_blur">缩略图 · 预览默认打码 (thumb_blur)</option>
                  <option value="compressed">压缩缩略图 (compressed)</option>
                  <option value="none">不留存图片 (none)</option>
                </select>
              </div>
              <div className="field">
                <label>留存天数</label>
                <input className="tnum" type="number" min="1" max="3650" value={pRetention} onChange={(e) => setPRetention(e.target.value)} />
              </div>
            </div>
            {!editingProj && (
              <label className="switch-row" style={{ marginTop: 12 }}>
                <span>同时生成独立项目 API Key (nsfwp_…)</span>
                <span className="switch">
                  <input type="checkbox" checked={pGenKey} onChange={(e) => setPGenKey(e.target.checked)} />
                  <span className="switch-slider" />
                </span>
              </label>
            )}
            <div className="modal-actions">
              <button type="button" className="btn sm" onClick={() => setProjModalOpen(false)}>取消</button>
              <button type="button" className="btn primary sm" onClick={saveProject}>保存</button>
            </div>
          </div>
        </div>
      )}

      {/* User Modal */}
      {userModalOpen && (
        <div
          className="modal-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) setUserModalOpen(false);
          }}
        >
          <div className="modal-card">
            <div className="modal-head" style={{ justifyContent: "space-between" }}>
              <h3>{editingUser ? `编辑账号 · ${editingUser.username}` : "新增账号"}</h3>
              <button type="button" className="btn ghost icon sm" onClick={() => setUserModalOpen(false)}><IconX /></button>
            </div>
            <div className="modal-grid-2" style={{ marginTop: 12 }}>
              <div className="field">
                <label>用户名</label>
                <input className="mono" disabled={Boolean(editingUser)} value={uUsername} onChange={(e) => setUUsername(e.target.value)} />
              </div>
              <div className="field">
                <label>显示名称</label>
                <input value={uDisplay} onChange={(e) => setUDisplay(e.target.value)} />
              </div>
              <div className="field">
                <label>角色</label>
                <select
                  value={uRole}
                  disabled={Boolean(editingUser && authState.user?.id === editingUser.id)}
                  onChange={(e) => setURole(e.target.value)}
                >
                  <option value="reviewer">审核员 (reviewer)</option>
                  <option value="viewer">只读访客 (viewer)</option>
                  <option value="admin">管理员 (admin · 全部项目)</option>
                </select>
              </div>
              <div className="field">
                <label>{editingUser ? "新密码（留空不改）" : "登录密码"}</label>
                <input type="password" value={uPassword} onChange={(e) => setUPassword(e.target.value)} placeholder="至少6位密码" />
              </div>
            </div>
            {uRole !== "admin" && (
              <div className="modal-section">
                <div className="modal-section-title"><span>可见项目范围</span></div>
                <div className="check-grid">
                  {projects.map((p) => (
                    <label className="check-item" key={p.id}>
                      <input
                        type="checkbox"
                        checked={uProjectIds.includes(p.id)}
                        onChange={() =>
                          setUProjectIds((prev) =>
                            prev.includes(p.id) ? prev.filter((x) => x !== p.id) : [...prev, p.id]
                          )
                        }
                      />
                      <span>{p.name} ({p.slug})</span>
                    </label>
                  ))}
                </div>
              </div>
            )}
            {editingUser && authState.user?.id !== editingUser.id && (
              <div className="modal-section">
                <label className="switch-row">
                  <span>禁用该账号登录</span>
                  <span className="switch">
                    <input type="checkbox" checked={uDisabled} onChange={(e) => setUDisabled(e.target.checked)} />
                    <span className="switch-slider" />
                  </span>
                </label>
              </div>
            )}
            <div className="modal-actions">
              <button type="button" className="btn sm" disabled={busy} onClick={() => setUserModalOpen(false)}>取消</button>
              <button type="button" className="btn primary sm" disabled={busy} onClick={saveUser}>
                {busy ? "保存中…" : "保存账号"}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
