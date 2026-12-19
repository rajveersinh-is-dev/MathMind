import { useState } from "react";
import type {
  CandidateResult,
  KnowledgeDependencyEdge,
  KnowledgeItemDTO,
} from "../types/mathmind";

export interface RepresentationGraphNode {
  id: string;
  label: string;
  expression: string;
  score: number;
  depth?: number;
}

export interface RepresentationGraphEdge {
  source: string;
  target: string;
  relation: string;
}

export function RepresentationGraphSvg({
  rootLabel,
  candidates,
  rawEdges,
}: {
  rootLabel: string;
  candidates: CandidateResult[];
  rawEdges?: RepresentationGraphEdge[];
}) {
  const [selectedId, setSelectedId] = useState<string>("root");

  const nodes: RepresentationGraphNode[] = [
    {
      id: "root",
      label: "Input",
      expression: rootLabel || "input",
      score: 1,
      depth: 0,
    },
    ...candidates.slice(0, 8).map((c, idx) => ({
      id: c.id || `cand_${idx}`,
      label: c.title,
      expression: c.canonical_form || c.expression,
      score: c.score,
      depth: 1,
    })),
  ];

  const edges: RepresentationGraphEdge[] =
    rawEdges && rawEdges.length > 0
      ? rawEdges
      : nodes.slice(1).map((n, idx) => ({
          source: "root",
          target: n.id,
          relation:
            String(candidates[idx]?.metadata?.relation_type ?? "EQUIVALENT"),
        }));

  const width = 760;
  const childCount = Math.max(1, nodes.length - 1);
  const height = Math.max(240, 70 + childCount * 46);

  const positions = new Map<string, { x: number; y: number }>();
  positions.set("root", { x: 135, y: height / 2 });
  nodes.slice(1).forEach((n, idx) => {
    const step = (height - 60) / Math.max(1, childCount);
    positions.set(n.id, {
      x: 520,
      y: 38 + idx * step + step / 2,
    });
  });

  const selectedNode = nodes.find((n) => n.id === selectedId) ?? nodes[0];

  return (
    <div className="stack">
      <div className="svg-panel">
        <svg
          viewBox={`0 0 ${width} ${height}`}
          role="img"
          aria-label="Interactive representation transformation graph"
          style={{ width: "100%", height: "auto", display: "block" }}
        >
          <defs>
            <marker
              id="rep-arrow"
              viewBox="0 0 10 10"
              refX="8"
              refY="5"
              markerWidth="6"
              markerHeight="6"
              orient="auto-start-reverse"
            >
              <path d="M 0 1 L 10 5 L 0 9 z" fill="#6366f1" />
            </marker>
          </defs>

          {edges.map((e, i) => {
            const p1 = positions.get(e.source);
            const p2 = positions.get(e.target);
            if (!p1 || !p2) return null;
            const mx = (p1.x + p2.x) / 2;
            const my = (p1.y + p2.y) / 2 - 6;
            return (
              <g key={`${e.source}-${e.target}-${i}`}>
                <line
                  x1={p1.x + 88}
                  y1={p1.y}
                  x2={p2.x - 125}
                  y2={p2.y}
                  stroke="#4f46e5"
                  strokeWidth="1.6"
                  markerEnd="url(#rep-arrow)"
                />
                <text
                  x={mx}
                  y={my}
                  fill="#93c5fd"
                  fontSize="10"
                  fontFamily="monospace"
                  textAnchor="middle"
                >
                  {e.relation}
                </text>
              </g>
            );
          })}

          {nodes.map((n) => {
            const pos = positions.get(n.id) ?? { x: 100, y: 100 };
            const isRoot = n.id === "root";
            const isSelected = n.id === selectedNode.id;
            const boxW = isRoot ? 176 : 240;
            const boxH = 34;
            return (
              <g
                key={n.id}
                transform={`translate(${pos.x - boxW / 2}, ${pos.y - boxH / 2})`}
                onClick={() => setSelectedId(n.id)}
                style={{ cursor: "pointer" }}
              >
                <rect
                  width={boxW}
                  height={boxH}
                  rx="6"
                  fill={isRoot ? "#1e1b4b" : "#111827"}
                  stroke={isSelected ? "#38bdf8" : "#394b6e"}
                  strokeWidth={isSelected ? "2" : "1.2"}
                />
                <text
                  x="10"
                  y="14"
                  fill="#e2e8f0"
                  fontSize="10.5"
                  fontWeight="600"
                >
                  {n.label.slice(0, 26)}
                </text>
                <text
                  x="10"
                  y="27"
                  fill="#93c5fd"
                  fontSize="10"
                  fontFamily="monospace"
                >
                  {n.expression.slice(0, 30)}
                </text>
              </g>
            );
          })}
        </svg>
      </div>
      {selectedNode && (
        <div className="notice" aria-live="polite">
          <span>
            Selected node: <strong>{selectedNode.label}</strong> —{" "}
            <code className="mono">{selectedNode.expression}</code>
          </span>
          <span className="mono">score: {selectedNode.score.toFixed(3)}</span>
        </div>
      )}
    </div>
  );
}

export function KnowledgeDagSvg({
  rootId,
  nodes,
  edges,
  ancestors,
  descendants,
  onSelectNode,
}: {
  rootId: string;
  nodes: KnowledgeItemDTO[];
  edges: KnowledgeDependencyEdge[];
  ancestors: KnowledgeItemDTO[];
  descendants: KnowledgeItemDTO[];
  onSelectNode?: (itemId: string) => void;
}) {
  const ancIds = new Set(ancestors.map((a) => a.id));
  const descIds = new Set(descendants.map((d) => d.id));

  const layers: KnowledgeItemDTO[][] = [
    nodes.filter((n) => ancIds.has(n.id)),
    nodes.filter((n) => n.id === rootId),
    nodes.filter((n) => descIds.has(n.id)),
  ];
  const unplaced = nodes.filter(
    (n) => n.id !== rootId && !ancIds.has(n.id) && !descIds.has(n.id)
  );
  if (unplaced.length > 0) {
    layers[2] = [...layers[2], ...unplaced];
  }

  const width = 760;
  const maxLayerLen = Math.max(1, ...layers.map((l) => l.length));
  const height = Math.max(220, maxLayerLen * 64 + 40);
  const colX = [130, 380, 630];

  const pos = new Map<string, { x: number; y: number }>();
  layers.forEach((layer, colIdx) => {
    const count = Math.max(1, layer.length);
    const step = (height - 40) / count;
    layer.forEach((item, rowIdx) => {
      pos.set(item.id, {
        x: colX[colIdx],
        y: 20 + rowIdx * step + step / 2,
      });
    });
  });

  return (
    <div className="svg-panel">
      <svg
        viewBox={`0 0 ${width} ${height}`}
        role="img"
        aria-label="Knowledge dependency DAG"
        style={{ width: "100%", height: "auto", display: "block" }}
      >
        <defs>
          <marker
            id="dag-arrow"
            viewBox="0 0 10 10"
            refX="8"
            refY="5"
            markerWidth="6"
            markerHeight="6"
            orient="auto"
          >
            <path d="M 0 1 L 10 5 L 0 9 z" fill="#38bdf8" />
          </marker>
        </defs>

        {edges.map((e) => {
          const p1 = pos.get(e.source_id);
          const p2 = pos.get(e.target_id);
          if (!p1 || !p2) return null;
          return (
            <g key={e.id}>
              <line
                x1={p1.x}
                y1={p1.y}
                x2={p2.x}
                y2={p2.y}
                stroke="#38bdf8"
                strokeOpacity="0.6"
                strokeWidth="1.5"
                markerEnd="url(#dag-arrow)"
              />
              <text
                x={(p1.x + p2.x) / 2}
                y={(p1.y + p2.y) / 2 - 5}
                fill="#bae6fd"
                fontSize="9.5"
                fontFamily="monospace"
                textAnchor="middle"
              >
                {e.relation_type}
              </text>
            </g>
          );
        })}

        {nodes.map((node) => {
          const p = pos.get(node.id);
          if (!p) return null;
          const isRoot = node.id === rootId;
          const stroke =
            node.verification_status === "VERIFIED"
              ? "#10b981"
              : node.verification_status === "REFUTED"
              ? "#f43f5e"
              : "#f59e0b";
          return (
            <g
              key={node.id}
              transform={`translate(${p.x - 95}, ${p.y - 22})`}
              onClick={() => onSelectNode?.(node.id)}
              style={{ cursor: onSelectNode ? "pointer" : "default" }}
            >
              <rect
                width="190"
                height="44"
                rx="7"
                fill={isRoot ? "#1e1b4b" : "#111827"}
                stroke={stroke}
                strokeWidth={isRoot ? "2.4" : "1.5"}
              />
              <text
                x="9"
                y="17"
                fill="#f8fafc"
                fontSize="10.5"
                fontWeight="600"
              >
                {node.title.slice(0, 24)}
              </text>
              <text
                x="9"
                y="33"
                fill="#94a3b8"
                fontSize="9.5"
                fontFamily="monospace"
              >
                {node.verification_status} · v{node.version}
              </text>
            </g>
          );
        })}
      </svg>
    </div>
  );
}

export interface DataPoint {
  x: number;
  y: number;
  label?: string;
}

export function ExperimentChartSvg({
  points,
  xLabel = "x",
  yLabel = "y",
}: {
  points: DataPoint[];
  xLabel?: string;
  yLabel?: string;
}) {
  if (points.length === 0) {
    return null;
  }

  const width = 680;
  const height = 240;
  const padL = 56;
  const padR = 24;
  const padT = 20;
  const padB = 36;

  const xs = points.map((p) => p.x);
  const ys = points.map((p) => p.y);
  const minX = Math.min(...xs);
  const maxX = Math.max(...xs);
  const minY = Math.min(...ys);
  const maxY = Math.max(...ys);

  const spanX = maxX - minX || 1;
  const spanY = maxY - minY || 1;

  const mapX = (x: number) =>
    padL + ((x - minX) / spanX) * (width - padL - padR);
  const mapY = (y: number) =>
    height - padB - ((y - minY) / spanY) * (height - padT - padB);

  const polylinePoints = points
    .map((p) => `${mapX(p.x).toFixed(1)},${mapY(p.y).toFixed(1)}`)
    .join(" ");

  return (
    <div className="svg-panel">
      <svg
        viewBox={`0 0 ${width} ${height}`}
        role="img"
        aria-label="Experiment numeric sweep and scaling plot"
        style={{ width: "100%", height: "auto", display: "block" }}
      >
        <line
          x1={padL}
          y1={height - padB}
          x2={width - padR}
          y2={height - padB}
          stroke="#475569"
          strokeWidth="1.2"
        />
        <line
          x1={padL}
          y1={padT}
          x2={padL}
          y2={height - padB}
          stroke="#475569"
          strokeWidth="1.2"
        />

        <polyline
          fill="none"
          stroke="#38bdf8"
          strokeWidth="2"
          points={polylinePoints}
        />

        {points.map((p, idx) => (
          <circle
            key={idx}
            cx={mapX(p.x)}
            cy={mapY(p.y)}
            r="3.8"
            fill="#818cf8"
            stroke="#e0e7ff"
            strokeWidth="1"
          >
            <title>
              {p.label ?? `${xLabel}=${p.x}, ${yLabel}=${p.y}`}
            </title>
          </circle>
        ))}

        <text
          x={padL - 8}
          y={padT + 8}
          fill="#94a3b8"
          fontSize="10"
          fontFamily="monospace"
          textAnchor="end"
        >
          {maxY.toFixed(2)}
        </text>
        <text
          x={padL - 8}
          y={height - padB}
          fill="#94a3b8"
          fontSize="10"
          fontFamily="monospace"
          textAnchor="end"
        >
          {minY.toFixed(2)}
        </text>
        <text
          x={width / 2}
          y={height - 8}
          fill="#cbd5e1"
          fontSize="11"
          textAnchor="middle"
        >
          {xLabel} ({minX} .. {maxX})
        </text>
      </svg>
    </div>
  );
}

export interface BenchmarkBarSeries {
  config: string;
  accuracy: number;
  verifiedRate: number;
}

export function BenchmarkComparisonSvg({
  series,
}: {
  series: BenchmarkBarSeries[];
}) {
  if (series.length === 0) return null;

  const width = 620;
  const height = 220;
  const padL = 52;
  const padB = 34;
  const padT = 24;
  const chartH = height - padT - padB;
  const groupW = (width - padL - 20) / series.length;

  return (
    <div className="svg-panel">
      <svg
        viewBox={`0 0 ${width} ${height}`}
        role="img"
        aria-label="Benchmark accuracy and formal verification rate chart"
        style={{ width: "100%", height: "auto", display: "block" }}
      >
        <line
          x1={padL}
          y1={height - padB}
          x2={width - 16}
          y2={height - padB}
          stroke="#475569"
        />
        <line
          x1={padL}
          y1={padT}
          x2={padL}
          y2={height - padB}
          stroke="#475569"
        />

        {series.map((item, idx) => {
          const x0 = padL + idx * groupW + groupW * 0.2;
          const barW = Math.min(36, groupW * 0.26);
          const accH = Math.max(2, Math.min(1, item.accuracy) * chartH);
          const verH = Math.max(2, Math.min(1, item.verifiedRate) * chartH);
          return (
            <g key={item.config}>
              <rect
                x={x0}
                y={height - padB - accH}
                width={barW}
                height={accH}
                fill="#6366f1"
                rx="3"
              />
              <text
                x={x0 + barW / 2}
                y={height - padB - accH - 4}
                fill="#c7d2fe"
                fontSize="10"
                fontFamily="monospace"
                textAnchor="middle"
              >
                {(item.accuracy * 100).toFixed(0)}%
              </text>

              <rect
                x={x0 + barW + 8}
                y={height - padB - verH}
                width={barW}
                height={verH}
                fill="#10b981"
                rx="3"
              />
              <text
                x={x0 + barW + 8 + barW / 2}
                y={height - padB - verH - 4}
                fill="#a7f3d0"
                fontSize="10"
                fontFamily="monospace"
                textAnchor="middle"
              >
                {(item.verifiedRate * 100).toFixed(0)}%
              </text>

              <text
                x={x0 + barW + 4}
                y={height - 12}
                fill="#e2e8f0"
                fontSize="11"
                fontWeight="600"
                textAnchor="middle"
              >
                Config {item.config}
              </text>
            </g>
          );
        })}

        <text
          x={padL + 10}
          y={14}
          fill="#c7d2fe"
          fontSize="10"
          fontFamily="monospace"
        >
          ■ Accuracy (indigo)   ■ Verified Yield (emerald)
        </text>
      </svg>
    </div>
  );
}
