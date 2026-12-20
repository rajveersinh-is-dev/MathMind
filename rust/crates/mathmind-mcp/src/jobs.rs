//! Bounded background-job tracking for asynchronous MCP tool calls.
//!
//! The tracker is deliberately small and bounded:
//!
//! - at most [`DEFAULT_MAX_ACTIVE_JOBS`] jobs may execute at once; further
//!   submissions are rejected instead of queueing without limit;
//! - at most [`DEFAULT_MAX_RETAINED_JOBS`] job records are kept, and only
//!   terminal records are evicted (oldest first);
//! - each job owns a [`CancellationToken`] that `cancel_job` flips, which the
//!   operator execution checks at its boundaries.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use mathmind_knowledge::dto::JobStatus;
use mathmind_knowledge::time::now_iso;
use mathmind_lean::CancellationToken;
use serde_json::{Value, json};

use crate::error::ToolError;

/// Default cap on concurrently executing jobs.
pub const DEFAULT_MAX_ACTIVE_JOBS: usize = 4;
/// Default cap on retained job records.
pub const DEFAULT_MAX_RETAINED_JOBS: usize = 64;

/// One tracked job.
struct JobRecord {
    job_id: String,
    kind: String,
    status: JobStatus,
    progress: f64,
    result: Option<Value>,
    error: Option<Value>,
    created_at: String,
    updated_at: String,
    cancel: CancellationToken,
}

/// Shared mutable tracker state.
#[derive(Default)]
struct TrackerState {
    jobs: BTreeMap<String, JobRecord>,
    finished: VecDeque<String>,
    active: usize,
}

/// Bounded, thread-safe job registry.
pub struct JobTracker {
    inner: Arc<Mutex<TrackerState>>,
    max_active: usize,
    max_retained: usize,
    sequence: Arc<AtomicU64>,
}

fn lock_state(inner: &Mutex<TrackerState>) -> MutexGuard<'_, TrackerState> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_terminal(status: JobStatus) -> bool {
    matches!(
        status,
        JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled
    )
}

fn record_snapshot(record: &JobRecord) -> Value {
    json!({
        "job_id": record.job_id,
        "kind": record.kind,
        "status": record.status.as_str(),
        "progress": record.progress,
        "result": record.result,
        "error": record.error,
        "created_at": record.created_at,
        "updated_at": record.updated_at,
    })
}

impl JobTracker {
    /// Tracker with the default bounds.
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_ACTIVE_JOBS, DEFAULT_MAX_RETAINED_JOBS)
    }

    /// Tracker with explicit bounds (each value is clamped to at least one).
    pub fn with_limits(max_active: usize, max_retained: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(TrackerState::default())),
            max_active: max_active.max(1),
            max_retained: max_retained.max(1),
            sequence: Arc::new(AtomicU64::new(1)),
        }
    }

    fn next_job_id(&self) -> String {
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed);
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        format!("job-{millis:x}-{sequence:04x}")
    }

    /// Submit `work` as a background job and return its initial snapshot.
    ///
    /// Rejects the submission with [`ToolError::job_capacity`] when the active
    /// or retained bounds are exhausted.
    pub fn submit<F>(&self, kind: &str, work: F) -> Result<Value, ToolError>
    where
        F: FnOnce(CancellationToken) -> Result<Value, ToolError> + Send + 'static,
    {
        let job_id = self.next_job_id();
        let token = CancellationToken::new();
        {
            let mut state = lock_state(&self.inner);
            if state.active >= self.max_active {
                return Err(ToolError::job_capacity(format!(
                    "{} jobs are already running (cap {})",
                    state.active, self.max_active
                )));
            }
            if state.jobs.len() >= self.max_retained {
                let mut evicted = false;
                while let Some(candidate) = state.finished.pop_front() {
                    let terminal = state
                        .jobs
                        .get(&candidate)
                        .is_some_and(|record| is_terminal(record.status));
                    if terminal {
                        state.jobs.remove(&candidate);
                        evicted = true;
                        break;
                    }
                }
                if !evicted {
                    return Err(ToolError::job_capacity(format!(
                        "{} retained jobs (cap {}) and none is finished",
                        state.jobs.len(),
                        self.max_retained
                    )));
                }
            }
            let now = now_iso();
            state.active += 1;
            state.jobs.insert(
                job_id.clone(),
                JobRecord {
                    job_id: job_id.clone(),
                    kind: kind.to_owned(),
                    status: JobStatus::Pending,
                    progress: 0.0,
                    result: None,
                    error: None,
                    created_at: now.clone(),
                    updated_at: now,
                    cancel: token.clone(),
                },
            );
        }

        let inner = Arc::clone(&self.inner);
        let thread_job_id = job_id.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("mathmind-job-{job_id}"))
            .spawn(move || run_job(&inner, &thread_job_id, token, work));
        if let Err(error) = spawned {
            let mut state = lock_state(&self.inner);
            if let Some(record) = state.jobs.get_mut(&job_id) {
                record.status = JobStatus::Failed;
                record.error = Some(json!({
                    "error_code": "JOB_SPAWN_ERROR",
                    "detail": format!("could not spawn worker thread: {error}"),
                }));
                record.updated_at = now_iso();
            }
            state.active = state.active.saturating_sub(1);
            state.finished.push_back(job_id);
            return Err(ToolError::new(
                "JobSpawnError",
                "JOB_SPAWN_ERROR",
                500,
                format!("could not spawn worker thread: {error}"),
            ));
        }

        self.get(&job_id)
    }

    /// Snapshot of one job, or a structured not-found error.
    pub fn get(&self, job_id: &str) -> Result<Value, ToolError> {
        let state = lock_state(&self.inner);
        state
            .jobs
            .get(job_id)
            .map(record_snapshot)
            .ok_or_else(|| ToolError::not_found(format!("Job {job_id:?} not found")))
    }

    /// Request cancellation and return the resulting snapshot.
    pub fn cancel(&self, job_id: &str) -> Result<Value, ToolError> {
        let mut state = lock_state(&self.inner);
        let Some(record) = state.jobs.get_mut(job_id) else {
            return Err(ToolError::not_found(format!("Job {job_id:?} not found")));
        };
        if !is_terminal(record.status) {
            record
                .cancel
                .cancel_with_reason("Cancelled by MCP client request");
            record.status = JobStatus::Cancelled;
            record.updated_at = now_iso();
        }
        Ok(record_snapshot(record))
    }

    /// Bounded-tracker statistics for `system_health`.
    pub fn stats(&self) -> Value {
        let state = lock_state(&self.inner);
        let mut status_counts = serde_json::Map::new();
        for status in JobStatus::ALL {
            status_counts.insert(status.as_str().to_owned(), json!(0_u64));
        }
        for record in state.jobs.values() {
            let key = record.status.as_str();
            let current = status_counts.get(key).and_then(Value::as_u64).unwrap_or(0);
            status_counts.insert(key.to_owned(), json!(current + 1));
        }
        json!({
            "active": state.active,
            "retained": state.jobs.len(),
            "max_active": self.max_active,
            "max_retained": self.max_retained,
            "status_counts": status_counts,
        })
    }
}

impl Default for JobTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Execute one job on its worker thread, recording the terminal state.
fn run_job<F>(inner: &Arc<Mutex<TrackerState>>, job_id: &str, token: CancellationToken, work: F)
where
    F: FnOnce(CancellationToken) -> Result<Value, ToolError>,
{
    {
        let mut state = lock_state(inner);
        if let Some(record) = state.jobs.get_mut(job_id) {
            if token.is_cancelled() {
                record.status = JobStatus::Cancelled;
                record.progress = 0.0;
                record.updated_at = now_iso();
                state.active = state.active.saturating_sub(1);
                state.finished.push_back(job_id.to_owned());
                return;
            }
            record.status = JobStatus::Running;
            record.progress = 0.5;
            record.updated_at = now_iso();
        }
    }

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(token.clone())));
    let (status, result, error) = match outcome {
        Ok(Ok(value)) => (JobStatus::Completed, Some(value), None),
        Ok(Err(tool_error)) => (JobStatus::Failed, None, Some(tool_error.to_json())),
        Err(_) => (
            JobStatus::Failed,
            None,
            Some(json!({
                "error_type": "Panic",
                "error_code": "JOB_PANIC",
                "http_status": 500,
                "detail": "job worker panicked",
                "details": {},
            })),
        ),
    };

    let mut state = lock_state(inner);
    if let Some(record) = state.jobs.get_mut(job_id) {
        record.status = if token.is_cancelled() {
            JobStatus::Cancelled
        } else {
            status
        };
        record.progress = 1.0;
        if !token.is_cancelled() {
            record.result = result;
            record.error = error;
        }
        record.updated_at = now_iso();
    }
    state.active = state.active.saturating_sub(1);
    state.finished.push_back(job_id.to_owned());
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn wait_terminal(tracker: &JobTracker, job_id: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snapshot = tracker.get(job_id).unwrap();
            let status = snapshot["status"].as_str().unwrap();
            if matches!(status, "COMPLETED" | "FAILED" | "CANCELLED") {
                return snapshot;
            }
            assert!(Instant::now() < deadline, "job did not finish: {snapshot}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn completed_job_exposes_its_result() {
        let tracker = JobTracker::new();
        let submitted = tracker
            .submit("unit", |_token| Ok(json!({"answer": 42})))
            .unwrap();
        let job_id = submitted["job_id"].as_str().unwrap().to_owned();
        let finished = wait_terminal(&tracker, &job_id);
        assert_eq!(finished["status"], json!("COMPLETED"));
        assert_eq!(finished["result"], json!({"answer": 42}));
        assert_eq!(finished["progress"], json!(1.0));
    }

    #[test]
    fn failed_job_records_a_structured_error() {
        let tracker = JobTracker::new();
        let submitted = tracker
            .submit("unit", |_token| Err(ToolError::validation("bad input")))
            .unwrap();
        let job_id = submitted["job_id"].as_str().unwrap().to_owned();
        let finished = wait_terminal(&tracker, &job_id);
        assert_eq!(finished["status"], json!("FAILED"));
        assert_eq!(finished["error"]["error_code"], json!("VALIDATION_ERROR"));
    }

    #[test]
    fn active_jobs_are_bounded() {
        let tracker = JobTracker::with_limits(1, 8);
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let submitted = tracker
            .submit("blocking", move |_token| {
                let _ = hold.recv();
                Ok(json!({"released": true}))
            })
            .unwrap();
        let error = tracker
            .submit("second", |_token| Ok(json!({})))
            .unwrap_err();
        assert_eq!(error.error_code, "JOB_CAPACITY_EXCEEDED");
        release.send(()).unwrap();
        let job_id = submitted["job_id"].as_str().unwrap().to_owned();
        assert_eq!(
            wait_terminal(&tracker, &job_id)["status"],
            json!("COMPLETED")
        );
    }

    #[test]
    fn retained_jobs_are_evicted_oldest_first() {
        let tracker = JobTracker::with_limits(4, 2);
        let mut ids = Vec::new();
        for _ in 0..3 {
            let submitted = tracker.submit("unit", |_token| Ok(json!(1))).unwrap();
            let id = submitted["job_id"].as_str().unwrap().to_owned();
            assert_eq!(wait_terminal(&tracker, &id)["status"], json!("COMPLETED"));
            ids.push(id);
        }
        assert!(tracker.get(&ids[0]).is_err());
        assert!(tracker.get(&ids[1]).is_ok());
        assert!(tracker.get(&ids[2]).is_ok());
        assert_eq!(tracker.stats()["retained"], json!(2));
    }

    #[test]
    fn cancel_marks_the_job_cancelled() {
        let tracker = JobTracker::new();
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let submitted = tracker
            .submit("blocking", move |token| {
                let _ = hold.recv();
                if token.is_cancelled() {
                    return Err(ToolError::new(
                        "Cancelled",
                        "OPERATION_CANCELLED",
                        409,
                        "cancelled",
                    ));
                }
                Ok(json!({}))
            })
            .unwrap();
        let job_id = submitted["job_id"].as_str().unwrap().to_owned();
        let cancelled = tracker.cancel(&job_id).unwrap();
        assert_eq!(cancelled["status"], json!("CANCELLED"));
        release.send(()).unwrap();
        assert_eq!(
            wait_terminal(&tracker, &job_id)["status"],
            json!("CANCELLED")
        );
    }

    #[test]
    fn unknown_jobs_are_not_found() {
        let tracker = JobTracker::new();
        assert_eq!(tracker.get("missing").unwrap_err().error_code, "NOT_FOUND");
        assert_eq!(
            tracker.cancel("missing").unwrap_err().error_code,
            "NOT_FOUND"
        );
    }
}
