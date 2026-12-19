import { useState, type ReactNode } from "react";
import type { HealthResponse, ViewId } from "../types/mathmind";

export interface NavItem {
  id: ViewId;
  label: string;
  tag: string;
}

export const NAV_ITEMS: readonly NavItem[] = [
  { id: "dashboard", label: "Dashboard", tag: "SYS" },
  { id: "problem-explorer", label: "Problem Explorer", tag: "A·B" },
  { id: "invariant-explorer", label: "Invariant Explorer", tag: "C" },
  { id: "analogy-explorer", label: "Analogy Explorer", tag: "D" },
  { id: "conjecture-laboratory", label: "Conjecture Laboratory", tag: "F·L" },
  { id: "experiment-laboratory", label: "Experiment Laboratory", tag: "H" },
  { id: "knowledge-graph", label: "Knowledge Graph", tag: "DB" },
  { id: "agent-playground", label: "Agent Playground", tag: "ORCH" },
  { id: "verification-center", label: "Verification Center", tag: "LEAN4" },
  { id: "benchmark-center", label: "Benchmark Center", tag: "EVAL" },
] as const;

interface LayoutProps {
  activeView: ViewId;
  onSelectView: (view: ViewId) => void;
  health: HealthResponse | null;
  healthError: string | null;
  children: ReactNode;
}

export function Layout({
  activeView,
  onSelectView,
  health,
  healthError,
  children,
}: LayoutProps) {
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false);

  const handleSelect = (view: ViewId) => {
    onSelectView(view);
    setMobileMenuOpen(false);
  };

  return (
    <div className="app-shell">
      <div className="mobile-topbar">
        <span className="brand-title">MathMind</span>
        <button
          type="button"
          className="btn btn-sm"
          aria-expanded={mobileMenuOpen}
          aria-controls="primary-sidebar"
          onClick={() => setMobileMenuOpen((prev) => !prev)}
        >
          {mobileMenuOpen ? "Close Nav" : "Menu"}
        </button>
      </div>

      <aside
        id="primary-sidebar"
        className={`sidebar${mobileMenuOpen ? " open" : ""}`}
      >
        <div className="brand-header">
          <div>
            <h1 className="brand-title">MathMind</h1>
            <p className="brand-subtitle">
              Computational &amp; Formal Discovery
            </p>
          </div>
          <span className="badge badge-experimental">v1</span>
        </div>

        <nav aria-label="Primary">
          <ul className="nav-list">
            {NAV_ITEMS.map((item) => {
              const isCurrent = item.id === activeView;
              return (
                <li key={item.id}>
                  <button
                    type="button"
                    className="nav-btn"
                    aria-current={isCurrent ? "page" : undefined}
                    onClick={() => handleSelect(item.id)}
                  >
                    <span>{item.label}</span>
                    <span className="nav-tag">{item.tag}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        </nav>

        <div className="sidebar-footer">
          <div style={{ fontWeight: 600, marginBottom: "0.25rem" }}>
            Backend Status
          </div>
          {health ? (
            <div className="stack" style={{ gap: "0.2rem" }}>
              <div>
                API:{" "}
                <strong style={{ color: "#6ee7b7" }}>{health.status}</strong>
              </div>
              <div>
                Lean 4:{" "}
                <strong
                  style={{
                    color: health.lean_available ? "#6ee7b7" : "#fcd34d",
                  }}
                >
                  {health.lean_available ? "Available" : "Unavailable"}
                </strong>
              </div>
              <div>
                Sandbox:{" "}
                <strong>{health.sandbox_ok ? "Active" : "Degraded"}</strong>
              </div>
            </div>
          ) : (
            <div style={{ color: "#fda4af" }}>
              {healthError ? "Offline / unreachable" : "Checking /api/v1/health..."}
            </div>
          )}
        </div>
      </aside>

      <main className="main-content" id="main-content">
        {children}
      </main>
    </div>
  );
}
