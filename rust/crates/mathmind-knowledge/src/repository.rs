//! Transactional knowledge repository.
//!
//! Port of `backend/mathmind/knowledge/repository.py`. It enforces epistemic
//! separation between the four tiers, deduplication/versioning, cycle-guarded
//! DAG traversal, hybrid search, checksummed export/import, and CRUD for
//! verification artifacts, experiments, operator executions, and jobs.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

use mathmind_core::schemas::{DuplicatePolicy, JsonMap};
use mathmind_core::{
    KnowledgeCreateRequest, KnowledgeItemDTO, KnowledgeTier, LeanVerifyRequest, MathMindError,
    VerificationArtifactDTO, VerificationStatus, is_tier_compatible_with_status,
};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::canonical::{canonical_json, sha256_hex};
use crate::db;
use crate::dto::{
    ExperimentRecordDTO, FeatureMap, JobStatus, JobStatusResponse, KnowledgeDependencyEdge,
    KnowledgeExportBundle, KnowledgeGraphResponse, KnowledgeImportResponse, KnowledgeSearchMatch,
    KnowledgeSearchRequest, KnowledgeSearchResponse, NewExperiment, NewOperatorExecution,
    OperatorExecutionAggregate, OperatorExecutionDTO, PruneReport,
};
use crate::error::{KnowledgeError, Result};
use crate::fts;
use crate::hmac::{constant_time_eq, decode_sha256_hex, hmac_sha256, hmac_sha256_hex};
use crate::ids::new_id;
use crate::similarity::{
    HybridScoreInput, compute_hybrid_score, compute_structural_fingerprint, cosine_similarity,
    extract_ast_tokens, extract_feature_vector, jaccard_similarity, round6, text_similarity,
};
use crate::time::now_iso;

/// Standard Lean axioms that may legitimately appear in a verified artifact.
const ALLOWED_STANDARD_AXIOMS: &[&str] = &["propext", "Classical.choice", "Quot.sound"];

/// Column list for knowledge items, in the order consumed by [`map_item_row`].
const ITEM_COLUMNS: &str = "id, title, domain, tier, verification_status, statement_text, \
     canonical_form, structural_fingerprint, payload_json, reproducibility_json, \
     verification_artifact_id, version, parent_version_id, created_at, updated_at";

/// Column list for verification artifacts.
const ARTIFACT_COLUMNS: &str = "id, knowledge_item_id, backend, theorem_name, expected_statement, \
     exit_code, stdout, stderr, has_sorry, forbidden_constructs_json, axioms_used_json, \
     unintended_axioms_json, statement_matched, verified, environment_json, created_at";

/// Column list for dependency edges.
const DEPENDENCY_COLUMNS: &str =
    "id, source_id, target_id, relation_type, metadata_json, created_at";

/// Column list for experiments.
const EXPERIMENT_COLUMNS: &str = "id, experiment_type, expression, parameters_json, predicate, \
     seed, verification_status, summary_json, reproducibility_json, created_at";

/// Column list for operator executions.
const OPERATOR_COLUMNS: &str = "id, operator_name, problem_class, verification_status, success, \
     verified_yield, refuted, duration_ms, cost_score, input_summary, reproducibility_json, created_at";

/// Column list for jobs.
const JOB_COLUMNS: &str =
    "id, kind, status, progress, result_json, error_text, created_at, updated_at";

/// Identifier of this process incarnation, used for job ownership.
fn process_instance_id() -> &'static str {
    static INSTANCE: OnceLock<String> = OnceLock::new();
    INSTANCE.get_or_init(crate::ids::process_instance_id)
}

// ---------------------------------------------------------------------------
// Artifact-to-claim binding
// ---------------------------------------------------------------------------

/// Exclusive end (char index) of a raw string starting at `chars[i] == 'r'`.
fn raw_string_end(chars: &[char], i: usize) -> Option<usize> {
    if chars.get(i) != Some(&'r') {
        return None;
    }
    if i > 0 && (chars[i - 1].is_ascii_alphanumeric() || matches!(chars[i - 1], '_' | '\'')) {
        return None;
    }
    let mut j = i + 1;
    let mut hashes = 0;
    while j < chars.len() && chars[j] == '#' {
        hashes += 1;
        j += 1;
    }
    if j >= chars.len() || chars[j] != '"' {
        return None;
    }
    let mut k = j + 1;
    while k < chars.len() {
        if chars[k] == '"' && (1..=hashes).all(|h| chars.get(k + h) == Some(&'#')) {
            return Some(k + hashes + 1);
        }
        k += 1;
    }
    Some(chars.len())
}

/// Normalize a statement for artifact-to-claim binding comparisons.
///
/// Collapses whitespace in code only: string literals, raw strings and
/// guillemet identifiers are preserved verbatim so `"a  b"` and `"a b"` stay
/// distinct claims.
fn normalize_claim_statement(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut pending_space = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            pending_space = true;
            i += 1;
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        if let Some(end) = raw_string_end(&chars, i) {
            out.extend(&chars[i..end]);
            i = end;
            continue;
        }
        match ch {
            '"' => {
                let start = i;
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\\' {
                        i += 2;
                        continue;
                    }
                    let closing = chars[i] == '"';
                    i += 1;
                    if closing {
                        break;
                    }
                }
                out.extend(&chars[start..i.min(chars.len())]);
            }
            '«' => {
                let start = i;
                i += 1;
                while i < chars.len() && chars[i] != '»' {
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
                out.extend(&chars[start..i]);
            }
            // Character literal (escaped, or exactly `'c'`); an identifier
            // prime such as `foo'` is not a literal.
            '\'' if chars.get(i + 1) == Some(&'\\') => {
                let start = i;
                i += 2;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                if i < chars.len() {
                    i += 1;
                }
                out.extend(&chars[start..i]);
            }
            '\'' if chars.get(i + 2) == Some(&'\'') => {
                out.extend(&chars[i..i + 3]);
                i += 3;
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

/// If `normalized` is a Lean declaration, return its proposition (the type).
fn lean_declaration_body(normalized: &str) -> Option<String> {
    let rest = normalized
        .strip_prefix("theorem")
        .or_else(|| normalized.strip_prefix("lemma"))?;
    let rest = rest.strip_prefix(char::is_whitespace)?;
    let after_name = rest.trim_start();
    let name_end = after_name
        .find(char::is_whitespace)
        .unwrap_or(after_name.len());
    let body = after_name[name_end..]
        .trim_start()
        .trim_start_matches(':')
        .trim();
    (!body.is_empty()).then(|| body.to_owned())
}

/// Return the normalized proposition forms a statement text can denote.
fn claim_statement_forms(value: &str) -> HashSet<String> {
    let normalized = normalize_claim_statement(value);
    if normalized.is_empty() {
        return HashSet::new();
    }
    let mut forms = HashSet::from([normalized.clone()]);
    if let Some(body) = lean_declaration_body(&normalized) {
        forms.insert(body);
    }
    forms
}

/// Return true when the statement an artifact proved matches the stored claim.
///
/// The artifact must match the claim's `statement_text` directly (after
/// whitespace normalization). A claim recorded as a full Lean declaration also
/// denotes its proposition body (`theorem foo (n : Nat) : n + 0 = n` denotes
/// `(n : Nat) : n + 0 = n`), but the artifact side is always the proposition
/// Lean checked: an artifact statement that is itself a declaration is never
/// accepted as a substitute for a bare claim.
///
/// `canonical_form` is a client-supplied display alias and is deliberately
/// never accepted as a substitute: nothing validates that it denotes the same
/// proposition as `statement_text`, so letting it certify a claim would
/// re-open the anti-conflation hole where a genuine `1 = 1` artifact certifies
/// the Riemann hypothesis.
pub fn statement_matches_claim(
    proved_statement: &str,
    statement_text: &str,
    canonical_form: Option<&str>,
) -> bool {
    let _ = canonical_form; // Accepted for call-site compatibility; never authoritative.
    let proved = normalize_claim_statement(proved_statement);
    let claim = normalize_claim_statement(statement_text);
    if proved.is_empty() || claim.is_empty() {
        return false;
    }
    if proved == claim {
        return true;
    }
    claim_statement_forms(&claim).contains(&proved)
}

/// Decode a JSON list column, returning a sentinel that never validates on corruption.
fn artifact_json_list(raw: Option<&str>) -> Vec<String> {
    let decoded: Value = match serde_json::from_str(raw.unwrap_or("[]")) {
        Ok(value) => value,
        Err(_) => return vec!["<malformed>".to_owned()],
    };
    match decoded {
        Value::Array(entries) => entries.iter().map(python_str).collect(),
        _ => vec!["<malformed>".to_owned()],
    }
}

/// Approximate Python's `str(value)` for JSON scalars.
fn python_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------------------
// Row mapping helpers
// ---------------------------------------------------------------------------

fn parse_enum_column<T>(row: &Row<'_>, index: usize) -> rusqlite::Result<T>
where
    T: std::str::FromStr<Err = MathMindError>,
{
    let raw: String = row.get(index)?;
    raw.parse().map_err(|error: MathMindError| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn parse_json_column<T>(row: &Row<'_>, index: usize) -> rusqlite::Result<T>
where
    T: DeserializeOwned,
{
    let raw: String = row.get(index)?;
    serde_json::from_str(&raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn u64_column(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    let raw: i64 = row.get(index)?;
    u64::try_from(raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn bool_column(row: &Row<'_>, index: usize) -> rusqlite::Result<bool> {
    Ok(row.get::<_, i64>(index)? != 0)
}

fn optional_json_column(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<Value>> {
    match row.get::<_, Option<String>>(index)? {
        None => Ok(None),
        Some(raw) if raw.is_empty() => Ok(None),
        Some(raw) => serde_json::from_str(&raw).map(Some).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                index,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        }),
    }
}

fn map_item_row(row: &Row<'_>) -> rusqlite::Result<KnowledgeItemDTO> {
    Ok(KnowledgeItemDTO {
        id: row.get(0)?,
        title: row.get(1)?,
        domain: row.get(2)?,
        tier: parse_enum_column(row, 3)?,
        verification_status: parse_enum_column(row, 4)?,
        statement_text: row.get(5)?,
        canonical_form: row.get(6)?,
        structural_fingerprint: row.get(7)?,
        payload: parse_json_column(row, 8)?,
        reproducibility: parse_json_column(row, 9)?,
        verification_artifact_id: row.get(10)?,
        version: u64_column(row, 11)?,
        parent_version_id: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
    })
}

fn map_dependency_row(row: &Row<'_>) -> rusqlite::Result<KnowledgeDependencyEdge> {
    Ok(KnowledgeDependencyEdge {
        id: row.get(0)?,
        source_id: row.get(1)?,
        target_id: row.get(2)?,
        relation_type: row.get(3)?,
        metadata: parse_json_column(row, 4)?,
        created_at: row.get(5)?,
    })
}

fn map_experiment_row(row: &Row<'_>) -> rusqlite::Result<ExperimentRecordDTO> {
    Ok(ExperimentRecordDTO {
        id: row.get(0)?,
        experiment_type: row.get(1)?,
        expression: row.get(2)?,
        parameters: parse_json_column(row, 3)?,
        predicate: row.get(4)?,
        seed: row.get(5)?,
        verification_status: parse_enum_column(row, 6)?,
        summary: parse_json_column(row, 7)?,
        reproducibility: parse_json_column(row, 8)?,
        created_at: row.get(9)?,
    })
}

fn map_operator_row(row: &Row<'_>) -> rusqlite::Result<OperatorExecutionDTO> {
    Ok(OperatorExecutionDTO {
        id: row.get(0)?,
        operator_name: row.get(1)?,
        problem_class: row.get(2)?,
        verification_status: parse_enum_column(row, 3)?,
        success: bool_column(row, 4)?,
        verified_yield: bool_column(row, 5)?,
        refuted: bool_column(row, 6)?,
        duration_ms: row.get(7)?,
        cost_score: row.get(8)?,
        input_summary: row.get(9)?,
        reproducibility: parse_json_column(row, 10)?,
        created_at: row.get(11)?,
    })
}

fn map_job_row(row: &Row<'_>) -> rusqlite::Result<JobStatusResponse> {
    Ok(JobStatusResponse {
        job_id: row.get(0)?,
        kind: row.get(1)?,
        status: parse_enum_column(row, 2)?,
        progress: row.get(3)?,
        result: optional_json_column(row, 4)?,
        error: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

/// Raw verification-artifact row.
///
/// JSON columns stay raw so anti-conflation validation can use the Python
/// `_artifact_json_list` sentinel semantics (malformed values must never
/// validate as an empty, trusted list).
#[derive(Debug, Clone)]
struct ArtifactRow {
    id: String,
    knowledge_item_id: Option<String>,
    backend: String,
    theorem_name: String,
    expected_statement: String,
    exit_code: i32,
    stdout: String,
    stderr: String,
    has_sorry: bool,
    forbidden_constructs_json: String,
    axioms_used_json: String,
    unintended_axioms_json: String,
    statement_matched: bool,
    verified: bool,
    environment_json: String,
    created_at: String,
}

impl ArtifactRow {
    fn to_dto(&self) -> Result<VerificationArtifactDTO> {
        Ok(VerificationArtifactDTO {
            id: self.id.clone(),
            knowledge_item_id: self.knowledge_item_id.clone(),
            backend: self.backend.clone(),
            theorem_name: self.theorem_name.clone(),
            expected_statement: self.expected_statement.clone(),
            exit_code: self.exit_code,
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            has_sorry: self.has_sorry,
            forbidden_constructs: serde_json::from_str(&self.forbidden_constructs_json)?,
            axioms_used: serde_json::from_str(&self.axioms_used_json)?,
            unintended_axioms: serde_json::from_str(&self.unintended_axioms_json)?,
            statement_matched: self.statement_matched,
            verified: self.verified,
            environment: serde_json::from_str(&self.environment_json)?,
            created_at: self.created_at.clone(),
        })
    }
}

fn map_artifact_row(row: &Row<'_>) -> rusqlite::Result<ArtifactRow> {
    let raw_exit: i64 = row.get(5)?;
    let exit_code = i32::try_from(raw_exit).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            5,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })?;
    Ok(ArtifactRow {
        id: row.get(0)?,
        knowledge_item_id: row.get(1)?,
        backend: row.get(2)?,
        theorem_name: row.get(3)?,
        expected_statement: row.get(4)?,
        exit_code,
        stdout: row.get(6)?,
        stderr: row.get(7)?,
        has_sorry: bool_column(row, 8)?,
        forbidden_constructs_json: row.get(9)?,
        axioms_used_json: row.get(10)?,
        unintended_axioms_json: row.get(11)?,
        statement_matched: bool_column(row, 12)?,
        verified: bool_column(row, 13)?,
        environment_json: row.get(14)?,
        created_at: row.get(15)?,
    })
}

// ---------------------------------------------------------------------------
// Query helpers (free functions so they can run inside a transaction)
// ---------------------------------------------------------------------------

fn load_item(conn: &Connection, item_id: &str) -> Result<Option<KnowledgeItemDTO>> {
    let sql = format!("SELECT {ITEM_COLUMNS} FROM knowledge_items WHERE id = ?1");
    Ok(conn
        .query_row(&sql, params![item_id], map_item_row)
        .optional()?)
}

fn item_exists(conn: &Connection, item_id: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM knowledge_items WHERE id = ?1",
            params![item_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .is_some())
}

fn find_latest_duplicate(
    conn: &Connection,
    fingerprint: &str,
    canonical_form: &str,
    tier: &str,
) -> Result<Option<KnowledgeItemDTO>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM knowledge_items
         WHERE structural_fingerprint = ?1 AND canonical_form = ?2 AND tier = ?3
         ORDER BY version DESC LIMIT 1"
    );
    Ok(conn
        .query_row(
            &sql,
            params![fingerprint, canonical_form, tier],
            map_item_row,
        )
        .optional()?)
}

fn find_duplicate_for_key(
    conn: &Connection,
    fingerprint: &str,
    canonical_form: &str,
    tier: &str,
    version: u64,
) -> Result<Option<KnowledgeItemDTO>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM knowledge_items
         WHERE structural_fingerprint = ?1 AND canonical_form = ?2 AND tier = ?3 AND version = ?4
         LIMIT 1"
    );
    let version = i64::try_from(version)
        .map_err(|_| MathMindError::validation("version does not fit in SQLite INTEGER"))?;
    Ok(conn
        .query_row(
            &sql,
            params![fingerprint, canonical_form, tier, version],
            map_item_row,
        )
        .optional()?)
}

fn load_artifact_row(conn: &Connection, artifact_id: &str) -> Result<Option<ArtifactRow>> {
    let sql = format!("SELECT {ARTIFACT_COLUMNS} FROM verification_artifacts WHERE id = ?1");
    Ok(conn
        .query_row(&sql, params![artifact_id], map_artifact_row)
        .optional()?)
}

fn artifact_exists(conn: &Connection, artifact_id: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM verification_artifacts WHERE id = ?1",
            params![artifact_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .is_some())
}

fn insert_artifact(conn: &Connection, artifact: &VerificationArtifactDTO) -> Result<()> {
    conn.execute(
        "INSERT INTO verification_artifacts
            (id, knowledge_item_id, backend, theorem_name, expected_statement, exit_code,
             stdout, stderr, has_sorry, forbidden_constructs_json, axioms_used_json,
             unintended_axioms_json, statement_matched, verified, environment_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            artifact.id,
            artifact.knowledge_item_id,
            artifact.backend,
            artifact.theorem_name,
            artifact.expected_statement,
            artifact.exit_code,
            artifact.stdout,
            artifact.stderr,
            i64::from(artifact.has_sorry),
            serde_json::to_string(&artifact.forbidden_constructs)?,
            serde_json::to_string(&artifact.axioms_used)?,
            serde_json::to_string(&artifact.unintended_axioms)?,
            i64::from(artifact.statement_matched),
            i64::from(artifact.verified),
            serde_json::to_string(&artifact.environment)?,
            artifact.created_at,
        ],
    )?;
    Ok(())
}

/// Reject artifacts whose stored flags are mutually inconsistent.
///
/// `verified = true` is a promotion oracle, so it may only be persisted
/// together with a clean Lean 4 record: exit code 0, no `sorry`, no forbidden
/// constructs, no unintended axioms and a matched statement (W22-K-02).
/// Unverified artifacts are kept as diagnostics and may record failures.
fn validate_artifact_consistency(artifact: &VerificationArtifactDTO) -> Result<()> {
    if !artifact.verified {
        return Ok(());
    }
    let mut problems: Vec<String> = Vec::new();
    if artifact.backend != "lean4" {
        problems.push(format!("backend {:?} is not 'lean4'", artifact.backend));
    }
    if artifact.exit_code != 0 {
        problems.push(format!("exit_code is {}", artifact.exit_code));
    }
    if artifact.has_sorry {
        problems.push("has_sorry is true".to_owned());
    }
    if !artifact.forbidden_constructs.is_empty() {
        problems.push(format!(
            "forbidden constructs {:?}",
            artifact.forbidden_constructs
        ));
    }
    if !artifact.unintended_axioms.is_empty() {
        problems.push(format!(
            "unintended axioms {:?}",
            artifact.unintended_axioms
        ));
    }
    if !artifact.statement_matched {
        problems.push("statement_matched is false".to_owned());
    }
    if !problems.is_empty() {
        return Err(MathMindError::verification(format!(
            "VerificationArtifact {:?} claims verified=true but is internally inconsistent: {}.",
            artifact.id,
            problems.join("; ")
        ))
        .into());
    }
    Ok(())
}

fn dependency_exists(conn: &Connection, dependency_id: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM knowledge_dependencies WHERE id = ?1",
            params![dependency_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
        .is_some())
}

// ---------------------------------------------------------------------------
// Anti-conflation validation
// ---------------------------------------------------------------------------

fn validate_artifact_for_verified(
    conn: &Connection,
    verification_artifact_id: Option<&str>,
    statement_text: &str,
    canonical_form: Option<&str>,
    knowledge_item_id: Option<&str>,
) -> Result<ArtifactRow> {
    let Some(artifact_id) = verification_artifact_id else {
        return Err(MathMindError::tier_promotion(
            "Storing or promoting into VERIFIED_KNOWLEDGE requires a valid verification_artifact_id.",
        )
        .into());
    };
    let Some(artifact) = load_artifact_row(conn, artifact_id)? else {
        return Err(MathMindError::tier_promotion(format!(
            "Referenced VerificationArtifact {artifact_id:?} does not exist."
        ))
        .into());
    };
    if artifact.backend != "lean4" {
        return Err(MathMindError::tier_promotion(format!(
            "VerificationArtifact {:?} was produced by backend {:?}, not 'lean4'; \
             it cannot certify VERIFIED_KNOWLEDGE.",
            artifact.id, artifact.backend
        ))
        .into());
    }
    let unintended = artifact_json_list(Some(&artifact.unintended_axioms_json));
    let forbidden = artifact_json_list(Some(&artifact.forbidden_constructs_json));
    let axioms_used = artifact_json_list(Some(&artifact.axioms_used_json));
    if !artifact.verified
        || artifact.has_sorry
        || !unintended.is_empty()
        || !forbidden.is_empty()
        || !artifact.statement_matched
        || artifact.exit_code != 0
    {
        return Err(MathMindError::tier_promotion(
            "VerificationArtifact failed formal Lean 4 checks; cannot enter VERIFIED_KNOWLEDGE.",
        )
        .into());
    }
    let nonstandard: Vec<&String> = axioms_used
        .iter()
        .filter(|axiom| !ALLOWED_STANDARD_AXIOMS.contains(&axiom.as_str()))
        .collect();
    if !nonstandard.is_empty() {
        return Err(MathMindError::tier_promotion(format!(
            "VerificationArtifact used non-standard axioms {nonstandard:?}; cannot enter VERIFIED_KNOWLEDGE."
        ))
        .into());
    }
    if let Some(bound) = artifact
        .knowledge_item_id
        .as_deref()
        .filter(|bound| !bound.is_empty())
    {
        if let Some(requested) = knowledge_item_id {
            if bound != requested {
                return Err(MathMindError::tier_promotion(format!(
                    "VerificationArtifact {:?} is bound to knowledge item {bound:?}, not {requested:?}.",
                    artifact.id
                ))
                .into());
            }
        }
    }
    if !statement_matches_claim(&artifact.expected_statement, statement_text, canonical_form) {
        return Err(MathMindError::tier_promotion(format!(
            "VerificationArtifact does not prove the statement of the knowledge claim \
             (artifact proves {:?}).",
            artifact.expected_statement
        ))
        .into());
    }
    Ok(artifact)
}

fn enforce_epistemic_invariants(
    conn: &Connection,
    tier: KnowledgeTier,
    status: VerificationStatus,
    verification_artifact_id: Option<&str>,
    statement_text: &str,
    canonical_form: Option<&str>,
    knowledge_item_id: Option<&str>,
) -> Result<()> {
    if !is_tier_compatible_with_status(tier, status) {
        return Err(MathMindError::tier_promotion(format!(
            "VerificationStatus {:?} is not permitted in tier {:?}.",
            status.as_str(),
            tier.as_str()
        ))
        .into());
    }
    if tier == KnowledgeTier::VerifiedKnowledge {
        validate_artifact_for_verified(
            conn,
            verification_artifact_id,
            statement_text,
            canonical_form,
            knowledge_item_id,
        )?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Bundle checksum
// ---------------------------------------------------------------------------

/// Compute the canonical SHA-256 checksum over a bundle payload.
///
/// This is byte-compatible with the Python implementation for the same DTO
/// values (see [`crate::canonical::canonical_json`]).
pub fn compute_bundle_checksum(
    bundle_version: &str,
    items: &[KnowledgeItemDTO],
    dependencies: &[KnowledgeDependencyEdge],
    verification_artifacts: &[VerificationArtifactDTO],
) -> Result<String> {
    let mut payload = serde_json::Map::new();
    payload.insert(
        "bundle_version".to_owned(),
        Value::String(bundle_version.to_owned()),
    );
    payload.insert("items".to_owned(), serde_json::to_value(items)?);
    payload.insert(
        "dependencies".to_owned(),
        serde_json::to_value(dependencies)?,
    );
    payload.insert(
        "verification_artifacts".to_owned(),
        serde_json::to_value(verification_artifacts)?,
    );
    let canonical = canonical_json(&Value::Object(payload));
    Ok(sha256_hex(canonical.as_bytes()))
}

// ---------------------------------------------------------------------------
// Bundle signing (RFC 2104 HMAC-SHA256)
// ---------------------------------------------------------------------------

/// Message authenticated by a signed bundle's HMAC-SHA256 tag.
///
/// Domain-separated and versioned so a bundle tag can never be confused with
/// an HMAC of the same bytes in another protocol:
/// `mathmind-knowledge-bundle-hmac-sha256-v1\n<bundle_version>\n<checksum>`.
fn bundle_signature_message(bundle: &KnowledgeExportBundle) -> Vec<u8> {
    format!(
        "mathmind-knowledge-bundle-hmac-sha256-v1\n{}\n{}",
        bundle.bundle_version, bundle.checksum_sha256
    )
    .into_bytes()
}

/// Reject an empty signing key: HMAC accepts it, but it authenticates nothing.
fn ensure_signing_key(key: &[u8]) -> Result<()> {
    if key.is_empty() {
        return Err(MathMindError::validation("bundle signing key must not be empty").into());
    }
    Ok(())
}

/// Verify a signed bundle's HMAC-SHA256 tag in constant time.
fn verify_bundle_signature(bundle: &KnowledgeExportBundle, key: &[u8]) -> Result<()> {
    ensure_signing_key(key)?;
    let Some(provided_hex) = bundle.signature_hmac_sha256.as_deref() else {
        return Err(MathMindError::verification(
            "KnowledgeExportBundle is not signed (missing HMAC-SHA256 signature); \
             use import_bundle for integrity-only imports, or import a bundle produced \
             by export_bundle_signed.",
        )
        .into());
    };
    let Some(provided) = decode_sha256_hex(provided_hex) else {
        return Err(MathMindError::verification(
            "KnowledgeExportBundle HMAC-SHA256 signature is malformed (expected 64 hex characters).",
        )
        .into());
    };
    let expected = hmac_sha256(key, &bundle_signature_message(bundle));
    if !constant_time_eq(&expected, &provided) {
        return Err(MathMindError::verification(
            "KnowledgeExportBundle HMAC-SHA256 signature verification failed: wrong signing \
             key or bundle was tampered with.",
        )
        .into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Lean verifier hook
// ---------------------------------------------------------------------------

/// Local Lean re-verification hook used by [`KnowledgeRepository::import_bundle`].
///
/// Implemented for any `Fn(&LeanVerifyRequest) -> Result<VerificationArtifactDTO>`
/// so callers can pass a plain closure.
pub trait LeanVerifier {
    /// Re-verify `request` locally and return the produced artifact.
    fn verify(&self, request: &LeanVerifyRequest) -> Result<VerificationArtifactDTO>;
}

impl<F> LeanVerifier for F
where
    F: Fn(&LeanVerifyRequest) -> Result<VerificationArtifactDTO>,
{
    fn verify(&self, request: &LeanVerifyRequest) -> Result<VerificationArtifactDTO> {
        self(request)
    }
}

/// Build the local re-verification request for one imported VERIFIED item.
///
/// Returns `None` when the bundle carries no Lean source, or no theorem name /
/// expected statement to bind the request to.
fn bundle_reverification_request(
    item: &KnowledgeItemDTO,
    artifact_map: &HashMap<&str, &VerificationArtifactDTO>,
) -> Option<LeanVerifyRequest> {
    let original_artifact = item
        .verification_artifact_id
        .as_deref()
        .and_then(|id| artifact_map.get(id).copied());
    let lean_source = item
        .payload
        .get("lean_source")
        .and_then(Value::as_str)
        .filter(|source| !source.trim().is_empty())?;
    let theorem_name = item
        .payload
        .get("theorem_name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| original_artifact.map(|artifact| artifact.theorem_name.clone()))
        .unwrap_or_default();
    let expected_statement = item
        .payload
        .get("expected_statement")
        .and_then(Value::as_str)
        .filter(|statement| !statement.is_empty())
        .map(str::to_owned)
        .or_else(|| original_artifact.map(|artifact| artifact.expected_statement.clone()))
        .unwrap_or_default();
    if theorem_name.is_empty() || expected_statement.is_empty() {
        return None;
    }
    Some(LeanVerifyRequest {
        lean_source: lean_source.to_owned(),
        theorem_name,
        expected_statement,
        knowledge_item_id: Some(item.id.clone()),
        timeout_s: 30.0,
    })
}

// ---------------------------------------------------------------------------
// Repository
// ---------------------------------------------------------------------------

/// One canonical claim carrying mutually incompatible epistemic states.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContradictionGroup {
    /// Stored canonical form shared by the grouped items.
    pub canonical_form: String,
    /// `"hard"` (VERIFIED + REFUTED coexist) or `"soft"` (REFUTED +
    /// CANDIDATE/EXPERIMENTAL coexist).
    pub severity: String,
    /// Item ids with VERIFIED status.
    pub verified_ids: Vec<String>,
    /// Item ids with REFUTED status.
    pub refuted_ids: Vec<String>,
    /// Item ids with any other (unverified) status.
    pub unverified_ids: Vec<String>,
}

/// Items colliding on the full dedup key — a legacy/import artifact,
/// since current write paths enforce uniqueness of this key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateGroup {
    pub structural_fingerprint: String,
    pub canonical_form: String,
    pub tier: String,
    pub version: u64,
    pub item_ids: Vec<String>,
}

/// An item whose epistemic basis is undermined by a hard contradiction
/// in something it (transitively) depends on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StaleDependent {
    /// The dependent item that should be re-examined.
    pub item_id: String,
    /// The contradicted item it depends on (directly or transitively).
    pub via_item_id: String,
    /// Dependency distance from the contradicted item (1 = direct).
    pub depth: u32,
}

/// Result of [`KnowledgeRepository::detect_contradictions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContradictionReport {
    pub contradictions: Vec<ContradictionGroup>,
    pub duplicate_groups: Vec<DuplicateGroup>,
    /// Items depending (transitively, via DEPENDS_ON/DERIVED_FROM) on a
    /// hard-contradicted item. Soft conflicts do not stale dependents.
    pub stale_dependents: Vec<StaleDependent>,
    pub items_scanned: usize,
}

/// Transactional repository enforcing epistemic separation, versioning, DAG
/// retrieval, hybrid search, and export/import.
pub struct KnowledgeRepository {
    conn: Connection,
}

enum CreateAttempt {
    Finished(Box<KnowledgeItemDTO>, bool),
    UniqueRace,
}

impl KnowledgeRepository {
    /// Wrap an initialized connection.
    pub fn new(conn: Connection) -> Self {
        Self { conn }
    }

    /// Open (and initialize) a file-backed knowledge database.
    pub fn open(path: impl AsRef<std::path::Path>) -> Result<Self> {
        Ok(Self::new(db::init_db(path)?))
    }

    /// Open a fresh in-memory knowledge database.
    pub fn open_in_memory() -> Result<Self> {
        Ok(Self::new(db::init_in_memory_db()?))
    }

    /// Borrow the underlying connection (read-only operations, tests).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Consume the repository and return the connection.
    pub fn into_connection(self) -> Connection {
        self.conn
    }

    // ------------------------------------------------------------------
    // Knowledge CRUD, deduplication & versioning
    // ------------------------------------------------------------------

    /// Insert a knowledge item enforcing anti-conflation, deduplication, and
    /// atomic dependencies.
    ///
    /// Returns `(item, created)` where `created` is false when
    /// `on_duplicate = ReturnExisting` resolved to an existing record.
    pub fn create_item_with_status(
        &mut self,
        req: &KnowledgeCreateRequest,
    ) -> Result<(KnowledgeItemDTO, bool)> {
        let item_id = new_id("ki");
        // canonical_form is only a display/search alias, never a certification
        // input; for verified items derive it from the authoritative statement.
        let canonical_form = if req.tier == KnowledgeTier::VerifiedKnowledge {
            req.statement_text.trim().to_owned()
        } else {
            req.canonical_form
                .as_deref()
                .filter(|value| !value.is_empty())
                .unwrap_or(&req.statement_text)
                .trim()
                .to_owned()
        };
        let fingerprint = req
            .structural_fingerprint
            .as_deref()
            .filter(|value| !value.is_empty())
            .map_or_else(
                || compute_structural_fingerprint(&canonical_form, &req.domain),
                str::to_owned,
            );

        let mut forced: Option<(String, u64)> = None;
        let mut raced = false;
        loop {
            match self.create_attempt(
                req,
                &item_id,
                &canonical_form,
                &fingerprint,
                forced.take(),
            )? {
                CreateAttempt::Finished(item, created) => return Ok((*item, created)),
                CreateAttempt::UniqueRace => {
                    let existing = find_latest_duplicate(
                        &self.conn,
                        &fingerprint,
                        &canonical_form,
                        req.tier.as_str(),
                    )?;
                    let Some(existing) = existing else {
                        return Err(MathMindError::duplicate_knowledge(
                            "Concurrent duplicate creation conflict for the same knowledge item",
                            None,
                        )
                        .into());
                    };
                    match req.on_duplicate {
                        DuplicatePolicy::ReturnExisting => return Ok((existing, false)),
                        DuplicatePolicy::Error => {
                            return Err(MathMindError::duplicate_knowledge(
                                format!(
                                    "Duplicate knowledge item exists in tier {:?}",
                                    req.tier.as_str()
                                ),
                                Some(existing.id),
                            )
                            .into());
                        }
                        DuplicatePolicy::CreateVersion => {
                            if raced {
                                return Err(MathMindError::duplicate_knowledge(
                                    "Concurrent version creation conflict for the same knowledge item",
                                    Some(existing.id),
                                )
                                .into());
                            }
                            raced = true;
                            let next_version =
                                existing.version.checked_add(1).ok_or_else(|| {
                                    MathMindError::validation("knowledge item version overflow")
                                })?;
                            forced = Some((existing.id, next_version));
                        }
                    }
                }
            }
        }
    }

    /// Insert a knowledge item and return its DTO.
    pub fn create_item(&mut self, req: &KnowledgeCreateRequest) -> Result<KnowledgeItemDTO> {
        let (item, _) = self.create_item_with_status(req)?;
        Ok(item)
    }

    fn create_attempt(
        &mut self,
        req: &KnowledgeCreateRequest,
        item_id: &str,
        canonical_form: &str,
        fingerprint: &str,
        forced: Option<(String, u64)>,
    ) -> Result<CreateAttempt> {
        let tx = self.conn.transaction()?;

        enforce_epistemic_invariants(
            &tx,
            req.tier,
            req.verification_status,
            req.verification_artifact_id.as_deref(),
            &req.statement_text,
            Some(canonical_form),
            Some(item_id),
        )?;

        let (parent_version_id, version) = match forced {
            Some((parent, version)) => (Some(parent), version),
            None => {
                match find_latest_duplicate(&tx, fingerprint, canonical_form, req.tier.as_str())? {
                    None => (None, 1),
                    Some(existing) => match req.on_duplicate {
                        DuplicatePolicy::ReturnExisting => {
                            return Ok(CreateAttempt::Finished(Box::new(existing), false));
                        }
                        DuplicatePolicy::Error => {
                            return Err(MathMindError::duplicate_knowledge(
                                format!(
                                    "Duplicate knowledge item exists in tier {:?}",
                                    req.tier.as_str()
                                ),
                                Some(existing.id),
                            )
                            .into());
                        }
                        DuplicatePolicy::CreateVersion => {
                            let next = existing.version.checked_add(1).ok_or_else(|| {
                                MathMindError::validation("knowledge item version overflow")
                            })?;
                            (Some(existing.id), next)
                        }
                    },
                }
            }
        };

        for dependency in &req.dependencies {
            if !item_exists(&tx, &dependency.target_id)? {
                return Err(MathMindError::not_found(format!(
                    "Dependency target knowledge item {:?} not found.",
                    dependency.target_id
                ))
                .into());
            }
        }

        let now = now_iso();
        let inserted = tx.execute(
            "INSERT INTO knowledge_items
                (id, title, domain, tier, verification_status, statement_text, canonical_form,
                 structural_fingerprint, payload_json, reproducibility_json,
                 verification_artifact_id, version, parent_version_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
            params![
                item_id,
                req.title,
                req.domain,
                req.tier.as_str(),
                req.verification_status.as_str(),
                req.statement_text,
                canonical_form,
                fingerprint,
                serde_json::to_string(&req.payload)?,
                serde_json::to_string(&req.reproducibility)?,
                req.verification_artifact_id,
                i64::try_from(version).map_err(|_| MathMindError::validation(
                    "version does not fit in SQLite INTEGER"
                ))?,
                parent_version_id,
                now,
            ],
        );
        match inserted {
            Ok(_) => {}
            Err(error) => {
                let wrapped = KnowledgeError::from(error);
                if wrapped.is_unique_violation() {
                    return Ok(CreateAttempt::UniqueRace);
                }
                return Err(wrapped);
            }
        }

        for dependency in &req.dependencies {
            tx.execute(
                "INSERT INTO knowledge_dependencies
                    (id, source_id, target_id, relation_type, metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    new_id("kd"),
                    item_id,
                    dependency.target_id,
                    dependency.relation_type.as_str(),
                    serde_json::to_string(&dependency.metadata)?,
                    now,
                ],
            )?;
        }

        if let Some(artifact_id) = &req.verification_artifact_id {
            tx.execute(
                "UPDATE verification_artifacts SET knowledge_item_id = ?1
                 WHERE id = ?2 AND (knowledge_item_id IS NULL OR knowledge_item_id = '')",
                params![item_id, artifact_id],
            )?;
        }

        tx.commit()?;
        Ok(CreateAttempt::Finished(
            Box::new(KnowledgeItemDTO {
                id: item_id.to_owned(),
                title: req.title.clone(),
                domain: req.domain.clone(),
                tier: req.tier,
                verification_status: req.verification_status,
                statement_text: req.statement_text.clone(),
                canonical_form: canonical_form.to_owned(),
                structural_fingerprint: fingerprint.to_owned(),
                payload: req.payload.clone(),
                reproducibility: req.reproducibility.clone(),
                verification_artifact_id: req.verification_artifact_id.clone(),
                version,
                parent_version_id,
                created_at: now.clone(),
                updated_at: now,
            }),
            true,
        ))
    }

    /// Promote an existing knowledge item to VERIFIED_KNOWLEDGE as a new version.
    pub fn promote_to_verified(
        &mut self,
        item_id: &str,
        verification_artifact_id: &str,
    ) -> Result<KnowledgeItemDTO> {
        let tx = self.conn.transaction()?;
        let source = load_item(&tx, item_id)?.ok_or_else(|| {
            MathMindError::not_found(format!("Knowledge item {item_id:?} not found."))
        })?;

        // canonical_form is a display/search alias; on promotion derive it from
        // the authoritative statement instead of carrying a potentially
        // misleading client-supplied alias into a verified item.
        let canonical_form = source.statement_text.trim().to_owned();
        // The candidate's fingerprint may describe a different alias, so
        // recompute it from the verified statement and domain (W22-K-09).
        let structural_fingerprint =
            compute_structural_fingerprint(&canonical_form, &source.domain);
        // The reproducibility record must describe the promoted item, not the
        // candidate it came from (W22-K-09).
        let mut reproducibility = source.reproducibility.clone();
        reproducibility.verification_status = VerificationStatus::Verified;
        enforce_epistemic_invariants(
            &tx,
            KnowledgeTier::VerifiedKnowledge,
            VerificationStatus::Verified,
            Some(verification_artifact_id),
            &source.statement_text,
            Some(&canonical_form),
            Some(&source.id),
        )?;

        let new_item_id = new_id("ki");
        let now = now_iso();
        let version = source
            .version
            .checked_add(1)
            .ok_or_else(|| MathMindError::validation("knowledge item version overflow"))?;
        let inserted = tx.execute(
            "INSERT INTO knowledge_items
                (id, title, domain, tier, verification_status, statement_text, canonical_form,
                 structural_fingerprint, payload_json, reproducibility_json,
                 verification_artifact_id, version, parent_version_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
            params![
                new_item_id,
                source.title,
                source.domain,
                KnowledgeTier::VerifiedKnowledge.as_str(),
                VerificationStatus::Verified.as_str(),
                source.statement_text,
                canonical_form,
                structural_fingerprint,
                serde_json::to_string(&source.payload)?,
                serde_json::to_string(&reproducibility)?,
                verification_artifact_id,
                i64::try_from(version).map_err(|_| MathMindError::validation(
                    "version does not fit in SQLite INTEGER"
                ))?,
                source.id,
                now,
            ],
        );
        match inserted {
            Ok(_) => {}
            Err(error) => {
                let wrapped = KnowledgeError::from(error);
                if wrapped.is_unique_violation() {
                    return Err(MathMindError::duplicate_knowledge(
                        format!(
                            "Knowledge item {:?} was already promoted concurrently",
                            source.id
                        ),
                        Some(source.id),
                    )
                    .into());
                }
                return Err(wrapped);
            }
        }

        tx.execute(
            "INSERT INTO knowledge_dependencies
                (id, source_id, target_id, relation_type, metadata_json, created_at)
             VALUES (?1, ?2, ?3, 'DERIVED_FROM', ?4, ?5)",
            params![
                new_id("kd"),
                new_item_id,
                source.id,
                serde_json::to_string(&serde_json::json!({"promotion": "VERIFIED_KNOWLEDGE"}))?,
                now,
            ],
        )?;
        tx.execute(
            "UPDATE verification_artifacts SET knowledge_item_id = ?1 WHERE id = ?2",
            params![new_item_id, verification_artifact_id],
        )?;
        tx.commit()?;

        Ok(KnowledgeItemDTO {
            id: new_item_id,
            title: source.title,
            domain: source.domain,
            tier: KnowledgeTier::VerifiedKnowledge,
            verification_status: VerificationStatus::Verified,
            statement_text: source.statement_text,
            canonical_form,
            structural_fingerprint,
            payload: source.payload,
            reproducibility,
            verification_artifact_id: Some(verification_artifact_id.to_owned()),
            version,
            parent_version_id: Some(source.id),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    /// Load a single item by id.
    pub fn get_item(&self, item_id: &str) -> Result<KnowledgeItemDTO> {
        load_item(&self.conn, item_id)?.ok_or_else(|| {
            MathMindError::not_found(format!("Knowledge item {item_id:?} not found.")).into()
        })
    }

    /// List persisted items with optional filters, newest first.
    pub fn list_items(
        &self,
        tier: Option<KnowledgeTier>,
        domain: Option<&str>,
        verification_status: Option<VerificationStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<KnowledgeItemDTO>> {
        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM knowledge_items
             WHERE (?1 IS NULL OR tier = ?1)
               AND (?2 IS NULL OR domain = ?2)
               AND (?3 IS NULL OR verification_status = ?3)
             ORDER BY created_at DESC LIMIT ?4 OFFSET ?5"
        );
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let offset = i64::try_from(offset).unwrap_or(i64::MAX);
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![
                tier.map(|tier| tier.as_str()),
                domain,
                verification_status.map(|status| status.as_str()),
                limit,
                offset
            ],
            map_item_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Detect epistemic contradictions and exact dedup-key collisions.
    ///
    /// A *contradiction* group shares one canonical form across
    /// incompatible verification states: `hard` when VERIFIED and
    /// REFUTED items coexist, `soft` when REFUTED coexists with
    /// CANDIDATE/EXPERIMENTAL items. A *duplicate* group shares the
    /// full dedup key `(structural_fingerprint, canonical_form, tier,
    /// version)` — impossible through the current write paths (unique
    /// index), so any hit is a legacy/import artifact worth auditing.
    /// Grouping is by stored canonical text, not semantic equivalence.
    pub fn detect_contradictions(&self) -> Result<ContradictionReport> {
        let mut stmt = self.conn.prepare(
            "SELECT id, canonical_form, structural_fingerprint, tier, version, \
             verification_status FROM knowledge_items \
             ORDER BY canonical_form, structural_fingerprint, tier, version, id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        let mut by_canonical: BTreeMap<String, (Vec<String>, Vec<String>, Vec<String>)> =
            BTreeMap::new();
        let mut by_dedup_key: BTreeMap<(String, String, String, i64), Vec<String>> =
            BTreeMap::new();
        let mut items_scanned = 0usize;
        for row in rows {
            let (id, canonical, fingerprint, tier, version, status) = row?;
            items_scanned += 1;
            let canonical_key = canonical.trim().to_owned();
            if !canonical_key.is_empty() {
                let entry = by_canonical.entry(canonical_key).or_default();
                if status == VerificationStatus::Verified.as_str() {
                    entry.0.push(id.clone());
                } else if status == VerificationStatus::Refuted.as_str() {
                    entry.1.push(id.clone());
                } else {
                    entry.2.push(id.clone());
                }
            }
            if !fingerprint.trim().is_empty() {
                by_dedup_key
                    .entry((fingerprint, canonical, tier, version))
                    .or_default()
                    .push(id);
            }
        }
        let contradictions: Vec<ContradictionGroup> = by_canonical
            .into_iter()
            .filter_map(
                |(canonical_form, (verified_ids, refuted_ids, unverified_ids))| {
                    if refuted_ids.is_empty() {
                        return None;
                    }
                    let severity = if verified_ids.is_empty() {
                        if unverified_ids.is_empty() {
                            return None;
                        }
                        "soft"
                    } else {
                        "hard"
                    };
                    Some(ContradictionGroup {
                        canonical_form,
                        severity: severity.to_owned(),
                        verified_ids,
                        refuted_ids,
                        unverified_ids,
                    })
                },
            )
            .collect();
        let duplicate_groups = by_dedup_key
            .into_iter()
            .filter_map(|((fingerprint, canonical, tier, version), item_ids)| {
                (item_ids.len() > 1).then_some(DuplicateGroup {
                    structural_fingerprint: fingerprint,
                    canonical_form: canonical,
                    tier,
                    version: u64::try_from(version).unwrap_or(0),
                    item_ids,
                })
            })
            .collect();
        // Stale dependents: BFS backwards over DEPENDS_ON/DERIVED_FROM
        // edges from every hard-contradicted item.
        let mut hard_ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for group in &contradictions {
            if group.severity == "hard" {
                hard_ids.extend(group.verified_ids.iter().cloned());
                hard_ids.extend(group.refuted_ids.iter().cloned());
            }
        }
        let mut stale_dependents: Vec<StaleDependent> = Vec::new();
        if !hard_ids.is_empty() {
            let mut dependents_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
            {
                let mut dep_stmt = self.conn.prepare(
                    "SELECT source_id, target_id FROM knowledge_dependencies \
                     WHERE relation_type IN ('DEPENDS_ON', 'DERIVED_FROM')",
                )?;
                let dep_rows = dep_stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                for dep_row in dep_rows {
                    let (source_id, target_id) = dep_row?;
                    dependents_of.entry(target_id).or_default().push(source_id);
                }
            }
            for targets in dependents_of.values_mut() {
                targets.sort();
                targets.dedup();
            }
            let mut visited: std::collections::BTreeSet<String> = hard_ids.clone();
            let mut queue: VecDeque<(String, u32)> =
                hard_ids.iter().map(|id| (id.clone(), 0)).collect();
            while let Some((current, depth)) = queue.pop_front() {
                if let Some(dependents) = dependents_of.get(&current) {
                    for dependent in dependents {
                        if visited.insert(dependent.clone()) {
                            stale_dependents.push(StaleDependent {
                                item_id: dependent.clone(),
                                via_item_id: current.clone(),
                                depth: depth + 1,
                            });
                            queue.push_back((dependent.clone(), depth + 1));
                        }
                    }
                }
            }
            stale_dependents.sort_by(|left, right| {
                left.depth
                    .cmp(&right.depth)
                    .then_with(|| left.item_id.cmp(&right.item_id))
            });
        }
        Ok(ContradictionReport {
            contradictions,
            duplicate_groups,
            stale_dependents,
            items_scanned,
        })
    }

    // ------------------------------------------------------------------
    // Cycle-guarded DAG dependency traversal
    // ------------------------------------------------------------------

    /// Add a typed dependency edge between two existing items.
    pub fn add_dependency(
        &mut self,
        source_id: &str,
        target_id: &str,
        relation_type: &str,
        metadata: JsonMap,
    ) -> Result<KnowledgeDependencyEdge> {
        if !item_exists(&self.conn, source_id)? {
            return Err(
                MathMindError::not_found(format!("Source item {source_id:?} not found.")).into(),
            );
        }
        if !item_exists(&self.conn, target_id)? {
            return Err(
                MathMindError::not_found(format!("Target item {target_id:?} not found.")).into(),
            );
        }
        let edge = KnowledgeDependencyEdge {
            id: new_id("kd"),
            source_id: source_id.to_owned(),
            target_id: target_id.to_owned(),
            relation_type: relation_type.to_owned(),
            metadata,
            created_at: now_iso(),
        };
        self.conn.execute(
            "INSERT INTO knowledge_dependencies
                (id, source_id, target_id, relation_type, metadata_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                edge.id,
                edge.source_id,
                edge.target_id,
                edge.relation_type,
                serde_json::to_string(&edge.metadata)?,
                edge.created_at,
            ],
        )?;
        Ok(edge)
    }

    /// Traverse ancestor (outgoing) and descendant (incoming) dependencies with
    /// cycle protection.
    pub fn get_dependency_graph(&self, root_id: &str) -> Result<KnowledgeGraphResponse> {
        if !item_exists(&self.conn, root_id)? {
            return Err(
                MathMindError::not_found(format!("Knowledge item {root_id:?} not found.")).into(),
            );
        }

        let all_edges: Vec<KnowledgeDependencyEdge> = {
            let sql =
                format!("SELECT {DEPENDENCY_COLUMNS} FROM knowledge_dependencies ORDER BY rowid");
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map([], map_dependency_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut outgoing: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut incoming: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, edge) in all_edges.iter().enumerate() {
            outgoing
                .entry(edge.source_id.as_str())
                .or_default()
                .push(index);
            incoming
                .entry(edge.target_id.as_str())
                .or_default()
                .push(index);
        }

        let mut collected_edges: Vec<KnowledgeDependencyEdge> = Vec::new();
        let mut collected_ids: HashSet<String> = HashSet::new();

        let mut ancestor_ids: Vec<String> = Vec::new();
        let mut seen_ancestors: HashSet<String> = HashSet::from([root_id.to_owned()]);
        let mut queue: VecDeque<String> = VecDeque::from([root_id.to_owned()]);
        while let Some(current) = queue.pop_front() {
            if let Some(indexes) = outgoing.get(current.as_str()) {
                for &index in indexes {
                    let edge = &all_edges[index];
                    if collected_ids.insert(edge.id.clone()) {
                        collected_edges.push(edge.clone());
                    }
                    if seen_ancestors.insert(edge.target_id.clone()) {
                        ancestor_ids.push(edge.target_id.clone());
                        queue.push_back(edge.target_id.clone());
                    }
                }
            }
        }

        let mut descendant_ids: Vec<String> = Vec::new();
        let mut seen_descendants: HashSet<String> = HashSet::from([root_id.to_owned()]);
        let mut queue: VecDeque<String> = VecDeque::from([root_id.to_owned()]);
        while let Some(current) = queue.pop_front() {
            if let Some(indexes) = incoming.get(current.as_str()) {
                for &index in indexes {
                    let edge = &all_edges[index];
                    if collected_ids.insert(edge.id.clone()) {
                        collected_edges.push(edge.clone());
                    }
                    if seen_descendants.insert(edge.source_id.clone()) {
                        descendant_ids.push(edge.source_id.clone());
                        queue.push_back(edge.source_id.clone());
                    }
                }
            }
        }

        let mut unique_node_ids: Vec<String> = vec![root_id.to_owned()];
        for node_id in ancestor_ids.iter().chain(descendant_ids.iter()) {
            if node_id != root_id && !unique_node_ids.contains(node_id) {
                unique_node_ids.push(node_id.clone());
            }
        }
        let mut node_map: HashMap<String, KnowledgeItemDTO> = HashMap::new();
        for node_id in &unique_node_ids {
            if let Some(item) = load_item(&self.conn, node_id)? {
                node_map.insert(node_id.clone(), item);
            }
        }

        Ok(KnowledgeGraphResponse {
            root_id: root_id.to_owned(),
            nodes: unique_node_ids
                .iter()
                .filter_map(|id| node_map.get(id).cloned())
                .collect(),
            edges: collected_edges,
            ancestors: ancestor_ids
                .iter()
                .filter_map(|id| node_map.get(id).cloned())
                .collect(),
            descendants: descendant_ids
                .iter()
                .filter_map(|id| node_map.get(id).cloned())
                .collect(),
        })
    }

    // ------------------------------------------------------------------
    // Hybrid structural + feature + AST token + text search
    // ------------------------------------------------------------------

    /// Run hybrid structural fingerprint, feature cosine, AST Jaccard, and text search.
    ///
    /// When a free-text query is the only matching criterion and the SQLite
    /// build provides the FTS5 index, candidate rows are pushed down to
    /// [`fts::FTS5_TABLE`] instead of scanning the whole library; the
    /// candidates are then re-ranked with the unchanged hybrid score. The
    /// prefilter is skipped when the caller supplies a structural fingerprint,
    /// features, or AST tokens (those matches must not be dropped by a text
    /// index), and search falls back to the in-memory scan when FTS5 is
    /// unavailable.
    pub fn search_knowledge(
        &self,
        req: &KnowledgeSearchRequest,
    ) -> Result<KnowledgeSearchResponse> {
        req.validate()?;
        let query_str = req.query.as_deref().unwrap_or("").trim().to_owned();
        let mut query_features = req.features.clone();
        if query_features.is_empty() && !query_str.is_empty() {
            query_features =
                extract_feature_vector(&query_str, req.domain.as_deref().unwrap_or(""));
        }
        let mut query_tokens = req.ast_tokens.clone();
        if query_tokens.is_empty() && !query_str.is_empty() {
            query_tokens = extract_ast_tokens(&query_str);
        }
        let has_query_text = !query_str.is_empty();
        let has_features = !query_features.is_empty();
        let has_tokens = !query_tokens.is_empty();

        let items = self.search_candidates(req, &query_str)?;

        let mut matches: Vec<KnowledgeSearchMatch> = Vec::with_capacity(items.len());
        for item in items {
            let exact_fingerprint =
                req.structural_fingerprint
                    .as_deref()
                    .is_some_and(|fingerprint| {
                        !fingerprint.is_empty() && item.structural_fingerprint == fingerprint
                    });
            let item_expression = if item.canonical_form.is_empty() {
                &item.statement_text
            } else {
                &item.canonical_form
            };
            let item_features = payload_feature_map(&item.payload)
                .unwrap_or_else(|| extract_feature_vector(item_expression, &item.domain));
            let item_tokens = payload_ast_tokens(&item.payload)
                .unwrap_or_else(|| extract_ast_tokens(item_expression));

            let cosine = if has_features {
                cosine_similarity(&query_features, &item_features)
            } else {
                0.0
            };
            let jaccard = if has_tokens {
                jaccard_similarity(query_tokens.iter(), item_tokens.iter())
            } else {
                0.0
            };
            let text = if has_query_text {
                text_similarity(
                    &query_str,
                    &format!(
                        "{} {} {}",
                        item.title, item.statement_text, item.canonical_form
                    ),
                )
            } else {
                0.0
            };
            let mut score = compute_hybrid_score(HybridScoreInput {
                exact_fingerprint,
                cosine_sim: cosine,
                jaccard_sim: jaccard,
                text_sim: text,
                has_query_text,
                has_features,
                has_tokens,
            });
            if !(exact_fingerprint || has_query_text || has_features || has_tokens) {
                score = 1.0;
            }
            matches.push(KnowledgeSearchMatch {
                item,
                score: round6(score),
                exact_fingerprint_match: exact_fingerprint,
                cosine_similarity: round6(cosine),
                jaccard_similarity: round6(jaccard),
                text_match_score: round6(text),
            });
        }

        matches.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| b.exact_fingerprint_match.cmp(&a.exact_fingerprint_match))
                .then_with(|| b.item.created_at.cmp(&a.item.created_at))
        });
        let total = matches.len();
        matches.truncate(req.limit);
        Ok(KnowledgeSearchResponse {
            total,
            results: matches,
        })
    }

    /// Candidate rows for [`Self::search_knowledge`].
    ///
    /// Uses the FTS5 index when the text query is the only matching criterion
    /// and the index is available; otherwise (or when the query has no
    /// indexable term) falls back to the filtered full scan. Structural,
    /// feature, and token criteria disable the text prefilter so their matches
    /// are never dropped.
    fn search_candidates(
        &self,
        req: &KnowledgeSearchRequest,
        query_str: &str,
    ) -> Result<Vec<KnowledgeItemDTO>> {
        let has_fingerprint = req
            .structural_fingerprint
            .as_deref()
            .is_some_and(|fingerprint| !fingerprint.is_empty());
        let text_only = !query_str.is_empty()
            && !has_fingerprint
            && req.features.is_empty()
            && req.ast_tokens.is_empty();
        if text_only {
            if let Some(match_expr) = fts::escape_fts5_query(query_str) {
                if fts::fts_index_available(&self.conn) {
                    let sql = format!(
                        "SELECT {ITEM_COLUMNS} FROM knowledge_items
                         WHERE rowid IN (
                             SELECT rowid FROM knowledge_items_fts
                             WHERE knowledge_items_fts MATCH ?1)
                           AND (?2 IS NULL OR domain = ?2)
                           AND (?3 IS NULL OR tier = ?3)
                           AND (?4 IS NULL OR verification_status = ?4)"
                    );
                    let mut stmt = self.conn.prepare(&sql)?;
                    let rows = stmt.query_map(
                        params![
                            match_expr,
                            req.domain.as_deref(),
                            req.tier.map(|tier| tier.as_str()),
                            req.verification_status.map(|status| status.as_str()),
                        ],
                        map_item_row,
                    )?;
                    return Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?);
                }
            }
        }

        let sql = format!(
            "SELECT {ITEM_COLUMNS} FROM knowledge_items
             WHERE (?1 IS NULL OR domain = ?1)
               AND (?2 IS NULL OR tier = ?2)
               AND (?3 IS NULL OR verification_status = ?3)"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![
                req.domain.as_deref(),
                req.tier.map(|tier| tier.as_str()),
                req.verification_status.map(|status| status.as_str()),
            ],
            map_item_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ------------------------------------------------------------------
    // Export & re-verified import bundle
    // ------------------------------------------------------------------

    /// Export knowledge items (optionally one tier), their dependencies, and
    /// referenced verification artifacts with a canonical SHA-256 checksum.
    ///
    /// Integrity only: the checksum detects corruption, but it is not
    /// authentication because anyone can recompute it. Use
    /// [`Self::export_bundle_signed`] when the bundle must be authenticated.
    pub fn export_bundle(&self, tier: Option<KnowledgeTier>) -> Result<KnowledgeExportBundle> {
        let items: Vec<KnowledgeItemDTO> = {
            let sql = format!(
                "SELECT {ITEM_COLUMNS} FROM knowledge_items
                 WHERE (?1 IS NULL OR tier = ?1) ORDER BY created_at ASC"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params![tier.map(|tier| tier.as_str())], map_item_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let item_ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();

        let dependencies: Vec<KnowledgeDependencyEdge> = if item_ids.is_empty() {
            Vec::new()
        } else {
            let placeholders = vec!["?"; item_ids.len()].join(",");
            let sql = format!(
                "SELECT {DEPENDENCY_COLUMNS} FROM knowledge_dependencies
                 WHERE source_id IN ({placeholders}) AND target_id IN ({placeholders})"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(
                params_from_iter(item_ids.iter().chain(item_ids.iter())),
                map_dependency_row,
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut artifact_ids: Vec<String> = Vec::new();
        let mut seen_artifacts: HashSet<String> = HashSet::new();
        for item in &items {
            if let Some(artifact_id) = &item.verification_artifact_id {
                if seen_artifacts.insert(artifact_id.clone()) {
                    artifact_ids.push(artifact_id.clone());
                }
            }
        }
        let artifacts: Vec<VerificationArtifactDTO> = if artifact_ids.is_empty() {
            Vec::new()
        } else {
            let placeholders = vec!["?"; artifact_ids.len()].join(",");
            let sql = format!(
                "SELECT {ARTIFACT_COLUMNS} FROM verification_artifacts WHERE id IN ({placeholders})"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(artifact_ids.iter()), map_artifact_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .map(|row| row.to_dto())
                .collect::<Result<Vec<_>>>()?
        };

        let checksum = compute_bundle_checksum("1.0", &items, &dependencies, &artifacts)?;
        Ok(KnowledgeExportBundle {
            bundle_version: "1.0".to_owned(),
            exported_at: now_iso(),
            checksum_sha256: checksum,
            signature_hmac_sha256: None,
            items,
            dependencies,
            verification_artifacts: artifacts,
        })
    }

    /// Export a bundle and authenticate it with an RFC 2104 HMAC-SHA256 tag.
    ///
    /// The tag covers the domain-separated message
    /// `mathmind-knowledge-bundle-hmac-sha256-v1\n<bundle_version>\n<checksum>`
    /// under `key`, so it authenticates the whole canonical payload while
    /// staying independent of the (unkeyed) checksum's own encoding. Import
    /// the result with [`Self::import_bundle_verified`]; an empty key is
    /// rejected because it would authenticate nothing.
    pub fn export_bundle_signed(&self, key: &[u8]) -> Result<KnowledgeExportBundle> {
        self.export_bundle_signed_tier(None, key)
    }

    /// Tier-filtered variant of [`Self::export_bundle_signed`].
    pub fn export_bundle_signed_tier(
        &self,
        tier: Option<KnowledgeTier>,
        key: &[u8],
    ) -> Result<KnowledgeExportBundle> {
        ensure_signing_key(key)?;
        let mut bundle = self.export_bundle(tier)?;
        bundle.signature_hmac_sha256 =
            Some(hmac_sha256_hex(key, &bundle_signature_message(&bundle)));
        Ok(bundle)
    }

    /// Import a bundle after verifying its checksum and re-verifying VERIFIED
    /// items through `lean_verifier`.
    ///
    /// Integrity only: the checksum is unkeyed, so this detects corruption but
    /// does not authenticate the sender. A signed bundle passed here has its
    /// signature ignored; use [`Self::import_bundle_verified`] to enforce it.
    ///
    /// Bundle-supplied artifacts are never trusted. When no verifier is
    /// supplied every VERIFIED_KNOWLEDGE item is downgraded to
    /// CANDIDATE_KNOWLEDGE (this crate has no Lean backend of its own, so it
    /// cannot honestly re-confirm them).
    pub fn import_bundle(
        &mut self,
        bundle: &KnowledgeExportBundle,
        lean_verifier: Option<&dyn LeanVerifier>,
    ) -> Result<KnowledgeImportResponse> {
        let expected_checksum = compute_bundle_checksum(
            &bundle.bundle_version,
            &bundle.items,
            &bundle.dependencies,
            &bundle.verification_artifacts,
        )?;
        if bundle.checksum_sha256 != expected_checksum {
            return Err(MathMindError::verification(
                "KnowledgeExportBundle SHA-256 checksum mismatch; bundle may be corrupted or tampered.",
            )
            .into());
        }

        let artifact_map: HashMap<&str, &VerificationArtifactDTO> = bundle
            .verification_artifacts
            .iter()
            .map(|artifact| (artifact.id.as_str(), artifact))
            .collect();

        // Local Lean re-verification is a long external process, so it runs
        // BEFORE the write transaction is opened: the SQLite write lock (and
        // the repository mutex) must never be held for minutes (W22-K-03).
        // Errors downgrade the affected item instead of aborting the whole
        // import (W22-K-11).
        let mut reverified_artifacts: HashMap<String, VerificationArtifactDTO> = HashMap::new();
        let mut reverification_errors: HashMap<String, String> = HashMap::new();
        if let Some(verifier) = lean_verifier {
            for item in &bundle.items {
                if item.tier != KnowledgeTier::VerifiedKnowledge
                    || item_exists(&self.conn, &item.id)?
                {
                    continue;
                }
                let Some(request) = bundle_reverification_request(item, &artifact_map) else {
                    continue;
                };
                match verifier.verify(&request) {
                    Ok(artifact) => {
                        reverified_artifacts.insert(item.id.clone(), artifact);
                    }
                    Err(error) => {
                        reverification_errors.insert(item.id.clone(), error.to_string());
                    }
                }
            }
        }

        let tx = self.conn.transaction()?;

        let mut imported_count = 0_usize;
        let mut skipped_count = 0_usize;
        let mut downgraded_ids: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut imported_ids: Vec<String> = Vec::new();
        // Items actually inserted by THIS call; bundle dependency edges are
        // only trusted between two of them.
        let mut actually_imported_ids: HashSet<String> = HashSet::new();
        let mut id_remap: HashMap<String, String> = HashMap::new();
        let mut imported_dedup_keys: HashSet<(String, String, String, u64)> = HashSet::new();

        for item in &bundle.items {
            if item_exists(&tx, &item.id)? {
                skipped_count += 1;
                id_remap.insert(item.id.clone(), item.id.clone());
                continue;
            }

            let mut target_tier = item.tier;
            let mut target_status = item.verification_status;
            let mut target_artifact_id: Option<String> = None;
            let mut payload = item.payload.clone();

            if item.tier == KnowledgeTier::VerifiedKnowledge {
                let mut reverified = false;
                if let Some(local_artifact) = reverified_artifacts.get(&item.id) {
                    let allowed_axioms = local_artifact
                        .axioms_used
                        .iter()
                        .all(|axiom| ALLOWED_STANDARD_AXIOMS.contains(&axiom.as_str()));
                    let claim_matches = statement_matches_claim(
                        &local_artifact.expected_statement,
                        &item.statement_text,
                        Some(&item.canonical_form),
                    );
                    if local_artifact.verified
                        && local_artifact.exit_code == 0
                        && !local_artifact.has_sorry
                        && local_artifact.unintended_axioms.is_empty()
                        && local_artifact.forbidden_constructs.is_empty()
                        && local_artifact.statement_matched
                        && allowed_axioms
                        && claim_matches
                    {
                        if !artifact_exists(&tx, &local_artifact.id)? {
                            insert_artifact(&tx, local_artifact)?;
                        }
                        reverified = true;
                        target_artifact_id = Some(local_artifact.id.clone());
                    }
                }

                if !reverified {
                    target_tier = KnowledgeTier::CandidateKnowledge;
                    target_status = VerificationStatus::Candidate;
                    target_artifact_id = None;
                    downgraded_ids.push(item.id.clone());
                    payload.insert(
                        "downgraded_from".to_owned(),
                        Value::String(KnowledgeTier::VerifiedKnowledge.as_str().to_owned()),
                    );
                    if let Some(error) = reverification_errors.get(&item.id) {
                        warnings.push(format!(
                            "Item {:?} ({}) downgraded to CANDIDATE_KNOWLEDGE: \
                             local Lean verifier error: {error}",
                            item.id, item.title
                        ));
                    } else {
                        warnings.push(format!(
                            "Item {:?} ({}) downgraded to CANDIDATE_KNOWLEDGE: \
                             local Lean 4 re-verification failed or source unavailable.",
                            item.id, item.title
                        ));
                    }
                }
            }

            // Bundle-supplied artifacts are untrusted data: their claimed flags
            // are never persisted as trusted verification.
            if target_artifact_id.is_none() {
                if let Some(artifact_id) = &item.verification_artifact_id {
                    if artifact_map.contains_key(artifact_id.as_str()) {
                        warnings.push(format!(
                            "Item {:?} ({}) references bundle artifact {artifact_id:?}; \
                             imported artifacts are not trusted and were discarded. \
                             Re-verify locally with Lean to obtain a trusted artifact.",
                            item.id, item.title
                        ));
                    }
                }
            }

            let stored_canonical_form = if target_tier == KnowledgeTier::VerifiedKnowledge {
                item.statement_text.trim().to_owned()
            } else {
                item.canonical_form.clone()
            };

            enforce_epistemic_invariants(
                &tx,
                target_tier,
                target_status,
                target_artifact_id.as_deref(),
                &item.statement_text,
                Some(&stored_canonical_form),
                Some(&item.id),
            )?;

            let dedup_key = (
                item.structural_fingerprint.clone(),
                stored_canonical_form.clone(),
                target_tier.as_str().to_owned(),
                item.version,
            );
            let duplicate = if imported_dedup_keys.contains(&dedup_key) {
                None
            } else {
                find_duplicate_for_key(
                    &tx,
                    &item.structural_fingerprint,
                    &stored_canonical_form,
                    target_tier.as_str(),
                    item.version,
                )?
            };
            if imported_dedup_keys.contains(&dedup_key) || duplicate.is_some() {
                skipped_count += 1;
                if let Some(duplicate) = &duplicate {
                    id_remap.insert(item.id.clone(), duplicate.id.clone());
                }
                warnings.push(format!(
                    "Item {:?} ({}) skipped: an item with the same structural \
                     fingerprint, canonical form, tier and version already exists.",
                    item.id, item.title
                ));
                continue;
            }
            imported_dedup_keys.insert(dedup_key);

            let now = now_iso();
            let inserted = tx.execute(
                "INSERT INTO knowledge_items
                    (id, title, domain, tier, verification_status, statement_text,
                     canonical_form, structural_fingerprint, payload_json,
                     reproducibility_json, verification_artifact_id, version,
                     parent_version_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, ?13, ?14)",
                params![
                    item.id,
                    item.title,
                    item.domain,
                    target_tier.as_str(),
                    target_status.as_str(),
                    item.statement_text,
                    stored_canonical_form,
                    item.structural_fingerprint,
                    serde_json::to_string(&payload)?,
                    serde_json::to_string(&item.reproducibility)?,
                    target_artifact_id,
                    i64::try_from(item.version).map_err(|_| {
                        MathMindError::validation("version does not fit in SQLite INTEGER")
                    })?,
                    item.created_at,
                    now,
                ],
            );
            match inserted {
                Ok(_) => {}
                Err(error) => {
                    let wrapped = KnowledgeError::from(error);
                    if wrapped.is_unique_violation() {
                        return Err(MathMindError::duplicate_knowledge(
                            "Knowledge bundle import conflicts with an existing item's \
                             dedup key (fingerprint/canonical_form/tier/version).",
                            None,
                        )
                        .into());
                    }
                    return Err(wrapped);
                }
            }
            id_remap.insert(item.id.clone(), item.id.clone());
            actually_imported_ids.insert(item.id.clone());
            imported_ids.push(item.id.clone());
            imported_count += 1;
        }

        for dependency in &bundle.dependencies {
            // Only edges whose BOTH endpoints were imported by this call are
            // trusted. Otherwise an untrusted bundle could inject REFUTES
            // edges (or cycles) between pre-existing local items and rewrite
            // their provenance graph (W22-K-01).
            if !actually_imported_ids.contains(&dependency.source_id)
                || !actually_imported_ids.contains(&dependency.target_id)
            {
                warnings.push(format!(
                    "Dependency {:?} ({} -> {}) skipped: both endpoints must be \
                     imported by this bundle.",
                    dependency.id, dependency.source_id, dependency.target_id
                ));
                continue;
            }
            let (Some(source_id), Some(target_id)) = (
                id_remap.get(&dependency.source_id),
                id_remap.get(&dependency.target_id),
            ) else {
                continue;
            };
            if dependency_exists(&tx, &dependency.id)? {
                continue;
            }
            tx.execute(
                "INSERT INTO knowledge_dependencies
                    (id, source_id, target_id, relation_type, metadata_json, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    dependency.id,
                    source_id,
                    target_id,
                    dependency.relation_type,
                    serde_json::to_string(&dependency.metadata)?,
                    dependency.created_at,
                ],
            )?;
        }

        tx.commit()?;
        Ok(KnowledgeImportResponse {
            imported_count,
            skipped_count,
            downgraded_ids,
            warnings,
            imported_ids,
        })
    }

    /// Import a bundle only after verifying its HMAC-SHA256 signature.
    ///
    /// Unsigned, malformed, and tampered bundles - including bundles whose
    /// unkeyed checksum was recomputed after modification - are rejected with
    /// a `VERIFICATION_ERROR` before any write. After the signature check this
    /// behaves exactly like [`Self::import_bundle`] (checksum validation,
    /// local Lean re-verification, anti-conflation).
    pub fn import_bundle_verified(
        &mut self,
        bundle: &KnowledgeExportBundle,
        key: &[u8],
        lean_verifier: Option<&dyn LeanVerifier>,
    ) -> Result<KnowledgeImportResponse> {
        verify_bundle_signature(bundle, key)?;
        self.import_bundle(bundle, lean_verifier)
    }

    // ------------------------------------------------------------------
    // Verification artifacts, experiments, operator executions & jobs
    // ------------------------------------------------------------------

    /// Persist a verification artifact after validating its internal
    /// consistency (`verified` implies a clean Lean 4 record).
    pub fn save_verification_artifact(
        &mut self,
        artifact: &VerificationArtifactDTO,
    ) -> Result<VerificationArtifactDTO> {
        validate_artifact_consistency(artifact)?;
        insert_artifact(&self.conn, artifact)?;
        Ok(artifact.clone())
    }

    /// Load one artifact by id.
    pub fn get_verification_artifact(&self, artifact_id: &str) -> Result<VerificationArtifactDTO> {
        let row = load_artifact_row(&self.conn, artifact_id)?.ok_or_else(|| {
            KnowledgeError::from(MathMindError::not_found(format!(
                "VerificationArtifact {artifact_id:?} not found."
            )))
        })?;
        row.to_dto()
    }

    /// List artifacts, newest first.
    pub fn list_verification_artifacts(
        &self,
        limit: usize,
    ) -> Result<Vec<VerificationArtifactDTO>> {
        let sql = format!(
            "SELECT {ARTIFACT_COLUMNS} FROM verification_artifacts
             ORDER BY created_at DESC LIMIT ?1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
            map_artifact_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .map(|row| row.to_dto())
            .collect()
    }

    /// Persist an experiment record.
    pub fn save_experiment(&mut self, input: &NewExperiment) -> Result<ExperimentRecordDTO> {
        let experiment_id = input.experiment_id.clone().unwrap_or_else(|| new_id("exp"));
        let now = now_iso();
        self.conn.execute(
            "INSERT INTO experiments
                (id, experiment_type, expression, parameters_json, predicate, seed,
                 verification_status, summary_json, reproducibility_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                experiment_id,
                input.experiment_type,
                input.expression,
                serde_json::to_string(&input.parameters)?,
                input.predicate,
                input.seed,
                input.verification_status.as_str(),
                serde_json::to_string(&input.summary)?,
                serde_json::to_string(&input.reproducibility)?,
                now,
            ],
        )?;
        Ok(ExperimentRecordDTO {
            id: experiment_id,
            experiment_type: input.experiment_type.clone(),
            expression: input.expression.clone(),
            parameters: input.parameters.clone(),
            predicate: input.predicate.clone(),
            seed: input.seed,
            verification_status: input.verification_status,
            summary: input.summary.clone(),
            reproducibility: input.reproducibility.clone(),
            created_at: now,
        })
    }

    /// List experiments, newest first.
    pub fn list_experiments(&self, limit: usize) -> Result<Vec<ExperimentRecordDTO>> {
        let sql = format!(
            "SELECT {EXPERIMENT_COLUMNS} FROM experiments ORDER BY created_at DESC LIMIT ?1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
            map_experiment_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Record one operator execution and return its identifier.
    pub fn record_operator_execution(&mut self, input: &NewOperatorExecution) -> Result<String> {
        let execution_id = new_id("opx");
        self.conn.execute(
            "INSERT INTO operator_executions
                (id, operator_name, problem_class, verification_status, success,
                 verified_yield, refuted, duration_ms, cost_score, input_summary,
                 reproducibility_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                execution_id,
                input.operator_name,
                input.problem_class,
                input.verification_status.as_str(),
                i64::from(input.success),
                i64::from(input.verified_yield),
                i64::from(input.refuted),
                input.duration_ms,
                input.cost_score,
                input.input_summary,
                serde_json::to_string(&input.reproducibility)?,
                now_iso(),
            ],
        )?;
        Ok(execution_id)
    }

    /// List operator executions, newest first.
    pub fn list_operator_executions(&self, limit: usize) -> Result<Vec<OperatorExecutionDTO>> {
        let sql = format!(
            "SELECT {OPERATOR_COLUMNS} FROM operator_executions
             ORDER BY created_at DESC LIMIT ?1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
            map_operator_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Aggregate operator telemetry per `(operator_name, problem_class)` in
    /// SQL, without loading execution rows or their reproducibility JSON.
    pub fn operator_execution_aggregates(&self) -> Result<Vec<OperatorExecutionAggregate>> {
        let mut stmt = self.conn.prepare(
            "SELECT operator_name, problem_class, COUNT(*),
                    COALESCE(SUM(success), 0), COALESCE(SUM(verified_yield), 0),
                    COALESCE(SUM(refuted), 0), COALESCE(AVG(duration_ms), 0.0),
                    COALESCE(AVG(cost_score), 0.0)
             FROM operator_executions
             GROUP BY operator_name, problem_class
             ORDER BY operator_name, problem_class",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(OperatorExecutionAggregate {
                operator_name: row.get(0)?,
                problem_class: row.get(1)?,
                executions: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                successes: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                verified_yields: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                refuted: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                mean_duration_ms: row.get(6)?,
                mean_cost_score: row.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Prune append-only history, keeping the newest `keep_latest` rows of
    /// `operator_executions` and `experiments`, and unreferenced verification
    /// artifacts. Artifacts bound to (or referenced by) a knowledge item are
    /// always kept. The WAL is checkpointed when anything was deleted
    /// (W22-K-07).
    pub fn prune_history(&mut self, keep_latest: usize) -> Result<PruneReport> {
        let keep = i64::try_from(keep_latest).unwrap_or(i64::MAX);
        let tx = self.conn.transaction()?;
        let operator_executions = tx.execute(
            "DELETE FROM operator_executions WHERE id NOT IN (
                 SELECT id FROM operator_executions
                 ORDER BY created_at DESC, rowid DESC LIMIT ?1)",
            params![keep],
        )?;
        let experiments = tx.execute(
            "DELETE FROM experiments WHERE id NOT IN (
                 SELECT id FROM experiments
                 ORDER BY created_at DESC, rowid DESC LIMIT ?1)",
            params![keep],
        )?;
        let verification_artifacts = tx.execute(
            "DELETE FROM verification_artifacts
             WHERE knowledge_item_id IS NULL
               AND id NOT IN (
                   SELECT verification_artifact_id FROM knowledge_items
                   WHERE verification_artifact_id IS NOT NULL)
               AND id NOT IN (
                   SELECT id FROM verification_artifacts
                   ORDER BY created_at DESC, rowid DESC LIMIT ?1)",
            params![keep],
        )?;
        tx.commit()?;

        let report = PruneReport {
            operator_executions,
            experiments,
            verification_artifacts,
        };
        if !report.is_empty() {
            db::checkpoint(&self.conn)?;
        }
        Ok(report)
    }

    /// Create an asynchronous job owned by this process.
    pub fn create_job(
        &mut self,
        kind: &str,
        request_data: &JsonMap,
        job_id: Option<String>,
        status: JobStatus,
    ) -> Result<JobStatusResponse> {
        let job_id = job_id.unwrap_or_else(|| new_id("job"));
        let now = now_iso();
        self.conn.execute(
            "INSERT INTO jobs
                (id, kind, status, progress, request_json, result_json, error_text,
                 created_at, updated_at, owner_pid, owner_instance, heartbeat_at)
             VALUES (?1, ?2, ?3, 0.0, ?4, NULL, NULL, ?5, ?5, ?6, ?7, ?5)",
            params![
                job_id,
                kind,
                status.as_str(),
                serde_json::to_string(request_data)?,
                now,
                i64::from(std::process::id()),
                process_instance_id(),
            ],
        )?;
        Ok(JobStatusResponse {
            job_id,
            kind: kind.to_owned(),
            status,
            progress: 0.0,
            result: None,
            error: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    /// Update a job, refreshing its ownership heartbeat.
    pub fn update_job(
        &mut self,
        job_id: &str,
        status: Option<JobStatus>,
        progress: Option<f64>,
        result: Option<&Value>,
        error: Option<&str>,
    ) -> Result<JobStatusResponse> {
        let mut job = self.get_job(job_id)?;
        if let Some(status) = status {
            job.status = status;
        }
        if let Some(progress) = progress {
            if !(0.0..=1.0).contains(&progress) {
                return Err(MathMindError::validation(format!(
                    "progress must be in [0, 1], got {progress}"
                ))
                .into());
            }
            job.progress = progress;
        }
        if let Some(result) = result {
            job.result = Some(result.clone());
        }
        if let Some(error) = error {
            job.error = Some(error.to_owned());
        }
        let now = now_iso();
        job.updated_at = now.clone();
        let result_json = job.result.as_ref().map(serde_json::to_string).transpose()?;
        self.conn.execute(
            "UPDATE jobs SET status = ?1, progress = ?2, result_json = ?3, error_text = ?4,
                 updated_at = ?5, heartbeat_at = ?5 WHERE id = ?6",
            params![
                job.status.as_str(),
                job.progress,
                result_json,
                job.error,
                now,
                job_id
            ],
        )?;
        Ok(job)
    }

    /// Load one job.
    pub fn get_job(&self, job_id: &str) -> Result<JobStatusResponse> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM jobs WHERE id = ?1");
        self.conn
            .query_row(&sql, params![job_id], map_job_row)
            .optional()?
            .ok_or_else(|| MathMindError::not_found(format!("Job {job_id:?} not found.")).into())
    }

    /// List jobs, newest first.
    pub fn list_jobs(&self, limit: usize) -> Result<Vec<JobStatusResponse>> {
        let sql = format!("SELECT {JOB_COLUMNS} FROM jobs ORDER BY created_at DESC LIMIT ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
            map_job_row,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Count knowledge items per tier (all four tiers always present).
    pub fn get_tier_counts(&self) -> Result<BTreeMap<KnowledgeTier, usize>> {
        let mut counts: BTreeMap<KnowledgeTier, usize> =
            KnowledgeTier::ALL.iter().map(|&tier| (tier, 0)).collect();
        let mut stmt = self
            .conn
            .prepare("SELECT tier, COUNT(id) FROM knowledge_items GROUP BY tier")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (tier, count) = row?;
            let tier: KnowledgeTier = tier.parse()?;
            counts.insert(tier, usize::try_from(count).unwrap_or(0));
        }
        Ok(counts)
    }

    /// Count jobs per status (the five canonical statuses always present).
    pub fn get_job_status_counts(&self) -> Result<BTreeMap<String, usize>> {
        let mut counts: BTreeMap<String, usize> = JobStatus::ALL
            .iter()
            .map(|status| (status.as_str().to_owned(), 0))
            .collect();
        let mut stmt = self
            .conn
            .prepare("SELECT status, COUNT(id) FROM jobs GROUP BY status")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (status, count) = row?;
            counts.insert(status, usize::try_from(count).unwrap_or(0));
        }
        Ok(counts)
    }
}

/// Decode a payload `features` object into a numeric feature map.
fn payload_feature_map(payload: &JsonMap) -> Option<FeatureMap> {
    let Value::Object(entries) = payload.get("features")? else {
        return None;
    };
    let mut features = FeatureMap::new();
    for (key, value) in entries {
        if let Some(number) = value.as_f64() {
            features.insert(key.clone(), number);
        }
    }
    (!features.is_empty()).then_some(features)
}

/// Decode a payload `ast_tokens` array, ignoring empty arrays.
fn payload_ast_tokens(payload: &JsonMap) -> Option<Vec<String>> {
    let Value::Array(entries) = payload.get("ast_tokens")? else {
        return None;
    };
    if entries.is_empty() {
        return None;
    }
    Some(
        entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_forms_normalize_whitespace() {
        assert_eq!(
            claim_statement_forms("  forall (n : Nat),   n + 0 = n "),
            HashSet::from(["forall (n : Nat), n + 0 = n".to_owned()])
        );
        assert!(claim_statement_forms("   ").is_empty());
    }

    #[test]
    fn claim_normalization_preserves_literal_contents() {
        assert_eq!(normalize_claim_statement("P  \"a  b\""), "P \"a  b\"");
        // Double and single spaces inside a literal are different claims.
        assert_ne!(
            claim_statement_forms("P \"a  b\""),
            claim_statement_forms("P \"a b\"")
        );
        assert_eq!(
            normalize_claim_statement("«x  y»   =   «x  y»"),
            "«x  y» = «x  y»"
        );
        assert_eq!(normalize_claim_statement("r#\"a  b\"#  q"), "r#\"a  b\"# q");
        // A character literal holding a quote cannot open a bogus string.
        assert_eq!(
            normalize_claim_statement("f '\"'  \"a  b\""),
            "f '\"' \"a  b\""
        );
    }

    #[test]
    fn claim_forms_include_lean_declaration_body() {
        let forms = claim_statement_forms("theorem nat_add_zero (n : Nat) : n + 0 = n");
        assert!(forms.contains("theorem nat_add_zero (n : Nat) : n + 0 = n"));
        // The declaration prefix regex only strips the keyword and the name;
        // binders stay part of the proposition form, exactly like Python.
        assert!(forms.contains("(n : Nat) : n + 0 = n"));
        // `lemma` and a colon directly after the name are accepted too.
        let forms = claim_statement_forms("lemma foo: n = n");
        assert!(forms.contains("n = n"));
        // Not a declaration: no whitespace after the keyword.
        assert_eq!(
            claim_statement_forms("theorem"),
            HashSet::from(["theorem".to_owned()])
        );
    }

    #[test]
    fn statement_binding_requires_the_claim_text() {
        let claim = "forall (n : Nat), n + 0 = n";
        assert!(statement_matches_claim(claim, claim, None));
        // A declaration with binders only contributes its post-name form,
        // which is not the bare proposition.
        assert!(!statement_matches_claim(
            "theorem t (n : Nat) : n + 0 = n",
            claim,
            None
        ));
        // Without binders the declaration body is the proposition itself.
        // Strict binding is one-way: a claim recorded as a declaration still
        // denotes its body, but an artifact recorded as a declaration never
        // certifies a bare claim.
        assert!(!statement_matches_claim(
            "theorem t : n + 0 = n",
            "n + 0 = n",
            None
        ));
        assert!(statement_matches_claim(
            "n + 0 = n",
            "theorem t : n + 0 = n",
            None
        ));
        assert!(!statement_matches_claim("1 = 1", claim, None));
        assert!(!statement_matches_claim("", claim, None));
    }

    #[test]
    fn canonical_form_is_never_accepted_as_a_substitute() {
        // A genuine 1 = 1 artifact must not certify a Riemann-claim alias.
        assert!(!statement_matches_claim(
            "1 = 1",
            "forall n, n + 0 = n",
            Some("1 = 1")
        ));
    }

    #[test]
    fn malformed_json_columns_never_validate_as_empty() {
        assert_eq!(artifact_json_list(Some("[]")), Vec::<String>::new());
        assert_eq!(
            artifact_json_list(Some("not json")),
            vec!["<malformed>".to_owned()]
        );
        assert_eq!(
            artifact_json_list(Some("{}")),
            vec!["<malformed>".to_owned()]
        );
        assert_eq!(
            artifact_json_list(Some(r#"["propext", 1]"#)),
            vec!["propext".to_owned(), "1".to_owned()]
        );
        assert_eq!(artifact_json_list(None), Vec::<String>::new());
    }

    #[test]
    fn payload_decoders_fall_back_on_missing_or_empty_data() {
        let mut payload = JsonMap::new();
        assert!(payload_feature_map(&payload).is_none());
        assert!(payload_ast_tokens(&payload).is_none());
        payload.insert(
            "features".to_owned(),
            serde_json::json!({"a": 1.5, "b": "x"}),
        );
        payload.insert("ast_tokens".to_owned(), serde_json::json!(["x", "^", 2]));
        let features = payload_feature_map(&payload).unwrap();
        assert_eq!(features.get("a"), Some(&1.5));
        assert!(!features.contains_key("b"));
        assert_eq!(
            payload_ast_tokens(&payload).unwrap(),
            vec!["x".to_owned(), "^".to_owned(), "2".to_owned()]
        );
        payload.insert("features".to_owned(), serde_json::json!({}));
        payload.insert("ast_tokens".to_owned(), serde_json::json!([]));
        assert!(payload_feature_map(&payload).is_none());
        assert!(payload_ast_tokens(&payload).is_none());
    }
}
