//! Known-malware-IP matcher, slice 1 (plan
//! `docs/superpowers/plans/2026-12-19-threat-ip-matcher-slice1.md`).
//!
//! Opt-in and off by default. Once the user enables it, the bridge fetches a
//! small fixed table of public feeds ([`feeds::FEEDS`]) over the guarded
//! https client, keeps them in an in-memory prefix [`matcher::Matcher`], and
//! checks each NEW connection destination against it. Matches become
//! [`findings`], which only ever go to the one GUI connection that asks and
//! never into the analysis export or diagnostics. Slice 1 only observes: no
//! deny, no notification, no auto-block.

pub mod consent;
pub mod expiry;
pub mod feeds;
pub mod fetch;
pub mod findings;
pub mod matcher;
pub mod parse;
pub mod schedule;
pub mod service;
pub mod store;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod consent_tests;
#[cfg(test)]
mod exclusion_tests;
#[cfg(test)]
mod findings_tests;
#[cfg(test)]
mod followup_tests;
#[cfg(test)]
mod matcher_tests;
#[cfg(test)]
mod parse_tests;
#[cfg(test)]
mod persistence_tests;
#[cfg(test)]
mod service_tests;
