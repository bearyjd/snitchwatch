//! Pure, local preparation of explicit IP research browser actions.
//!
//! This module never resolves a name, performs a request, or launches a browser.
//! A caller must obtain per-provider consent and preview the exact prepared URL
//! on every launch. Existing pending-dialog `rdap_enabled` is independent.

pub mod providers;
pub mod target;
pub mod url_builder;
