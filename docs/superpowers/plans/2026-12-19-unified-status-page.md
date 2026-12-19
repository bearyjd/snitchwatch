# Unified Status page (O03)

## Goal

One read-only "Status" page that shows, side by side, the health signals the
GUI already holds: bridge transport, opensnitchd, process monitor, history
store and blocklists. Each row says plainly whether it is healthy, a problem,
or *unknown/unavailable*, and links to the page that has the detail. No new
bridge messages, no new Rust, no controls that change anything.

## Design

- `qml/StatusRow.qml`: one row (heading, state word, detail text, optional
  "Open <page>" button). The state is a word ("Healthy", "Problem", "Unknown",
  "Off"), never colour alone. The row has `signal openRequested(string key)`.
- `qml/StatusPage.qml`: the page. Inputs are `property var` (no Rust-typed
  properties, so the qmltestrunner stub list does not change):
  `bridge` (BridgeFeed), `daemonHealth` (DaemonHealthModel), `traffic`
  (TrafficModel), `blocklists` (BlocklistsModel). `signal openPage(string key)`.
- Rows and their rules:
  - **Transport**: `bridge.linkState` token -> one fixed sentence
    (connecting, connected, retrying, failed, stopped). Any other token, or no
    bridge object, is "Unknown". `bridge.statusText` (runtime error text) is
    never shown here.
  - **opensnitchd**: unknown whenever the bridge is not `ok` (the last report
    may be stale). Otherwise the model's fixed `statusSummary`: problem when
    `hasProblem`, unknown while it is the "Waiting for ..." sentence, else
    healthy. Connected-with-stats uses About's expression
    (`ok && !daemonDown && statsReceived`) for a one-line statistics note.
  - **Process monitor**: `daemonHealth.monitorStatus` verbatim; "Unknown" when
    it is the not-reported sentence, "Problem" for a reported fallback. A mode
    is never named (Q04).
  - **History**: a fixed line plus a link. The Status page does NOT read or
    drive `HistoryController`: its state only exists between `start()` and
    `suspend()`, and `StackNav.replaceMain` creates the new page before the old
    one is destroyed, so either page's late `suspend()` would wipe the other's
    state. The row therefore says recording state and coverage gaps are shown
    on the Connection History page, and links there. State: "Unknown".
  - **Blocklists**: from `BlocklistsModel` (no "first message received" flag
    exists, so zero lists is worded "No blocklist subscriptions reported").
    Problem when storage is unreadable, a list is over its limit / not
    enforced, or leftover rules exist; "Unknown" while the bridge is down.
    Bridge-supplied reasons are not shown here (PlainText only on the
    Blocklists page).
- Deep links: `openPage(key)` is connected in `main.qml` to
  `root.globalDrawer.openPage(key)`, so keyboard focus moves into the new page
  exactly like a drawer entry. Buttons are `GuardedButton` (a held Space
  cannot navigate).
- Registration (minimal): `build.rs` QML list (2 files), `main.qml`
  (one Component + one `pages` key + one handler line), `GlobalDrawer.qml`
  (one Action "Status", before "Daemon Health"). `lib.rs` is unchanged: no
  Rust module is added. `main.qml` stays under 800 lines.

## Tests (written first)

- `tests/status_page_qml.rs` (headless, real `DaemonHealthModel` and
  `BlocklistsModel` driven through `applyServerMessageJson`; `bridge`,
  `traffic` as `QtObject` fakes; history needs no object at all):
  - each link token's sentence, an unknown token, and no bridge;
  - daemon: unknown when the bridge is down, waiting, healthy, problem;
  - monitor line equals the model's and never names eBPF/proc as active;
  - blocklists wording for none / ok / over limit / unreadable / leftovers;
  - the history row is fixed text with a link and the page holds no
    HistoryController reference;
  - every button has an accessible name and is tabbable; each button emits
    `openPage` with the right key; a Space auto-repeat does not.
- `tests/probes/drawer_keyboard_phases.qmlpart`: the new drawer entry opens the
  Status page and focus lands on its first control.
- `tests/honest_ui_*`/source guards: the new files hold no markup-rendering
  text for external strings.

## Risks

- History row is informational only (see above): the page cannot show live
  recording state without a refcounted start/suspend on `HistoryController`,
  which is out of scope.
- `statusSummary` "Waiting" detection is a prefix match on the model's fixed
  pending sentence; the real-model test pins it so a rewording fails loudly.
- Visual layout was checked only offscreen (no real GUI session).

## Wire and capability impact

None. No new message, field or capability string. Everything shown is already
delivered to the GUI; on an older bridge the existing models simply stay in
their default state, which this page words as unknown.

## As shipped (corrections after review, review-leftovers PR)

- State words in use: Healthy, Warning, Problem, Unknown, and "See page" for a
  row that only links (History). "Off" is not emitted.
- The process-monitor fallback, blocklist over-limit, not-enforced, leftover
  rules, per-user blocklists and unreadable storage are "Warning", not
  "Problem". "Problem" is for the transport (retrying, failed, stopped) and a
  daemon `hasProblem`.
- The daemon row is Healthy only for the model's one healthy sentence; any
  other sentence (pending, a future one) is Unknown.
- The History row says "See page" instead of a permanent "Unknown", which read
  as a verdict. The page still cannot show the history store's state; that
  needs a refcounted history read and is left to a follow-up.
- Each state word carries the accessible name "<heading>: <state>".
- `tests/status_page_qml.rs` clicks `b.clicked()`, which bypasses GuardedButton:
  the "Space auto-repeat does not open" claim above is NOT tested here. The
  drawer probe change adds an entry only; it does not check first-control focus.
