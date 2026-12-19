import { useCallback, useEffect, useState, type FormEvent } from "react";
import { mathmindApi } from "../api/client";
import { StateNotice } from "../components/StateNotice";
import { KnowledgeTierBadge, StatusBadge } from "../components/StatusBadge";
import { KnowledgeDagSvg } from "../components/SvgCharts";
import {
  KNOWLEDGE_TIERS,
  type KnowledgeExportBundle,
  type KnowledgeGraphResponse,
  type KnowledgeImportResponse,
  type KnowledgeItemDTO,
  type KnowledgeSearchMatch,
  type KnowledgeTier,
} from "../types/mathmind";

export function KnowledgeGraphView() {
  const [activeTier, setActiveTier] = useState<KnowledgeTier>(
    "VERIFIED_KNOWLEDGE"
  );
  const [items, setItems] = useState<KnowledgeItemDTO[]>([]);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchMatches, setSearchMatches] = useState<
    KnowledgeSearchMatch[] | null
  >(null);
  const [selectedItem, setSelectedItem] = useState<KnowledgeItemDTO | null>(
    null
  );
  const [dag, setDag] = useState<KnowledgeGraphResponse | null>(null);

  const [exportBundle, setExportBundle] = useState<KnowledgeExportBundle | null>(
    null
  );
  const [importJson, setImportJson] = useState("");
  const [importResult, setImportResult] =
    useState<KnowledgeImportResponse | null>(null);

  const [loading, setLoading] = useState(true);
  const [dagLoading, setDagLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const loadTierItems = useCallback(async (tier: KnowledgeTier) => {
    setLoading(true);
    setError(null);
    setSearchMatches(null);
    try {
      const list = await mathmindApi.listKnowledge({ tier, limit: 100 });
      setItems(list);
      if (list.length > 0) {
        setSelectedItem(list[0]);
      } else {
        setSelectedItem(null);
        setDag(null);
      }
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Failed to load knowledge items for tier."
      );
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadTierItems(activeTier);
  }, [activeTier, loadTierItems]);

  const loadDagForItem = useCallback(async (itemId: string) => {
    setDagLoading(true);
    try {
      const [item, graph] = await Promise.all([
        mathmindApi.getKnowledgeItem(itemId),
        mathmindApi.getKnowledgeDependencies(itemId),
      ]);
      setSelectedItem(item);
      setDag(graph);
    } catch (err) {
      setError(
        err instanceof Error
          ? err.message
          : "Failed to load knowledge dependency DAG."
      );
    } finally {
      setDagLoading(false);
    }
  }, []);

  useEffect(() => {
    if (selectedItem) {
      void loadDagForItem(selectedItem.id);
    }
  }, [selectedItem?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const handleSearch = async (e: FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);
    try {
      const res = await mathmindApi.searchKnowledge({
        query: searchQuery.trim() || null,
        tier: activeTier,
        limit: 30,
      });
      setSearchMatches(res.results);
      if (res.results.length > 0) {
        setSelectedItem(res.results[0].item);
      }
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Hybrid knowledge search failed."
      );
    } finally {
      setLoading(false);
    }
  };

  const handleExport = async () => {
    setError(null);
    try {
      const bundle = await mathmindApi.exportKnowledge(activeTier);
      setExportBundle(bundle);
      setImportJson(JSON.stringify(bundle, null, 2));
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to export knowledge bundle."
      );
    }
  };

  const handleImport = async () => {
    setError(null);
    setImportResult(null);
    try {
      const parsed = JSON.parse(importJson) as KnowledgeExportBundle;
      const res = await mathmindApi.importKnowledge(parsed);
      setImportResult(res);
      void loadTierItems(activeTier);
    } catch (err) {
      setError(
        err instanceof Error ? err.message : "Failed to import knowledge bundle."
      );
    }
  };

  const displayedItems = searchMatches
    ? searchMatches.map((m) => m.item)
    : items;

  return (
    <div className="stack">
      <header className="view-header">
        <div>
          <h2 className="view-title">Knowledge Graph &amp; Epistemic Memory</h2>
          <p className="view-desc">
            Strict 4-tier separation, hybrid structural/AST/cosine search,
            interactive dependency DAG, provenance versioning, and
            re-verified JSON bundle export/import.
          </p>
        </div>
        <div className="row">
          <button type="button" className="btn" onClick={() => void handleExport()}>
            Export Tier Bundle
          </button>
        </div>
      </header>

      <div className="tabs" role="tablist" aria-label="Knowledge tiers">
        {KNOWLEDGE_TIERS.map((tier) => (
          <button
            key={tier}
            type="button"
            role="tab"
            aria-selected={activeTier === tier}
            className="tab-btn"
            onClick={() => setActiveTier(tier)}
          >
            {tier}
          </button>
        ))}
      </div>

      <form className="card row" onSubmit={handleSearch}>
        <input
          aria-label="Similarity search query"
          className="input mono"
          style={{ flex: "1 1 280px" }}
          value={searchQuery}
          onChange={(e) => setSearchQuery(e.target.value)}
          placeholder="Search statement, canonical form, or AST tokens..."
        />
        <button type="submit" className="btn btn-primary">
          Similarity Search
        </button>
        {searchMatches !== null && (
          <button
            type="button"
            className="btn"
            onClick={() => void loadTierItems(activeTier)}
          >
            Clear Search
          </button>
        )}
      </form>

      {loading && (
        <StateNotice kind="loading" message="Querying knowledge repository..." />
      )}

      {error && <StateNotice kind="error" message={error} />}

      {!loading && displayedItems.length === 0 && !error && (
        <StateNotice
          kind="empty"
          message={`No knowledge items stored in ${activeTier}.`}
        />
      )}

      {displayedItems.length > 0 && (
        <div className="grid-2">
          <section className="card stack">
            <h3 className="card-title">
              <span>Items ({displayedItems.length})</span>
              <KnowledgeTierBadge tier={activeTier} />
            </h3>
            <div className="stack">
              {displayedItems.map((item, idx) => {
                const match = searchMatches?.[idx];
                const isSelected = selectedItem?.id === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    className="stat-tile"
                    style={{
                      textAlign: "left",
                      cursor: "pointer",
                      borderColor: isSelected
                        ? "var(--accent-indigo)"
                        : undefined,
                    }}
                    onClick={() => setSelectedItem(item)}
                  >
                    <div
                      className="row"
                      style={{ justifyContent: "space-between" }}
                    >
                      <strong>{item.title}</strong>
                      <StatusBadge status={item.verification_status} />
                    </div>
                    <div
                      className="mono"
                      style={{
                        marginTop: "0.3rem",
                        fontSize: "0.8rem",
                        color: "#93c5fd",
                      }}
                    >
                      {item.canonical_form || item.statement_text}
                    </div>
                    <div
                      style={{
                        marginTop: "0.25rem",
                        fontSize: "0.75rem",
                        color: "var(--text-muted)",
                      }}
                    >
                      v{item.version} · {item.domain}
                      {match ? ` · score=${match.score.toFixed(3)}` : ""}
                    </div>
                  </button>
                );
              })}
            </div>
          </section>

          <section className="card stack">
            <h3 className="card-title">Provenance &amp; Dependency DAG</h3>
            {dagLoading && (
              <StateNotice kind="loading" message="Loading dependency DAG..." />
            )}
            {selectedItem && (
              <div className="stack">
                <div className="row" style={{ justifyContent: "space-between" }}>
                  <strong>{selectedItem.title}</strong>
                  <StatusBadge status={selectedItem.verification_status} />
                </div>
                <div style={{ fontSize: "0.8rem", color: "var(--text-secondary)" }}>
                  <div>
                    ID: <code className="mono">{selectedItem.id}</code> · Version:{" "}
                    <code className="mono">v{selectedItem.version}</code>
                  </div>
                  <div>
                    Parent Version:{" "}
                    <code className="mono">
                      {selectedItem.parent_version_id ?? "none"}
                    </code>
                  </div>
                  <div>
                    Verification Artifact:{" "}
                    <code className="mono">
                      {selectedItem.verification_artifact_id ?? "none"}
                    </code>
                  </div>
                  <div style={{ wordBreak: "break-all" }}>
                    Fingerprint:{" "}
                    <code className="mono">
                      {selectedItem.structural_fingerprint}
                    </code>
                  </div>
                </div>

                {dag && (
                  <KnowledgeDagSvg
                    rootId={dag.root_id}
                    nodes={dag.nodes}
                    edges={dag.edges}
                    ancestors={dag.ancestors}
                    descendants={dag.descendants}
                    onSelectNode={(nid) => void loadDagForItem(nid)}
                  />
                )}
              </div>
            )}
          </section>
        </div>
      )}

      <section className="card stack">
        <h3 className="card-title">
          Bundle Export &amp; Re-Verified Import (SHA-256 + Lean 4 Check)
        </h3>
        {exportBundle && (
          <div className="notice">
            <span>
              Exported {exportBundle.items.length} items · SHA-256:{" "}
              <code className="mono">{exportBundle.checksum_sha256}</code>
            </span>
          </div>
        )}
        <div className="field">
          <label className="field-label" htmlFor="kg-bundle-json">
            KnowledgeExportBundle JSON
          </label>
          <textarea
            id="kg-bundle-json"
            rows={5}
            className="textarea mono"
            value={importJson}
            onChange={(e) => setImportJson(e.target.value)}
            placeholder="Export a tier above or paste a KnowledgeExportBundle JSON to import..."
          />
        </div>
        <div className="row">
          <button
            type="button"
            className="btn btn-primary"
            disabled={!importJson.trim()}
            onClick={() => void handleImport()}
          >
            Import &amp; Re-Verify Bundle
          </button>
        </div>
        {importResult && (
          <div className="stack">
            <div className="notice">
              <span>
                Imported: <strong>{importResult.imported_count}</strong> ·
                Skipped: <strong>{importResult.skipped_count}</strong> ·
                Downgraded:{" "}
                <strong>{importResult.downgraded_ids.length}</strong>
              </span>
            </div>
            {importResult.warnings.length > 0 && (
              <pre className="code-block">
                {importResult.warnings.join("\n")}
              </pre>
            )}
          </div>
        )}
      </section>
    </div>
  );
}
