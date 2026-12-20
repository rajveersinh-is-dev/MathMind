//! Process-wide runtime state shared by the stdio loop and background jobs.
//!
//! One runtime owns the knowledge repository handle (SQLite is not `Sync`, so
//! it lives behind a mutex), the bounded job tracker, the resolved Lean
//! workspace, and the counters used by `system_health`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use mathmind_core::schemas::VerificationArtifactDTO;
use mathmind_knowledge::KnowledgeRepository;
use mathmind_knowledge::time::now_iso;
use mathmind_lean::LeanConfig;
use serde_json::{Value, json};

use crate::error::ToolError;
use crate::jobs::JobTracker;
use crate::protocol::MAX_FRAME_BYTES;

/// Environment variable naming the Lean workspace.
pub const LEAN_WORKSPACE_ENV: &str = "MATHMIND_LEAN_WORKSPACE";
/// Environment variable overriding the SQLite database path.
pub const DB_PATH_ENV: &str = "MATHMIND_DB_PATH";
/// Default SQLite path, mirroring the Python layout (`<root>/data/mathmind.db`).
pub const DEFAULT_DB_PATH: &str = "data/mathmind.db";

/// Construction options for a [`ServerRuntime`].
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// SQLite path; `None` opens an ephemeral in-memory database.
    pub db_path: Option<PathBuf>,
    /// Maximum accepted JSON-RPC frame size.
    pub max_frame_bytes: usize,
    /// Default tool responses to the minimal-token form (`--compact`).
    pub compact: bool,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            db_path: None,
            max_frame_bytes: MAX_FRAME_BYTES,
            compact: false,
        }
    }
}

/// Bounded cache of passing Lean artifacts.
///
/// Entries are keyed by `(theorem_name, expected_statement, source_hash)` so a
/// cached artifact is only ever reused for the exact same verification input.
/// Only fully verified artifacts are stored, and the oldest entry is evicted
/// once [`LeanArtifactCache::CAPACITY`] is reached, keeping memory bounded.
#[derive(Default)]
pub struct LeanArtifactCache {
    entries: Mutex<VecDeque<(String, VerificationArtifactDTO)>>,
}

impl LeanArtifactCache {
    /// Maximum number of retained artifacts.
    pub const CAPACITY: usize = 64;

    /// Empty cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<(String, VerificationArtifactDTO)>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Artifact stored under `key`, if any.
    #[must_use]
    pub fn lookup(&self, key: &str) -> Option<VerificationArtifactDTO> {
        self.lock()
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, artifact)| artifact.clone())
    }

    /// Store a passing artifact under `key`, evicting the oldest entry when
    /// full. Non-verified artifacts are never cached.
    pub fn insert(&self, key: String, artifact: VerificationArtifactDTO) {
        if !artifact.verified {
            return;
        }
        let mut entries = self.lock();
        if let Some(position) = entries.iter().position(|(candidate, _)| *candidate == key) {
            entries.remove(position);
        }
        entries.push_back((key, artifact));
        while entries.len() > Self::CAPACITY {
            entries.pop_front();
        }
    }

    /// Number of cached artifacts.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether the cache holds no artifacts.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Shared server state.
pub struct ServerRuntime {
    started: Instant,
    started_iso: String,
    db_path: Option<PathBuf>,
    repository: Mutex<Result<KnowledgeRepository, String>>,
    jobs: JobTracker,
    lean_workspace: Option<PathBuf>,
    lean_cache: LeanArtifactCache,
    compact: bool,
    frame_limit: usize,
    tool_calls: AtomicU64,
}

fn lock_repository(
    repository: &Mutex<Result<KnowledgeRepository, String>>,
) -> MutexGuard<'_, Result<KnowledgeRepository, String>> {
    repository.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Resolve the Lean workspace: explicit env var, else `./lean_workspace`
/// when that directory exists.
pub fn resolve_lean_workspace() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(LEAN_WORKSPACE_ENV) {
        return Some(PathBuf::from(path));
    }
    let fallback = PathBuf::from("lean_workspace");
    fallback.is_dir().then_some(fallback)
}

/// Resolve the SQLite path: CLI override, then `MATHMIND_DB_PATH`, then the
/// Python-compatible default.
pub fn resolve_db_path(cli_override: Option<PathBuf>) -> PathBuf {
    cli_override
        .or_else(|| std::env::var_os(DB_PATH_ENV).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_DB_PATH))
}

impl ServerRuntime {
    /// Build a runtime, capturing (not panicking on) repository open failures.
    pub fn new(config: RuntimeConfig) -> Self {
        let repository = match &config.db_path {
            Some(path) => KnowledgeRepository::open(path).map_err(|error| error.to_string()),
            None => KnowledgeRepository::open_in_memory().map_err(|error| error.to_string()),
        };
        Self {
            started: Instant::now(),
            started_iso: now_iso(),
            db_path: config.db_path,
            repository: Mutex::new(repository),
            jobs: JobTracker::new(),
            lean_workspace: resolve_lean_workspace(),
            lean_cache: LeanArtifactCache::new(),
            compact: config.compact,
            frame_limit: config.max_frame_bytes.max(1),
            tool_calls: AtomicU64::new(0),
        }
    }

    /// Runtime backed by an ephemeral in-memory database (tests, `bench`).
    pub fn in_memory() -> Self {
        Self::new(RuntimeConfig::default())
    }

    /// Override the resolved Lean workspace (tests, embedded callers).
    #[must_use]
    pub fn with_lean_workspace(mut self, workspace: impl Into<PathBuf>) -> Self {
        self.lean_workspace = Some(workspace.into());
        self
    }

    /// Access the repository through a callback while holding its lock.
    pub fn with_repository<T>(
        &self,
        action: impl FnOnce(&mut KnowledgeRepository) -> Result<T, ToolError>,
    ) -> Result<T, ToolError> {
        let mut guard = lock_repository(&self.repository);
        match guard.as_mut() {
            Ok(repository) => action(repository),
            Err(message) => Err(ToolError::knowledge_unavailable(message.clone())),
        }
    }

    /// Bounded job tracker.
    pub fn jobs(&self) -> &JobTracker {
        &self.jobs
    }

    /// Resolved Lean workspace, when configured.
    pub fn lean_workspace(&self) -> Option<&Path> {
        self.lean_workspace.as_deref()
    }

    /// Lean backend configuration, or a structured error when unconfigured.
    pub fn lean_config(&self) -> Result<LeanConfig, ToolError> {
        match &self.lean_workspace {
            Some(workspace) => Ok(LeanConfig::new(workspace)),
            None => Err(ToolError::new(
                "LeanWorkspaceMissing",
                "LEAN_WORKSPACE_MISSING",
                503,
                format!("{LEAN_WORKSPACE_ENV} is not set and no ./lean_workspace directory exists"),
            )
            .with_details(json!({"env_var": LEAN_WORKSPACE_ENV}))),
        }
    }

    /// Configured SQLite path (`None` for in-memory).
    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }

    /// Bounded cache of passing Lean artifacts shared by tool calls.
    pub fn lean_cache(&self) -> &LeanArtifactCache {
        &self.lean_cache
    }

    /// Whether tool responses default to the minimal-token form (`--compact`).
    pub fn compact_responses(&self) -> bool {
        self.compact
    }

    /// Accepted frame size.
    pub fn frame_limit(&self) -> usize {
        self.frame_limit
    }

    /// Seconds since the runtime was created.
    pub fn uptime_s(&self) -> f64 {
        (self.started.elapsed().as_secs_f64() * 1000.0).round() / 1000.0
    }

    /// ISO-8601 start timestamp.
    pub fn started_iso(&self) -> &str {
        &self.started_iso
    }

    /// Count one dispatched tool call.
    pub fn record_tool_call(&self) {
        self.tool_calls.fetch_add(1, Ordering::Relaxed);
    }

    /// Number of tool calls dispatched so far.
    pub fn tool_call_count(&self) -> u64 {
        self.tool_calls.load(Ordering::Relaxed)
    }

    /// Knowledge-store snapshot for health reporting.
    pub fn knowledge_snapshot(&self) -> Value {
        let mut guard = lock_repository(&self.repository);
        match guard.as_mut() {
            Ok(repository) => {
                let mut tiers = serde_json::Map::new();
                let mut item_count = 0_usize;
                match repository.get_tier_counts() {
                    Ok(counts) => {
                        for (tier, count) in counts {
                            item_count += count;
                            tiers.insert(tier.as_str().to_owned(), json!(count));
                        }
                        json!({
                            "available": true,
                            "backend": "sqlite",
                            "db_path": self.db_path.as_ref().map(|path| path.display().to_string()),
                            "item_count": item_count,
                            "tier_counts": tiers,
                        })
                    }
                    Err(error) => json!({
                        "available": false,
                        "backend": "sqlite",
                        "db_path": self.db_path.as_ref().map(|path| path.display().to_string()),
                        "error": error.to_string(),
                    }),
                }
            }
            Err(message) => json!({
                "available": false,
                "backend": "sqlite",
                "db_path": self.db_path.as_ref().map(|path| path.display().to_string()),
                "error": message,
            }),
        }
    }

    /// Lean backend snapshot for health reporting.
    pub fn lean_snapshot(&self) -> Value {
        match &self.lean_workspace {
            Some(workspace) => {
                let config = LeanConfig::new(workspace);
                json!({
                    "configured": true,
                    "workspace": workspace.display().to_string(),
                    "workspace_exists": workspace.is_dir(),
                    "mathlib_available": config.mathlib_available(),
                })
            }
            None => json!({
                "configured": false,
                "workspace": null,
                "workspace_exists": false,
                "mathlib_available": false,
                "env_var": LEAN_WORKSPACE_ENV,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use mathmind_core::schemas::JsonMap;

    use super::*;

    fn artifact(id: &str, verified: bool) -> VerificationArtifactDTO {
        VerificationArtifactDTO {
            id: id.to_owned(),
            knowledge_item_id: None,
            backend: "lean4".to_owned(),
            theorem_name: "t".to_owned(),
            expected_statement: "True".to_owned(),
            exit_code: if verified { 0 } else { 1 },
            stdout: String::new(),
            stderr: String::new(),
            has_sorry: false,
            forbidden_constructs: Vec::new(),
            axioms_used: Vec::new(),
            unintended_axioms: Vec::new(),
            statement_matched: verified,
            verified,
            environment: JsonMap::new(),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        }
    }

    #[test]
    fn lean_cache_is_bounded_and_only_keeps_verified_artifacts() {
        let cache = LeanArtifactCache::new();
        assert!(cache.is_empty());
        cache.insert("rejected".to_owned(), artifact("va_rejected", false));
        assert!(cache.lookup("rejected").is_none());
        cache.insert("passed".to_owned(), artifact("va_passed", true));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.lookup("passed").unwrap().id, "va_passed");

        for index in 0..LeanArtifactCache::CAPACITY {
            cache.insert(format!("k{index}"), artifact(&format!("va_{index}"), true));
        }
        assert_eq!(cache.len(), LeanArtifactCache::CAPACITY);
        // The oldest entry was evicted once the cap was reached.
        assert!(cache.lookup("passed").is_none());
        assert!(
            cache
                .lookup(&format!("k{}", LeanArtifactCache::CAPACITY - 1))
                .is_some()
        );
    }

    #[test]
    fn in_memory_runtime_is_healthy_and_usable() {
        let runtime = ServerRuntime::in_memory();
        let knowledge = runtime.knowledge_snapshot();
        assert_eq!(knowledge["available"], json!(true));
        assert_eq!(knowledge["item_count"], json!(0));
        assert_eq!(knowledge["tier_counts"]["VERIFIED_KNOWLEDGE"], json!(0));
        assert!(runtime.db_path().is_none());
        assert_eq!(runtime.frame_limit(), MAX_FRAME_BYTES);
        assert!(runtime.uptime_s() >= 0.0);
        assert!(!runtime.started_iso().is_empty());
    }

    #[test]
    fn tool_call_counter_advances() {
        let runtime = ServerRuntime::in_memory();
        assert_eq!(runtime.tool_call_count(), 0);
        runtime.record_tool_call();
        runtime.record_tool_call();
        assert_eq!(runtime.tool_call_count(), 2);
    }

    #[test]
    fn repository_callback_sees_a_live_database() {
        let runtime = ServerRuntime::in_memory();
        let counts = runtime
            .with_repository(|repository| repository.get_tier_counts().map_err(ToolError::from))
            .unwrap();
        assert_eq!(counts.len(), 4);
    }
}
