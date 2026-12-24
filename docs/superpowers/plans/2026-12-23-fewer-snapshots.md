# Fewer bridge snapshots from the GUI (eff-gui findings 2, 4, 6)

Every `RequestSnapshot` makes the bridge rebroadcast all state, starting with
a clear of the connection rows. Scope: `crates/snitchwatch-kirigami`.

## Changes

1. Feeds a snapshot carries nothing for ask for none
   (`result_feed::spawn_reply_feed`): `RulesIoController`,
   `AnalysisExportController`, `BlocklistEntriesModel`, `TrafficModel`. What
   lag drops there was never recoverable by asking.
2. Feeds that ask close together share one request
   (`bridge_runtime/snapshot_requests.rs`): one sender task waits until no
   feed has asked for 25 ms (at most 100 ms), then sends, retrying every
   100 ms. An ask counts as covered only if it was made before the send.
   `run_feed`'s subscribe-then-ask and lag resync are unchanged; the
   runtime's own request on every connect stays. Measured with the real
   `main.qml`: its eight state feeds ask within 1.3 ms, two requests at start.
3. A feed ends once its `QObject` is destroyed, checked on every received
   message (no timer). The link watchers of page-lived controllers are
   aborted on drop instead (`result_feed::AbortOnDrop`): subscribing them to
   the message stream would clone every message once more each.

Not changed: `ConnectionsModel`'s call (`src/connections_model` is being
edited on another branch; it lives as long as the window).
