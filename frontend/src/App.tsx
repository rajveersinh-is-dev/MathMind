import { useCallback, useEffect, useState } from "react";
import { mathmindApi } from "./api/client";
import { Layout } from "./components/Layout";
import type {
  HealthResponse,
  LeanPrefillPayload,
  ViewId,
} from "./types/mathmind";
import { AgentPlaygroundView } from "./views/AgentPlaygroundView";
import { AnalogyExplorerView } from "./views/AnalogyExplorerView";
import { BenchmarkCenterView } from "./views/BenchmarkCenterView";
import { ConjectureLaboratoryView } from "./views/ConjectureLaboratoryView";
import { DashboardView } from "./views/DashboardView";
import { ExperimentLaboratoryView } from "./views/ExperimentLaboratoryView";
import { InvariantExplorerView } from "./views/InvariantExplorerView";
import { KnowledgeGraphView } from "./views/KnowledgeGraphView";
import { ProblemExplorerView } from "./views/ProblemExplorerView";
import { VerificationCenterView } from "./views/VerificationCenterView";

export function App({ initialView = "dashboard" }: { initialView?: ViewId }) {
  const [activeView, setActiveView] = useState<ViewId>(initialView);
  const [health, setHealth] = useState<HealthResponse | null>(null);
  const [healthError, setHealthError] = useState<string | null>(null);
  const [leanPrefill, setLeanPrefill] = useState<LeanPrefillPayload | null>(
    null
  );

  const refreshHealth = useCallback(async () => {
    setHealthError(null);
    try {
      const res = await mathmindApi.getHealth();
      setHealth(res);
    } catch (err) {
      setHealth(null);
      setHealthError(
        err instanceof Error ? err.message : "Backend health check failed."
      );
    }
  }, []);

  useEffect(() => {
    void refreshHealth();
  }, [refreshHealth]);

  const handleSendToVerification = (payload: LeanPrefillPayload) => {
    setLeanPrefill(payload);
    setActiveView("verification-center");
  };

  return (
    <Layout
      activeView={activeView}
      onSelectView={setActiveView}
      health={health}
      healthError={healthError}
    >
      {activeView === "dashboard" && (
        <DashboardView
          health={health}
          onNavigate={setActiveView}
          onRefreshHealth={() => void refreshHealth()}
        />
      )}
      {activeView === "problem-explorer" && <ProblemExplorerView />}
      {activeView === "invariant-explorer" && (
        <InvariantExplorerView
          onSendToVerification={handleSendToVerification}
        />
      )}
      {activeView === "analogy-explorer" && <AnalogyExplorerView />}
      {activeView === "conjecture-laboratory" && (
        <ConjectureLaboratoryView
          onSendToVerification={handleSendToVerification}
        />
      )}
      {activeView === "experiment-laboratory" && <ExperimentLaboratoryView />}
      {activeView === "knowledge-graph" && <KnowledgeGraphView />}
      {activeView === "agent-playground" && <AgentPlaygroundView />}
      {activeView === "verification-center" && (
        <VerificationCenterView prefill={leanPrefill} />
      )}
      {activeView === "benchmark-center" && <BenchmarkCenterView />}
    </Layout>
  );
}

export default App;
