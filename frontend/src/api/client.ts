import type {
  BenchmarkDatasetSummary,
  BenchmarkReportDTO,
  BenchmarkRunRequest,
  DemoDescriptor,
  DemoRunResultDTO,
  ExperimentInput,
  ExperimentRecordDTO,
  HealthResponse,
  JobStatusResponse,
  JobSubmittedResponse,
  KnowledgeCreateRequest,
  KnowledgeExportBundle,
  KnowledgeGraphResponse,
  KnowledgeImportResponse,
  KnowledgeItemDTO,
  KnowledgeSearchRequest,
  KnowledgeSearchResponse,
  KnowledgeTier,
  LeanVerifyRequest,
  LearningTelemetryResponse,
  MetricsResponse,
  OperatorInvokeRequest,
  OperatorName,
  OperatorOutput,
  OperatorsListResponse,
  OrchestrateRequest,
  OrchestrateResponse,
  VerificationArtifactDTO,
  VerificationStatus,
} from "../types/mathmind";

export class ApiError extends Error {
  readonly status: number;
  readonly errorCode: string;
  readonly details: Record<string, unknown>;

  constructor(
    message: string,
    status: number,
    errorCode = "HTTP_ERROR",
    details: Record<string, unknown> = {}
  ) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.errorCode = errorCode;
    this.details = details;
  }
}

export interface RequestOptions {
  signal?: AbortSignal;
}

function buildQuery(
  params: Record<string, string | number | boolean | undefined | null>
): string {
  const sp = new URLSearchParams();
  for (const [key, val] of Object.entries(params)) {
    if (val !== undefined && val !== null && val !== "") {
      sp.set(key, String(val));
    }
  }
  const qs = sp.toString();
  return qs ? `?${qs}` : "";
}

function unwrapList<T>(payload: unknown, ...keys: string[]): T[] {
  if (Array.isArray(payload)) {
    return payload as T[];
  }
  if (payload && typeof payload === "object") {
    const rec = payload as Record<string, unknown>;
    for (const key of keys) {
      if (Array.isArray(rec[key])) {
        return rec[key] as T[];
      }
    }
  }
  return [];
}

async function requestJson<T>(
  path: string,
  init: RequestInit = {}
): Promise<T> {
  const headers = new Headers(init.headers);
  if (init.body !== undefined && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }
  if (!headers.has("Accept")) {
    headers.set("Accept", "application/json");
  }

  let res: Response;
  try {
    res = await fetch(path, { ...init, headers });
  } catch (err) {
    const msg =
      err instanceof Error ? err.message : "Network request failed";
    throw new ApiError(
      `Cannot reach MathMind API (${msg}). Ensure backend is running on http://127.0.0.1:8000.`,
      0,
      "NETWORK_ERROR"
    );
  }

  const text = await res.text();
  let parsed: unknown = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = text;
    }
  }

  if (!res.ok) {
    let message = `Request failed with HTTP ${res.status}`;
    let errorCode = "HTTP_ERROR";
    let details: Record<string, unknown> = {};

    if (parsed && typeof parsed === "object") {
      const obj = parsed as Record<string, unknown>;
      if (typeof obj.message === "string") {
        message = obj.message;
      } else if (typeof obj.detail === "string") {
        message = obj.detail;
      } else if (obj.detail && typeof obj.detail === "object") {
        const d = obj.detail as Record<string, unknown>;
        if (typeof d.message === "string") {
          message = d.message;
        } else {
          message = JSON.stringify(obj.detail);
        }
        if (typeof d.error_code === "string") {
          errorCode = d.error_code;
        }
        if (d.details && typeof d.details === "object") {
          details = d.details as Record<string, unknown>;
        }
      }
      if (typeof obj.error_code === "string") {
        errorCode = obj.error_code;
      }
      if (obj.details && typeof obj.details === "object") {
        details = obj.details as Record<string, unknown>;
      }
    } else if (typeof parsed === "string" && parsed.trim()) {
      message = parsed;
    }

    throw new ApiError(message, res.status, errorCode, details);
  }

  return parsed as T;
}

export const mathmindApi = {
  // Health & Metrics
  getHealth(
    opts?: RequestOptions & { rootEndpoint?: boolean }
  ): Promise<HealthResponse> {
    const path = opts?.rootEndpoint ? "/health" : "/api/v1/health";
    return requestJson<HealthResponse>(path, { signal: opts?.signal });
  },

  getMetrics(opts?: RequestOptions): Promise<MetricsResponse> {
    return requestJson<MetricsResponse>("/api/v1/metrics", {
      signal: opts?.signal,
    });
  },

  // Operators
  listOperators(opts?: RequestOptions): Promise<OperatorsListResponse> {
    return requestJson<OperatorsListResponse>("/api/v1/operators", {
      signal: opts?.signal,
    });
  },

  invokeOperator<TInput = Record<string, unknown>>(
    operatorName: OperatorName | string,
    body: OperatorInvokeRequest<TInput>,
    opts?: RequestOptions
  ): Promise<OperatorOutput | JobSubmittedResponse> {
    return requestJson<OperatorOutput | JobSubmittedResponse>(
      `/api/v1/operators/${encodeURIComponent(operatorName)}`,
      {
        method: "POST",
        body: JSON.stringify(body),
        signal: opts?.signal,
      }
    );
  },

  // Orchestrator & Learning Layer
  orchestrate(
    body: OrchestrateRequest,
    opts?: RequestOptions
  ): Promise<OrchestrateResponse | JobSubmittedResponse> {
    return requestJson<OrchestrateResponse | JobSubmittedResponse>(
      "/api/v1/orchestrate",
      {
        method: "POST",
        body: JSON.stringify(body),
        signal: opts?.signal,
      }
    );
  },

  getLearningTelemetry(
    opts?: RequestOptions
  ): Promise<LearningTelemetryResponse> {
    return requestJson<LearningTelemetryResponse>(
      "/api/v1/orchestrator/learning",
      { signal: opts?.signal }
    );
  },

  // Jobs
  async listJobs(
    limit = 50,
    opts?: RequestOptions
  ): Promise<JobStatusResponse[]> {
    const data = await requestJson<unknown>(
      `/api/v1/jobs${buildQuery({ limit })}`,
      { signal: opts?.signal }
    );
    return unwrapList<JobStatusResponse>(data, "jobs", "items");
  },

  getJob(jobId: string, opts?: RequestOptions): Promise<JobStatusResponse> {
    return requestJson<JobStatusResponse>(
      `/api/v1/jobs/${encodeURIComponent(jobId)}`,
      { signal: opts?.signal }
    );
  },

  cancelJob(jobId: string, opts?: RequestOptions): Promise<JobStatusResponse> {
    return requestJson<JobStatusResponse>(
      `/api/v1/jobs/${encodeURIComponent(jobId)}/cancel`,
      {
        method: "POST",
        signal: opts?.signal,
      }
    );
  },

  // Knowledge System
  async listKnowledge(
    params?: {
      tier?: KnowledgeTier;
      domain?: string;
      verification_status?: VerificationStatus;
      limit?: number;
      offset?: number;
    },
    opts?: RequestOptions
  ): Promise<KnowledgeItemDTO[]> {
    const qs = buildQuery({
      tier: params?.tier,
      domain: params?.domain,
      verification_status: params?.verification_status,
      limit: params?.limit,
      offset: params?.offset,
    });
    const data = await requestJson<unknown>(`/api/v1/knowledge${qs}`, {
      signal: opts?.signal,
    });
    return unwrapList<KnowledgeItemDTO>(data, "items", "results");
  },

  createKnowledge(
    body: KnowledgeCreateRequest,
    opts?: RequestOptions
  ): Promise<KnowledgeItemDTO> {
    return requestJson<KnowledgeItemDTO>("/api/v1/knowledge", {
      method: "POST",
      body: JSON.stringify(body),
      signal: opts?.signal,
    });
  },

  getKnowledgeItem(
    id: string,
    opts?: RequestOptions
  ): Promise<KnowledgeItemDTO> {
    return requestJson<KnowledgeItemDTO>(
      `/api/v1/knowledge/${encodeURIComponent(id)}`,
      { signal: opts?.signal }
    );
  },

  getKnowledgeDependencies(
    id: string,
    opts?: RequestOptions
  ): Promise<KnowledgeGraphResponse> {
    return requestJson<KnowledgeGraphResponse>(
      `/api/v1/knowledge/${encodeURIComponent(id)}/dependencies`,
      { signal: opts?.signal }
    );
  },

  searchKnowledge(
    body: KnowledgeSearchRequest,
    opts?: RequestOptions
  ): Promise<KnowledgeSearchResponse> {
    return requestJson<KnowledgeSearchResponse>("/api/v1/knowledge/search", {
      method: "POST",
      body: JSON.stringify(body),
      signal: opts?.signal,
    });
  },

  exportKnowledge(
    tier?: KnowledgeTier,
    opts?: RequestOptions
  ): Promise<KnowledgeExportBundle> {
    return requestJson<KnowledgeExportBundle>(
      `/api/v1/knowledge/export${buildQuery({ tier })}`,
      { signal: opts?.signal }
    );
  },

  importKnowledge(
    bundle: KnowledgeExportBundle,
    opts?: RequestOptions
  ): Promise<KnowledgeImportResponse> {
    return requestJson<KnowledgeImportResponse>("/api/v1/knowledge/import", {
      method: "POST",
      body: JSON.stringify(bundle),
      signal: opts?.signal,
    });
  },

  // Lean 4 Formal Verification
  verifyLean(
    body: LeanVerifyRequest,
    opts?: RequestOptions
  ): Promise<VerificationArtifactDTO> {
    return requestJson<VerificationArtifactDTO>("/api/v1/verify/lean", {
      method: "POST",
      body: JSON.stringify(body),
      signal: opts?.signal,
    });
  },

  async listVerificationArtifacts(
    limit = 50,
    opts?: RequestOptions
  ): Promise<VerificationArtifactDTO[]> {
    const data = await requestJson<unknown>(
      `/api/v1/verify/artifacts${buildQuery({ limit })}`,
      { signal: opts?.signal }
    );
    return unwrapList<VerificationArtifactDTO>(data, "artifacts", "items");
  },

  getVerificationArtifact(
    id: string,
    opts?: RequestOptions
  ): Promise<VerificationArtifactDTO> {
    return requestJson<VerificationArtifactDTO>(
      `/api/v1/verify/artifacts/${encodeURIComponent(id)}`,
      { signal: opts?.signal }
    );
  },

  // Experiments
  async listExperiments(
    limit = 50,
    opts?: RequestOptions
  ): Promise<ExperimentRecordDTO[]> {
    const data = await requestJson<unknown>(
      `/api/v1/experiments${buildQuery({ limit })}`,
      { signal: opts?.signal }
    );
    return unwrapList<ExperimentRecordDTO>(data, "experiments", "items");
  },

  runExperiment(
    body: ExperimentInput & { seed?: number | null },
    opts?: RequestOptions
  ): Promise<ExperimentRecordDTO> {
    return requestJson<ExperimentRecordDTO>("/api/v1/experiments/run", {
      method: "POST",
      body: JSON.stringify(body),
      signal: opts?.signal,
    });
  },

  // Benchmarks & Demos
  async listBenchmarkDatasets(
    opts?: RequestOptions
  ): Promise<BenchmarkDatasetSummary[]> {
    const data = await requestJson<unknown>("/api/v1/benchmarks/datasets", {
      signal: opts?.signal,
    });
    return unwrapList<BenchmarkDatasetSummary>(data, "datasets", "items");
  },

  runBenchmarks(
    body: BenchmarkRunRequest,
    opts?: RequestOptions
  ): Promise<BenchmarkReportDTO> {
    return requestJson<BenchmarkReportDTO>("/api/v1/benchmarks/run", {
      method: "POST",
      body: JSON.stringify(body),
      signal: opts?.signal,
    });
  },

  async listBenchmarkResults(
    opts?: RequestOptions
  ): Promise<BenchmarkReportDTO[]> {
    const data = await requestJson<unknown>("/api/v1/benchmarks/results", {
      signal: opts?.signal,
    });
    return unwrapList<BenchmarkReportDTO>(data, "results", "reports", "items");
  },

  async listDemos(opts?: RequestOptions): Promise<DemoDescriptor[]> {
    const data = await requestJson<unknown>("/api/v1/demos", {
      signal: opts?.signal,
    });
    return unwrapList<DemoDescriptor>(data, "demos", "items");
  },

  runDemo(demoId: string, opts?: RequestOptions): Promise<DemoRunResultDTO> {
    return requestJson<DemoRunResultDTO>(
      `/api/v1/demos/${encodeURIComponent(demoId)}/run`,
      {
        method: "POST",
        signal: opts?.signal,
      }
    );
  },
};
