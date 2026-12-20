//! The GUI's request-id session tag (O04-1, OD7).
//!
//! Request ids are `<prefix>-<session>-<n>`. The session is eight random hex
//! digits drawn once per GUI start, so two GUIs (or two runs) never share an
//! id the way a process id can across sandboxes or after a restart, and the
//! id says nothing about the machine (a pid does). The bridge logs a valid id
//! as its correlation tag, so this is the GUI half of "one id to follow".

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Eight random hex digits, the same for the life of the process.
pub fn session() -> &'static str {
    static SESSION: OnceLock<String> = OnceLock::new();
    SESSION.get_or_init(|| {
        let token = snitchwatch_bridge::auth::Token::generate();
        token.as_str().chars().take(8).collect()
    })
}

/// `<prefix>-<session>-<n>` for the next `n` of `counter`. Valid for the
/// bridge (`valid_request_id`) for a short `[A-Za-z0-9-]` prefix.
pub fn next(prefix: &str, counter: &AtomicU64) -> String {
    format!(
        "{prefix}-{}-{}",
        session(),
        counter.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use snitchwatch_bridge::ws_messages::valid_request_id;

    #[test]
    fn the_session_is_eight_hex_digits_and_stable() {
        let s = session();
        assert_eq!(s.len(), 8);
        assert!(s.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(s, session());
    }

    #[test]
    fn an_id_is_valid_for_the_bridge_carries_no_pid_and_counts_up() {
        let counter = AtomicU64::new(1);
        let (a, b) = (next("edit", &counter), next("edit", &counter));
        assert!(valid_request_id(&a) && valid_request_id(&b));
        assert_eq!(a, format!("edit-{}-1", session()));
        assert_eq!(b, format!("edit-{}-2", session()));
        let pid = std::process::id().to_string();
        assert!(!a.contains(&format!("-{pid}-")), "{a}");
    }

    #[test]
    fn every_gui_request_id_builder_uses_the_session() {
        let ids = [
            crate::rule_commands::next_request_id("edit"),
            crate::profiles::request_note::next_request_id(),
        ];
        for id in ids {
            assert!(valid_request_id(&id), "{id}");
            assert!(id.contains(&format!("-{}-", session())), "{id}");
        }
    }
}
