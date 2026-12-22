//! MCP tool registry and implementations.
//!
//! Twenty-three tools are exposed for backward compatibility: the eleven
//! standardized reasoning operators, nine service tools (orchestration, Lean
//! verification, knowledge query/search/dependencies/store, job status/cancel,
//! health), and three machine-oriented composites (`batch_investigate`,
//! `verify_and_store`, `batch_verify_lean`). `knowledge_query` remains as the
//! combined search-or-fetch entry point, while `knowledge_search` and
//! `knowledge_dependencies` preserve the Python-era 18-tool surface.
//!
//! Every tool answers with compact JSON. Reasoning operators are executed by
//! the native Rust engines in `mathmind-orchestrator`; nothing here calls an
//! external model or requires an API key. Tool calls accept an optional
//! `verbosity` argument (`full` or `minimal`): the minimal form strips verbose
//! explanations and duplicate metadata while keeping verification status,
//! witnesses, canonical forms, structural fingerprints and Lean artifacts.
//! The `serve --compact` CLI flag makes the minimal form the default.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use mathmind_core::schemas::{
    DependencyEdgeInput, DuplicatePolicy, ExecutionEnvironment, JsonMap, KnowledgeCreateRequest,
    LeanVerifyRequest, OperatorInput, OperatorOutput, OrchestrationCheckpoint,
    ReproducibilityMetadata, ResourceBudget, VerificationArtifactDTO,
};
use mathmind_core::{KnowledgeTier, VerificationStatus};
use mathmind_knowledge::dto::KnowledgeSearchRequest;
use mathmind_knowledge::time::now_iso;
use mathmind_lean::{
    CancellationToken, LeanConfig, diagnose_lean_error, verify_lean_code_with_cancellation,
};
use mathmind_orchestrator::combine_verification_status;
use mathmind_orchestrator::engine::{OrchestrateRequest, ReasoningOrchestrator};
use mathmind_orchestrator::operators::{
    DEFAULT_SEED, OperatorCall, OperatorContext, OperatorKind, OperatorResult, execute_operator,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::error::ToolError;
use crate::runtime::ServerRuntime;

/// One registered tool.
#[derive(Debug, Clone)]
pub struct ToolSpec {
    /// Canonical tool name.
    pub name: &'static str,
    /// Short display title.
    pub title: &'static str,
    /// What the tool does.
    pub description: &'static str,
    /// Frozen JSON input schema.
    pub input_schema: Value,
    /// Implementation selector.
    pub handler: ToolHandler,
}

/// Implementation selector for a registered tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolHandler {
    /// One of the eleven standardized reasoning operators.
    Operator(OperatorKind),
    /// Adaptive multi-step orchestration.
    Orchestrate,
    /// Four-stage Lean 4 audit.
    VerifyLean,
    /// Hybrid knowledge search / dependency graph.
    KnowledgeQuery,
    /// Hybrid knowledge search only.
    KnowledgeSearch,
    /// Dependency DAG of one knowledge item.
    KnowledgeDependencies,
    /// Anti-conflation knowledge insertion.
    KnowledgeStore,
    /// Async job status.
    JobStatus,
    /// Async job cancellation.
    CancelJob,
    /// Server health snapshot.
    SystemHealth,
    /// Composite: bounded structure/representation/invariant investigation.
    BatchInvestigate,
    /// Composite: Lean verification followed by tiered storage.
    VerifyAndStore,
    /// Composite: dependency-ordered Lean verification of a lemma DAG.
    BatchVerifyLean,
}

// ---------------------------------------------------------------------------
// Schema helpers
// ---------------------------------------------------------------------------

fn object_schema(properties: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut map = Map::new();
    for (name, schema) in properties {
        map.insert(name.to_owned(), schema);
    }
    map.entry("verbosity".to_owned())
        .or_insert_with(verbosity_prop);
    json!({
        "type": "object",
        "properties": map,
        "required": required,
        "additionalProperties": true,
    })
}

fn string_prop(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn integer_prop(description: &str, default: Option<i64>) -> Value {
    match default {
        Some(default) => json!({"type": "integer", "description": description, "default": default}),
        None => json!({"type": "integer", "description": description}),
    }
}

fn number_prop(description: &str, default: Option<f64>) -> Value {
    match default {
        Some(default) => json!({"type": "number", "description": description, "default": default}),
        None => json!({"type": "number", "description": description}),
    }
}

fn boolean_prop(description: &str, default: bool) -> Value {
    json!({"type": "boolean", "description": description, "default": default})
}

fn enum_prop(values: &[&str], default: Option<&str>, description: &str) -> Value {
    match default {
        Some(default) => {
            json!({"type": "string", "enum": values, "default": default, "description": description})
        }
        None => json!({"type": "string", "enum": values, "description": description}),
    }
}

/// Optional response-verbosity control accepted by every tool call.
fn verbosity_prop() -> Value {
    enum_prop(
        &["full", "minimal"],
        Some("full"),
        "Response verbosity: 'minimal' strips verbose explanations and duplicate metadata \
         while keeping verification status, witnesses, canonical forms, structural \
         fingerprints and Lean artifacts. Defaults to 'minimal' when the server runs \
         with --compact.",
    )
}

fn array_prop(items: Value, description: &str) -> Value {
    json!({"type": "array", "items": items, "description": description})
}

fn object_prop(description: &str) -> Value {
    json!({"type": "object", "description": description, "additionalProperties": true})
}

// ---------------------------------------------------------------------------
// Output schemas (MCP 2025-06-18 `outputSchema`)
// ---------------------------------------------------------------------------

fn string_output() -> Value {
    json!({"type": "string"})
}

fn number_output() -> Value {
    json!({"type": "number"})
}

fn integer_output() -> Value {
    json!({"type": "integer"})
}

fn boolean_output() -> Value {
    json!({"type": "boolean"})
}

fn nullable_string_output() -> Value {
    json!({"type": ["string", "null"]})
}

/// Any JSON value (used for open, polymorphic payload slots).
fn any_output() -> Value {
    json!({})
}

fn array_output(items: Value) -> Value {
    json!({"type": "array", "items": items})
}

fn open_object_output() -> Value {
    json!({"type": "object", "additionalProperties": true})
}

fn object_output(properties: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut map = Map::new();
    for (name, schema) in properties {
        map.insert(name.to_owned(), schema);
    }
    json!({
        "type": "object",
        "properties": map,
        "required": required,
        "additionalProperties": true,
    })
}

fn one_of_output(options: Vec<Value>) -> Value {
    json!({"type": "object", "oneOf": options})
}

/// Shared payload of `isError` tool results (kept in `structuredContent` for
/// machine consumers), so an `outputSchema` stays valid on failures too.
fn tool_error_output_schema() -> Value {
    object_output(
        vec![
            ("error_type", string_output()),
            ("error_code", string_output()),
            ("http_status", integer_output()),
            ("detail", string_output()),
            ("details", open_object_output()),
        ],
        &["error_code", "detail"],
    )
}

/// Success schema plus the shared error alternative.
fn with_error_output(success: Value) -> Value {
    json!({
        "type": "object",
        "anyOf": [success, tool_error_output_schema()],
    })
}

/// Shared contract of all eleven reasoning operators.
fn operator_output_schema() -> Value {
    object_output(
        vec![
            ("operation_id", string_output()),
            ("operator_name", string_output()),
            ("input_summary", string_output()),
            (
                "candidates",
                array_output(object_output(
                    vec![
                        ("id", string_output()),
                        ("title", string_output()),
                        ("verification_status", string_output()),
                        ("score", number_output()),
                        ("canonical_form", nullable_string_output()),
                    ],
                    &["id", "verification_status"],
                )),
            ),
            ("mathematical_explanations", array_output(string_output())),
            ("verification_status", string_output()),
            ("evidence", array_output(open_object_output())),
            ("computational_cost", open_object_output()),
            ("known_limitations", array_output(string_output())),
            ("reproducibility", open_object_output()),
            (
                "suggested_next_operations",
                array_output(open_object_output()),
            ),
        ],
        &[
            "operation_id",
            "operator_name",
            "input_summary",
            "verification_status",
            "computational_cost",
            "reproducibility",
        ],
    )
}

fn knowledge_search_output_schema() -> Value {
    object_output(
        vec![
            ("total", integer_output()),
            (
                "results",
                array_output(object_output(
                    vec![
                        ("item", open_object_output()),
                        ("score", number_output()),
                        ("exact_fingerprint_match", boolean_output()),
                        ("cosine_similarity", number_output()),
                        ("jaccard_similarity", number_output()),
                        ("text_match_score", number_output()),
                    ],
                    &["item", "score"],
                )),
            ),
        ],
        &["total", "results"],
    )
}

fn dependency_graph_output_schema() -> Value {
    object_output(
        vec![
            ("root_id", string_output()),
            ("nodes", array_output(open_object_output())),
            ("edges", array_output(open_object_output())),
            ("ancestors", array_output(open_object_output())),
            ("descendants", array_output(open_object_output())),
        ],
        &["root_id", "nodes", "edges"],
    )
}

fn job_output_schema() -> Value {
    object_output(
        vec![
            ("job_id", string_output()),
            ("kind", string_output()),
            ("status", string_output()),
            ("progress", number_output()),
            ("result", any_output()),
            ("error", any_output()),
            ("created_at", string_output()),
            ("updated_at", string_output()),
        ],
        &["job_id", "status", "progress"],
    )
}

fn lean_artifact_output_schema(extra: Vec<(&str, Value)>, required_extra: &[&str]) -> Value {
    let mut properties = vec![
        ("id", string_output()),
        ("knowledge_item_id", nullable_string_output()),
        ("backend", string_output()),
        ("theorem_name", string_output()),
        ("expected_statement", string_output()),
        ("exit_code", integer_output()),
        ("stdout", string_output()),
        ("stderr", string_output()),
        ("has_sorry", boolean_output()),
        ("forbidden_constructs", array_output(string_output())),
        ("axioms_used", array_output(string_output())),
        ("unintended_axioms", array_output(string_output())),
        ("statement_matched", boolean_output()),
        ("verified", boolean_output()),
        ("environment", open_object_output()),
        ("created_at", string_output()),
    ];
    properties.extend(extra);
    let mut required = vec![
        "id",
        "backend",
        "theorem_name",
        "verified",
        "statement_matched",
    ];
    required.extend(required_extra);
    object_output(properties, &required)
}

fn orchestration_output_schema() -> Value {
    object_output(
        vec![
            ("orchestration_id", string_output()),
            ("problem_class", string_output()),
            ("steps", array_output(open_object_output())),
            ("final_verification_status", string_output()),
            ("summary", string_output()),
            (
                "suggested_next_operations",
                array_output(open_object_output()),
            ),
            ("reproducibility", open_object_output()),
        ],
        &[
            "orchestration_id",
            "problem_class",
            "final_verification_status",
            "summary",
        ],
    )
}

fn knowledge_store_output_schema() -> Value {
    object_output(
        vec![
            ("id", string_output()),
            ("title", string_output()),
            ("domain", string_output()),
            ("tier", string_output()),
            ("verification_status", string_output()),
            ("statement_text", string_output()),
            ("created", boolean_output()),
            ("payload", open_object_output()),
        ],
        &["id", "tier", "verification_status", "created"],
    )
}

fn system_health_output_schema() -> Value {
    object_output(
        vec![
            ("status", string_output()),
            ("server", open_object_output()),
            ("security", open_object_output()),
            ("tools", open_object_output()),
            ("prompts", open_object_output()),
            ("resources", open_object_output()),
            ("jobs", open_object_output()),
            ("knowledge", open_object_output()),
            ("lean", open_object_output()),
        ],
        &["status", "server"],
    )
}

fn batch_investigate_output_schema() -> Value {
    object_output(
        vec![
            ("expression", string_output()),
            ("domain", string_output()),
            ("depth", integer_output()),
            ("seed", integer_output()),
            ("steps", array_output(open_object_output())),
            ("step_count", integer_output()),
            ("failed_steps", integer_output()),
            ("aggregate_verification_status", string_output()),
        ],
        &[
            "steps",
            "step_count",
            "failed_steps",
            "aggregate_verification_status",
        ],
    )
}

fn batch_verify_lean_output_schema() -> Value {
    object_output(
        vec![
            ("items", array_output(open_object_output())),
            ("order", array_output(string_output())),
            ("total", integer_output()),
            ("passed", integer_output()),
            ("failed", integer_output()),
            ("skipped", integer_output()),
            ("errors", integer_output()),
            ("cache_hits", integer_output()),
            ("stored", integer_output()),
            ("all_verified", boolean_output()),
        ],
        &[
            "items",
            "order",
            "total",
            "passed",
            "failed",
            "skipped",
            "errors",
            "all_verified",
        ],
    )
}

impl ToolSpec {
    /// MCP `outputSchema` for the tool's `structuredContent` (success and
    /// `isError` payloads both validate). Composite/open-ended results stay
    /// permissive but are still objects.
    pub fn output_schema(&self) -> Option<Value> {
        let success = match self.handler {
            ToolHandler::Operator(_) => operator_output_schema(),
            ToolHandler::Orchestrate => orchestration_output_schema(),
            ToolHandler::VerifyLean => lean_artifact_output_schema(
                vec![
                    ("persisted", boolean_output()),
                    ("persist_error", string_output()),
                    (
                        "diagnostics",
                        array_output(object_output(
                            vec![
                                ("category", string_output()),
                                ("summary", string_output()),
                                ("hint", string_output()),
                                ("evidence", array_output(string_output())),
                            ],
                            &["category", "hint"],
                        )),
                    ),
                ],
                &[],
            ),
            ToolHandler::KnowledgeQuery => one_of_output(vec![
                knowledge_search_output_schema(),
                object_output(
                    vec![
                        ("item", open_object_output()),
                        ("dependency_graph", dependency_graph_output_schema()),
                    ],
                    &["item", "dependency_graph"],
                ),
            ]),
            ToolHandler::KnowledgeSearch => knowledge_search_output_schema(),
            ToolHandler::KnowledgeDependencies => dependency_graph_output_schema(),
            ToolHandler::KnowledgeStore => knowledge_store_output_schema(),
            ToolHandler::JobStatus | ToolHandler::CancelJob => job_output_schema(),
            ToolHandler::SystemHealth => system_health_output_schema(),
            ToolHandler::BatchInvestigate => batch_investigate_output_schema(),
            ToolHandler::VerifyAndStore => object_output(
                vec![
                    ("verified", boolean_output()),
                    ("stored", boolean_output()),
                    ("failures", array_output(string_output())),
                    ("artifact", lean_artifact_output_schema(Vec::new(), &[])),
                    ("artifact_persisted", boolean_output()),
                    ("artifact_persist_error", string_output()),
                    ("knowledge", open_object_output()),
                    (
                        "diagnostics",
                        array_output(object_output(
                            vec![
                                ("category", string_output()),
                                ("summary", string_output()),
                                ("hint", string_output()),
                                ("evidence", array_output(string_output())),
                            ],
                            &["category", "hint"],
                        )),
                    ),
                ],
                &["verified", "stored"],
            ),
            ToolHandler::BatchVerifyLean => batch_verify_lean_output_schema(),
        };
        Some(with_error_output(success))
    }
}

fn common_props() -> Vec<(&'static str, Value)> {
    vec![
        (
            "budget",
            json!({
                "type": "object",
                "description": "Optional ResourceBudget overrides: max_wall_time_s (0<..<=120), max_cpu_time_s (0<..<=90), max_memory_mb (32..=2048), max_iterations (1..=100000), max_output_bytes (1024..=10485760).",
                "additionalProperties": true,
            }),
        ),
        (
            "async_mode",
            boolean_prop(
                "Submit the work as a bounded background job and return its job id.",
                false,
            ),
        ),
        (
            "seed",
            integer_prop("Deterministic random seed.", Some(DEFAULT_SEED)),
        ),
    ]
}

fn operator_schema(extra: Vec<(&'static str, Value)>, required: &[&str]) -> Value {
    let mut properties = extra;
    properties.extend(common_props());
    object_schema(properties, required)
}

/// Arguments shared by `knowledge_query` and `knowledge_search`.
fn knowledge_search_props() -> Vec<(&'static str, Value)> {
    vec![
        ("query", string_prop("Free-text query.")),
        ("domain", string_prop("Restrict to a mathematical domain.")),
        (
            "tier",
            enum_prop(
                &[
                    "VERIFIED_KNOWLEDGE",
                    "CANDIDATE_KNOWLEDGE",
                    "EXPERIMENTAL_EVIDENCE",
                    "REJECTED_OR_INVALID_RESULTS",
                ],
                None,
                "Restrict to an epistemic tier.",
            ),
        ),
        (
            "verification_status",
            enum_prop(
                &[
                    "VERIFIED",
                    "CANDIDATE",
                    "EXPERIMENTAL",
                    "REFUTED",
                    "INCONCLUSIVE",
                    "ERROR",
                ],
                None,
                "Restrict to a verification status.",
            ),
        ),
        (
            "structural_fingerprint",
            string_prop("Exact structural fingerprint to match."),
        ),
        (
            "features",
            json!({"type": "object", "additionalProperties": {"type": "number"}, "description": "Pre-computed query feature vector."}),
        ),
        (
            "ast_tokens",
            array_prop(json!({"type": "string"}), "Pre-computed query AST tokens."),
        ),
        (
            "limit",
            integer_prop("Maximum number of results (1..=200).", Some(20)),
        ),
    ]
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

/// All registered tools, in a stable order.
pub fn tool_specs() -> Vec<ToolSpec> {
    let budget_seed = || {
        vec![
            (
                "budget",
                object_prop("Optional ResourceBudget overrides for the whole run."),
            ),
            (
                "seed",
                integer_prop("Deterministic random seed.", Some(DEFAULT_SEED)),
            ),
        ]
    };
    let mut orchestrate_props = vec![
        ("problem", object_prop("Structured problem dictionary.")),
        ("goal", string_prop("Optional natural-language goal.")),
        (
            "max_steps",
            integer_prop("Maximum adaptive reasoning steps (1..=15).", Some(5)),
        ),
        (
            "checkpoint",
            object_prop(
                "Optional OrchestrationCheckpoint from a previous partial run to resume without re-executing completed steps.",
            ),
        ),
    ];
    orchestrate_props.extend(budget_seed());
    orchestrate_props.push((
        "async_mode",
        boolean_prop("Run the orchestration as a tracked background job.", false),
    ));
    orchestrate_props.push((
        "strategy",
        string_prop("Operator-selection strategy: 'ucb1' (default) or 'thompson'."),
    ));

    vec![
        ToolSpec {
            name: "analyze_structure",
            title: "Analyze structure",
            description: "Module A: Parse expressions, equations, sequences, recurrences, matrices, graphs, or relations into canonical AST/DAG, SHA-256 fingerprint, symmetries, and equivalence checks.",
            input_schema: operator_schema(
                vec![
                    ("expression", string_prop("Expression to analyze.")),
                    (
                        "domain",
                        enum_prop(
                            &[
                                "auto",
                                "expression",
                                "equation",
                                "sequence",
                                "recurrence",
                                "matrix",
                                "graph",
                                "set_relation",
                                "combinatorics",
                            ],
                            Some("auto"),
                            "Input domain selector.",
                        ),
                    ),
                    (
                        "payload",
                        object_prop("Structured payload for non-expression domains."),
                    ),
                    (
                        "compare_with",
                        string_prop("Optional second expression to compare against."),
                    ),
                ],
                &[],
            ),
            handler: ToolHandler::Operator(OperatorKind::AnalyzeStructure),
        },
        ToolSpec {
            name: "search_representations",
            title: "Search representations",
            description: "Module B: Discover alternative algebraic, variable-change, optimization, recurrence, matrix, or graph representations with tractability scoring.",
            input_schema: operator_schema(
                vec![
                    ("expression", string_prop("Expression to re-represent.")),
                    ("domain", string_prop("Domain hint (default \"auto\").")),
                    ("payload", object_prop("Structured payload.")),
                    (
                        "target_forms",
                        array_prop(json!({"type": "string"}), "Target representation families."),
                    ),
                    ("max_depth", integer_prop("Search depth (1..=6).", Some(2))),
                ],
                &[],
            ),
            handler: ToolHandler::Operator(OperatorKind::SearchRepresentations),
        },
        ToolSpec {
            name: "discover_invariants",
            title: "Discover invariants",
            description: "Module C: Discover exact linear, polynomial (Vandermonde nullspace), modular, matrix, graph, or algebraic invariants.",
            input_schema: operator_schema(
                vec![
                    (
                        "system_type",
                        enum_prop(
                            &["recurrence", "transition", "matrix", "graph", "algebraic"],
                            Some("transition"),
                            "Kind of system being analyzed.",
                        ),
                    ),
                    (
                        "transitions",
                        json!({"type": "object", "additionalProperties": {"type": "string"}, "description": "Named transition rules, e.g. {\"x\": \"x + y\", \"y\": \"x\"}."}),
                    ),
                    ("initial_state", object_prop("Initial state assignment.")),
                    (
                        "matrix",
                        array_prop(
                            array_prop(json!({"type": ["number", "string"]}), "Matrix row."),
                            "Matrix entries (numbers or symbolic strings).",
                        ),
                    ),
                    (
                        "edges",
                        array_prop(
                            array_prop(
                                json!({"type": "integer"}),
                                "Graph edge as [source, target].",
                            ),
                            "Graph edges.",
                        ),
                    ),
                    ("expression", string_prop("Expression form of the system.")),
                    (
                        "max_degree",
                        integer_prop("Maximum invariant degree (1..=4).", Some(2)),
                    ),
                    (
                        "modulus",
                        integer_prop("Optional modular modulus (2..=10007).", None),
                    ),
                ],
                &[],
            ),
            handler: ToolHandler::Operator(OperatorKind::DiscoverInvariants),
        },
        ToolSpec {
            name: "transfer_analogy",
            title: "Transfer analogy",
            description: "Module D: Extract structural signatures across domains, classify isomorphisms/homomorphisms/analogies, and test transferred claims in the target domain.",
            input_schema: operator_schema(
                vec![
                    ("source", object_prop("Source structure description.")),
                    ("target", object_prop("Target structure description.")),
                    (
                        "source_claim",
                        string_prop("Claim to transport from source to target."),
                    ),
                ],
                &["source", "target"],
            ),
            handler: ToolHandler::Operator(OperatorKind::TransferAnalogy),
        },
        ToolSpec {
            name: "find_recursive_structure",
            title: "Find recursive structure",
            description: "Module E: Detect linear recurrences (Hankel RREF + Berlekamp-Massey), finite-difference polynomials, generating functions, fixed points, and matrix self-similarity.",
            input_schema: operator_schema(
                vec![
                    (
                        "sequence",
                        array_prop(
                            json!({"type": ["integer", "number", "string"]}),
                            "Observed sequence values.",
                        ),
                    ),
                    (
                        "expression",
                        string_prop("Optional closed-form expression."),
                    ),
                    (
                        "matrix",
                        array_prop(
                            array_prop(json!({"type": ["number", "string"]}), "Matrix row."),
                            "Matrix entries.",
                        ),
                    ),
                    (
                        "max_order",
                        integer_prop("Maximum recurrence order (1..=20).", Some(6)),
                    ),
                ],
                &[],
            ),
            handler: ToolHandler::Operator(OperatorKind::FindRecursiveStructure),
        },
        ToolSpec {
            name: "attack_conjecture",
            title: "Attack conjecture",
            description: "Module F: Attack conjectures via boundary cases, seeded random trials, bounded exhaustive search, and symbolic difference solving; minimize witnesses and suggest domain restrictions.",
            input_schema: operator_schema(
                vec![
                    (
                        "conjecture",
                        string_prop("Conjecture statement or expression."),
                    ),
                    (
                        "domain",
                        enum_prop(
                            &[
                                "integers", "naturals", "reals", "algebra", "graph", "matrix",
                            ],
                            Some("integers"),
                            "Domain of quantification.",
                        ),
                    ),
                    (
                        "variables",
                        array_prop(
                            json!({"type": "string"}),
                            "Free variables (inferred when empty).",
                        ),
                    ),
                    (
                        "assumptions",
                        array_prop(
                            json!({"type": "string"}),
                            "Assumptions restricting the search.",
                        ),
                    ),
                    (
                        "search_bound",
                        integer_prop("Bounded exhaustive search bound (1..=500).", Some(20)),
                    ),
                    (
                        "trials",
                        integer_prop("Seeded random trials (1..=50000).", Some(200)),
                    ),
                ],
                &["conjecture"],
            ),
            handler: ToolHandler::Operator(OperatorKind::AttackConjecture),
        },
        ToolSpec {
            name: "abstract_problem",
            title: "Abstract problem",
            description: "Module G: Lift concrete mathematical objects into verified algebraic/relational structures and track preserved vs lost properties.",
            input_schema: operator_schema(
                vec![
                    (
                        "problem",
                        object_prop("Structured concrete problem description."),
                    ),
                    (
                        "target_structures",
                        array_prop(
                            json!({"type": "string"}),
                            "Structures to abstract toward (e.g. \"group\", \"ring\").",
                        ),
                    ),
                ],
                &["problem"],
            ),
            handler: ToolHandler::Operator(OperatorKind::AbstractProblem),
        },
        ToolSpec {
            name: "refine_abstraction",
            title: "Refine abstraction",
            description: "Module G: Identify missing axioms from counterexamples or required properties and refine the abstract structure along axiom hierarchies.",
            input_schema: operator_schema(
                vec![
                    (
                        "problem",
                        object_prop("Structured concrete problem description."),
                    ),
                    (
                        "current_abstraction",
                        string_prop("Current abstraction name or description."),
                    ),
                    (
                        "counterexample",
                        object_prop("Counterexample forcing refinement."),
                    ),
                    (
                        "required_properties",
                        array_prop(
                            json!({"type": "string"}),
                            "Properties the refined abstraction must preserve.",
                        ),
                    ),
                ],
                &["problem", "current_abstraction"],
            ),
            handler: ToolHandler::Operator(OperatorKind::RefineAbstraction),
        },
        ToolSpec {
            name: "experiment",
            title: "Run experiment",
            description: "Module H: Execute seeded reproducible symbolic sweeps, numerical evaluations, Monte Carlo trials, bounded exhaustive searches, or asymptotic scaling fits.",
            input_schema: operator_schema(
                vec![
                    ("expression", string_prop("Expression under test.")),
                    (
                        "experiment_type",
                        enum_prop(
                            &[
                                "symbolic_sweep",
                                "numerical_eval",
                                "monte_carlo",
                                "bounded_exhaustive",
                                "asymptotic_scaling",
                            ],
                            Some("symbolic_sweep"),
                            "Experiment family.",
                        ),
                    ),
                    (
                        "parameters",
                        json!({"type": "object", "description": "Parameter ranges to sweep (name -> list or object).", "additionalProperties": true}),
                    ),
                    (
                        "predicate",
                        string_prop("Optional predicate applied to results."),
                    ),
                    (
                        "trials",
                        integer_prop("Number of trials (1..=50000).", Some(100)),
                    ),
                ],
                &["expression"],
            ),
            handler: ToolHandler::Operator(OperatorKind::Experiment),
        },
        ToolSpec {
            name: "generate_intermediate_lemmas",
            title: "Generate intermediate lemmas",
            description: "Deterministic structural goal decomposition producing topologically ordered sub-lemmas with Lean-4-exportable skeletons.",
            input_schema: operator_schema(
                vec![
                    ("target_statement", string_prop("Statement to decompose.")),
                    (
                        "domain",
                        string_prop("Mathematical domain hint (default \"algebra\")."),
                    ),
                    (
                        "assumptions",
                        array_prop(json!({"type": "string"}), "Available assumptions."),
                    ),
                    (
                        "max_lemmas",
                        integer_prop("Maximum number of lemmas (1..=20).", Some(6)),
                    ),
                ],
                &["target_statement"],
            ),
            handler: ToolHandler::Operator(OperatorKind::GenerateIntermediateLemmas),
        },
        ToolSpec {
            name: "rank_reasoning_paths",
            title: "Rank reasoning paths",
            description: "Deterministic 1-3 step reasoning path ranker combining Module A features, LearningLayer telemetry, synergy, and cost.",
            input_schema: operator_schema(
                vec![
                    ("problem", object_prop("Structured problem description.")),
                    (
                        "candidate_paths",
                        json!({"type": "array", "items": {"type": "array", "items": {"type": "string"}}, "description": "Candidate paths as operator-name sequences."}),
                    ),
                    (
                        "objective",
                        enum_prop(
                            &["accuracy", "verification_yield", "low_cost", "balanced"],
                            Some("balanced"),
                            "Ranking objective.",
                        ),
                    ),
                    (
                        "max_paths",
                        integer_prop("Maximum number of paths to return (1..=20).", Some(5)),
                    ),
                ],
                &["problem"],
            ),
            handler: ToolHandler::Operator(OperatorKind::RankReasoningPaths),
        },
        ToolSpec {
            name: "orchestrate_reasoning",
            title: "Orchestrate reasoning",
            description: "Run the adaptive multi-step reasoning orchestrator with UCB1 learning telemetry and knowledge memory.",
            input_schema: object_schema(orchestrate_props, &["problem"]),
            handler: ToolHandler::Orchestrate,
        },
        ToolSpec {
            name: "verify_lean",
            title: "Verify Lean 4",
            description: "Verify a named Lean 4 theorem via the 4-stage comment-aware, kernel, axiom, and elaborated signature audit.",
            input_schema: object_schema(
                vec![
                    (
                        "lean_source",
                        string_prop("Complete Lean source containing the theorem."),
                    ),
                    (
                        "theorem_name",
                        string_prop("Fully qualified theorem name to verify."),
                    ),
                    (
                        "expected_statement",
                        string_prop("Expected Lean type of the theorem."),
                    ),
                    (
                        "knowledge_item_id",
                        string_prop("Optional knowledge item this verification belongs to."),
                    ),
                    (
                        "timeout_s",
                        number_prop("Lean process timeout in seconds (0.5<..<=120).", Some(30.0)),
                    ),
                    (
                        "max_memory_mb",
                        integer_prop(
                            "Lean memory cap in MiB (32..=8192; default 2048), forwarded to Lean's -M flag.",
                            None,
                        ),
                    ),
                ],
                &["lean_source", "theorem_name", "expected_statement"],
            ),
            handler: ToolHandler::VerifyLean,
        },
        ToolSpec {
            name: "knowledge_query",
            title: "Query knowledge",
            description: "Hybrid search over persistent mathematical knowledge memory (fingerprint, feature cosine, AST Jaccard, and text), or fetch one item with its dependency DAG by item_id.",
            input_schema: {
                let mut properties = vec![(
                    "item_id",
                    string_prop(
                        "Fetch this knowledge item and its ancestor/descendant dependency graph instead of searching.",
                    ),
                )];
                properties.extend(knowledge_search_props());
                object_schema(properties, &[])
            },
            handler: ToolHandler::KnowledgeQuery,
        },
        ToolSpec {
            name: "knowledge_search",
            title: "Search knowledge",
            description: "Hybrid search over persistent mathematical knowledge memory (fingerprint, feature cosine, AST Jaccard, and text). Python-era alias kept alongside knowledge_query.",
            input_schema: object_schema(knowledge_search_props(), &[]),
            handler: ToolHandler::KnowledgeSearch,
        },
        ToolSpec {
            name: "knowledge_dependencies",
            title: "Knowledge dependencies",
            description: "Retrieve the ancestor and descendant dependency DAG for a stored knowledge item. Python-era alias kept alongside knowledge_query.",
            input_schema: object_schema(
                vec![(
                    "item_id",
                    string_prop("Knowledge item whose dependency DAG should be returned."),
                )],
                &["item_id"],
            ),
            handler: ToolHandler::KnowledgeDependencies,
        },
        ToolSpec {
            name: "knowledge_store",
            title: "Store knowledge",
            description: "Persist a mathematical knowledge item enforcing strict anti-conflation tiers, deduplication, and atomic dependencies.",
            input_schema: object_schema(
                vec![
                    ("title", string_prop("Title.")),
                    ("domain", string_prop("Mathematical domain.")),
                    (
                        "tier",
                        enum_prop(
                            &[
                                "VERIFIED_KNOWLEDGE",
                                "CANDIDATE_KNOWLEDGE",
                                "EXPERIMENTAL_EVIDENCE",
                                "REJECTED_OR_INVALID_RESULTS",
                            ],
                            None,
                            "Target epistemic tier.",
                        ),
                    ),
                    (
                        "verification_status",
                        enum_prop(
                            &[
                                "VERIFIED",
                                "CANDIDATE",
                                "EXPERIMENTAL",
                                "REFUTED",
                                "INCONCLUSIVE",
                                "ERROR",
                            ],
                            None,
                            "Verification status (must be permitted by the tier).",
                        ),
                    ),
                    ("statement_text", string_prop("Statement text.")),
                    ("canonical_form", string_prop("Canonical form, when known.")),
                    (
                        "structural_fingerprint",
                        string_prop("Structural fingerprint, when precomputed."),
                    ),
                    ("payload", object_prop("Open JSON payload.")),
                    (
                        "verification_artifact_id",
                        string_prop("Verification artifact backing the item."),
                    ),
                    (
                        "dependencies",
                        array_prop(
                            json!({
                                "type": "object",
                                "properties": {
                                    "target_id": {"type": "string"},
                                    "relation_type": {"type": "string", "enum": ["DEPENDS_ON", "DERIVED_FROM", "ANALOGOUS_TO", "REFUTES", "REFINES"]},
                                    "metadata": {"type": "object"},
                                },
                                "required": ["target_id", "relation_type"],
                            }),
                            "Dependency edges to existing items.",
                        ),
                    ),
                    (
                        "on_duplicate",
                        enum_prop(
                            &["return_existing", "create_version", "error"],
                            Some("return_existing"),
                            "Duplicate-handling policy.",
                        ),
                    ),
                    (
                        "reproducibility",
                        object_prop(
                            "ReproducibilityMetadata; generated automatically when omitted.",
                        ),
                    ),
                ],
                &[
                    "title",
                    "domain",
                    "tier",
                    "verification_status",
                    "statement_text",
                ],
            ),
            handler: ToolHandler::KnowledgeStore,
        },
        ToolSpec {
            name: "get_job_status",
            title: "Get job status",
            description: "Check the execution status, progress, and result/error of an async MathMind job.",
            input_schema: object_schema(
                vec![(
                    "job_id",
                    string_prop("Job identifier returned by an async tool call."),
                )],
                &["job_id"],
            ),
            handler: ToolHandler::JobStatus,
        },
        ToolSpec {
            name: "cancel_job",
            title: "Cancel job",
            description: "Cancel a running or pending async MathMind job through its cooperative cancellation token.",
            input_schema: object_schema(
                vec![("job_id", string_prop("Job identifier to cancel."))],
                &["job_id"],
            ),
            handler: ToolHandler::CancelJob,
        },
        ToolSpec {
            name: "system_health",
            title: "System health",
            description: "Report server version, transport, tool counts, bounded job tracker state, knowledge-store counts, and Lean workspace availability as compact JSON.",
            input_schema: object_schema(Vec::new(), &[]),
            handler: ToolHandler::SystemHealth,
        },
        ToolSpec {
            name: "batch_investigate",
            title: "Batch investigate",
            description: "Composite: run a bounded structure -> representations -> knowledge -> invariants -> conjecture -> lemmas pipeline over one problem and return compact per-step evidence with an aggregate verification status.",
            input_schema: object_schema(
                vec![
                    (
                        "problem",
                        json!({
                            "type": "object",
                            "description": "Problem description; must contain a string 'expression', 'statement' or 'conjecture'. Optional keys: 'domain', 'transitions', 'matrix', 'edges', 'variables'.",
                            "additionalProperties": true,
                        }),
                    ),
                    (
                        "depth",
                        integer_prop("Investigation depth (1..=4).", Some(2)),
                    ),
                    (
                        "include_knowledge",
                        boolean_prop("Query stored knowledge for related items.", true),
                    ),
                    (
                        "budget",
                        object_prop("Optional ResourceBudget overrides, split across steps."),
                    ),
                    (
                        "seed",
                        integer_prop("Deterministic random seed.", Some(DEFAULT_SEED)),
                    ),
                ],
                &["problem"],
            ),
            handler: ToolHandler::BatchInvestigate,
        },
        ToolSpec {
            name: "verify_and_store",
            title: "Verify and store",
            description: "Composite: run the 4-stage Lean audit and, only when it fully passes, persist the result as VERIFIED_KNOWLEDGE tied to the artifact id. Never promotes partial results.",
            input_schema: object_schema(
                vec![
                    (
                        "lean_source",
                        string_prop("Complete Lean source containing the theorem."),
                    ),
                    (
                        "theorem_name",
                        string_prop("Fully qualified theorem name to verify."),
                    ),
                    (
                        "expected_statement",
                        string_prop("Expected Lean type of the theorem."),
                    ),
                    (
                        "title",
                        string_prop("Knowledge title (default derived from theorem_name)."),
                    ),
                    (
                        "domain",
                        string_prop("Mathematical domain (default \"algebra\")."),
                    ),
                    (
                        "knowledge_item_id",
                        string_prop("Optional knowledge item this verification belongs to."),
                    ),
                    (
                        "timeout_s",
                        number_prop("Lean process timeout in seconds (0.5<..<=120).", Some(30.0)),
                    ),
                    (
                        "max_memory_mb",
                        integer_prop(
                            "Lean memory cap in MiB (32..=8192; default 2048), forwarded to Lean's -M flag.",
                            None,
                        ),
                    ),
                ],
                &["lean_source", "theorem_name", "expected_statement"],
            ),
            handler: ToolHandler::VerifyAndStore,
        },
        ToolSpec {
            name: "batch_verify_lean",
            title: "Batch verify Lean",
            description: "Composite: verify a DAG of Lean lemmas plus a theorem in topological order, reusing cached passing artifacts, skipping dependents of failed prerequisites, and optionally persisting passing results as VERIFIED_KNOWLEDGE.",
            input_schema: object_schema(
                vec![
                    (
                        "items",
                        array_prop(
                            json!({
                                "type": "object",
                                "properties": {
                                    "id": {"type": "string", "description": "Unique item id inside this batch."},
                                    "lean_source": {"type": "string", "description": "Complete Lean source containing the theorem."},
                                    "theorem_name": {"type": "string", "description": "Fully qualified theorem name to verify."},
                                    "expected_statement": {"type": "string", "description": "Expected Lean type of the theorem."},
                                    "depends_on": {
                                        "type": "array",
                                        "items": {"type": "string"},
                                        "default": [],
                                        "description": "Ids of items that must pass before this one runs.",
                                    },
                                },
                                "required": ["id", "lean_source", "theorem_name", "expected_statement"],
                                "additionalProperties": true,
                            }),
                            "Dependency DAG of lemmas and the final theorem (verified in topological order).",
                        ),
                    ),
                    (
                        "timeout_s",
                        number_prop(
                            "Per-item Lean process timeout in seconds (0.5<..<=120).",
                            Some(30.0),
                        ),
                    ),
                    (
                        "max_memory_mb",
                        integer_prop(
                            "Lean memory cap in MiB (32..=8192; default 2048), forwarded to Lean's -M flag.",
                            None,
                        ),
                    ),
                    (
                        "store_verified",
                        boolean_prop(
                            "Persist passing artifacts and their statements as VERIFIED_KNOWLEDGE.",
                            false,
                        ),
                    ),
                ],
                &["items"],
            ),
            handler: ToolHandler::BatchVerifyLean,
        },
    ]
}

/// Look up a tool by name.
pub fn find_tool(name: &str) -> Option<ToolSpec> {
    tool_specs().into_iter().find(|spec| spec.name == name)
}

/// `tools/list` payload.
pub fn tool_list_json() -> Value {
    let tools: Vec<Value> = tool_specs()
        .into_iter()
        .map(|spec| {
            let mut entry = json!({
                "name": spec.name,
                "title": spec.title,
                "description": spec.description,
                "inputSchema": spec.input_schema,
            });
            if let Some(output_schema) = spec.output_schema() {
                entry["outputSchema"] = output_schema;
            }
            entry
        })
        .collect();
    json!({"tools": tools})
}

/// Compact counts for health reporting.
pub fn tool_summary() -> Value {
    let specs = tool_specs();
    let operators = specs
        .iter()
        .filter(|spec| matches!(spec.handler, ToolHandler::Operator(_)))
        .count();
    let composites = specs
        .iter()
        .filter(|spec| {
            matches!(
                spec.handler,
                ToolHandler::BatchInvestigate
                    | ToolHandler::VerifyAndStore
                    | ToolHandler::BatchVerifyLean
            )
        })
        .count();
    json!({
        "count": specs.len(),
        "operators": operators,
        "composites": composites,
        "service": specs.len() - operators - composites,
    })
}

/// Catalog of the eleven reasoning operators with their frozen input schemas.
pub fn operator_catalog() -> Value {
    let operators: Vec<Value> = tool_specs()
        .into_iter()
        .filter_map(|spec| match spec.handler {
            ToolHandler::Operator(kind) => {
                let index = OperatorKind::ALL
                    .iter()
                    .position(|candidate| *candidate == kind)
                    .map_or(0, |position| position + 1);
                Some(json!({
                    "name": spec.name,
                    "module": format!("Operator {index}"),
                    "description": spec.description,
                    "input_schema": spec.input_schema,
                }))
            }
            _ => None,
        })
        .collect();
    json!({"operators": operators})
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Invoke one tool with JSON arguments.
///
/// Unknown tools are `NOT_FOUND`; malformed arguments are `VALIDATION_ERROR`.
/// Reasoning-operator and Lean failures are structured `isError` payloads.
pub fn call_tool(
    runtime: &ServerRuntime,
    name: &str,
    arguments: Value,
) -> Result<Value, ToolError> {
    call_tool_cancellable(runtime, name, arguments, None)
}

/// Invoke one tool, cooperatively checking `cancellation` at its boundaries.
pub fn call_tool_cancellable(
    runtime: &ServerRuntime,
    name: &str,
    arguments: Value,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    if let Some(token) = cancellation {
        token.raise_if_cancelled().map_err(cancellation_error)?;
    }
    let spec =
        find_tool(name).ok_or_else(|| ToolError::not_found(format!("Tool {name:?} not found")))?;
    let mut args = match arguments {
        Value::Object(map) => map,
        Value::Null => Map::new(),
        _ => return Err(ToolError::validation("arguments must be a JSON object")),
    };
    enforce_argument_size(&args)?;
    let verbosity = requested_verbosity(&args, runtime)?;
    // `verbosity` is a transport-level control: never forward it to a tool.
    args.remove("verbosity");
    runtime.record_tool_call();
    let value = dispatch(runtime, spec.handler, &args, cancellation)?;
    Ok(apply_verbosity(value, verbosity))
}

fn cancellation_error(error: mathmind_lean::LeanError) -> ToolError {
    ToolError::new("Cancelled", "OPERATION_CANCELLED", 409, error.to_string())
}

fn enforce_argument_size(args: &Map<String, Value>) -> Result<(), ToolError> {
    let encoded = serde_json::to_vec(&Value::Object(args.clone())).map_err(ToolError::from)?;
    let limit = crate::protocol::MAX_FRAME_BYTES;
    if encoded.len() > limit {
        return Err(ToolError::new(
            "PayloadTooLarge",
            "PAYLOAD_TOO_LARGE",
            413,
            format!("MCP tool arguments exceed the {limit}-byte limit"),
        )
        .with_details(json!({
            "limit_bytes": limit,
            "observed_bytes": encoded.len(),
        })));
    }
    Ok(())
}

fn dispatch(
    runtime: &ServerRuntime,
    handler: ToolHandler,
    args: &Map<String, Value>,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    match handler {
        ToolHandler::Operator(kind) => operator_tool(runtime, kind, args, cancellation),
        ToolHandler::Orchestrate => orchestrate_tool(runtime, args, cancellation),
        ToolHandler::VerifyLean => verify_lean_tool(runtime, args, cancellation),
        ToolHandler::KnowledgeQuery => knowledge_query_tool(runtime, args),
        ToolHandler::KnowledgeSearch => knowledge_search_tool(runtime, args),
        ToolHandler::KnowledgeDependencies => knowledge_dependencies_tool(runtime, args),
        ToolHandler::KnowledgeStore => knowledge_store_tool(runtime, args),
        ToolHandler::JobStatus => job_status_tool(runtime, args),
        ToolHandler::CancelJob => cancel_job_tool(runtime, args),
        ToolHandler::SystemHealth => Ok(crate::health::health_json(runtime)),
        ToolHandler::BatchInvestigate => batch_investigate_tool(runtime, args, cancellation),
        ToolHandler::VerifyAndStore => verify_and_store_tool(runtime, args, cancellation),
        ToolHandler::BatchVerifyLean => batch_verify_lean_tool(runtime, args, cancellation),
    }
}

// ---------------------------------------------------------------------------
// Response verbosity (minimal-token mode)
// ---------------------------------------------------------------------------

/// Response verbosity of one tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verbosity {
    /// Every field the tool produced.
    Full,
    /// Verbose explanations and duplicate metadata stripped.
    Minimal,
}

/// Keys carrying verbose explanations or metadata duplicated elsewhere.
///
/// Nothing listed here is part of the preserved minimal contract:
/// `verification_status`, `witnesses`, `canonical_form`,
/// `structural_fingerprint` and every Lean artifact field survive untouched.
const MINIMAL_DROP_KEYS: &[&str] = &[
    "mathematical_explanations",
    "input_summary",
    "known_limitations",
    "suggested_next_operations",
    "reproducibility",
];

/// Explicit `verbosity` argument, else the server-wide `--compact` default.
fn requested_verbosity(
    args: &Map<String, Value>,
    runtime: &ServerRuntime,
) -> Result<Verbosity, ToolError> {
    match args.get("verbosity") {
        None | Some(Value::Null) => Ok(if runtime.compact_responses() {
            Verbosity::Minimal
        } else {
            Verbosity::Full
        }),
        Some(value) => match value.as_str() {
            Some("full") => Ok(Verbosity::Full),
            Some("minimal") => Ok(Verbosity::Minimal),
            _ => Err(ToolError::validation(format!(
                "verbosity must be 'full' or 'minimal', got {value}"
            ))),
        },
    }
}

/// Recursively drop [`MINIMAL_DROP_KEYS`] from an object tree.
fn strip_verbose_metadata(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for key in MINIMAL_DROP_KEYS {
                map.remove(*key);
            }
            for child in map.values_mut() {
                strip_verbose_metadata(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_verbose_metadata(item);
            }
        }
        _ => {}
    }
}

/// Apply the requested verbosity to a successful tool result.
fn apply_verbosity(mut value: Value, verbosity: Verbosity) -> Value {
    if verbosity == Verbosity::Minimal {
        strip_verbose_metadata(&mut value);
    }
    value
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

fn orchestrator_tool_error(error: mathmind_orchestrator::OrchestratorError) -> ToolError {
    ToolError::new(
        "OrchestratorError",
        error.error_code(),
        error.http_status(),
        error.to_string(),
    )
}

fn get_json<T: DeserializeOwned>(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<T>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone())
            .map(Some)
            .map_err(ToolError::from),
    }
}

fn get_string(args: &Map<String, Value>, key: &str) -> Result<Option<String>, ToolError> {
    get_json::<String>(args, key)
}

fn required_string(args: &Map<String, Value>, key: &str) -> Result<String, ToolError> {
    get_string(args, key)?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ToolError::validation(format!("missing required string argument '{key}'")))
}

fn get_object(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<Map<String, Value>>, ToolError> {
    get_json::<Map<String, Value>>(args, key)
}

fn required_object(args: &Map<String, Value>, key: &str) -> Result<Map<String, Value>, ToolError> {
    get_object(args, key)?
        .ok_or_else(|| ToolError::validation(format!("missing required object argument '{key}'")))
}

fn get_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>, ToolError> {
    get_json::<bool>(args, key)
}

fn get_u64(args: &Map<String, Value>, key: &str) -> Result<Option<u64>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| {
            ToolError::validation(format!("argument '{key}' must be a non-negative integer"))
        }),
    }
}

fn get_f64(args: &Map<String, Value>, key: &str) -> Result<Option<f64>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| ToolError::validation(format!("argument '{key}' must be a number"))),
    }
}

fn to_json_map(map: &Map<String, Value>) -> JsonMap {
    map.iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn budget_from(args: &Map<String, Value>) -> Result<ResourceBudget, ToolError> {
    let budget = get_json::<ResourceBudget>(args, "budget")?.unwrap_or_default();
    budget.validate().map_err(ToolError::from)?;
    Ok(budget)
}

fn seed_from(args: &Map<String, Value>) -> i64 {
    args.get("seed")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_SEED)
}

fn async_mode_from(args: &Map<String, Value>) -> bool {
    args.get("async_mode")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Input object for an operator: every argument except the common controls,
/// with explicit `null`s dropped so serde defaults apply.
fn operator_input(args: &Map<String, Value>) -> Value {
    let mut filtered = Map::new();
    for (key, value) in args {
        if matches!(key.as_str(), "budget" | "async_mode" | "seed") || value.is_null() {
            continue;
        }
        filtered.insert(key.clone(), value.clone());
    }
    Value::Object(filtered)
}

fn validate_call(call: &OperatorCall) -> Result<(), ToolError> {
    let validated = match call {
        OperatorCall::AnalyzeStructure(input) => input.validate(),
        OperatorCall::SearchRepresentations(input) => input.validate(),
        OperatorCall::DiscoverInvariants(input) => input.validate(),
        OperatorCall::TransferAnalogy(input) => input.validate(),
        OperatorCall::FindRecursiveStructure(input) => input.validate(),
        OperatorCall::AttackConjecture(input) => input.validate(),
        OperatorCall::AbstractProblem(input) => input.validate(),
        OperatorCall::RefineAbstraction(input) => input.validate(),
        OperatorCall::Experiment(input) => input.validate(),
        OperatorCall::GenerateIntermediateLemmas(input) => input.validate(),
        OperatorCall::RankReasoningPaths(input) => input.validate(),
    };
    validated.map_err(ToolError::from)
}

fn execute_call(
    call: &OperatorCall,
    budget: ResourceBudget,
    seed: i64,
    cancellation: Option<CancellationToken>,
) -> Result<OperatorResult, ToolError> {
    validate_call(call)?;
    let mut context = OperatorContext::new().with_budget(budget).with_seed(seed);
    if let Some(token) = cancellation {
        context = context.with_cancellation(token);
    }
    execute_operator(call, &context).map_err(orchestrator_tool_error)
}

// ---------------------------------------------------------------------------
// Reasoning operators
// ---------------------------------------------------------------------------

fn operator_tool(
    runtime: &ServerRuntime,
    kind: OperatorKind,
    args: &Map<String, Value>,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    let budget = budget_from(args)?;
    let seed = seed_from(args);
    let async_mode = async_mode_from(args);
    let call =
        OperatorCall::from_json(kind, operator_input(args)).map_err(orchestrator_tool_error)?;

    if async_mode {
        runtime.jobs().submit(kind.as_str(), move |token| {
            let result = execute_call(&call, budget, seed, Some(token))?;
            Ok(json!(result.output()))
        })
    } else {
        let result = execute_call(&call, budget, seed, cancellation.cloned())?;
        Ok(json!(result.output()))
    }
}

fn orchestrate_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    let problem = required_object(args, "problem")?;
    let checkpoint = match args.get("checkpoint") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<OrchestrationCheckpoint>(value.clone())
                .map_err(|error| ToolError::validation(format!("invalid checkpoint: {error}")))?,
        ),
    };
    let request = OrchestrateRequest {
        problem: to_json_map(&problem),
        goal: get_string(args, "goal")?,
        max_steps: u32::try_from(get_u64(args, "max_steps")?.unwrap_or(5))
            .map_err(|_| ToolError::validation("max_steps is out of range"))?,
        budget: budget_from(args)?,
        seed: seed_from(args),
        checkpoint,
    };
    request.validate().map_err(orchestrator_tool_error)?;
    let seed = request.seed;
    let use_thompson = match get_string(args, "strategy")?.as_deref() {
        None | Some("ucb1") => false,
        Some("thompson") => true,
        Some(other) => {
            return Err(ToolError::validation(format!(
                "unknown strategy '{other}' (expected 'ucb1' or 'thompson')"
            )));
        }
    };

    if async_mode_from(args) {
        runtime
            .jobs()
            .submit("orchestrate_reasoning", move |token| {
                let mut orchestrator = if use_thompson {
                    ReasoningOrchestrator::new()
                        .with_seed(seed)
                        .with_thompson_sampling(seed as u64)
                } else {
                    ReasoningOrchestrator::new().with_seed(seed)
                };
                let response = orchestrator
                    .orchestrate_with_cancellation(&request, Some(&token))
                    .map_err(orchestrator_tool_error)?;
                Ok(json!(response))
            })
    } else {
        let mut orchestrator = if use_thompson {
            ReasoningOrchestrator::new()
                .with_seed(seed)
                .with_thompson_sampling(seed as u64)
        } else {
            ReasoningOrchestrator::new().with_seed(seed)
        };
        let response = orchestrator
            .orchestrate_with_cancellation(&request, cancellation)
            .map_err(orchestrator_tool_error)?;
        Ok(json!(response))
    }
}

// ---------------------------------------------------------------------------
// Lean verification
// ---------------------------------------------------------------------------

fn lean_request(args: &Map<String, Value>) -> Result<LeanVerifyRequest, ToolError> {
    Ok(LeanVerifyRequest {
        lean_source: required_string(args, "lean_source")?,
        theorem_name: required_string(args, "theorem_name")?,
        expected_statement: required_string(args, "expected_statement")?,
        knowledge_item_id: get_string(args, "knowledge_item_id")?,
        timeout_s: get_f64(args, "timeout_s")?.unwrap_or(30.0),
    })
}

/// Bounds of the optional per-call Lean memory cap (MiB).
const MIN_LEAN_MEMORY_MB: u64 = 32;
/// Upper bound of the optional per-call Lean memory cap (MiB).
const MAX_LEAN_MEMORY_MB: u64 = 8192;

/// Reject a Lean memory cap outside the supported bounds.
pub(crate) fn validate_memory_mb(max_memory_mb: Option<u64>) -> Result<(), ToolError> {
    if let Some(mb) = max_memory_mb {
        if !(MIN_LEAN_MEMORY_MB..=MAX_LEAN_MEMORY_MB).contains(&mb) {
            return Err(ToolError::validation(format!(
                "max_memory_mb must be in {MIN_LEAN_MEMORY_MB}..={MAX_LEAN_MEMORY_MB}, got {mb}"
            )));
        }
    }
    Ok(())
}

/// Runtime Lean configuration with the call's optional memory cap applied.
fn lean_config_for(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
) -> Result<LeanConfig, ToolError> {
    let max_memory_mb = get_u64(args, "max_memory_mb")?;
    validate_memory_mb(max_memory_mb)?;
    let mut config = runtime.lean_config()?;
    if let Some(mb) = max_memory_mb {
        config.max_memory_mb = mb;
    }
    Ok(config)
}

/// Structured repair hints derived from a failed artifact's Lean output.
fn artifact_diagnostics(artifact: &VerificationArtifactDTO) -> Value {
    Value::Array(
        diagnose_lean_error(&artifact.stderr, &artifact.stdout)
            .into_iter()
            .map(|diagnostic| {
                json!({
                    "category": diagnostic.category.as_str(),
                    "summary": diagnostic.summary,
                    "hint": diagnostic.hint,
                    "evidence": diagnostic.evidence,
                })
            })
            .collect(),
    )
}

/// Human-readable reasons an artifact did not pass the audit.
fn artifact_failures(artifact: &VerificationArtifactDTO) -> Vec<String> {
    let mut failures: Vec<String> = Vec::new();
    if artifact.exit_code != 0 {
        failures.push(format!("lean exited with code {}", artifact.exit_code));
    }
    if artifact.has_sorry {
        failures.push("proof contains sorry".to_owned());
    }
    if !artifact.statement_matched {
        failures.push("proved statement does not match expected_statement".to_owned());
    }
    if !artifact.unintended_axioms.is_empty() {
        failures.push(format!(
            "unintended axioms: {}",
            artifact.unintended_axioms.join(", ")
        ));
    }
    if !artifact.forbidden_constructs.is_empty() {
        failures.push(format!(
            "forbidden constructs: {}",
            artifact.forbidden_constructs.join(", ")
        ));
    }
    if !artifact.verified && failures.is_empty() {
        failures.push("kernel verification failed".to_owned());
    }
    failures
}

fn persist_artifact(
    runtime: &ServerRuntime,
    artifact: &mathmind_core::VerificationArtifactDTO,
) -> (bool, Option<String>) {
    match runtime.with_repository(|repository| {
        repository
            .save_verification_artifact(artifact)
            .map(|_| ())
            .map_err(ToolError::from)
    }) {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error.detail)),
    }
}

/// Persist an artifact once: an already-stored artifact counts as success.
fn persist_artifact_if_absent(
    runtime: &ServerRuntime,
    artifact: &VerificationArtifactDTO,
) -> (bool, Option<String>) {
    let outcome = runtime.with_repository(|repository| {
        match repository.save_verification_artifact(artifact) {
            Ok(_) => Ok((true, None)),
            Err(error) => {
                // A cached artifact may already be stored: that is success.
                if repository.get_verification_artifact(&artifact.id).is_ok() {
                    Ok((true, None))
                } else {
                    Ok((false, Some(error.to_string())))
                }
            }
        }
    });
    match outcome {
        Ok(outcome) => outcome,
        Err(error) => (false, Some(error.detail)),
    }
}

fn verify_lean_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    let request = lean_request(args)?;
    request.validate().map_err(ToolError::from)?;
    let config = lean_config_for(runtime, args)?;
    let artifact = verify_lean_code_with_cancellation(&request, &config, cancellation)
        .map_err(|error| ToolError::lean(error.to_string()))?;
    let diagnostics = (!artifact.verified).then(|| artifact_diagnostics(&artifact));
    let (persisted, persist_error) = persist_artifact(runtime, &artifact);
    let mut value = json!(artifact);
    if let Some(diagnostics) = diagnostics {
        value["diagnostics"] = diagnostics;
    }
    value["persisted"] = json!(persisted);
    if let Some(error) = persist_error {
        value["persist_error"] = json!(error);
    }
    Ok(value)
}

// ---------------------------------------------------------------------------
// Knowledge
// ---------------------------------------------------------------------------

fn knowledge_search_request(
    args: &Map<String, Value>,
) -> Result<KnowledgeSearchRequest, ToolError> {
    Ok(KnowledgeSearchRequest {
        query: get_string(args, "query")?,
        domain: get_string(args, "domain")?,
        tier: get_json::<KnowledgeTier>(args, "tier")?,
        verification_status: get_json::<VerificationStatus>(args, "verification_status")?,
        structural_fingerprint: get_string(args, "structural_fingerprint")?,
        features: get_json::<BTreeMap<String, f64>>(args, "features")?.unwrap_or_default(),
        ast_tokens: get_json::<Vec<String>>(args, "ast_tokens")?.unwrap_or_default(),
        limit: usize::try_from(get_u64(args, "limit")?.unwrap_or(20))
            .map_err(|_| ToolError::validation("limit is out of range"))?,
    })
}

fn knowledge_query_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    if let Some(item_id) = get_string(args, "item_id")? {
        return runtime.with_repository(|repository| {
            let item = repository.get_item(&item_id)?;
            let graph = repository.get_dependency_graph(&item_id)?;
            Ok(json!({"item": item, "dependency_graph": graph}))
        });
    }
    knowledge_search_tool(runtime, args)
}

fn knowledge_search_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let request = knowledge_search_request(args)?;
    runtime.with_repository(|repository| Ok(json!(repository.search_knowledge(&request)?)))
}

fn knowledge_dependencies_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let item_id = required_string(args, "item_id")?;
    runtime.with_repository(|repository| Ok(json!(repository.get_dependency_graph(&item_id)?)))
}

/// Build a reproducibility record when the client did not supply one.
pub(crate) fn build_reproducibility(
    input: Value,
    algorithm: &str,
    verification_status: VerificationStatus,
) -> ReproducibilityMetadata {
    let mut parameters = JsonMap::new();
    parameters.insert("transport".to_owned(), json!("stdio"));
    ReproducibilityMetadata {
        input,
        algorithm: algorithm.to_owned(),
        algorithm_version: env!("CARGO_PKG_VERSION").to_owned(),
        parameters,
        random_seed: Some(DEFAULT_SEED),
        output: json!({}),
        execution_environment: ExecutionEnvironment {
            python_version: "rust-native".to_owned(),
            platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
            sympy_version: "not-applicable".to_owned(),
            numpy_version: "not-applicable".to_owned(),
            scipy_version: "not-applicable".to_owned(),
            networkx_version: "not-applicable".to_owned(),
            lean_version: None,
            mathlib_available: false,
            sandboxed: true,
        },
        verification_status,
        intermediate_artifacts: Vec::new(),
        timestamp: now_iso(),
        duration_ms: 0.0,
    }
}

fn knowledge_create_request(
    args: &Map<String, Value>,
) -> Result<KnowledgeCreateRequest, ToolError> {
    let tier = get_json::<KnowledgeTier>(args, "tier")?
        .ok_or_else(|| ToolError::validation("missing required argument 'tier'"))?;
    let verification_status = get_json::<VerificationStatus>(args, "verification_status")?
        .ok_or_else(|| ToolError::validation("missing required argument 'verification_status'"))?;
    let title = required_string(args, "title")?;
    let domain = required_string(args, "domain")?;
    let statement_text = required_string(args, "statement_text")?;
    let reproducibility = match get_json::<ReproducibilityMetadata>(args, "reproducibility")? {
        Some(reproducibility) => reproducibility,
        None => build_reproducibility(
            json!({"title": title, "domain": domain, "statement_text": statement_text}),
            "mcp_knowledge_store",
            verification_status,
        ),
    };
    Ok(KnowledgeCreateRequest {
        title,
        domain,
        tier,
        verification_status,
        statement_text,
        canonical_form: get_string(args, "canonical_form")?,
        structural_fingerprint: get_string(args, "structural_fingerprint")?,
        payload: get_json::<JsonMap>(args, "payload")?.unwrap_or_default(),
        reproducibility,
        verification_artifact_id: get_string(args, "verification_artifact_id")?,
        dependencies: get_json::<Vec<DependencyEdgeInput>>(args, "dependencies")?
            .unwrap_or_default(),
        on_duplicate: get_json::<DuplicatePolicy>(args, "on_duplicate")?.unwrap_or_default(),
    })
}

fn knowledge_store_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
) -> Result<Value, ToolError> {
    let request = knowledge_create_request(args)?;
    request.validate().map_err(ToolError::from)?;
    runtime.with_repository(|repository| {
        let (item, created) = repository.create_item_with_status(&request)?;
        let mut value = json!(item);
        value["created"] = json!(created);
        Ok(value)
    })
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

fn job_status_tool(runtime: &ServerRuntime, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let job_id = required_string(args, "job_id")?;
    runtime.jobs().get(&job_id)
}

fn cancel_job_tool(runtime: &ServerRuntime, args: &Map<String, Value>) -> Result<Value, ToolError> {
    let job_id = required_string(args, "job_id")?;
    runtime.jobs().cancel(&job_id)
}

// ---------------------------------------------------------------------------
// Composite tools
// ---------------------------------------------------------------------------

fn build_call(kind: OperatorKind, input: Value) -> Result<OperatorCall, ToolError> {
    OperatorCall::from_json(kind, input).map_err(orchestrator_tool_error)
}

fn push_operator_step(
    steps: &mut Vec<Value>,
    statuses: &mut Vec<VerificationStatus>,
    operator: &str,
    call: &OperatorCall,
    budget: &ResourceBudget,
    seed: i64,
    cancellation: Option<&CancellationToken>,
) {
    match execute_call(call, budget.clone(), seed, cancellation.cloned()) {
        Ok(result) => {
            let output: &OperatorOutput = result.output();
            statuses.push(output.verification_status);
            steps.push(json!({
                "operator": operator,
                "ok": true,
                "verification_status": output.verification_status.as_str(),
                "input_summary": output.input_summary,
                "candidates": output.candidates.iter().map(|candidate| json!({
                    "id": candidate.id,
                    "title": candidate.title,
                    "verification_status": candidate.verification_status.as_str(),
                    "score": candidate.score,
                    "canonical_form": candidate.canonical_form,
                })).collect::<Vec<_>>(),
                "evidence": output.evidence.iter().map(|evidence| json!({
                    "kind": evidence.kind,
                    "description": evidence.description,
                })).collect::<Vec<_>>(),
                "limitations": output.known_limitations,
                "wall_ms": output.computational_cost.wall_ms,
            }));
        }
        Err(error) => {
            steps.push(json!({
                "operator": operator,
                "ok": false,
                "error": error.to_json(),
            }));
        }
    }
}

/// Record one pipeline step whether or not its `OperatorCall` could be built.
///
/// A construction failure (bad argument shape) is surfaced in `steps` with
/// `stage: "construction"` instead of being silently dropped.
fn push_built_step(
    steps: &mut Vec<Value>,
    statuses: &mut Vec<VerificationStatus>,
    operator: &str,
    call: Result<OperatorCall, ToolError>,
    budget: &ResourceBudget,
    seed: i64,
    cancellation: Option<&CancellationToken>,
) {
    match call {
        Ok(call) => {
            push_operator_step(steps, statuses, operator, &call, budget, seed, cancellation)
        }
        Err(error) => steps.push(json!({
            "operator": operator,
            "ok": false,
            "stage": "construction",
            "error": error.to_json(),
        })),
    }
}

/// Split a caller budget across `steps` pipeline stages so one stage cannot
/// consume the whole allowance. Time limits never drop below half a second,
/// iteration limits never below 1, and output limits never below the 1 KiB
/// floor required by [`ResourceBudget::validate`].
fn split_budget(full: &ResourceBudget, steps: u64) -> ResourceBudget {
    let steps = steps.max(1);
    let steps_f = steps as f64;
    ResourceBudget {
        max_wall_time_s: (full.max_wall_time_s / steps_f).max(0.5),
        max_cpu_time_s: (full.max_cpu_time_s / steps_f).max(0.5),
        max_memory_mb: full.max_memory_mb,
        max_iterations: (full.max_iterations / steps).max(1),
        max_output_bytes: (full.max_output_bytes / steps).max(1024),
    }
}

fn batch_investigate_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    let problem = required_object(args, "problem")?;
    let depth = get_u64(args, "depth")?.unwrap_or(2);
    if !(1..=4).contains(&depth) {
        return Err(ToolError::validation("depth must be in 1..=4"));
    }
    let include_knowledge = get_bool(args, "include_knowledge")?.unwrap_or(true);
    let seed = seed_from(args);
    let full_budget = budget_from(args)?;

    let expression = problem
        .get("expression")
        .or_else(|| problem.get("statement"))
        .or_else(|| problem.get("conjecture"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            ToolError::validation(
                "problem must contain a string 'expression', 'statement' or 'conjecture'",
            )
        })?;
    let domain = problem
        .get("domain")
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_owned();
    // The problem-level domain may target the conjecture (e.g. "integers"),
    // which is not an analyze_structure domain; fall back to auto then.
    let structure_domain = match domain.as_str() {
        "auto" | "expression" | "equation" | "sequence" | "recurrence" | "matrix" | "graph"
        | "set_relation" | "combinatorics" => domain.clone(),
        _ => "auto".to_owned(),
    };

    // Bound the whole investigation: split the caller's budget across at most
    // six steps so a single step cannot consume the entire allowance.
    let per_step_budget = split_budget(&full_budget, 6);
    per_step_budget.validate().map_err(ToolError::from)?;

    let mut steps: Vec<Value> = Vec::new();
    let mut statuses: Vec<VerificationStatus> = Vec::new();

    push_built_step(
        &mut steps,
        &mut statuses,
        "analyze_structure",
        build_call(
            OperatorKind::AnalyzeStructure,
            json!({"expression": expression, "domain": structure_domain}),
        ),
        &per_step_budget,
        seed,
        cancellation,
    );

    push_built_step(
        &mut steps,
        &mut statuses,
        "search_representations",
        build_call(
            OperatorKind::SearchRepresentations,
            json!({"expression": expression, "domain": structure_domain, "max_depth": depth}),
        ),
        &per_step_budget,
        seed,
        cancellation,
    );

    if include_knowledge {
        let query_args = Map::from_iter([("query".to_owned(), Value::String(expression.clone()))]);
        match knowledge_query_tool(runtime, &query_args) {
            Ok(results) => {
                let hits: Vec<Value> = results["results"]
                    .as_array()
                    .map(|matches| {
                        matches
                            .iter()
                            .map(|entry| {
                                json!({
                                    "id": entry["item"]["id"],
                                    "title": entry["item"]["title"],
                                    "tier": entry["item"]["tier"],
                                    "verification_status": entry["item"]["verification_status"],
                                    "score": entry["score"],
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                steps.push(json!({
                    "operator": "knowledge_query",
                    "ok": true,
                    "total": results["total"],
                    "hits": hits,
                }));
            }
            Err(error) => steps.push(json!({
                "operator": "knowledge_query",
                "ok": false,
                "error": error.to_json(),
            })),
        }
    }

    let has_system = ["transitions", "matrix", "edges", "system_type"]
        .iter()
        .any(|key| problem.contains_key(*key));
    if has_system {
        let mut input = Map::new();
        for key in [
            "system_type",
            "transitions",
            "initial_state",
            "matrix",
            "edges",
        ] {
            if let Some(value) = problem.get(key) {
                input.insert(key.to_owned(), value.clone());
            }
        }
        input.insert("expression".to_owned(), Value::String(expression.clone()));
        push_built_step(
            &mut steps,
            &mut statuses,
            "discover_invariants",
            build_call(OperatorKind::DiscoverInvariants, Value::Object(input)),
            &per_step_budget,
            seed,
            cancellation,
        );
    }

    if let Some(conjecture) = problem.get("conjecture").and_then(Value::as_str) {
        let conjecture_domain = problem
            .get("domain")
            .and_then(Value::as_str)
            .unwrap_or("integers");
        let variables = problem
            .get("variables")
            .cloned()
            .unwrap_or_else(|| json!([]));
        push_built_step(
            &mut steps,
            &mut statuses,
            "attack_conjecture",
            build_call(
                OperatorKind::AttackConjecture,
                json!({
                    "conjecture": conjecture,
                    "domain": conjecture_domain,
                    "variables": variables,
                    "search_bound": 20,
                    "trials": 100,
                }),
            ),
            &per_step_budget,
            seed,
            cancellation,
        );
    }

    if depth >= 3 {
        push_built_step(
            &mut steps,
            &mut statuses,
            "generate_intermediate_lemmas",
            build_call(
                OperatorKind::GenerateIntermediateLemmas,
                json!({"target_statement": expression, "max_lemmas": 4}),
            ),
            &per_step_budget,
            seed,
            cancellation,
        );
    }

    let failed_steps = steps
        .iter()
        .filter(|step| step["ok"].as_bool() == Some(false))
        .count();
    Ok(json!({
        "problem": expression,
        "domain": domain,
        "depth": depth,
        "seed": seed,
        "steps": steps,
        "step_count": steps.len(),
        "failed_steps": failed_steps,
        "aggregate_verification_status": combine_verification_status(&statuses).as_str(),
    }))
}

fn verify_and_store_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    let request = lean_request(args)?;
    request.validate().map_err(ToolError::from)?;
    let title = get_string(args, "title")?
        .unwrap_or_else(|| format!("Lean verification: {}", request.theorem_name));
    let domain = get_string(args, "domain")?.unwrap_or_else(|| "algebra".to_owned());
    let config = lean_config_for(runtime, args)?;
    let artifact = verify_lean_code_with_cancellation(&request, &config, cancellation)
        .map_err(|error| ToolError::lean(error.to_string()))?;
    let (artifact_persisted, artifact_persist_error) = persist_artifact(runtime, &artifact);

    let failures = artifact_failures(&artifact);

    if !failures.is_empty() || !artifact.verified {
        let diagnostics = artifact_diagnostics(&artifact);
        let mut value = json!({
            "verified": false,
            "stored": false,
            "failures": failures,
            "artifact": artifact,
            "artifact_persisted": artifact_persisted,
        });
        value["diagnostics"] = diagnostics;
        if let Some(error) = artifact_persist_error {
            value["artifact_persist_error"] = json!(error);
        }
        return Ok(value);
    }

    let request_create = KnowledgeCreateRequest {
        title,
        domain,
        tier: KnowledgeTier::VerifiedKnowledge,
        verification_status: VerificationStatus::Verified,
        statement_text: request.expected_statement.clone(),
        canonical_form: Some(request.expected_statement.clone()),
        structural_fingerprint: None,
        payload: JsonMap::from_iter([
            ("lean_source".to_owned(), json!(request.lean_source)),
            ("theorem_name".to_owned(), json!(request.theorem_name)),
        ]),
        reproducibility: build_reproducibility(
            json!({
                "lean_source_sha256": sha256_hex(request.lean_source.as_bytes()),
                "theorem_name": request.theorem_name,
                "expected_statement": request.expected_statement,
            }),
            "mcp_verify_and_store",
            VerificationStatus::Verified,
        ),
        verification_artifact_id: Some(artifact.id.clone()),
        dependencies: Vec::new(),
        on_duplicate: DuplicatePolicy::ReturnExisting,
    };
    request_create.validate().map_err(ToolError::from)?;
    let stored = runtime.with_repository(|repository| {
        let (item, created) = repository.create_item_with_status(&request_create)?;
        Ok(json!({"item": item, "created": created}))
    })?;
    Ok(json!({
        "verified": true,
        "stored": true,
        "artifact": artifact,
        "artifact_persisted": artifact_persisted,
        "knowledge": stored,
    }))
}

// ---------------------------------------------------------------------------
// Batch Lean verification
// ---------------------------------------------------------------------------

/// One item of a `batch_verify_lean` dependency DAG.
#[derive(Debug, Clone, Deserialize)]
struct BatchVerifyItem {
    id: String,
    lean_source: String,
    theorem_name: String,
    expected_statement: String,
    #[serde(default)]
    depends_on: Vec<String>,
}

/// Terminal state of one batch item, used to skip dependents of failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchOutcome {
    Passed,
    Failed,
    Skipped,
    Error,
}

impl BatchOutcome {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Error => "error",
        }
    }

    /// Whether a dependent item must be skipped.
    const fn blocks_dependents(self) -> bool {
        matches!(self, Self::Failed | Self::Skipped | Self::Error)
    }
}

/// Cache key: theorem identity plus a hash of the exact submitted source.
fn artifact_cache_key(theorem_name: &str, expected_statement: &str, source_hash: &str) -> String {
    format!("{theorem_name}\u{1f}{expected_statement}\u{1f}{source_hash}")
}

/// Topological order of the DAG, rejecting duplicate/unknown ids and cycles.
fn topological_order(items: &[BatchVerifyItem]) -> Result<Vec<usize>, ToolError> {
    let mut index_by_id: HashMap<&str, usize> = HashMap::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if item.id.trim().is_empty() {
            return Err(ToolError::validation("item 'id' must not be empty"));
        }
        if index_by_id.insert(item.id.as_str(), index).is_some() {
            return Err(ToolError::validation(format!(
                "duplicate item id '{}'",
                item.id
            )));
        }
    }
    let mut indegree = vec![0_usize; items.len()];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); items.len()];
    for (index, item) in items.iter().enumerate() {
        let mut seen: HashSet<usize> = HashSet::new();
        for dependency in &item.depends_on {
            let Some(&dependency_index) = index_by_id.get(dependency.as_str()) else {
                return Err(ToolError::validation(format!(
                    "item '{}' depends on unknown id '{dependency}'",
                    item.id
                )));
            };
            if seen.insert(dependency_index) {
                dependents[dependency_index].push(index);
                indegree[index] += 1;
            }
        }
    }
    let mut ready: VecDeque<usize> = (0..items.len())
        .filter(|&index| indegree[index] == 0)
        .collect();
    let mut order = Vec::with_capacity(items.len());
    while let Some(index) = ready.pop_front() {
        order.push(index);
        for &dependent in &dependents[index] {
            indegree[dependent] -= 1;
            if indegree[dependent] == 0 {
                ready.push_back(dependent);
            }
        }
    }
    if order.len() != items.len() {
        let cycle: Vec<&str> = (0..items.len())
            .filter(|&index| indegree[index] > 0)
            .map(|index| items[index].id.as_str())
            .collect();
        return Err(ToolError::validation(format!(
            "dependency graph contains a cycle involving: {}",
            cycle.join(", ")
        )));
    }
    Ok(order)
}

/// Persist one passing batch item as VERIFIED_KNOWLEDGE.
fn store_batch_knowledge(
    runtime: &ServerRuntime,
    item: &BatchVerifyItem,
    artifact: &VerificationArtifactDTO,
) -> Result<Value, ToolError> {
    let source_hash = sha256_hex(item.lean_source.as_bytes());
    let request = KnowledgeCreateRequest {
        title: format!("Lean verification: {}", item.theorem_name),
        domain: "algebra".to_owned(),
        tier: KnowledgeTier::VerifiedKnowledge,
        verification_status: VerificationStatus::Verified,
        statement_text: item.expected_statement.clone(),
        canonical_form: Some(item.expected_statement.clone()),
        structural_fingerprint: None,
        payload: JsonMap::from_iter([
            ("theorem_name".to_owned(), json!(item.theorem_name)),
            ("batch_item_id".to_owned(), json!(item.id)),
            ("lean_source_sha256".to_owned(), json!(source_hash)),
        ]),
        reproducibility: build_reproducibility(
            json!({
                "lean_source_sha256": source_hash,
                "theorem_name": item.theorem_name,
                "expected_statement": item.expected_statement,
            }),
            "mcp_batch_verify_lean",
            VerificationStatus::Verified,
        ),
        verification_artifact_id: Some(artifact.id.clone()),
        dependencies: Vec::new(),
        on_duplicate: DuplicatePolicy::ReturnExisting,
    };
    request.validate().map_err(ToolError::from)?;
    runtime.with_repository(|repository| {
        let (stored, created) = repository.create_item_with_status(&request)?;
        Ok(json!({"item": stored, "created": created}))
    })
}

fn batch_verify_lean_tool(
    runtime: &ServerRuntime,
    args: &Map<String, Value>,
    cancellation: Option<&CancellationToken>,
) -> Result<Value, ToolError> {
    let items: Vec<BatchVerifyItem> = get_json(args, "items")?
        .ok_or_else(|| ToolError::validation("missing required array argument 'items'"))?;
    if items.is_empty() {
        return Err(ToolError::validation(
            "'items' must contain at least one item",
        ));
    }
    let order = topological_order(&items)?;
    let timeout_s = get_f64(args, "timeout_s")?.unwrap_or(30.0);
    if !(timeout_s > 0.5 && timeout_s <= 120.0) {
        return Err(ToolError::validation(
            "timeout_s must be greater than 0.5 and at most 120",
        ));
    }
    let max_memory_mb = get_u64(args, "max_memory_mb")?;
    validate_memory_mb(max_memory_mb)?;
    let store_verified = get_bool(args, "store_verified")?.unwrap_or(false);

    // Resolved lazily: a batch served entirely from the cache needs no
    // Lean workspace at all.
    let mut config: Option<LeanConfig> = None;
    let mut outcomes: HashMap<String, BatchOutcome> = HashMap::with_capacity(items.len());
    let mut entries: Vec<Value> = Vec::with_capacity(items.len());
    let mut order_ids: Vec<String> = Vec::with_capacity(items.len());
    // passed, failed, skipped, errors
    let mut counts = [0_usize; 4];
    let mut cache_hits = 0_usize;
    let mut stored = 0_usize;

    for &index in &order {
        if let Some(token) = cancellation {
            token.raise_if_cancelled().map_err(cancellation_error)?;
        }
        let item = &items[index];
        order_ids.push(item.id.clone());

        let failed_dependencies: Vec<&str> = item
            .depends_on
            .iter()
            .filter(|dependency| {
                outcomes
                    .get(dependency.as_str())
                    .is_some_and(|outcome| outcome.blocks_dependents())
            })
            .map(String::as_str)
            .collect();
        if !failed_dependencies.is_empty() {
            outcomes.insert(item.id.clone(), BatchOutcome::Skipped);
            counts[2] += 1;
            entries.push(json!({
                "id": item.id,
                "theorem_name": item.theorem_name,
                "status": BatchOutcome::Skipped.as_str(),
                "verified": false,
                "reason": "prerequisite_failed",
                "failed_dependencies": failed_dependencies,
            }));
            continue;
        }

        let source_hash = sha256_hex(item.lean_source.as_bytes());
        let cache_key =
            artifact_cache_key(&item.theorem_name, &item.expected_statement, &source_hash);
        let cached = runtime.lean_cache().lookup(&cache_key);
        let (artifact, from_cache) = match cached {
            Some(artifact) => {
                cache_hits += 1;
                (artifact, true)
            }
            None => {
                if config.is_none() {
                    let mut resolved = runtime.lean_config()?;
                    if let Some(mb) = max_memory_mb {
                        resolved.max_memory_mb = mb;
                    }
                    config = Some(resolved);
                }
                let config = config.as_ref().expect("Lean config initialized above");
                let request = LeanVerifyRequest {
                    lean_source: item.lean_source.clone(),
                    theorem_name: item.theorem_name.clone(),
                    expected_statement: item.expected_statement.clone(),
                    knowledge_item_id: None,
                    timeout_s,
                };
                request.validate().map_err(ToolError::from)?;
                match verify_lean_code_with_cancellation(&request, config, cancellation) {
                    Ok(artifact) => (artifact, false),
                    Err(error) => {
                        if cancellation.is_some_and(CancellationToken::is_cancelled) {
                            return Err(cancellation_error(error));
                        }
                        outcomes.insert(item.id.clone(), BatchOutcome::Error);
                        counts[3] += 1;
                        entries.push(json!({
                            "id": item.id,
                            "theorem_name": item.theorem_name,
                            "status": BatchOutcome::Error.as_str(),
                            "verified": false,
                            "error": error.to_string(),
                        }));
                        continue;
                    }
                }
            }
        };

        if !artifact.verified {
            let failures = artifact_failures(&artifact);
            let diagnostics = artifact_diagnostics(&artifact);
            outcomes.insert(item.id.clone(), BatchOutcome::Failed);
            counts[1] += 1;
            entries.push(json!({
                "id": item.id,
                "theorem_name": item.theorem_name,
                "status": BatchOutcome::Failed.as_str(),
                "verified": false,
                "artifact": artifact,
                "failures": failures,
                "diagnostics": diagnostics,
            }));
            continue;
        }

        // Only passing artifacts are cached, keyed by the exact input triple.
        runtime.lean_cache().insert(cache_key, artifact.clone());
        outcomes.insert(item.id.clone(), BatchOutcome::Passed);
        counts[0] += 1;
        let mut entry = json!({
            "id": item.id,
            "theorem_name": item.theorem_name,
            "status": BatchOutcome::Passed.as_str(),
            "verified": true,
            "cached": from_cache,
        });
        if store_verified {
            let (artifact_persisted, artifact_error) =
                persist_artifact_if_absent(runtime, &artifact);
            entry["artifact_persisted"] = json!(artifact_persisted);
            if let Some(error) = artifact_error {
                entry["artifact_persist_error"] = json!(error);
            }
            match store_batch_knowledge(runtime, item, &artifact) {
                Ok(knowledge) => {
                    stored += 1;
                    entry["stored"] = json!(true);
                    entry["knowledge"] = knowledge;
                }
                Err(error) => {
                    entry["stored"] = json!(false);
                    entry["store_error"] = json!(error.detail);
                }
            }
        }
        entry["artifact"] = json!(artifact);
        entries.push(entry);
    }

    Ok(json!({
        "items": entries,
        "order": order_ids,
        "total": items.len(),
        "passed": counts[0],
        "failed": counts[1],
        "skipped": counts[2],
        "errors": counts[3],
        "cache_hits": cache_hits,
        "stored": stored,
        "all_verified": counts[1] == 0 && counts[2] == 0 && counts[3] == 0,
    }))
}

/// Hex SHA-256 of `data` (used for reproducibility inputs).
fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(data);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use crate::runtime::RuntimeConfig;

    use super::*;

    fn temp_workspace(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "mathmind-mcp-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn batch_item(
        id: &str,
        source: &str,
        theorem: &str,
        statement: &str,
        depends_on: &[&str],
    ) -> Value {
        json!({
            "id": id,
            "lean_source": source,
            "theorem_name": theorem,
            "expected_statement": statement,
            "depends_on": depends_on,
        })
    }

    fn test_artifact(id: &str) -> VerificationArtifactDTO {
        VerificationArtifactDTO {
            id: id.to_owned(),
            knowledge_item_id: None,
            backend: "lean4".to_owned(),
            theorem_name: "cached".to_owned(),
            expected_statement: "True".to_owned(),
            exit_code: 0,
            stdout: String::new(),
            stderr: String::new(),
            has_sorry: false,
            forbidden_constructs: Vec::new(),
            axioms_used: Vec::new(),
            unintended_axioms: Vec::new(),
            statement_matched: true,
            verified: true,
            environment: JsonMap::new(),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        }
    }

    #[test]
    fn registry_exposes_twenty_three_unique_tools() {
        let specs = tool_specs();
        assert_eq!(specs.len(), 23);
        let names: std::collections::BTreeSet<&str> = specs.iter().map(|spec| spec.name).collect();
        assert_eq!(names.len(), 23);
        assert_eq!(tool_summary()["operators"], json!(11));
        assert_eq!(tool_summary()["composites"], json!(3));
        assert_eq!(tool_summary()["service"], json!(9));
        assert_eq!(
            operator_catalog()["operators"].as_array().unwrap().len(),
            11
        );
        let listed = tool_list_json();
        assert_eq!(listed["tools"].as_array().unwrap().len(), 23);
        assert!(listed["tools"][0]["inputSchema"].is_object());
        // Python-era names and the combined Rust entry point all coexist.
        for name in [
            "knowledge_query",
            "knowledge_search",
            "knowledge_dependencies",
            "batch_verify_lean",
        ] {
            assert!(find_tool(name).is_some(), "missing tool {name}");
        }
    }

    #[test]
    fn unknown_tool_is_not_found() {
        let runtime = ServerRuntime::in_memory();
        let error = call_tool(&runtime, "nope", json!({})).unwrap_err();
        assert_eq!(error.error_code, "NOT_FOUND");
    }

    #[test]
    fn analyze_structure_runs_natively() {
        let runtime = ServerRuntime::in_memory();
        let output = call_tool(
            &runtime,
            "analyze_structure",
            json!({"expression": "x^2 + 2*x + 1", "domain": "expression"}),
        )
        .unwrap();
        assert_eq!(output["operator_name"], json!("analyze_structure"));
        assert!(output["reproducibility"]["execution_environment"].is_object());
        assert_eq!(runtime.tool_call_count(), 1);
    }

    #[test]
    fn operator_argument_validation_is_structured() {
        let runtime = ServerRuntime::in_memory();
        let error = call_tool(
            &runtime,
            "attack_conjecture",
            json!({"conjecture": "n + 1 = n", "search_bound": 0}),
        )
        .unwrap_err();
        assert_eq!(error.error_code, "VALIDATION_ERROR");
        assert_eq!(error.http_status, 422);
    }

    #[test]
    fn async_operator_job_completes() {
        let runtime = ServerRuntime::in_memory();
        let submitted = call_tool(
            &runtime,
            "analyze_structure",
            json!({"expression": "x + 1", "async_mode": true}),
        )
        .unwrap();
        let job_id = submitted["job_id"].as_str().unwrap().to_owned();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = call_tool(&runtime, "get_job_status", json!({"job_id": job_id})).unwrap();
            match status["status"].as_str().unwrap() {
                "COMPLETED" => {
                    assert_eq!(
                        status["result"]["operator_name"],
                        json!("analyze_structure")
                    );
                    break;
                }
                "FAILED" | "CANCELLED" => panic!("job did not complete: {status}"),
                _ => {}
            }
            assert!(Instant::now() < deadline, "job timed out: {status}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn knowledge_store_and_query_roundtrip() {
        let runtime = ServerRuntime::in_memory();
        let stored = call_tool(
            &runtime,
            "knowledge_store",
            json!({
                "title": "Commutativity",
                "domain": "algebra",
                "tier": "CANDIDATE_KNOWLEDGE",
                "verification_status": "CANDIDATE",
                "statement_text": "x + 1 = 1 + x",
            }),
        )
        .unwrap();
        assert_eq!(stored["created"], json!(true));
        let item_id = stored["id"].as_str().unwrap().to_owned();

        let searched = call_tool(
            &runtime,
            "knowledge_query",
            json!({"query": "x + 1", "limit": 10}),
        )
        .unwrap();
        assert!(searched["total"].as_u64().unwrap() >= 1);

        let fetched = call_tool(&runtime, "knowledge_query", json!({"item_id": item_id})).unwrap();
        assert_eq!(fetched["item"]["id"], json!(item_id));
        assert_eq!(fetched["dependency_graph"]["root_id"], json!(item_id));
    }

    #[test]
    fn python_era_knowledge_aliases_match_knowledge_query() {
        let runtime = ServerRuntime::in_memory();
        let stored = call_tool(
            &runtime,
            "knowledge_store",
            json!({
                "title": "Alias item",
                "domain": "algebra",
                "tier": "CANDIDATE_KNOWLEDGE",
                "verification_status": "CANDIDATE",
                "statement_text": "x + 2 = 2 + x",
            }),
        )
        .unwrap();
        let item_id = stored["id"].as_str().unwrap().to_owned();

        let searched = call_tool(
            &runtime,
            "knowledge_search",
            json!({"query": "x + 2", "limit": 10}),
        )
        .unwrap();
        assert!(searched["total"].as_u64().unwrap() >= 1);
        assert!(
            searched["results"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["item"]["id"] == json!(item_id))
        );

        let graph = call_tool(
            &runtime,
            "knowledge_dependencies",
            json!({"item_id": item_id}),
        )
        .unwrap();
        assert_eq!(graph["root_id"], json!(item_id));

        let missing = call_tool(&runtime, "knowledge_dependencies", json!({})).unwrap_err();
        assert_eq!(missing.error_code, "VALIDATION_ERROR");
    }

    #[test]
    fn split_budget_divides_every_bounded_resource() {
        let full = ResourceBudget {
            max_wall_time_s: 12.0,
            max_cpu_time_s: 6.0,
            max_memory_mb: 512,
            max_iterations: 600,
            max_output_bytes: 12_000,
        };
        let split = split_budget(&full, 6);
        assert_eq!(split.max_wall_time_s, 2.0);
        assert_eq!(split.max_cpu_time_s, 1.0);
        assert_eq!(split.max_memory_mb, 512);
        assert_eq!(split.max_iterations, 100);
        assert_eq!(split.max_output_bytes, 2000);

        let floor = split_budget(
            &ResourceBudget {
                max_wall_time_s: 0.2,
                max_cpu_time_s: 0.2,
                max_memory_mb: 32,
                max_iterations: 1,
                max_output_bytes: 1024,
            },
            6,
        );
        assert_eq!(floor.max_wall_time_s, 0.5);
        assert_eq!(floor.max_cpu_time_s, 0.5);
        assert_eq!(floor.max_iterations, 1);
        assert_eq!(floor.max_output_bytes, 1024);
        floor.validate().unwrap();
    }

    #[test]
    fn anti_conflation_guard_rejects_verified_tier_without_verified_status() {
        let runtime = ServerRuntime::in_memory();
        let error = call_tool(
            &runtime,
            "knowledge_store",
            json!({
                "title": "Bad promotion",
                "domain": "algebra",
                "tier": "VERIFIED_KNOWLEDGE",
                "verification_status": "CANDIDATE",
                "statement_text": "x = x",
            }),
        )
        .unwrap_err();
        assert_eq!(error.error_code, "TIER_PROMOTION_ERROR");
    }

    #[test]
    fn batch_investigate_runs_a_bounded_pipeline() {
        let runtime = ServerRuntime::in_memory();
        let output = call_tool(
            &runtime,
            "batch_investigate",
            json!({
                "problem": {"expression": "x^2 + 2*x + 1", "domain": "expression"},
                "depth": 3,
            }),
        )
        .unwrap();
        let steps = output["steps"].as_array().unwrap();
        assert!(steps.len() >= 4, "expected a pipeline, got {output}");
        assert_eq!(steps[0]["operator"], json!("analyze_structure"));
        assert_eq!(steps[1]["operator"], json!("search_representations"));
        assert!(output["aggregate_verification_status"].is_string());
    }

    #[test]
    fn verify_lean_without_workspace_fails_cleanly() {
        let runtime = ServerRuntime::in_memory();
        if runtime.lean_workspace().is_some() {
            return; // a real workspace is configured on this machine
        }
        let error = call_tool(
            &runtime,
            "verify_lean",
            json!({
                "lean_source": "theorem t : True := trivial",
                "theorem_name": "t",
                "expected_statement": "True",
            }),
        )
        .unwrap_err();
        assert_eq!(error.error_code, "LEAN_WORKSPACE_MISSING");
    }

    #[test]
    fn verify_lean_rejects_out_of_range_timeout() {
        let runtime = ServerRuntime::in_memory();
        let error = call_tool(
            &runtime,
            "verify_lean",
            json!({
                "lean_source": "theorem t : True := trivial",
                "theorem_name": "t",
                "expected_statement": "True",
                "timeout_s": 0.1,
            }),
        )
        .unwrap_err();
        assert_eq!(error.error_code, "VALIDATION_ERROR");
    }

    #[test]
    fn orchestrate_reasoning_runs_natively() {
        let runtime = ServerRuntime::in_memory();
        let output = call_tool(
            &runtime,
            "orchestrate_reasoning",
            json!({"problem": {"expression": "x^2 - 1"}, "max_steps": 2}),
        )
        .unwrap();
        assert!(output["orchestration_id"].is_string());
        assert!(output["steps"].is_array());
        assert!(output["final_verification_status"].is_string());
    }

    #[test]
    fn system_health_tool_reports_the_runtime() {
        let runtime = ServerRuntime::in_memory();
        let health = call_tool(&runtime, "system_health", json!({})).unwrap();
        assert_eq!(health["status"], json!("ok"));
        assert_eq!(health["tools"]["count"], json!(23));
        assert_eq!(health["jobs"]["max_active"], json!(4));
        assert_eq!(health["security"]["llm_api_keys_required"], json!(false));
    }

    #[test]
    fn batch_investigate_records_failed_step_constructions() {
        let runtime = ServerRuntime::in_memory();
        let output = call_tool(
            &runtime,
            "batch_investigate",
            json!({
                "problem": {"expression": "x + 1", "matrix": "not-a-matrix"},
                "depth": 1,
                "include_knowledge": false,
            }),
        )
        .unwrap();
        let steps = output["steps"].as_array().unwrap();
        let failed = steps
            .iter()
            .find(|step| step["operator"] == json!("discover_invariants"))
            .expect("a failed discover_invariants step must be recorded");
        assert_eq!(failed["ok"], json!(false));
        assert_eq!(failed["stage"], json!("construction"));
        assert!(failed["error"].is_object());
        assert!(output["failed_steps"].as_u64().unwrap() >= 1);
        assert_eq!(
            output["failed_steps"].as_u64().unwrap(),
            steps
                .iter()
                .filter(|step| step["ok"].as_bool() == Some(false))
                .count() as u64
        );
    }

    #[test]
    fn batch_investigate_accepts_a_conjecture_domain() {
        let runtime = ServerRuntime::in_memory();
        let output = call_tool(
            &runtime,
            "batch_investigate",
            json!({
                "problem": {"conjecture": "n + 1 = n", "domain": "integers"},
                "depth": 1,
                "include_knowledge": false,
            }),
        )
        .unwrap();
        let steps = output["steps"].as_array().unwrap();
        assert_eq!(steps[0]["operator"], json!("analyze_structure"));
        assert!(
            steps
                .iter()
                .any(|step| step["operator"] == json!("attack_conjecture"))
        );
    }

    #[test]
    fn tool_list_advertises_output_schemas_for_every_tool() {
        let listed = tool_list_json();
        let tools = listed["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 23);
        for tool in tools {
            let schema = &tool["outputSchema"];
            assert_eq!(schema["type"], json!("object"), "{tool}");
            assert_eq!(schema["anyOf"].as_array().unwrap().len(), 2, "{tool}");
            assert!(schema["anyOf"][0].is_object(), "{tool}");
            assert!(schema["anyOf"][1].is_object(), "{tool}");
        }
    }

    #[test]
    fn structured_results_satisfy_the_advertised_output_schema() {
        let runtime = ServerRuntime::in_memory();
        let spec = find_tool("analyze_structure").unwrap();
        let schema = spec.output_schema().unwrap();

        let output = call_tool(
            &runtime,
            "analyze_structure",
            json!({"expression": "x + 1"}),
        )
        .unwrap();
        for key in schema["anyOf"][0]["required"].as_array().unwrap() {
            let key = key.as_str().unwrap();
            assert!(output.get(key).is_some(), "success payload lacks {key}");
        }

        let error = call_tool(&runtime, "missing_tool", json!({})).unwrap_err();
        let payload = error.to_json();
        for key in schema["anyOf"][1]["required"].as_array().unwrap() {
            let key = key.as_str().unwrap();
            assert!(payload.get(key).is_some(), "error payload lacks {key}");
        }
    }

    #[test]
    fn cancelled_operator_calls_do_not_run() {
        let runtime = ServerRuntime::in_memory();
        let token = CancellationToken::new();
        token.cancel_with_reason("unit test");
        let error = call_tool_cancellable(
            &runtime,
            "analyze_structure",
            json!({"expression": "x + 1"}),
            Some(&token),
        )
        .unwrap_err();
        assert_eq!(error.error_code, "OPERATION_CANCELLED");
        assert_eq!(runtime.tool_call_count(), 0);
    }

    // -----------------------------------------------------------------------
    // Verbosity / minimal-token mode
    // -----------------------------------------------------------------------

    #[test]
    fn every_tool_advertises_the_verbosity_control() {
        for spec in tool_specs() {
            assert_eq!(
                spec.input_schema["properties"]["verbosity"]["enum"],
                json!(["full", "minimal"]),
                "{} does not advertise verbosity",
                spec.name
            );
        }
    }

    #[test]
    fn verbosity_minimal_reduces_bytes_and_preserves_contract_fields() {
        let runtime = ServerRuntime::in_memory();
        let arguments = json!({"expression": "x^2 + 2*x + 1"});
        let full = call_tool(&runtime, "analyze_structure", arguments.clone()).unwrap();
        let mut minimal_arguments = arguments;
        minimal_arguments["verbosity"] = json!("minimal");
        let minimal = call_tool(&runtime, "analyze_structure", minimal_arguments).unwrap();

        let full_bytes = serde_json::to_vec(&full).unwrap().len();
        let minimal_bytes = serde_json::to_vec(&minimal).unwrap().len();
        assert!(
            minimal_bytes < full_bytes,
            "minimal mode did not shrink the payload: {minimal_bytes} vs {full_bytes}"
        );
        assert!(
            minimal_bytes * 10 <= full_bytes * 9,
            "expected at least a 10% reduction: {minimal_bytes} vs {full_bytes}"
        );
        for key in ["verification_status", "candidates", "operator_name"] {
            assert_eq!(minimal[key], full[key], "minimal mode changed {key}");
        }
        assert!(full["reproducibility"].is_object());
        assert!(minimal.get("reproducibility").is_none());
        assert!(minimal.get("mathematical_explanations").is_none());
    }

    #[test]
    fn verbosity_argument_is_validated() {
        let runtime = ServerRuntime::in_memory();
        let error = call_tool(
            &runtime,
            "analyze_structure",
            json!({"expression": "x + 1", "verbosity": "terse"}),
        )
        .unwrap_err();
        assert_eq!(error.error_code, "VALIDATION_ERROR");
        assert!(error.detail.contains("verbosity"), "{}", error.detail);
    }

    #[test]
    fn compact_runtime_defaults_to_minimal_and_full_can_override() {
        let runtime = ServerRuntime::new(RuntimeConfig {
            compact: true,
            ..RuntimeConfig::default()
        });
        let minimal = call_tool(
            &runtime,
            "analyze_structure",
            json!({"expression": "x + 1"}),
        )
        .unwrap();
        assert!(minimal.get("reproducibility").is_none());
        let full = call_tool(
            &runtime,
            "analyze_structure",
            json!({"expression": "x + 1", "verbosity": "full"}),
        )
        .unwrap();
        assert!(full.get("reproducibility").is_some());
    }

    // -----------------------------------------------------------------------
    // Batch Lean verification
    // -----------------------------------------------------------------------

    #[test]
    fn batch_verify_lean_advertises_a_structured_output_schema() {
        let spec = find_tool("batch_verify_lean").unwrap();
        let schema = spec.output_schema().unwrap();
        let success = &schema["anyOf"][0];
        for key in [
            "items",
            "order",
            "total",
            "passed",
            "failed",
            "skipped",
            "errors",
            "all_verified",
        ] {
            assert!(
                success["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(key)),
                "missing required output field {key}"
            );
        }
        assert_eq!(success["properties"]["items"]["type"], json!("array"));
    }

    #[test]
    fn batch_verify_lean_rejects_cyclic_dependencies() {
        let runtime = ServerRuntime::in_memory();
        let error = call_tool(
            &runtime,
            "batch_verify_lean",
            json!({
                "items": [
                    batch_item("a", "theorem a : True := trivial", "a", "True", &["b"]),
                    batch_item("b", "theorem b : True := trivial", "b", "True", &["a"]),
                ],
            }),
        )
        .unwrap_err();
        assert_eq!(error.error_code, "VALIDATION_ERROR");
        assert!(error.detail.contains("cycle"), "{}", error.detail);
    }

    #[test]
    fn batch_verify_lean_rejects_bad_ids_and_empty_batches() {
        let runtime = ServerRuntime::in_memory();
        let invalid_batches = [
            // self-dependency is a cycle
            vec![batch_item(
                "a",
                "theorem a : True := trivial",
                "a",
                "True",
                &["a"],
            )],
            // duplicate ids
            vec![
                batch_item("a", "theorem a : True := trivial", "a", "True", &[]),
                batch_item("a", "theorem a : True := trivial", "a", "True", &[]),
            ],
            // unknown dependency
            vec![batch_item(
                "a",
                "theorem a : True := trivial",
                "a",
                "True",
                &["ghost"],
            )],
        ];
        for items in invalid_batches {
            let error =
                call_tool(&runtime, "batch_verify_lean", json!({"items": items})).unwrap_err();
            assert_eq!(error.error_code, "VALIDATION_ERROR");
        }
        let empty = call_tool(&runtime, "batch_verify_lean", json!({"items": []})).unwrap_err();
        assert_eq!(empty.error_code, "VALIDATION_ERROR");
    }

    #[test]
    fn batch_verify_lean_validates_timeout_and_memory() {
        let runtime = ServerRuntime::in_memory();
        let items = json!([batch_item(
            "a",
            "theorem a : True := trivial",
            "a",
            "True",
            &[]
        )]);
        for extra in [
            json!({"timeout_s": 0.1}),
            json!({"timeout_s": 121}),
            json!({"max_memory_mb": 1}),
            json!({"max_memory_mb": 9000}),
        ] {
            let mut args = json!({"items": items});
            for (key, value) in extra.as_object().unwrap() {
                args[key] = value.clone();
            }
            let error = call_tool(&runtime, "batch_verify_lean", args).unwrap_err();
            assert_eq!(error.error_code, "VALIDATION_ERROR", "{extra}");
        }
    }

    #[test]
    fn batch_verify_lean_skips_dependents_of_failures_in_topological_order() {
        let workspace = temp_workspace("batch-skip");
        let runtime = ServerRuntime::in_memory().with_lean_workspace(&workspace);
        let output = call_tool(
            &runtime,
            "batch_verify_lean",
            json!({
                "items": [
                    batch_item("theorem", "theorem theorem : True := trivial", "theorem", "True", &["lemma"]),
                    batch_item("lemma", "theorem lemma : True := by sorry", "lemma", "True", &[]),
                    batch_item("tail", "theorem tail : True := trivial", "tail", "True", &["theorem"]),
                ],
                "max_memory_mb": 512,
            }),
        )
        .unwrap();
        assert_eq!(output["order"], json!(["lemma", "theorem", "tail"]));
        let entries = output["items"].as_array().unwrap();
        assert_eq!(entries[0]["id"], json!("lemma"));
        assert_eq!(entries[0]["status"], json!("failed"));
        assert_eq!(
            entries[0]["artifact"]["environment"]["lean_max_memory_mb"],
            json!(512)
        );
        assert!(
            entries[0]["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|diagnostic| diagnostic["category"] == json!("security_rejected"))
        );
        assert_eq!(entries[1]["status"], json!("skipped"));
        assert_eq!(entries[1]["failed_dependencies"], json!(["lemma"]));
        assert_eq!(entries[2]["status"], json!("skipped"));
        assert_eq!(output["failed"], json!(1));
        assert_eq!(output["skipped"], json!(2));
        assert_eq!(output["all_verified"], json!(false));
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn batch_verify_lean_reuses_cached_passing_artifacts() {
        let runtime = ServerRuntime::in_memory();
        let source = "theorem cached : True := trivial";
        let key = artifact_cache_key("cached", "True", &sha256_hex(source.as_bytes()));
        runtime.lean_cache().insert(key, test_artifact("va_cached"));

        // No Lean workspace is needed: the item is served from the cache.
        let output = call_tool(
            &runtime,
            "batch_verify_lean",
            json!({"items": [batch_item("cached-item", source, "cached", "True", &[])]}),
        )
        .unwrap();
        assert_eq!(output["cache_hits"], json!(1));
        assert_eq!(output["items"][0]["cached"], json!(true));
        assert_eq!(output["items"][0]["status"], json!("passed"));
        assert_eq!(output["passed"], json!(1));
        assert_eq!(output["all_verified"], json!(true));
        assert_eq!(output["stored"], json!(0));
    }

    #[test]
    fn lean_memory_cap_is_validated_and_forwarded() {
        let workspace = temp_workspace("memory");
        let runtime = ServerRuntime::in_memory().with_lean_workspace(&workspace);
        let args = Map::from_iter([("max_memory_mb".to_owned(), json!(512))]);
        assert_eq!(lean_config_for(&runtime, &args).unwrap().max_memory_mb, 512);
        assert_eq!(
            lean_config_for(&runtime, &Map::new())
                .unwrap()
                .max_memory_mb,
            mathmind_lean::DEFAULT_MAX_MEMORY_MB
        );
        let too_small = Map::from_iter([("max_memory_mb".to_owned(), json!(1))]);
        assert!(lean_config_for(&runtime, &too_small).is_err());
        let _ = std::fs::remove_dir_all(&workspace);
    }

    // -----------------------------------------------------------------------
    // Lean repair hints
    // -----------------------------------------------------------------------

    #[test]
    fn verify_lean_returns_repair_hints_on_failure() {
        let workspace = temp_workspace("diagnostics");
        let runtime = ServerRuntime::in_memory().with_lean_workspace(&workspace);
        let output = call_tool(
            &runtime,
            "verify_lean",
            json!({
                "lean_source": "theorem t : True := by sorry",
                "theorem_name": "t",
                "expected_statement": "True",
                "max_memory_mb": 512,
            }),
        )
        .unwrap();
        assert_eq!(output["verified"], json!(false));
        // The cap is forwarded into the Lean configuration snapshot.
        assert_eq!(output["environment"]["lean_max_memory_mb"], json!(512));
        let diagnostics = output["diagnostics"].as_array().unwrap();
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic["category"] == json!("security_rejected"))
        );
        assert!(diagnostics[0]["hint"].as_str().unwrap().contains("Stage-1"));
        assert_eq!(output["persisted"], json!(true));
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn verify_and_store_returns_repair_hints_without_promoting() {
        let workspace = temp_workspace("verify-store-diagnostics");
        let runtime = ServerRuntime::in_memory().with_lean_workspace(&workspace);
        let output = call_tool(
            &runtime,
            "verify_and_store",
            json!({
                "lean_source": "theorem t : True := by sorry",
                "theorem_name": "t",
                "expected_statement": "True",
            }),
        )
        .unwrap();
        assert_eq!(output["verified"], json!(false));
        assert_eq!(output["stored"], json!(false));
        assert!(!output["diagnostics"].as_array().unwrap().is_empty());
        assert!(!output["failures"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&workspace);
    }
}
