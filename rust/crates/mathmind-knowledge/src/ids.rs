//! Identifier generation without an external UUID dependency.
//!
//! Identifiers keep the Python wire shape (`ki_` plus 16 hex characters) but
//! are derived from process id, wall-clock nanoseconds, and a process-local
//! counter hashed with SHA-256. That is unique within a process by
//! construction (the counter) and practically unique across processes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// Monotonic per-process counter mixed into every identifier.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Return `chars` lowercase hex characters of process-unique entropy.
fn entropy_hex(chars: usize) -> String {
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let mut hasher = Sha256::new();
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(nanos.to_le_bytes());
    hasher.update(counter.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex.truncate(chars);
    hex
}

/// Generate an identifier with the Python-compatible `prefix_hex16` shape.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", entropy_hex(16))
}

/// Identifier of this process incarnation, used for job ownership.
pub fn process_instance_id() -> String {
    format!("{}-{}", std::process::id(), entropy_hex(8))
}
