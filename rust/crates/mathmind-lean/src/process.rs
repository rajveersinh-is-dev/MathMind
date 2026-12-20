//! Lean process execution: bounded concurrency, timeout, output cap,
//! process-tree termination and temp-file cleanup.
//!
//! Port of the runtime half of `backend/mathmind/verification/lean_backend.py`.
//! Everything here is safe Rust: on Windows the process tree is terminated with
//! `taskkill /T /F`, on Unix with a `SIGKILL` to the process group.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// Default cap on simultaneous Lean verifications.
pub const DEFAULT_MAX_CONCURRENT_LEAN: usize = 4;
/// Environment variable overriding [`DEFAULT_MAX_CONCURRENT_LEAN`].
pub const MAX_CONCURRENT_LEAN_ENV: &str = "MATHMIND_MAX_CONCURRENT_LEAN";
/// Default cap on captured Lean output bytes.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 262_144;
/// Default memory cap for one Lean process, in MiB.
///
/// Matches the `2048 MB` ceiling of `ResourceBudget::max_memory_mb` and is
/// comfortably above Mathlib's import footprint.
pub const DEFAULT_MAX_MEMORY_MB: u64 = 2048;

/// Flags that force Lean's kernel to check every imported module.
///
/// `-t 0` (`--trust=0`) refuses to trust macros in imported modules and
/// type-checks all imported modules, closing the "trust the olean" gap.
pub const LEAN_KERNEL_TRUST_FLAGS: &[&str] = &["-t", "0"];

const POLL_INTERVAL: Duration = Duration::from_millis(20);
const CANCELLATION_POLL: Duration = Duration::from_millis(50);
const TERMINATION_WAIT: Duration = Duration::from_secs(2);
const DRAINER_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
const TEMP_FILE_CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);
const TEMP_FILE_CLEANUP_INITIAL_DELAY: Duration = Duration::from_millis(20);
const TEMP_FILE_CLEANUP_MAX_DELAY: Duration = Duration::from_millis(250);

/// Errors that abort a verification instead of producing an artifact.
#[derive(Debug)]
pub enum LeanError {
    /// The operation was cancelled through a [`CancellationToken`].
    Cancelled(String),
    /// The Lean workspace could not be prepared.
    Workspace(String),
    /// The verification request was invalid (e.g. timeout out of bounds).
    InvalidRequest(String),
    /// An I/O operation failed.
    Io(std::io::Error),
}

impl fmt::Display for LeanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled(reason) => write!(f, "operation cancelled: {reason}"),
            Self::Workspace(message) => write!(f, "Lean workspace error: {message}"),
            Self::InvalidRequest(message) => {
                write!(f, "invalid Lean verification request: {message}")
            }
            Self::Io(error) => write!(f, "Lean I/O error: {error}"),
        }
    }
}

impl std::error::Error for LeanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for LeanError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<mathmind_core::MathMindError> for LeanError {
    fn from(error: mathmind_core::MathMindError) -> Self {
        Self::InvalidRequest(error.to_string())
    }
}

/// Cooperative cancellation flag shared between a caller and running Lean work.
#[derive(Debug, Clone, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
    reason: Arc<Mutex<Option<String>>>,
}

impl CancellationToken {
    /// Create a fresh token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark the token cancelled, keeping the first reason if one was recorded.
    pub fn cancel_with_reason(&self, reason: impl Into<String>) {
        let mut slot = self
            .reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(reason.into());
        }
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Mark the token cancelled with a default reason.
    pub fn cancel(&self) {
        self.cancel_with_reason("Operation cancelled");
    }

    /// Whether cancellation was requested.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// The recorded cancellation reason, if any.
    #[must_use]
    pub fn reason(&self) -> Option<String> {
        self.reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Return an error when the token is already cancelled.
    pub fn raise_if_cancelled(&self) -> Result<(), LeanError> {
        if self.is_cancelled() {
            let reason = self
                .reason()
                .unwrap_or_else(|| "Operation cancelled".to_owned());
            return Err(LeanError::Cancelled(reason));
        }
        Ok(())
    }
}

/// Counting semaphore with a timed acquire (no external dependency).
#[derive(Debug)]
pub struct Semaphore {
    permits: Mutex<usize>,
    available: Condvar,
}

impl Semaphore {
    /// Create a semaphore with `permits` slots (at least one).
    #[must_use]
    pub fn new(permits: usize) -> Self {
        Self {
            permits: Mutex::new(permits.max(1)),
            available: Condvar::new(),
        }
    }

    /// Try to take a permit, waiting at most `timeout`.
    pub fn acquire_timeout(&self, timeout: Duration) -> bool {
        let mut permits = self
            .permits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let deadline = Instant::now() + timeout;
        loop {
            if *permits > 0 {
                *permits -= 1;
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let waited = self
                .available
                .wait_timeout(permits, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            permits = waited.0;
        }
    }

    /// Return a permit and wake one waiter.
    pub fn release(&self) {
        let mut permits = self
            .permits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *permits += 1;
        self.available.notify_one();
    }
}

/// RAII admission slot: released when dropped, even on early return or panic.
#[derive(Debug)]
pub struct LeanSlot {
    semaphore: Arc<Semaphore>,
}

impl Drop for LeanSlot {
    fn drop(&mut self) {
        self.semaphore.release();
    }
}

type GlobalSemaphore = Mutex<Option<(usize, Arc<Semaphore>)>>;

static GLOBAL_SEMAPHORE: LazyLock<GlobalSemaphore> = LazyLock::new(|| Mutex::new(None));

/// Configured cap on simultaneous Lean verifications.
///
/// Read from [`MAX_CONCURRENT_LEAN_ENV`] (default 4). Invalid values fall back
/// to the default; non-positive values clamp to 1.
#[must_use]
pub fn max_concurrent_lean_runs() -> usize {
    match std::env::var(MAX_CONCURRENT_LEAN_ENV) {
        Ok(raw) => parse_max_concurrent(&raw),
        Err(_) => DEFAULT_MAX_CONCURRENT_LEAN,
    }
}

fn parse_max_concurrent(raw: &str) -> usize {
    let raw = raw.trim();
    if raw.is_empty() {
        return DEFAULT_MAX_CONCURRENT_LEAN;
    }
    raw.parse::<i64>()
        .map_or(DEFAULT_MAX_CONCURRENT_LEAN, |value| {
            usize::try_from(value.max(1)).unwrap_or(DEFAULT_MAX_CONCURRENT_LEAN)
        })
}

fn global_semaphore() -> Arc<Semaphore> {
    let limit = max_concurrent_lean_runs();
    let mut guard = GLOBAL_SEMAPHORE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match guard.as_ref() {
        Some((current, semaphore)) if *current == limit => Arc::clone(semaphore),
        _ => {
            let semaphore = Arc::new(Semaphore::new(limit));
            *guard = Some((limit, Arc::clone(&semaphore)));
            semaphore
        }
    }
}

/// Acquire a Lean admission slot, polling for cancellation every 50 ms.
pub fn acquire_lean_slot(cancellation: Option<&CancellationToken>) -> Result<LeanSlot, LeanError> {
    let semaphore = global_semaphore();
    loop {
        if semaphore.acquire_timeout(CANCELLATION_POLL) {
            break;
        }
        if let Some(token) = cancellation {
            token.raise_if_cancelled()?;
        }
    }
    if let Some(token) = cancellation {
        if token.is_cancelled() {
            semaphore.release();
            token.raise_if_cancelled()?;
        }
    }
    Ok(LeanSlot { semaphore })
}

/// Captured result of one Lean invocation.
#[derive(Debug, Clone)]
pub struct LeanRunOutput {
    /// Process exit code (124 on timeout, 127 when Lean could not be spawned).
    pub exit_code: i32,
    /// Captured standard output (capped).
    pub stdout: String,
    /// Captured standard error (capped, with audit diagnostics appended).
    pub stderr: String,
    /// Whether the run was stopped because of the timeout.
    pub timed_out: bool,
    /// Whether the run was stopped because the output cap was exceeded.
    pub output_exceeded: bool,
}

impl LeanRunOutput {
    /// A synthetic failure result, used when a run cannot even start.
    #[must_use]
    pub fn failure(message: impl Into<String>) -> Self {
        Self {
            exit_code: 127,
            stdout: String::new(),
            stderr: message.into(),
            timed_out: false,
            output_exceeded: false,
        }
    }
}

#[derive(Debug)]
struct OutputBudget {
    remaining: AtomicUsize,
    exceeded: AtomicBool,
}

/// Longest prefix of `bytes` that is at most `max` bytes and ends on a UTF-8
/// character boundary.
///
/// Used before `from_utf8_lossy`: truncating the converted `String` (or byte
/// slicing it) panics when the cap lands inside a multi-byte character, which
/// Lean output (∀, →, the submitted Unicode source) makes routine (W22-L-04).
fn utf8_prefix(bytes: &[u8], max: usize) -> &[u8] {
    let mut end = max.min(bytes.len());
    while end > 0 && end < bytes.len() && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    &bytes[..end]
}

fn reserve(budget: &AtomicUsize, wanted: usize) -> usize {
    let mut current = budget.load(Ordering::Relaxed);
    loop {
        if current == 0 {
            return 0;
        }
        let take = wanted.min(current);
        match budget.compare_exchange_weak(
            current,
            current - take,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return take,
            Err(actual) => current = actual,
        }
    }
}

fn spawn_drainer<R: Read + Send + 'static>(
    mut reader: R,
    budget: Arc<OutputBudget>,
    done: mpsc::Sender<()>,
) -> (thread::JoinHandle<()>, Arc<Mutex<Vec<u8>>>) {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&buffer);
    let handle = thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let taken = reserve(&budget.remaining, n);
                    if taken < n {
                        budget.exceeded.store(true, Ordering::SeqCst);
                    }
                    if taken > 0 {
                        sink.lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .extend_from_slice(&chunk[..taken]);
                    }
                }
            }
        }
        let _ = done.send(());
    });
    (handle, buffer)
}

/// Terminate a Lean process tree (Job-Object equivalent without unsafe code).
fn terminate_process_tree(child: &mut Child) {
    let pid = child.id().to_string();
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid, "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-9", &format!("-{pid}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();

    let deadline = Instant::now() + TERMINATION_WAIT;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

fn prepend_executable_dir(command: &mut Command, executable: &str) {
    let Some(dir) = Path::new(executable).parent() else {
        return;
    };
    if dir.as_os_str().is_empty() {
        return;
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let mut paths: Vec<PathBuf> = vec![dir.to_path_buf()];
    paths.extend(std::env::split_paths(&current));
    if let Ok(joined) = std::env::join_paths(paths) {
        command.env("PATH", joined);
    }
}

/// Apply the platform-specific address-space backstop to `command`.
///
/// Lean's native `-M <mb>` flag is passed on every platform and respects the
/// runtime's virtual-address reservations (worker thread stacks, mimalloc
/// arenas, and mmap-backed `.olean` files). Applying `ulimit -v` to Lean on
/// Linux causes `pthread_create` to fail with `Resource temporarily
/// unavailable`, so `limited_command` leaves `command` unchanged and relies on
/// `-M`. [`unix_memory_limited_command`] remains exported for callers that want
/// an explicit POSIX `ulimit -v` wrapper around other commands.
fn limited_command(command: &[String], max_memory_mb: Option<u64>) -> Vec<String> {
    let _ = max_memory_mb;
    command.to_vec()
}

/// Wrap the Lean process in `command` so a POSIX shell applies `ulimit -v`.
///
/// `ulimit -v` is a shell builtin and the workspace forbids `unsafe`, so the
/// only safe way to set the child's address-space limit is to let `sh` set it
/// and then `exec` the real command. The limit is given in KiB, the unit of
/// POSIX `ulimit -v`. Lean's own `-M` flag stays authoritative; this wrapper is
/// a coarse hard backstop against runaway address-space growth. The
/// `2>/dev/null` keeps shells that do not support `-v` from aborting the run.
///
/// When the command is a Lake invocation (`lake env lean ...`), only the Lean
/// suffix is wrapped: Lake is a GHC program that reserves a very large virtual
/// address space up front and must not run under the limit itself.
#[must_use]
pub fn unix_memory_limited_command(command: &[String], max_memory_mb: u64) -> Vec<String> {
    if command.is_empty() {
        return Vec::new();
    }
    let split = command
        .iter()
        .position(|argument| is_lean_executable(argument))
        .unwrap_or(0);
    let (prefix, target) = command.split_at(split);
    let kilobytes = max_memory_mb.max(1).saturating_mul(1024);
    let mut wrapped: Vec<String> = prefix.to_vec();
    wrapped.extend([
        "sh".to_owned(),
        "-c".to_owned(),
        format!("ulimit -v {kilobytes} 2>/dev/null; exec \"$@\""),
        "sh".to_owned(),
    ]);
    wrapped.extend(target.iter().cloned());
    wrapped
}

/// Whether `argument` names the `lean` executable (bare or a path with an
/// optional Windows extension).
fn is_lean_executable(argument: &str) -> bool {
    Path::new(argument)
        .file_stem()
        .is_some_and(|stem| stem == "lean")
}

/// Run a Lean command with a timeout, output cap, process-tree kill and
/// cancellation.
///
/// Cancellation returns [`LeanError::Cancelled`]; a timeout or output-cap hit
/// is reported in the returned [`LeanRunOutput`] so the audit can still report
/// an artifact, matching the Python backend.
pub fn run_lean_process(
    command: &[String],
    cwd: &Path,
    timeout: Duration,
    max_output_bytes: usize,
    cancellation: Option<&CancellationToken>,
) -> Result<LeanRunOutput, LeanError> {
    run_lean_process_with_memory_limit(command, cwd, timeout, max_output_bytes, None, cancellation)
}

/// Run a Lean command with an optional hard address-space cap.
///
/// `max_memory_mb` is the Unix `ulimit -v` backstop applied by
/// [`unix_memory_limited_command`]; Lean's own `-M` flag (built into the
/// command by [`LeanToolchain::command_for_with_memory`]) remains the
/// authoritative allocator cap. On non-Unix platforms the parameter is
/// accepted but no extra wrapper is applied.
///
/// Cancellation returns [`LeanError::Cancelled`]; a timeout or output-cap hit
/// is reported in the returned [`LeanRunOutput`] so the audit can still report
/// an artifact, matching the Python backend.
pub fn run_lean_process_with_memory_limit(
    command: &[String],
    cwd: &Path,
    timeout: Duration,
    max_output_bytes: usize,
    max_memory_mb: Option<u64>,
    cancellation: Option<&CancellationToken>,
) -> Result<LeanRunOutput, LeanError> {
    if let Some(token) = cancellation {
        token.raise_if_cancelled()?;
    }
    if command.is_empty() {
        return Ok(LeanRunOutput::failure("Empty Lean command."));
    }
    // W22-L-02: resolve a relative cwd against the caller's directory here,
    // once. Relative paths inside the command (in particular the source file)
    // then resolve against a stable absolute root instead of depending on how
    // the child interprets its own working directory.
    let cwd = std::path::absolute(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let launch = limited_command(command, max_memory_mb);
    let Some(executable) = launch.first() else {
        return Ok(LeanRunOutput::failure("Empty Lean command."));
    };
    let mut cmd = Command::new(executable);
    cmd.args(&launch[1..])
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // When the command is wrapped in `sh`, the directory of the real Lean or
    // Lake executable must still be on the child's PATH.
    if let Some(inner) = command.first() {
        prepend_executable_dir(&mut cmd, inner);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Ok(LeanRunOutput::failure(format!(
                "Failed to execute Lean 4 verifier: {error}"
            )));
        }
    };

    let budget = Arc::new(OutputBudget {
        remaining: AtomicUsize::new(max_output_bytes),
        exceeded: AtomicBool::new(false),
    });
    let (done_tx, done_rx) = mpsc::channel();
    let mut drainers = Vec::new();
    let mut buffers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        let (handle, buffer) = spawn_drainer(stdout, Arc::clone(&budget), done_tx.clone());
        drainers.push(handle);
        buffers.push(buffer);
    }
    if let Some(stderr) = child.stderr.take() {
        let (handle, buffer) = spawn_drainer(stderr, Arc::clone(&budget), done_tx.clone());
        drainers.push(handle);
        buffers.push(buffer);
    }
    drop(done_tx);

    let started = Instant::now();
    let mut timed_out = false;
    let mut output_exceeded = false;
    let mut cancelled = false;
    let mut status = None;
    loop {
        match child.try_wait() {
            Ok(Some(exit)) => {
                status = Some(exit);
                break;
            }
            Ok(None) => {}
            Err(_) => break,
        }
        if budget.exceeded.load(Ordering::SeqCst) {
            output_exceeded = true;
            terminate_process_tree(&mut child);
            break;
        }
        if started.elapsed() > timeout {
            timed_out = true;
            terminate_process_tree(&mut child);
            break;
        }
        if cancellation.is_some_and(CancellationToken::is_cancelled) {
            cancelled = true;
            terminate_process_tree(&mut child);
            break;
        }
        thread::sleep(POLL_INTERVAL);
    }

    if status.is_none() {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match child.try_wait() {
                Ok(Some(exit)) => {
                    status = Some(exit);
                    break;
                }
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => break,
            }
        }
    }

    // Join drainers, but never block forever on a pipe a surviving grandchild
    // could keep open: after the timeout the threads are detached.
    let join_deadline = Instant::now() + DRAINER_JOIN_TIMEOUT;
    let mut completed = 0;
    while completed < drainers.len() {
        let now = Instant::now();
        if now >= join_deadline {
            break;
        }
        if done_rx.recv_timeout(join_deadline - now).is_err() {
            break;
        }
        completed += 1;
    }
    for handle in drainers {
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
    output_exceeded |= budget.exceeded.load(Ordering::SeqCst);

    let stdout_bytes = buffers
        .first()
        .map(|buffer| {
            buffer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        })
        .unwrap_or_default();
    let stderr_bytes = buffers
        .get(1)
        .map(|buffer| {
            buffer
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        })
        .unwrap_or_default();

    if cancelled {
        let reason = cancellation
            .and_then(CancellationToken::reason)
            .unwrap_or_else(|| "Operation cancelled".to_owned());
        return Err(LeanError::Cancelled(reason));
    }

    let mut stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let mut stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
    let total = stdout_bytes.len() + stderr_bytes.len();
    if output_exceeded || total > max_output_bytes {
        // Truncate the raw byte buffers on a UTF-8 boundary *before* the lossy
        // conversion; `String::truncate` and byte slicing both panic when the
        // cap lands inside a multi-byte character.
        stdout = String::from_utf8_lossy(utf8_prefix(&stdout_bytes, max_output_bytes)).into_owned();
        stderr = format!(
            "{}\nLean output exceeded {max_output_bytes} bytes.",
            String::from_utf8_lossy(utf8_prefix(&stderr_bytes, max_output_bytes))
        );
        return Ok(LeanRunOutput {
            exit_code: 1,
            stdout,
            stderr,
            timed_out,
            output_exceeded: true,
        });
    }
    if timed_out {
        return Ok(LeanRunOutput {
            exit_code: 124,
            stdout,
            stderr: format!(
                "{stderr}\nLean 4 verification timed out after {}s.",
                timeout.as_secs_f64()
            ),
            timed_out: true,
            output_exceeded: false,
        });
    }
    Ok(LeanRunOutput {
        exit_code: status.and_then(|s| s.code()).unwrap_or(1),
        stdout,
        stderr,
        timed_out: false,
        output_exceeded: false,
    })
}

/// Delete per-run Lean temp files, retrying past Windows sharing violations.
///
/// After the process tree is killed, Lean children can keep `.lean` handles
/// open briefly; each file is retried with bounded exponential backoff until it
/// is gone or the 10 s deadline expires (then a warning is logged).
pub fn remove_temporary_files(paths: &[PathBuf]) {
    for path in paths {
        let deadline = Instant::now() + TEMP_FILE_CLEANUP_TIMEOUT;
        let mut delay = TEMP_FILE_CLEANUP_INITIAL_DELAY;
        loop {
            match std::fs::remove_file(path) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                Err(error) => {
                    if Instant::now() >= deadline {
                        eprintln!(
                            "warning: could not remove temporary Lean file {} within {}s: {error}",
                            path.display(),
                            TEMP_FILE_CLEANUP_TIMEOUT.as_secs()
                        );
                        break;
                    }
                    thread::sleep(delay);
                    delay = (delay * 2).min(TEMP_FILE_CLEANUP_MAX_DELAY);
                }
            }
        }
    }
}

/// Resolve an executable by explicit path or by scanning `PATH`.
#[must_use]
pub fn resolve_executable(name: &str, explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Some(path.to_path_buf());
        }
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for candidate in executable_candidates(name) {
            let full = dir.join(candidate);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

#[cfg(windows)]
fn executable_candidates(name: &str) -> Vec<String> {
    vec![
        format!("{name}.exe"),
        format!("{name}.cmd"),
        format!("{name}.bat"),
        name.to_owned(),
    ]
}

#[cfg(not(windows))]
fn executable_candidates(name: &str) -> Vec<String> {
    vec![name.to_owned()]
}

/// Resolved Lean and Lake executables.
#[derive(Debug, Clone, Default)]
pub struct LeanToolchain {
    /// Path to the `lean` executable, when found.
    pub lean: Option<PathBuf>,
    /// Path to the `lake` executable, when found.
    pub lake: Option<PathBuf>,
}

impl LeanToolchain {
    /// Resolve both executables, preferring explicit paths over `PATH`.
    #[must_use]
    pub fn resolve(lean_explicit: Option<&Path>, lake_explicit: Option<&Path>) -> Self {
        Self {
            lean: resolve_executable("lean", lean_explicit),
            lake: resolve_executable("lake", lake_explicit),
        }
    }

    /// Whether at least one executable is available.
    #[must_use]
    pub fn is_available(&self) -> bool {
        self.lean.is_some() || self.lake.is_some()
    }

    /// Build the Lean command for `source`, using `lake env lean` when the
    /// workspace is a Lake project.
    ///
    /// The kernel trust flags ([`LEAN_KERNEL_TRUST_FLAGS`]) and the default
    /// memory cap ([`DEFAULT_MAX_MEMORY_MB`]) are always passed before the
    /// source file. A relative `source` is joined onto `workspace` first
    /// (W22-L-02): [`run_lean_process`] runs the child with `workspace` as cwd,
    /// so passing the path through verbatim would resolve it a second time and
    /// look for `<workspace>/<workspace>/...`.
    #[must_use]
    pub fn command_for(&self, workspace: &Path, source: &Path) -> Option<Vec<String>> {
        self.command_for_with_memory(workspace, source, DEFAULT_MAX_MEMORY_MB)
    }

    /// Like [`Self::command_for`], with an explicit Lean memory cap in MiB.
    ///
    /// `max_memory_mb` is passed as Lean's native `-M` flag (verified against
    /// `lean --help`: `-M, --memory=num maximum amount of memory that should be
    /// used by Lean (in megabytes)`). Values below 1 are clamped to 1.
    #[must_use]
    pub fn command_for_with_memory(
        &self,
        workspace: &Path,
        source: &Path,
        max_memory_mb: u64,
    ) -> Option<Vec<String>> {
        let source = if source.is_absolute() {
            source.to_path_buf()
        } else {
            workspace.join(source)
        };
        let mut command: Vec<String> = if let Some(lake) = &self.lake {
            if workspace.join("lakefile.toml").is_file()
                || workspace.join("lakefile.lean").is_file()
            {
                vec![
                    lake.display().to_string(),
                    "env".to_owned(),
                    "lean".to_owned(),
                ]
            } else {
                vec![self.lean.as_ref()?.display().to_string()]
            }
        } else {
            vec![self.lean.as_ref()?.display().to_string()]
        };
        command.extend(
            LEAN_KERNEL_TRUST_FLAGS
                .iter()
                .map(|flag| (*flag).to_owned()),
        );
        command.push("-M".to_owned());
        command.push(max_memory_mb.max(1).to_string());
        command.push(source.display().to_string());
        Some(command)
    }
}

/// Default output cap in bytes.
#[must_use]
pub fn default_max_output_bytes() -> usize {
    DEFAULT_MAX_OUTPUT_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn parses_concurrency_limit() {
        assert_eq!(parse_max_concurrent("3"), 3);
        assert_eq!(parse_max_concurrent(" 8 "), 8);
        assert_eq!(parse_max_concurrent("0"), 1);
        assert_eq!(parse_max_concurrent("-2"), 1);
        assert_eq!(parse_max_concurrent("abc"), DEFAULT_MAX_CONCURRENT_LEAN);
        assert_eq!(parse_max_concurrent(""), DEFAULT_MAX_CONCURRENT_LEAN);
    }

    #[test]
    fn semaphore_bounds_concurrency() {
        let semaphore = Arc::new(Semaphore::new(2));
        let active = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..6 {
            let semaphore = Arc::clone(&semaphore);
            let active = Arc::clone(&active);
            let peak = Arc::clone(&peak);
            handles.push(thread::spawn(move || {
                assert!(semaphore.acquire_timeout(Duration::from_secs(10)));
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(15));
                active.fetch_sub(1, Ordering::SeqCst);
                semaphore.release();
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert!(peak.load(Ordering::SeqCst) <= 2);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn semaphore_acquire_timeout_fails_when_exhausted() {
        let semaphore = Semaphore::new(1);
        assert!(semaphore.acquire_timeout(Duration::from_millis(10)));
        let started = Instant::now();
        assert!(!semaphore.acquire_timeout(Duration::from_millis(50)));
        assert!(started.elapsed() >= Duration::from_millis(40));
        semaphore.release();
        assert!(semaphore.acquire_timeout(Duration::from_millis(10)));
    }

    #[test]
    fn slot_releases_permit_on_drop() {
        let semaphore = Arc::new(Semaphore::new(1));
        assert!(semaphore.acquire_timeout(Duration::from_millis(10)));
        let slot = LeanSlot {
            semaphore: Arc::clone(&semaphore),
        };
        assert!(!semaphore.acquire_timeout(Duration::from_millis(10)));
        drop(slot);
        assert!(semaphore.acquire_timeout(Duration::from_millis(10)));
    }

    #[cfg(windows)]
    fn shell_command(script: &str) -> Vec<String> {
        vec!["cmd".to_owned(), "/C".to_owned(), script.to_owned()]
    }

    #[cfg(not(windows))]
    fn shell_command(script: &str) -> Vec<String> {
        vec!["sh".to_owned(), "-c".to_owned(), script.to_owned()]
    }

    #[test]
    fn runs_process_and_captures_output() {
        let command = shell_command("echo hello-lean");
        let cwd = std::env::temp_dir();
        let out = run_lean_process(
            &command,
            &cwd,
            Duration::from_secs(30),
            DEFAULT_MAX_OUTPUT_BYTES,
            None,
        )
        .unwrap();
        assert_eq!(out.exit_code, 0);
        assert!(out.stdout.contains("hello-lean"), "{:?}", out);
        assert!(!out.timed_out);
        assert!(!out.output_exceeded);
    }

    #[test]
    fn enforces_output_cap() {
        #[cfg(windows)]
        let command = shell_command("dir /B C:\\Windows\\System32");
        #[cfg(not(windows))]
        let command = shell_command("ls /usr/bin");
        let cwd = std::env::temp_dir();
        let out = run_lean_process(&command, &cwd, Duration::from_secs(30), 32, None).unwrap();
        assert!(out.output_exceeded, "{:?}", out);
        assert_eq!(out.exit_code, 1);
        assert!(out.stderr.contains("exceeded"));
        assert!(out.stdout.len() <= 32);
    }

    #[test]
    fn enforces_timeout_and_kills_tree() {
        #[cfg(windows)]
        let command = shell_command("ping -n 20 127.0.0.1");
        #[cfg(not(windows))]
        let command = shell_command("sleep 20");
        let cwd = std::env::temp_dir();
        let started = Instant::now();
        let out = run_lean_process(
            &command,
            &cwd,
            Duration::from_millis(300),
            DEFAULT_MAX_OUTPUT_BYTES,
            None,
        )
        .unwrap();
        assert!(out.timed_out, "{:?}", out);
        assert_eq!(out.exit_code, 124);
        assert!(out.stderr.contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn cancellation_stops_run() {
        #[cfg(windows)]
        let command = shell_command("ping -n 20 127.0.0.1");
        #[cfg(not(windows))]
        let command = shell_command("sleep 20");
        let token = CancellationToken::new();
        let clone = token.clone();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            clone.cancel_with_reason("test cancellation");
        });
        let out = run_lean_process(
            &command,
            &std::env::temp_dir(),
            Duration::from_secs(30),
            DEFAULT_MAX_OUTPUT_BYTES,
            Some(&token),
        );
        canceller.join().unwrap();
        match out {
            Err(LeanError::Cancelled(reason)) => assert_eq!(reason, "test cancellation"),
            other => panic!("expected cancellation, got {other:?}"),
        }
        assert!(token.is_cancelled());
    }

    #[test]
    fn removes_temp_files_with_retries() {
        let path =
            std::env::temp_dir().join(format!("mathmind_lean_cleanup_{}.lean", std::process::id()));
        std::fs::write(&path, "theorem t : True := trivial\n").unwrap();
        remove_temporary_files(std::slice::from_ref(&path));
        assert!(!path.exists());
        // Missing files are not an error.
        remove_temporary_files(std::slice::from_ref(&path));
    }

    #[test]
    fn command_for_forces_kernel_trust_checking() {
        let dir = std::env::temp_dir().join(format!(
            "mathmind_lean_cmd_{}_{}",
            std::process::id(),
            crate::token::random_token()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lakefile.toml"), "").unwrap();
        let toolchain = LeanToolchain {
            lean: Some(PathBuf::from("lean")),
            lake: Some(PathBuf::from("lake")),
        };
        let command = toolchain
            .command_for(&dir, Path::new("audit.lean"))
            .unwrap();
        assert_eq!(command[0], "lake");
        assert_eq!(command[1], "env");
        assert_eq!(command[2], "lean");
        assert_eq!(command[3], "-t");
        assert_eq!(command[4], "0");
        assert_eq!(command[5], "-M");
        assert_eq!(command[6], DEFAULT_MAX_MEMORY_MB.to_string());
        // A relative source is joined onto the workspace (W22-L-02).
        assert_eq!(
            Path::new(command.last().unwrap().as_str()),
            dir.join("audit.lean")
        );
        std::fs::remove_dir_all(&dir).ok();

        // Without a Lake project the plain lean executable is used, still with
        // the kernel trust flags and the default memory cap.
        let bare = LeanToolchain {
            lean: Some(PathBuf::from("lean")),
            lake: None,
        };
        let command = bare
            .command_for(Path::new("no_such_workspace"), Path::new("audit.lean"))
            .unwrap();
        assert_eq!(command[..5].join(" "), "lean -t 0 -M 2048");
        assert_eq!(
            Path::new(command[5].as_str()),
            Path::new("no_such_workspace").join("audit.lean")
        );

        // An explicit memory cap replaces the default.
        let capped = bare
            .command_for_with_memory(Path::new("no_such_workspace"), Path::new("audit.lean"), 512)
            .unwrap();
        assert!(capped.windows(2).any(|pair| pair == ["-M", "512"]));

        // An absolute source is passed through untouched.
        let absolute = dir.join("absolute.lean");
        let command = bare
            .command_for(Path::new("no_such_workspace"), &absolute)
            .unwrap();
        assert_eq!(Path::new(command.last().unwrap().as_str()), absolute);
    }

    #[test]
    fn unix_memory_wrapper_sets_ulimit_and_execs_the_command() {
        let command = vec![
            "/opt/lean/bin/lean".to_owned(),
            "-t".to_owned(),
            "0".to_owned(),
            "audit.lean".to_owned(),
        ];
        let wrapped = unix_memory_limited_command(&command, 2048);
        assert_eq!(wrapped[0], "sh");
        assert_eq!(wrapped[1], "-c");
        assert_eq!(wrapped[2], "ulimit -v 2097152 2>/dev/null; exec \"$@\"");
        assert_eq!(wrapped[3], "sh");
        assert_eq!(&wrapped[4..], command.as_slice());

        // A zero cap still produces a syntactically valid wrapper (1 MiB).
        let minimal = unix_memory_limited_command(&command, 0);
        assert!(minimal[2].contains("ulimit -v 1024"));

        // `lake env lean ...`: Lake stays outside the limit, Lean is wrapped.
        let lake_command = vec![
            "/opt/lean/bin/lake".to_owned(),
            "env".to_owned(),
            "lean".to_owned(),
            "-t".to_owned(),
            "0".to_owned(),
            "audit.lean".to_owned(),
        ];
        let wrapped = unix_memory_limited_command(&lake_command, 2048);
        assert_eq!(&wrapped[..2], ["/opt/lean/bin/lake", "env"]);
        assert_eq!(wrapped[2], "sh");
        assert_eq!(wrapped[3], "-c");
        assert!(wrapped[4].contains("ulimit -v 2097152"));
        assert_eq!(wrapped[5], "sh");
        assert_eq!(&wrapped[6..], ["lean", "-t", "0", "audit.lean"]);

        // An empty command cannot be wrapped.
        assert!(unix_memory_limited_command(&[], 512).is_empty());
    }

    #[test]
    fn runs_process_with_memory_limit() {
        let command = shell_command("echo memory-limited");
        let out = run_lean_process_with_memory_limit(
            &command,
            &std::env::temp_dir(),
            Duration::from_secs(30),
            DEFAULT_MAX_OUTPUT_BYTES,
            Some(512),
            None,
        )
        .unwrap();
        assert_eq!(out.exit_code, 0, "{out:?}");
        assert!(out.stdout.contains("memory-limited"), "{out:?}");
        assert!(!out.timed_out);
        assert!(!out.output_exceeded);
    }

    #[test]
    fn utf8_prefix_never_splits_a_character() {
        let text = "∀x → «é»";
        let bytes = text.as_bytes();
        for max in 0..=bytes.len() + 2 {
            let prefix = utf8_prefix(bytes, max);
            assert!(prefix.len() <= max.min(bytes.len()));
            let decoded = std::str::from_utf8(prefix).expect("prefix must stay valid UTF-8");
            assert!(
                text.starts_with(decoded),
                "{decoded:?} is not a prefix of {text:?}"
            );
        }
        assert_eq!(utf8_prefix(bytes, bytes.len() + 10), bytes);
    }

    #[test]
    fn relative_cwd_is_resolved_before_spawning() {
        #[cfg(windows)]
        let command = shell_command("cd");
        #[cfg(not(windows))]
        let command = shell_command("pwd");
        let out = run_lean_process(
            &command,
            Path::new("."),
            Duration::from_secs(30),
            DEFAULT_MAX_OUTPUT_BYTES,
            None,
        )
        .unwrap();
        assert_eq!(out.exit_code, 0, "{out:?}");
        let printed = out.stdout.trim();
        assert!(
            Path::new(printed).is_absolute(),
            "child printed a non-absolute cwd: {printed:?}"
        );
    }

    #[test]
    fn resolves_executables_from_path_and_explicit() {
        #[cfg(windows)]
        let shell = "cmd";
        #[cfg(not(windows))]
        let shell = "sh";
        assert!(resolve_executable(shell, None).is_some());
        assert!(resolve_executable("definitely-not-an-executable-xyz", None).is_none());
        let current = std::env::current_exe().unwrap();
        assert!(resolve_executable("ignored", Some(&current)).is_some());
        assert!(resolve_executable("ignored", Some(Path::new("no/such/file"))).is_none());
    }
}
