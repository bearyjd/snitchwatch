<!-- Generated: 2026-11-25 | Files scanned: 588 | Token estimate: ~870 -->
# GUI

## snitchwatch-kirigami (the only shell; excluded from `default-members`)
Qt6/QML + Kirigami (cxx-qt). 439 tracked .rs, 103 `qml/*.qml` (~15.9k lines), 191 tracked files under `tests/` (155 .rs). QML module `com.snitchwatch.shell` is declared in `crates/snitchwatch-kirigami/build.rs:18`; `qml/main.qml` is loaded from `src/main.rs`.

### Startup (`src/main.rs`)
`logging::init` (:32) -> `panic_hook::install(paths::crash_log_path())` (:35) -> `single_instance::acquire()` (:42; a second launch raises the first and exits, fails open) -> `bridge_runtime::ensure_started()` (:72, skipped when `demo::enabled()`) -> QQmlApplicationEngine loads `main.qml` -> on exit `learned::flush_and_wait` (:100).

### State flow
```
bridge WS (Unix sock) --bridge_runtime.rs--> broadcast<ServerMessage> --bridge_dispatch/bridge_feed--> per-model tasks --> Qt thread --> QML
QML action --> model/controller (qinvokable) --> BridgeHandles::send ClientMessage --> bridge
```
- `bridge_runtime.rs`: `client_loop` :374, `connect_and_relay` :412, `await_authentication_ack` :513, `resolve_token_path` :292, `handles()` :695. Env: `SNITCHWATCH_WS_SOCKET`, `SNITCHWATCH_SYSTEM_BRIDGE`, `SNITCHWATCH_WS_TOKEN_PATH`.
- `bridge_feed.rs:145` `BridgeFeedRust`: link status for the `main.qml` InlineMessage. Each model filters messages before queueing to Qt.
- `connections_model/apply.rs` and `connections/grouping.rs` project grouped connection rows. An active filter opens matching groups by default and preserves manual collapses until the filter changes. An eligible pending row can reopen its host when the parent groups are open.
- Daemon state from the bridge: `DaemonPolicy` (editor, simulator and rules list flag what the daemon refuses, `rules/daemon_refusal.rs`); a `/proc` monitor fallback shows in tray and Daemon Health.

### Rust <-> QML objects (cxx-qt, non-exhaustive)
BridgeFeed, `*Model` types (Connections, Rules, Traffic, Blocklists, Profiles, CuratedDefaults, DaemonHealth, DenyStatus, Geo, About) and `*Controller` types (Settings, Tray, Notification, Scanner, Wizard, RuleEditor, MakeRule, RulesIo, LearningReview, AnalysisExport, Firewall), plus AppInfo. Qt-free logic sits in modules beside the wrappers (`connections/`, `rules/`, `geo/`, `learned/`); the crate itself always builds with Qt (`build.rs:17`) and integration tests link the cxx-qt code (`src/lib.rs:5`).

### QML tree (`qml/`, non-exhaustive)
`main.qml` -> `GlobalDrawer`, `StackNav`; pages: Connections, Rules (+ editor/import/simulator sheets), Blocklists, Profiles, CuratedGroups, Traffic, Geo (`Map*`), Diagnostics/DaemonHealth, Scanner, Learning, SilentMode, Host Firewall, Onboarding, About. Alerts: `AlertHost`, `AlertWindow`, `PendingDecisionSheet`.

### Host Firewall

`HostFirewallPage.qml` uses `firewall_controller.rs` and the async D-Bus
client in `host_firewall.rs`. It reads firewalld directly over the system bus,
displays Live and Saved zones and policies, compares services and ports across
scopes, and previews and verifies scope-specific edits. The system Flatpak manifest grants
access to the firewalld bus name.

### Connection History

`HistoryPage.qml` and `history_controller.rs` use the authenticated bridge
capability to manage consent, page and filter events, and inspect event-time
rule evidence. The controller retains one page and bounded cursors.
`HistoryRuleEvidence.qml` compares redacted snapshots and labels the last
inspected firewalld default zone as current context.

### Threat Feeds

`ThreatFeedsPage.qml` and `threat_feeds_controller.rs` (capability `threatFeedsV1`; `threatFeedsConsentV2` adds the feed-list digest). Off until the user enables; the enable request names the digest of the list the page rendered (`rendered_digest`), only on a session that advertised V2. `interpret` cleans every string (`threat_deny::clean`, the bridge's `strip_display_hazards`), keeps at most 200 findings and attaches each finding's deny `choices` once. `threat_deny.rs` builds the rule draft (a range must pass the bridge's `public_entry`); `threat_watch.rs` posts at most one notification per window. Findings are never exported.

### IP research

`ConnectionActions.qml` captures a concrete connection using its existing
snapshot/lifetime checks; `IpResearchDialog.qml` owns the provider chooser and
mandatory preview outside recycled row delegates. `src/ip_research_model.rs`
reads the authoritative stored IP, prepares an exact URL, and revalidates the
row, session, provider configuration, and single-use preparation on `confirm()`.
An enabled built-in provider can preview its URL while verification is pending.
The preview shows the verification status and exposes **Open in browser** once
the route is verified. Enabled custom routes can launch from their preview.
Only an explicit **Open in browser** click dispatches that returned URL through
the injectable launcher (`Qt.openUrlExternally` by default). Passive interaction
and provider enablement send nothing. Failed dispatch keeps the target and URL
for copy and explicit retry. `ClipboardCopy.qml` / `src/clipboard.rs` remain
the shared local copy path.

`IpResearchSettings.qml`, surfaced separately in `DiagnosticsPage.qml`, provides
per-provider switches and minimal custom-provider add/remove with model
validation errors. Every provider defaults off; these preferences are independent
of pending-dialog `rdap_enabled`. `src/ip_research/` owns public-unicast
classification, the Hurricane Electric / AbuseIPDB / rdap.org intermediary
catalog, and HTTPS template validation. Hostnames are copy-only; all MVP IPv6
provider capability flags are false because their browser routes are unverified.
No HTTP client, API keys, or Flatpak permission changes are part of this feature.
`tests/ip_research_qml.rs` and `tests/probes/ip_research_probe.qml` exercise the
real QML with an injected launcher, including consent and stale-target gates.

### Tray, notifications, modes
`TrayController` (`src/tray_controller.rs`) feeds `TrayMenu.qml`; `src/tray.rs` derives tooltip/menu label from bridge `TrayState`. `settings.rs:20` `SilentMode {Off, Allow, Deny}`; `silent_mode.rs` answers new rows once-only. Learning mode records via `learned/` (`shared.rs:77`; stale file discarded after 30 days, `store.rs:229`).

### Debug flags
`SNITCHWATCH_TEXT_TRACE=1` (exactly "1", `src/bridge_bindings.rs:44`) shows `qml/TextTrace.qml`. `SNITCHWATCH_DEMO=1` fake rows, no bridge (`src/demo.rs:14`); `SNITCHWATCH_SCREENSHOT_DIR` (`demo.rs:16`); `SNITCHWATCH_LOG` file logging (`logging.rs`).

