//! Bounded, private source projection for cache-only analysis exports.

mod build;
mod dto;
mod redaction;
mod session;
mod snapshot;
pub use session::{
    encode_artifact_pretty, prepare_reply, ExportRun, ExportSession, ExportSessionGuard, PendingExportReply,
    PreparedExport, WeakExportSession, MAX_ARTIFACT_BYTES,
};

pub use build::{build, ANALYSIS_PROMPT};
pub use redaction::fresh_key;
pub(crate) use redaction::bundle_profile_label;

#[cfg(test)]
mod redaction_tests;

#[cfg(test)]
mod build_tests;

pub use dto::*;
pub use snapshot::{capture, Snapshot};

#[cfg(test)]
mod snapshot_tests;

#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod wire_tests;
