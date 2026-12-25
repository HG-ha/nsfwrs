import { useEffect, useState } from "react";
import { useApp } from "../context/AppContext";
import { IconKey } from "./Icons";

export function AuthModal() {
  const {
    authModalOpen,
    authModalDismissible,
    authModalTab,
    setAuthModalTab,
    closeAuthModal,
    authState,
    apiKey,
    saveApiKey,
    clearApiKey,
    afterAuthChanged,
  } = useApp();

  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [setupUser, setSetupUser] = useState("admin");
  const [setupName, setSetupName] = useState("管理员");
  const [setupPw, setSetupPw] = useState("");
  const [keyInput, setKeyInput] = useState(apiKey);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (authModalOpen) {
      setKeyInput(apiKey);
      setErr("");
      setPassword("");
      setSetupPw("");
      setBusy(false);
    }
  }, [authModalOpen, apiKey]);

  if (!authModalOpen) return null;

  const submitLogin = async () => {
    setErr("");
    if (!username.trim() || !password) {
      setErr("请输入用户名和密码");
      return;
    }
    setBusy(true);
    try {
      const r = await fetch("/v2/auth/login", {
        method: "POST",
        credentials: "same-origin",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ username: username.trim(), password }),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) {
        setErr(d.detail || `登录失败 (HTTP ${r.status})`);
        return;
      }
      await afterAuthChanged(`欢迎回来，${d.user?.display_name || username.trim()}`);
    } catch (e) {
      setErr(e instanceof Error ? e.message : "网络错误");
    } finally {
      setBusy(false);
    }
  };

  const submitSetup = async () => {
    setErr("");
    if (!setupUser.trim()) {
      setErr("请输入管理员用户名");
      return;
    }
    if (setupPw.length < 6) {
      setErr("密码至少需要 6 位");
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
          password: setupPw,
        }),
      });
      const d = await r.json().catch(() => ({}));
      if (!r.ok) {
        setErr(d.detail || `初始化失败 (HTTP ${r.status})`);
        return;
      }
      await afterAuthChanged("管理员账号创建成功并已登录");
    } catch (e) {
      setErr(e instanceof Error ? e.message : "网络错误");
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="modal-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && authModalDismissible) closeAuthModal();
      }}
    >
      <div className="modal-card">
        <div className="modal-head">
          <div className="modal-icon">
            <IconKey size={16} />
          </div>
          <h3>身份认证</h3>
        </div>
        <div className="modal-tabs">
          <button
            type="button"
            className={`modal-tab ${authModalTab === "login" ? "active" : ""}`}
            onClick={() => {
              setErr("");
              setAuthModalTab("login");
            }}
          >
            账号登录
          </button>
          {authState.setup_needed && (
            <button
              type="button"
              className={`modal-tab ${authModalTab === "setup" ? "active" : ""}`}
              onClick={() => {
                setErr("");
                setAuthModalTab("setup");
              }}
            >
              初始化管理员
            </button>
          )}
          <button
            type="button"
            className={`modal-tab ${authModalTab === "apikey" ? "active" : ""}`}
            onClick={() => {
              setErr("");
              setAuthModalTab("apikey");
            }}
          >
            API Key
          </button>
        </div>

        {authModalTab === "login" && (
          <div>
            <p>使用管理员或审核员账号登录（HttpOnly 会话 Cookie 有效期 7 天）。</p>
            <div style={{ display: "flex", flexDirection: "column", gap: 9 }}>
              <div className="field">
                <label>用户名</label>
                <input
                  value={username}
                  placeholder="输入用户名"
                  autoFocus
                  onChange={(e) => setUsername(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Escape" && authModalDismissible) closeAuthModal();
                  }}
                />
              </div>
              <div className="field">
                <label>密码</label>
                <input
                  type="password"
                  value={password}
                  placeholder="输入密码"
                  onChange={(e) => setPassword(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") submitLogin();
                    else if (e.key === "Escape" && authModalDismissible) closeAuthModal();
                  }}
                />
              </div>
            </div>
            <div className="modal-actions">
              <span style={{ fontSize: 11, color: "var(--block)" }}>{err}</span>
              <div style={{ display: "flex", gap: 8 }}>
                {authModalDismissible && (
                  <button type="button" className="btn sm" onClick={closeAuthModal}>
                    取消
                  </button>
                )}
                <button type="button" className="btn primary sm" disabled={busy} onClick={submitLogin}>
                  {busy ? "登录中…" : "登录"}
                </button>
              </div>
            </div>
          </div>
        )}

        {authModalTab === "setup" && (
          <div>
            <p>创建首个管理员账号，启用多角色登录与项目权限隔离。</p>
            <div style={{ display: "flex", flexDirection: "column", gap: 9 }}>
              <div className="field">
                <label>管理员用户名</label>
                <input value={setupUser} onChange={(e) => setSetupUser(e.target.value)} />
              </div>
              <div className="field">
                <label>显示名称</label>
                <input value={setupName} onChange={(e) => setSetupName(e.target.value)} />
              </div>
              <div className="field">
                <label>密码 (至少6位)</label>
                <input
                  type="password"
                  value={setupPw}
                  placeholder="设置管理员密码"
                  onChange={(e) => setSetupPw(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") submitSetup();
                    else if (e.key === "Escape" && authModalDismissible) closeAuthModal();
                  }}
                />
              </div>
            </div>
            <div className="modal-actions">
              <span style={{ fontSize: 11, color: "var(--block)" }}>{err}</span>
              <div style={{ display: "flex", gap: 8 }}>
                {authModalDismissible && (
                  <button type="button" className="btn sm" onClick={closeAuthModal}>
                    取消
                  </button>
                )}
                <button type="button" className="btn primary sm" disabled={busy} onClick={submitSetup}>
                  {busy ? "创建中…" : "创建并登录"}
                </button>
              </div>
            </div>
          </div>
        )}

        {authModalTab === "apikey" && (
          <div>
            <p>配置请求头 X-API-Key（支持全局 NSFWRS_API_KEY 或项目级 nsfwp_ 密钥，仅保存在本地 localStorage）。</p>
            <input
              className="txt-input mono"
              type="password"
              value={keyInput}
              placeholder="输入 X-API-Key"
              style={{ width: "100%" }}
              onChange={(e) => setKeyInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !busy) {
                  setBusy(true);
                  setErr("");
                  saveApiKey(keyInput)
                    .catch((ex) => setErr(ex instanceof Error ? ex.message : "校验失败"))
                    .finally(() => setBusy(false));
                } else if (e.key === "Escape" && authModalDismissible) {
                  closeAuthModal();
                }
              }}
            />
            <div className="modal-actions">
              <button type="button" className="btn ghost sm danger" disabled={busy} onClick={() => clearApiKey()}>
                清除密钥
              </button>
              <div style={{ display: "flex", gap: 8 }}>
                {authModalDismissible && (
                  <button type="button" className="btn sm" disabled={busy} onClick={closeAuthModal}>
                    取消
                  </button>
                )}
                <button
                  type="button"
                  className="btn primary sm"
                  disabled={busy}
                  onClick={() => {
                    setBusy(true);
                    setErr("");
                    saveApiKey(keyInput)
                      .catch((ex) => setErr(ex instanceof Error ? ex.message : "校验失败"))
                      .finally(() => setBusy(false));
                  }}
                >
                  {busy ? "校验中…" : "保存并应用"}
                </button>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
