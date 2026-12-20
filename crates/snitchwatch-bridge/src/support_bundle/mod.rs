//! Bridge support data is built from aggregate snapshots.
mod router;
pub mod section;
pub use router::SupportBundleRouter;
pub(crate) mod command_window;
mod sources;
pub use sources::Sources;
