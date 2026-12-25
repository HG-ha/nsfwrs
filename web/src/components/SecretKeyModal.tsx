import { useApp } from "../context/AppContext";
import { IconKey } from "./Icons";

export function SecretKeyModal() {
  const { secretKeyModal, closeSecretKeyModal, copyText } = useApp();
  if (!secretKeyModal) return null;
  return (
    <div
      className="modal-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget) closeSecretKeyModal();
      }}
    >
      <div className="modal-card">
        <div className="modal-head">
          <div
            className="modal-icon"
            style={{
              background: "var(--review-soft)",
              borderColor: "var(--review-border)",
              color: "var(--review)",
            }}
          >
            <IconKey size={16} />
          </div>
          <h3>{secretKeyModal.title}</h3>
        </div>
        <p style={{ color: "var(--review)" }}>
          请立即复制并妥善保存，关闭弹窗后服务端不再保留明文，无法再次查看！
        </p>
        <div className="secret-box">{secretKeyModal.plainKey}</div>
        <div className="modal-actions">
          <button
            type="button"
            className="btn sm"
            onClick={() => copyText(secretKeyModal.plainKey, "项目 API Key")}
          >
            一键复制
          </button>
          <button type="button" className="btn primary sm" onClick={closeSecretKeyModal}>
            我已保存，关闭
          </button>
        </div>
      </div>
    </div>
  );
}
