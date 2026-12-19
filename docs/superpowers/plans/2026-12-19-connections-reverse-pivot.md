# Connections reverse pivot: destination to apps (conn-pivot, C04)

## Goal

From a destination (a domain group, a host group or a single connection row)
show which applications connected to it. The Connections list is the surface:
the pivot narrows it to that destination and switches it to the grouped view,
so the level-0 headers are the apps, each with its connection count, verdict
counts and its host rows underneath. It is reachable from the row context menu
and the group header Actions menu (one `ConnectionActions` menu serves both),
by keyboard (Menu / Shift+F10, arrows, Enter), and cleared from a focusable
control in the filter bar.

## Design

* **Exact match, not the `host:` term.** `host:a.com` is a substring over
  `dst_host` and `dst_ip` and would also list `data.com`. A pivot that claims
  "apps that connected to X" must not include other destinations, so it is a new
  session-only `DestinationScope` on `ConnectionFilter`, modelled on `GeoScope`.
  It matches by the same grouping keys the list uses (`domain_key`,
  `host_key` in `grouping/keys.rs`, re-exported `pub(crate)`), so what the pivot
  shows is exactly what the group row of that destination holds, including bare
  IPs, which key on `dst_ip`.
  * `Domain(key)`: `domain_key(row) == key` (a level-1 header).
  * `Host(key)`: `host_key(row) == key` (a level-2 header, or a plain row).
* **Filter identity.** The scope is part of `PartialEq`, `is_active`, and
  `summary` (`destination pivot: apps connecting to <key>`). It is not
  "narrows only by collapse", so the row store takes the full re-projection path
  for deltas, exactly as for a search term.
* **Handled rows stay visible while pivoted.** The default "needs attention"
  collapse hides rows a rule already handles. That would under-report the apps
  that connected, so `collapses()` is false while a pivot is set; the summary
  says "background and system rows included". Clearing the pivot restores the
  user's own Full list switch unchanged (the switch is never written).
* **Model surface** (`connections_model.rs` is ~770 lines, bodies go in the new
  `connections_model/destination_pivot.rs`): invokable
  `setDestinationPivot(kind, key) -> bool` (`kind` is `"domain"` or `"host"`,
  both empty clears; an unknown kind or empty key is refused and changes
  nothing), properties `destinationPivotKind` / `destinationPivotKey`
  mirrored in `refresh_filter_state`. Setting a pivot also turns grouped mode
  on (deliberate side effect, stated in the menu text and the banner); clearing
  leaves the mode as the user has it. `rowDetailsJson` gains `hostKey` so
  the menu can capture a plain row's destination at open time (group headers
  carry their own key).
* **No persistence.** No settings module references `ConnectionFilter` (a
  `grep` over `src/settings*` and `src/paths.rs` finds nothing); the pivot dies
  with the process, like the geo scope.
* **Stale targets.** `ConnectionActions.snapshot()` copies the destination
  (kind + key) into the menu target when the menu opens. The pivot action
  dispatches only from `actions.target` behind `actions.valid()`, never from a
  delegate, so a recycled delegate, a reordered list or a disappeared row cannot
  change what is pivoted. The scope is a value (a key), not a row id, so rows
  arriving, updating or leaving while it is active just enter or leave the
  projection through the normal filter path.
* **QML.** One `MenuItem` in `ConnectionActions.qml` ("Show apps that connected
  to <key>", PlainText because the key is external text), hidden for level-0
  app headers (no destination) and when the menu is rules-only. A banner row
  `ConnectionsPivotBar.qml` in `ConnectionsFilterBar.qml`: "Apps that connected
  to <key>" plus a focusable "Clear pivot" button, zero height and invisible when
  inactive (the `connections_accessible_names_qml` probe has no vertical slack).
  Registered in `build.rs` and the QML guard source lists. While pivoted,
  `BackgroundGroupBar` hides its "Showing N of M" and "Background and system"
  rows (`suspended`): they describe the collapse, which the pivot suspends, and
  their counts are global. They return when the pivot clears.

## Files

* new: `src/connections/destination_scope.rs` (+ `destination_scope/tests.rs`),
  `src/connections_model/destination_pivot.rs`, `qml/ConnectionsPivotBar.qml`,
  `tests/connections_destination_pivot_qml.rs`
* edit: `connections.rs`, `connections/filter.rs`, `connections/grouping.rs` and
  `grouping/keys.rs` (visibility only), `connections_model.rs`,
  `connections_model/apply.rs`, `connections_model/queries.rs`,
  `qml/ConnectionActions.qml`, `qml/ConnectionsFilterBar.qml`, `build.rs`,
  guard source lists in `tests/`.

## Tests (failing first)

Rust: exact vs substring (`a.com` does not match `data.com` or `a.com.evil.net`);
domain level groups `x.a.com` and `a.com`; IP-only rows key on `dst_ip`;
`parse` refuses unknown kinds / empty keys; filter identity (`eq`, `is_active`,
not incremental, summary); the collapse is suspended while the scope is set.
Row store: an upsert that moves a row into or out of the destination while the
scope is set is planned correctly.

QML probe (real key events through QtTest; the probe window is 4000 px high so
every delegate of the cache-less list is instantiated): the Menu key on a domain
header opens the menu (Shift+F10 opens the same menu and is covered by
`connections_keyboard_qml`), a real mouse click on a header's Actions button
opens it too, the pivot item is reachable by arrows and fires on Enter, the
headers are then exactly the apps that connected, including a handled
(recommended-rule) app the default list collapses, with the background controls
hidden and back after Clear; with rows updating while it
is active (a new app on the same host appears, a row to another host does not,
an app's last row leaving removes its header); a menu opened on one
destination and then reordered / recycled by injected rows still pivots the
captured destination; Clear pivot by Enter restores the list and returns focus;
`setDestinationPivot("bogus", "x")` is refused.

## Risks

* Switching to grouped mode resets the model (as the existing grouping action
  does); the selection is lost. Accepted and stated.
* Suspending the background collapse differs from the Full list switch state;
  documented above and in the summary text.
* Visual rendering is only exercised headless (offscreen); not looked at on a
  real display.

## Wire / capability impact

None. Client-side only: no bridge message, no capability string, no "older
bridge" state is possible. History consent wording is untouched.
