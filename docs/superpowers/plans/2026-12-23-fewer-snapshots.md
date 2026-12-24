# Fewer bridge snapshots from the GUI (eff-gui findings 2, 4, 6)

Every `RequestSnapshot` makes the bridge rebroadcast all state, starting with
a clear of the connection rows. Scope: `crates/snitchwatch-kirigami`.

## Changes

1. Result-only feeds ask for no snapshot (`result_feed::spawn_reply_feed`):
   `RulesIoController`, `AnalysisExportController`, `BlocklistEntriesModel`.
   The bridge's snapshot answer carries none of their messages, so a reply
   lost to lag was never recoverable by asking.
2. Feeds that ask close together share one request
   (`bridge_runtime/snapshot_requests.rs`): one sender task waits until no
   feed has asked for 25 ms (at most 100 ms), then sends, retrying every
   100 ms. A want counts as covered only if it was made before the send.
   `run_feed`'s subscribe-then-ask and lag resync are unchanged; the
   runtime's own request on every connect stays.
3. Feeds of page-lived objects end once the `QObject` is destroyed, checked on
   every received message (no timer). So do the two link watchers a page
   creates (`RulesIoController`, `RuleEditorController`).

Not changed: `ConnectionsModel`'s call (`src/connections_model` is being
edited on another branch; it lives as long as the window). `TrafficModel`
keeps asking: it costs nothing once shared.
