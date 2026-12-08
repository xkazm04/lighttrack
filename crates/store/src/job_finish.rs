//! The finish door's shared validation, so every backend refuses the same writes the same way.

use lighttrack_core::JobStatus;

use crate::{Result, StoreError};

/// Parse the status a worker asked to finish a job into. An unknown literal is an error rather than
/// a stored string: the column is read back by every list/claim query, so a typo'd status would
/// make a job invisible to all of them.
pub fn finish_target(status: &str) -> Result<JobStatus> {
    JobStatus::from_wire(status).ok_or_else(|| {
        StoreError::Other(format!(
            "unknown job status '{status}'; expected {}",
            JobStatus::vocabulary()
        ))
    })
}
