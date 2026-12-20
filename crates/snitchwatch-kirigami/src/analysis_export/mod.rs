//! Immutable cache-summary preview state and explicit, private local saving.
mod save;
mod view;

pub use save::{save_artifact, save_support_bundle, Durability, SaveError, SavedArtifact};
pub use view::ExportView;
