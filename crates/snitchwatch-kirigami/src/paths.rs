//! XDG-aware path resolver.
//!
//! All Snitchwatch state lives under $XDG_STATE_HOME (logs, crash dumps),
//! $XDG_DATA_HOME (sqlite), and $XDG_CONFIG_HOME (autostart, settings).
//! Falls back to ~/.local/{state,share}/ and ~/.config/ when the env vars
//! are unset.
//!
//! Ported verbatim from `snitchwatch-tauri::paths` (Task 14): pure `std`, no
//! Tauri dependency — the XDG resolution is toolkit-agnostic.

use std::path::PathBuf;

pub fn state_dir() -> PathBuf {
    state_dir_from(xdg("XDG_STATE_HOME").as_deref(), home().as_deref())
}

pub fn data_dir() -> PathBuf {
    data_dir_from(xdg("XDG_DATA_HOME").as_deref(), home().as_deref())
}

/// Dedicated directory for explicitly saved cache summaries.
pub fn analysis_exports_dir() -> PathBuf {
    data_dir().join("analysis-exports")
}

pub fn support_bundles_dir() -> PathBuf {
    data_dir().join("support-bundles")
}

pub fn config_dir() -> PathBuf {
    config_dir_from(xdg("XDG_CONFIG_HOME").as_deref(), home().as_deref())
}

pub fn autostart_path() -> PathBuf {
    autostart_path_from(xdg("XDG_CONFIG_HOME").as_deref(), home().as_deref())
}

/// Per-user autostart entry for upstream `opensnitch-ui`, if installed —
/// see `crate::coexistence` and README.md's "Coexistence with upstream
/// opensnitch-ui" section. Same directory as our own `autostart_path()`,
/// just the upstream project's filename.
pub fn opensnitch_ui_autostart_path() -> PathBuf {
    opensnitch_ui_autostart_path_from(xdg("XDG_CONFIG_HOME").as_deref(), home().as_deref())
}

/// Persisted preferences (`crate::settings`), e.g. the RDAP opt-in flag.
pub fn settings_path() -> PathBuf {
    settings_path_from(xdg("XDG_CONFIG_HOME").as_deref(), home().as_deref())
}

/// What learning mode recorded (`crate::learned`): programs and destinations,
/// 0600, deleted after 30 days. Its advisory lock is `<this path>.lock`.
pub fn learned_path() -> PathBuf {
    learned_path_from(xdg("XDG_CONFIG_HOME").as_deref(), home().as_deref())
}

pub fn bridge_log_path() -> PathBuf {
    state_dir().join("bridge.log")
}

pub fn crash_log_path() -> PathBuf {
    state_dir().join("crash.log")
}

/// The GUI's own log, written when `SNITCHWATCH_LOG` is set
/// (`crate::logging`).
pub fn gui_log_path() -> PathBuf {
    state_dir().join("gui.log")
}

// Pure cores of the resolvers above: the environment's values come in as
// parameters, so tests never touch process-global state (issues #96, #97).

fn state_dir_from(xdg_state_home: Option<&str>, home: Option<&str>) -> PathBuf {
    xdg_dir_from(xdg_state_home, home, ".local/state").join("snitchwatch")
}

fn data_dir_from(xdg_data_home: Option<&str>, home: Option<&str>) -> PathBuf {
    xdg_dir_from(xdg_data_home, home, ".local/share").join("snitchwatch")
}

fn config_dir_from(xdg_config_home: Option<&str>, home: Option<&str>) -> PathBuf {
    xdg_dir_from(xdg_config_home, home, ".config").join("snitchwatch")
}

fn autostart_dir_from(xdg_config_home: Option<&str>, home: Option<&str>) -> PathBuf {
    xdg_dir_from(xdg_config_home, home, ".config").join("autostart")
}

fn autostart_path_from(xdg_config_home: Option<&str>, home: Option<&str>) -> PathBuf {
    autostart_dir_from(xdg_config_home, home).join("snitchwatch.desktop")
}

fn opensnitch_ui_autostart_path_from(xdg_config_home: Option<&str>, home: Option<&str>) -> PathBuf {
    autostart_dir_from(xdg_config_home, home).join("opensnitch_ui.desktop")
}

fn settings_path_from(xdg_config_home: Option<&str>, home: Option<&str>) -> PathBuf {
    config_dir_from(xdg_config_home, home).join("settings.json")
}

fn learned_path_from(xdg_config_home: Option<&str>, home: Option<&str>) -> PathBuf {
    config_dir_from(xdg_config_home, home).join("learned.json")
}

/// An unset or empty `xdg` value is treated as unset; with no `home` either,
/// resolution falls back to `/tmp`. (The process-reading `home()` never gets
/// there: it supplies a per-user root instead.)
fn xdg_dir_from(xdg: Option<&str>, home: Option<&str>, fallback_subpath: &str) -> PathBuf {
    match xdg {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => PathBuf::from(home.unwrap_or("/tmp")).join(fallback_subpath),
    }
}

/// The only places this module reads the process environment.
fn xdg(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Where nothing can be created or read: the no-`HOME` base when its root
/// can't be trusted, so no setting is read from or written into it.
const REFUSED_BASE: &str = "/proc/snitchwatch-no-trusted-home";

/// `HOME`, or with it unset or empty a per-user root under `/tmp`. That root
/// is checked once, here, before any path under it is handed out (settings
/// and autostart too, not only the logs): if it isn't a real directory of
/// ours, every path points somewhere that can't exist, so settings read as
/// defaults and can't be written (#116 review M1).
fn home() -> Option<String> {
    Some(home_base())
}

/// The base every per-user path hangs off: `HOME`, or the checked no-`HOME`
/// root. Also the GeoIP lookup's base, so it never searches a shared `/tmp`.
pub(crate) fn home_base() -> String {
    home_from(std::env::var("HOME").ok(), no_home_base)
}

/// [`home_base`] for a use that must not trust the cached check (the GeoIP
/// lookup, #176): with `HOME` unset the no-`HOME` root is checked again now,
/// the way [`write_settings`](crate::settings::write_settings) re-checks it.
pub(crate) fn home_base_rechecked() -> String {
    home_base_rechecked_from(
        std::env::var("HOME").ok(),
        &crate::private_files::no_home_root(),
    )
}

fn home_base_rechecked_from(home: Option<String>, root: &std::path::Path) -> String {
    home_from(home, || {
        resolve_no_home(root, crate::private_files::ensure_private_root(root))
    })
}

fn home_from(home: Option<String>, no_home: impl FnOnce() -> String) -> String {
    match home {
        Some(home) if !home.is_empty() => home,
        _ => no_home(),
    }
}

fn no_home_base() -> String {
    static BASE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BASE.get_or_init(|| {
        let root = crate::private_files::no_home_root();
        resolve_no_home(&root, crate::private_files::ensure_private_root(&root))
    })
    .clone()
}

fn resolve_no_home(root: &std::path::Path, checked: std::io::Result<()>) -> String {
    match checked {
        Ok(()) => root.to_string_lossy().into_owned(),
        Err(error) => {
            tracing::warn!(%error, root = %root.display(),
                "HOME is unset and the per-user fallback directory isn't ours; \
                 settings are not read or saved");
            REFUSED_BASE.to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // These exercise the pure `*_from` resolvers with explicit inputs. They
    // must never call `std::env::set_var`/`remove_var`: env vars are
    // process-global and `cargo test` runs tests on parallel threads.

    /// #170: with `HOME` unset or empty the base is the checked fallback,
    /// never a bare `/tmp`.
    #[test]
    fn an_unset_or_empty_home_uses_the_checked_fallback() {
        let fallback = || REFUSED_BASE.to_string();
        assert_eq!(home_from(None, fallback), REFUSED_BASE);
        assert_eq!(home_from(Some(String::new()), fallback), REFUSED_BASE);
        assert_eq!(home_from(Some("/home/a".into()), fallback), "/home/a");
    }

    /// #116 review M1: a refused no-HOME root hands out paths that can't be
    /// read or written, and settings fall back to defaults.
    #[test]
    fn an_untrusted_no_home_root_leaves_settings_unread_and_unwritten() {
        let (foreign, _guard) = crate::private_files::foreign_owned_dir();
        let root = foreign.as_path();
        let checked = crate::private_files::ensure_private_root(root);
        let base = resolve_no_home(root, checked);
        assert_eq!(base, REFUSED_BASE);
        let path = settings_path_from(None, Some(&base));
        assert!(path.starts_with(REFUSED_BASE));
        assert_eq!(
            crate::settings::read_settings(&path),
            crate::settings::Settings::default()
        );
        assert!(crate::settings::write_settings(&path, &Default::default()).is_err());
        assert!(!std::path::Path::new(REFUSED_BASE).exists());
    }

    #[test]
    fn state_dir_uses_xdg_when_set() {
        assert_eq!(
            state_dir_from(Some("/tmp/snitchwatch-test-state"), Some("/home/alice")),
            PathBuf::from("/tmp/snitchwatch-test-state/snitchwatch")
        );
    }

    #[test]
    fn state_dir_falls_back_to_home_local_state() {
        assert_eq!(
            state_dir_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.local/state/snitchwatch")
        );
        assert_eq!(
            state_dir_from(Some(""), Some("/home/alice")),
            PathBuf::from("/home/alice/.local/state/snitchwatch"),
            "an empty value counts as unset"
        );
        assert_eq!(
            state_dir_from(None, None),
            PathBuf::from("/tmp/.local/state/snitchwatch")
        );
    }

    #[test]
    fn data_and_config_dirs_follow_their_xdg_vars() {
        assert_eq!(
            data_dir_from(Some("/x/data"), Some("/home/alice")),
            PathBuf::from("/x/data/snitchwatch")
        );
        assert_eq!(
            data_dir_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.local/share/snitchwatch")
        );
        assert_eq!(
            config_dir_from(Some("/x/cfg"), Some("/home/alice")),
            PathBuf::from("/x/cfg/snitchwatch")
        );
        assert_eq!(
            config_dir_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.config/snitchwatch")
        );
    }

    #[test]
    fn autostart_entries_use_the_config_dir() {
        assert_eq!(
            autostart_dir_from(Some("/tmp/cfg"), Some("/home/alice")),
            PathBuf::from("/tmp/cfg/autostart")
        );
        assert_eq!(
            autostart_dir_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.config/autostart")
        );
    }

    #[test]
    fn autostart_path_names_our_desktop_file() {
        assert_eq!(
            autostart_path_from(Some("/tmp/cfg"), Some("/home/alice")),
            PathBuf::from("/tmp/cfg/autostart/snitchwatch.desktop")
        );
        assert_eq!(
            autostart_path_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.config/autostart/snitchwatch.desktop")
        );
    }

    #[test]
    fn opensnitch_ui_autostart_path_names_the_upstream_desktop_file() {
        assert_eq!(
            opensnitch_ui_autostart_path_from(Some("/tmp/cfg"), Some("/home/alice")),
            PathBuf::from("/tmp/cfg/autostart/opensnitch_ui.desktop")
        );
        assert_eq!(
            opensnitch_ui_autostart_path_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.config/autostart/opensnitch_ui.desktop")
        );
    }

    #[test]
    fn learned_path_sits_next_to_the_settings_file() {
        assert_eq!(
            learned_path_from(Some("/tmp/cfg"), None),
            PathBuf::from("/tmp/cfg/snitchwatch/learned.json")
        );
        assert_eq!(
            learned_path_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.config/snitchwatch/learned.json")
        );
    }

    #[test]
    fn settings_path_uses_config_dir() {
        assert_eq!(
            settings_path_from(Some("/tmp/cfg"), None),
            PathBuf::from("/tmp/cfg/snitchwatch/settings.json")
        );
        assert_eq!(
            settings_path_from(None, Some("/home/alice")),
            PathBuf::from("/home/alice/.config/snitchwatch/settings.json")
        );
    }

    /// #176: unlike the cached base, the re-check notices a root that is no
    /// longer ours, and leaves a set `HOME` alone.
    #[test]
    fn a_rechecked_base_refuses_a_root_that_is_not_ours() {
        let (foreign, _guard) = crate::private_files::foreign_owned_dir();
        assert_eq!(home_base_rechecked_from(None, &foreign), REFUSED_BASE);
        assert_eq!(
            home_base_rechecked_from(Some(String::new()), &foreign),
            REFUSED_BASE
        );
        assert_eq!(
            home_base_rechecked_from(Some("/home/x".into()), &foreign),
            "/home/x"
        );
        let dir = tempfile::tempdir().unwrap();
        let ours = dir.path().join("snitchwatch-root");
        assert_eq!(
            home_base_rechecked_from(None, &ours),
            ours.to_string_lossy()
        );
    }
}
