import { useApp } from "./context/AppContext";
import { Sidebar } from "./components/Sidebar";
import { Topbar } from "./components/Topbar";
import { AuthModal } from "./components/AuthModal";
import { EvidenceModal } from "./components/EvidenceModal";
import { SecretKeyModal } from "./components/SecretKeyModal";
import { DashboardView } from "./views/DashboardView";
import { WorkbenchView } from "./views/WorkbenchView";
import { TextView } from "./views/TextView";
import { AudioView } from "./views/AudioView";
import { ReviewQueueView } from "./views/ReviewQueueView";
import { ListsView } from "./views/ListsView";
import { PoliciesView } from "./views/PoliciesView";
import { AuditLogsView } from "./views/AuditLogsView";
import { AdminView } from "./views/AdminView";
import { SettingsView } from "./views/SettingsView";
import { ApiDocsView } from "./views/ApiDocsView";

export function App() {
  const { activeTab } = useApp();

  return (
    <div className="shell">
      <Sidebar />
      <div className="main-col">
        <Topbar />
        {activeTab === "dashboard" && <DashboardView />}
        {/* Keep Workbench mounted so queued media survives tab switches */}
        <WorkbenchView />
        {activeTab === "text" && <TextView />}
        {activeTab === "audio" && <AudioView />}
        {activeTab === "review" && <ReviewQueueView />}
        {activeTab === "lists" && <ListsView />}
        {activeTab === "policies" && <PoliciesView />}
        {(activeTab === "audit" || activeTab === "jobs") && (
          <AuditLogsView initialSubTab={activeTab === "jobs" ? "live" : "audit"} />
        )}
        {activeTab === "admin" && <AdminView />}
        {activeTab === "settings" && <SettingsView />}
        {activeTab === "apidocs" && <ApiDocsView />}
      </div>
      <AuthModal />
      <EvidenceModal />
      <SecretKeyModal />
    </div>
  );
}
