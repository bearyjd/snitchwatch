# Changelog

Snitchwatch publishes bridge tarballs under `v*` tags and system GUI Flatpak bundles under `r*` tags.
Candidate tags are published prereleases. See each release’s notes for its assets, verification, and install
steps.
[Roadmap](ROADMAP.md)

## Unreleased

This section tracks source changes since r16.2. The accepted Tower system-image pin uses bridge source
`468425c1`, which includes schema v5, authenticated history control, and `historyV1`. Host Firewall ships
with a separate Kirigami GUI build.
[Changes through the Tower pin](https://github.com/bearyjd/snitchwatch/compare/r16.2...468425c1) ·
[Tower pin](https://github.com/bearyjd/bazzite-tower/commit/7e81ad4e1f9e40b2e50fcd4bc78dcaa0d9388a34)

### Saved History searches

- Save named search criteria and relative or custom time ranges locally.
  Reopen a search against current history, or remove it without changing
  recorded events. Save and reopen require a bridge with `historyFilterV1`.

### Gaming Mode

- Start a 15-, 30-, or 60-minute presentation break from the tray. Open an
  individual waiting prompt on request or end the session early. Automatic
  prompt windows and new pending-decision notifications resume when the
  timer expires. Filtering and prompt deadlines stay in effect.

### Schedules

- Profiles now opens a read-only Schedules sheet with the active profile,
  estimated timed-rule expiries, and a weekly transition planner. The planner
  supports system local time and UTC, skips ambiguous or nonexistent local
  times, and does not change firewall policy.

### Traffic accounting research

- Traffic identifies its connection and rule totals and explains that per-app
  byte totals are unavailable. An optional host-side loopback probe checks
  systemd user-unit accounting in both directions and resets on restart.
  Stock systemd documents accounting for system services only. Validation
  on a host with user-unit support remains pending.

### Rule Health Inspector

- **Rules → Analyze rules** opens a filterable review of duplicate, broad,
  shadowed and unused rules. Conflicts identify opposing actions in a
  shadowing pair. Open either rule to compare its conditions. The inspector
  discards outdated findings when the rules change.
- **Check host executable paths** reports exact rule paths missing from the
  system bridge's `/usr/bin` and shows how many eligible rules it could check.
- Record and compare an executable baseline for the current bridge connection.
  The inspector reports file identity and metadata changes for comparable paths.
- The rules import preview lists current rules absent from a saved file.
  Applying the import leaves these rules in place.

### What’s Changed

- Compare 24 hours, 7 days or 30 days of opt-in history with the previous
  period. The desktop highlights newly observed apps, destinations and ports,
  and repeated denials. Review examples or start a rule draft from one.
  The page uses the existing history reader and reports limited coverage.
- **Activity Digest** summarizes recorded verdict rows, known gaps and
  uncovered time for the chosen recent period. Different versions of a named
  rule are shown only when recorded daemon evidence supports them.

### IP research

- Concrete public IPv4 connections gain **Research…**, a provider chooser, and
  a mandatory preview of the IP, initial recipient host, and exact URL before
  **Open in browser**. Hurricane Electric, AbuseIPDB, and rdap.org (an
  intermediary) default off and show previews once enabled. Hurricane Electric,
  rdap.org, and custom providers can launch from the preview with an explicit
  click. AbuseIPDB stays preview-only pending manual verification. Enabling
  a provider sends nothing.
- Settings offer separate provider switches and minimal custom-provider
  add/remove with validation errors. Existing pending-dialog RDAP settings keep
  their meaning and default. Hostnames remain copy-only, special-use IPs are
  refused, and unverified IPv6 browser routes remain unavailable. The feature
  adds no HTTP client, API keys, dependencies, or Flatpak permissions.
  [#504](https://github.com/bearyjd/snitchwatch/pull/504)

### Host Firewall

- The r17 comparison highlights service and port differences between Live and
  Saved and shows zones present in only one scope. Load Saved explicitly for
  the comparison. Existing firewall changes still go through preview and
  confirmation.

- A Host Firewall page inspects firewalld zones, bindings, services, ports, rich rules, and policies.
  Compare Live and Saved settings, then preview and apply a single zone-scoped service or port edit.
  Snitchwatch rechecks the preview before writing and reads the result back from firewalld. Live inspection
  remains available on its own. Loading Saved settings can prompt for administrator approval.
  [#452](https://github.com/bearyjd/snitchwatch/pull/452)

### Connection history

- The r17 desktop and bridge can opt in to recording, browse one page at a
  time, filter by application, destination, time and verdict, and search a
  bounded batch of older pages. Recording starts off. Gaps are shown with
  estimates, and older bridges report the feature as unavailable.
- Open a recorded event to compare its redacted rule snapshot with the current
  rule. A rule's recorded fields can match even when withheld conditions or
  unrecorded list contents changed.

- The bridge now has an opt-in local history store with sessions, connection and prompt outcomes, rule
  snapshots, and records of gaps in coverage. History starts off. The storage budget, time-based expiry,
  per-process retention, and bounded reads limit the cost of keeping history.
  [Capture #415](https://github.com/bearyjd/snitchwatch/pull/415) ·
  [Prompt outcomes #416](https://github.com/bearyjd/snitchwatch/pull/416) ·
  [Coverage #417](https://github.com/bearyjd/snitchwatch/pull/417) ·
  [Retention #427](https://github.com/bearyjd/snitchwatch/pull/427) ·
  [Reader #431](https://github.com/bearyjd/snitchwatch/pull/431)
- Clear saves events received after the preview before replacing the old store. Recovery reports incomplete
  removal, surviving copies, or a change that may be lost after a crash. Startup also cleans up recognized
  files from interrupted operations when it owns the store.
  [Controls #439](https://github.com/bearyjd/snitchwatch/pull/439) ·
  [Staged clear #451](https://github.com/bearyjd/snitchwatch/pull/451) ·
  [Recovery #458](https://github.com/bearyjd/snitchwatch/pull/458)
- Preview, clear, and delete are available over the authenticated GUI socket when persistent history control
  is configured. Preview tokens expire and belong to the connection that issued them. Replies are private,
  and history operations run separately from verdicts. Older desktop releases
  do not expose these controls.
  [Token ownership #460](https://github.com/bearyjd/snitchwatch/pull/460) ·
  [WebSocket controls #462](https://github.com/bearyjd/snitchwatch/pull/462)
- History database schema v5 distinguishes eviction from the start of the history from eviction limited to
  one process. The transactional upgrade preserves existing rows and coverage markers. Older bridge versions
  refuse to open the upgraded history database.
  [#461](https://github.com/bearyjd/snitchwatch/pull/461)
- The bridge records loss more reliably across daemon and bridge restarts, overlapping updates, outages, and
  clock changes. Outage loss totals can include duplicate counts, so treat them as estimates. Expiry and
  per-process eviction now behave more consistently under storage pressure.
  [Loss accounting #454](https://github.com/bearyjd/snitchwatch/pull/454) ·
  [Outage #456](https://github.com/bearyjd/snitchwatch/pull/456) ·
  [Overlap #455](https://github.com/bearyjd/snitchwatch/pull/455) ·
  [Estimate limitation #450](https://github.com/bearyjd/snitchwatch/pull/450) ·
  [Retention #457](https://github.com/bearyjd/snitchwatch/pull/457) ·
  [Expiry #459](https://github.com/bearyjd/snitchwatch/pull/459)

- The History page shows plain-language labels for the ten gap causes instead of the raw wire value. An
  unrecognized cause is shown as unrecognized, and labels keep loss figures described as estimates.
  [#468](https://github.com/bearyjd/snitchwatch/pull/468)
- History has a Clear action and a retention picker. Clear previews the exact count the bridge reports and
  then confirms with that preview. Recording and settings stay as they were. The picker can only raise
  retention (7, 30 or 90 days). Both appear only when the bridge
  advertises `historyControlV1`, and older bridges show a single unavailable message. Checked with headless
  Qt tests only, not against a live bridge or on screen.
  [#475](https://github.com/bearyjd/snitchwatch/pull/475)
- Operator docs cover where history lives on disk, excluding it from backups, multi-user systems, and the
  order to uninstall in. A packaging check keeps the docs in step with the code and the service unit.
  [#469](https://github.com/bearyjd/snitchwatch/pull/469)
- Connection History now previews and confirms UTC time-range deletion and
  shorter retention on a compatible bridge. The desktop distinguishes partial
  removal, failure to resume recording, and an unknown outcome. Reconnect or
  history invalidation discards an outstanding preview.
- The bridge can shorten history retention and delete a time range, each as a preview and then a confirm,
  evicting in small chunks and recording each as an eviction gap. It advertises `historyScopedDeleteV1`
  alongside `historyControlV1`. Reducing the storage budget stays refused. Hardening after review: a refused
  continuation can be previewed again, the checksum binds each row's id and timestamp, a continuation scans
  only the rows frozen at preview, the check against removing every stored event is repeated at confirm, and
  the clock-slew allowance is capped at 3 minutes. Tested against the in-process rig only, not a live daemon
  or host. [Reduction and range delete #477](https://github.com/bearyjd/snitchwatch/pull/477) ·
  [Hardening #481](https://github.com/bearyjd/snitchwatch/pull/481)
- The documentation guard for the history operator docs is stricter. It checks every `rm` in the runbook
  against the history directory, the stop, check, remove, start order, and that every cited source path and
  sidecar file exists. The documented commands were not run on a real host.
  [#480](https://github.com/bearyjd/snitchwatch/pull/480)
- The bridge can filter stored history and search a selected time range through `historyFilterV1`.
  Paging can continue after a page with no matches, and coverage describes the span actually scanned.
  The History page shows search chips, presets and a custom time range, with an explicit option to search
  older pages. Older bridges keep the existing page filters and paging controls.
  [Reader #492](https://github.com/bearyjd/snitchwatch/pull/492) ·
  [Paging #495](https://github.com/bearyjd/snitchwatch/pull/495) ·
  [Coverage #497](https://github.com/bearyjd/snitchwatch/pull/497) ·
  [Protocol #499](https://github.com/bearyjd/snitchwatch/pull/499) ·
  [Search terms #500](https://github.com/bearyjd/snitchwatch/pull/500) ·
  [Controller #501](https://github.com/bearyjd/snitchwatch/pull/501) ·
  [History search bar #502](https://github.com/bearyjd/snitchwatch/pull/502)

### Desktop and rules

These are client-side changes in the Kirigami GUI. They need no bridge change and were checked with headless
Qt tests, not on a real display.

- A read-only Status page shows the background service, opensnitchd, process monitor, connection history and
  blocklists together, each as Healthy, Warning, Problem or Unknown with a link to its detail page. The
  history row is fixed text with a link, not live state.
  [#476](https://github.com/bearyjd/snitchwatch/pull/476)
- Collapsing a group in Connections keeps it closed while the filter stays the same.
  Changing the filter can expand matches again. A matching pending decision can
  expand its host if all parent groups are open.
  [#503](https://github.com/bearyjd/snitchwatch/pull/503)
- Connections shows its `verdict:`, `app:`, `host:`, `port:` and `country:` search terms as removable chips.
  The search text stays the single source of truth, malformed terms are shown with a warning, and `verdict:`
  is now a recognized term.
  [#471](https://github.com/bearyjd/snitchwatch/pull/471)
- Connections can pivot from a destination to the applications that connected to it, with an exact match
  on the destination, and a Clear pivot control.
  [#474](https://github.com/bearyjd/snitchwatch/pull/474)
- Rules can be cloned from the inspector or the row menu. The editor opens prefilled under a new name and
  nothing is saved until you save.
  [#470](https://github.com/bearyjd/snitchwatch/pull/470)
- Analyze rules also flags duplicate rules and over-broad allow rules that take precedence over narrower
  ones. Findings cite the rules involved, change nothing, and are worded as possible where they depend on
  regular expressions.
  [#472](https://github.com/bearyjd/snitchwatch/pull/472)
- Keyboard and accessible-name tests now cover the History and Host Firewall pages. Host Firewall zone
  cards were skipped by Tab and can now be focused and chosen with the keyboard.
  [#473](https://github.com/bearyjd/snitchwatch/pull/473)
- Review fixes for the pages above. The upstream-loss gap label no longer implies a count. Cloning a rule the
  editor cannot express explains why instead of doing nothing. `country:` chips are flagged when they match
  nothing, and equivalent chips such as `port:080` and `port:80` are deduplicated. Identical timed rules are no
  longer called duplicates. The pivot banner words an IP address correctly. A lost or late Clear or retention
  reply keeps its outcome visible. Status shows a daemon as Healthy only for the healthy report, and its state
  words carry accessible names. Checked with headless Qt tests only, with no screen reader or real display.
  [#483](https://github.com/bearyjd/snitchwatch/pull/483)

### Known-malware IP feeds

Off by default and local only. Findings are kept in memory (lost on restart), not broadcast, and not in the
analysis export. The bridge offers it only with a persistent state folder.

- When enabled, the bridge downloads the abuse.ch Feodo Tracker IP blocklist and the Spamhaus DROP IPv4 and
  IPv6 lists at runtime, caches them locally, and checks each new connection destination. Hits appear on a
  read-only Threat Feeds page. A feed is refreshed about every 6 hours, never more than once an hour, and a
  failed refresh keeps the previous list until it expires. Parsing rejects a malformed list in full. The bridge
  advertises `threatFeedsV1` only when the feature is available, and older bridges show an update message. The
  Spamhaus terms for this use and the 6 hour interval are an open maintainer decision. The feed download
  against the real hosts was not tested, only a fake fetcher.
  [#484](https://github.com/bearyjd/snitchwatch/pull/484)
- Each finding offers a Deny action that only opens the rule editor, prefilled for you to review and save;
  nothing is blocked automatically. For a listed range, a second action shows what the range covers first.
  One desktop notice with a count is posted at most every 10 minutes, with no address or feed name, and is
  held while silent mode is on. This is a desktop-side change with no wire change. Tested with headless Qt
  tests; no notification or real display was observed.
  [#486](https://github.com/bearyjd/snitchwatch/pull/486)
- Consent now covers the specific feed list shown at enablement. A changed set of feeds
  requires fresh consent before fetching resumes. Lists expire after three days.
  Disabling removes consent and cached lists but preserves the hourly fetch limit.
  [#489](https://github.com/bearyjd/snitchwatch/pull/489)

### Profile history

- Profiles has a collapsed **Recent changes** section with older-page navigation, local timestamps,
  gap notices and a confirmed Clear action. The bridge keeps up to 200 records for 90 days and
  records startup, activation, deactivation and the release of a manual choice. Manual changes
  include the caller’s user ID when available. Pages and results are returned only to the requesting
  authenticated connection through `profileAuditV1`.
  [Audit writer #496](https://github.com/bearyjd/snitchwatch/pull/496) ·
  [Protocol #508](https://github.com/bearyjd/snitchwatch/pull/508) ·
  [Transition records #510](https://github.com/bearyjd/snitchwatch/pull/510) ·
  [Profile history #514](https://github.com/bearyjd/snitchwatch/pull/514)
- Recording network names starts off and requires consent. Other authenticated users can read
  the audit, and a profile tied to a place can reveal when the computer was there even without
  network names. Turning recording off erases saved names when possible and reports failures.
  Clear also reports when saved history could not be cleared.
- After activation, the audit counts rules installed, not installed and still pending when
  installation settles or 30 seconds pass. Pending summaries are retired when an activation is superseded
  or its history is cleared.
  [#515](https://github.com/bearyjd/snitchwatch/pull/515)

### Process details

- The Connections inspector has an opt-in **Process** section through `processDetailsV1`.
  Only the owning user’s authenticated session can see the redacted command line, working
  directory and parent process chain. The bridge keeps details only in bounded memory,
  for up to 15 minutes, and clears them when the setting is turned off. It retains details
  only for connections seen after opt-in. Turning off reports when the choice could not be saved.
  [Redactor #498](https://github.com/bearyjd/snitchwatch/pull/498) ·
  [Redactor tests #506](https://github.com/bearyjd/snitchwatch/pull/506) ·
  [Private capture #512](https://github.com/bearyjd/snitchwatch/pull/512) ·
  [Process inspector #516](https://github.com/bearyjd/snitchwatch/pull/516)

### Support diagnostics

- For rule commands, correlation IDs connect a GUI request to the bridge’s daemon command and reply. The bridge
  keeps a bounded, allowlisted diagnostic log, and the GUI tracks event-loop stalls and feed lag.
  [Correlation #490](https://github.com/bearyjd/snitchwatch/pull/490) ·
  [Diagnostic log #507](https://github.com/bearyjd/snitchwatch/pull/507) ·
  [GUI measurements #505](https://github.com/bearyjd/snitchwatch/pull/505)
- Status can preview and save a redacted support bundle locally. The bridge section uses
  `supportBundleV1`. If it is unavailable, you can still save the GUI section.
  Optional crash and GUI log excerpts start unchecked. The bundle excludes connection records,
  captured process details and daemon logs.
  [Bridge snapshot #511](https://github.com/bearyjd/snitchwatch/pull/511) ·
  [Preview and save #513](https://github.com/bearyjd/snitchwatch/pull/513)

### Monitoring, packaging, and reliability

- Refreshed the pinned DB-IP Country Lite source used by Flatpak packaging.
  [#509](https://github.com/bearyjd/snitchwatch/pull/509)

- The privileged security scan checks changed RPM-managed files against the booted OSTree image. Expected
  image and mutable-path changes are accounted for, and incomplete checks keep earlier findings visible.
  [RPM checks #405](https://github.com/bearyjd/snitchwatch/pull/405) ·
  [Mutable paths #409](https://github.com/bearyjd/snitchwatch/pull/409) ·
  [OSTree comparison #410](https://github.com/bearyjd/snitchwatch/pull/410) ·
  [Layered packages #411](https://github.com/bearyjd/snitchwatch/pull/411)
- Process monitor diagnostics show when OpenSnitch reports a fallback to `/proc`. Without a usable report,
  the monitor status is unknown. The eBPF build helper takes its kernel version from the target image, and
  the shipped configs point OpenSnitch at the packaged modules.
  [Diagnostics #353](https://github.com/bearyjd/snitchwatch/pull/353) ·
  [Module location #348](https://github.com/bearyjd/snitchwatch/pull/348) ·
  [Kernel matching #374](https://github.com/bearyjd/snitchwatch/pull/374)
- The bridge defaults to a Unix socket for daemon connections. Loopback TCP remains available through the
  explicit developer setting `SNITCHWATCH_DEV_TCP=1`. Per-user Unix connections are tracked separately. The
  shipped per-user service unit and its Flatpak profile were retired.
  [Unix transport #371](https://github.com/bearyjd/snitchwatch/pull/371) ·
  [Packaging #372](https://github.com/bearyjd/snitchwatch/pull/372) ·
  [Peer tracking #402](https://github.com/bearyjd/snitchwatch/pull/402)
- Kirigami is the maintained desktop shell. The legacy Tauri and browser frontends and the bridge’s static
  web routes were removed. Onboarding leaves host service control to the installed system.
  [Tauri #387](https://github.com/bearyjd/snitchwatch/pull/387) ·
  [Web frontend #388](https://github.com/bearyjd/snitchwatch/pull/388) ·
  [Onboarding #393](https://github.com/bearyjd/snitchwatch/pull/393)
- Packaging verifies the pinned OpenSnitch RPM checksum before installing it. Bridge builds update SQLite
  through the Rust SQLite bindings and pin the Rust 1.100.0 toolchain.
  [RPM verification #370](https://github.com/bearyjd/snitchwatch/pull/370) ·
  [SQLite #352](https://github.com/bearyjd/snitchwatch/pull/352) ·
  [Toolchain #394](https://github.com/bearyjd/snitchwatch/pull/394)

### System daemon integration

With a matching Tower daemon, the Rules page follows file reloads even when the rule count
stays the same. Daemon Health reports blocklist load failures and distinguishes a process
restart from a reconnect when attributing monitor fallback alerts. Older daemons retain the
rule-count hint and three-second fallback grace. These features need the matching system
image. Additional recommended rules still require real host observations.
[External dependencies #178](https://github.com/bearyjd/snitchwatch/issues/178) ·
[Fallback identity #356](https://github.com/bearyjd/snitchwatch/issues/356)

## r16.2 · 2026-11-16

- Launching Snitchwatch again raises its existing window. Set `SNITCHWATCH_ALLOW_MULTIPLE=1` for a second
  window.
  [#338](https://github.com/bearyjd/snitchwatch/pull/338) ·
  [#339](https://github.com/bearyjd/snitchwatch/pull/339)
- The GUI follows the connected daemon’s policy for `source.network` rules.
  [Bridge #341](https://github.com/bearyjd/snitchwatch/pull/341) ·
  [GUI #342](https://github.com/bearyjd/snitchwatch/pull/342)
- The release promotes the verified r16.2 candidate assets. The owner reported passing Tower checks for
  single-instance launch, the multiple-window override, unchanged Flatpak permissions, and a working
  `source.network` rule.
  [Candidate notes](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2-candidate) ·
  [Release notes](https://github.com/bearyjd/snitchwatch/releases/tag/r16.2)

## r16.1 · 2026-11-07

- Reduced GUI idle wakeups while the window is hidden or minimized. Bridge link changes refresh GUI state,
  and the bridge reuses its NetworkManager proxy.
  [Idle wakeups #315](https://github.com/bearyjd/snitchwatch/pull/315) ·
  [NetworkManager #312](https://github.com/bearyjd/snitchwatch/pull/312)
- Added optional on-screen text tracing with `SNITCHWATCH_TEXT_TRACE`.
  [#316](https://github.com/bearyjd/snitchwatch/pull/316)
- The release includes the GUI work previewed in r16-candidate and promotes the verified r16.1 candidate
  assets. CI and provenance checks passed. On-device runtime acceptance was pending at publication.
  [Candidate notes](https://github.com/bearyjd/snitchwatch/releases/tag/r16.1-candidate) ·
  [Release notes](https://github.com/bearyjd/snitchwatch/releases/tag/r16.1)

## r16-candidate · 2026-11-01

- Refreshed the desktop layout across Connections, Rules, dialogs, and the inspector. Added selectable text
  and row copy menus, and expanded keyboard navigation across prompts, lists, the map, and the learning
  review.
  [Selectable text #284](https://github.com/bearyjd/snitchwatch/pull/284) ·
  [Styling #286](https://github.com/bearyjd/snitchwatch/pull/286) ·
  [Prompt keyboard control #258](https://github.com/bearyjd/snitchwatch/pull/258) ·
  [List navigation #278](https://github.com/bearyjd/snitchwatch/pull/278)
- Improved the connection map with pan, zoom, geographic drilldown, and previews of the exact scope of a
  connection action. The bundle includes country geodata, with optional city data from a local database.
  [Country data #212](https://github.com/bearyjd/snitchwatch/pull/212) ·
  [Map #217](https://github.com/bearyjd/snitchwatch/pull/217) ·
  [City data #218](https://github.com/bearyjd/snitchwatch/pull/218) ·
  [Drilldown #219](https://github.com/bearyjd/snitchwatch/pull/219)
- Added a private export of the cached connection summary for analysis, clearer group verdict counts and
  tray status, and an About page.
  [Export #223](https://github.com/bearyjd/snitchwatch/pull/223) ·
  [Group counts #228](https://github.com/bearyjd/snitchwatch/pull/228) ·
  [Tray state #235](https://github.com/bearyjd/snitchwatch/pull/235) ·
  [About #265](https://github.com/bearyjd/snitchwatch/pull/265)
- The Connections view starts with routine background traffic collapsed, leaving exceptions visible. Daemon
  Health displays the Tower deny-mode state when available.
  [Connections #234](https://github.com/bearyjd/snitchwatch/pull/234) ·
  [Deny status #241](https://github.com/bearyjd/snitchwatch/pull/241)
- The Flatpak requests host scans through a constrained broker. The Scan page shows scan outcomes and keeps
  failed results visible.
  [Broker #209](https://github.com/bearyjd/snitchwatch/pull/209) ·
  [Scan results #260](https://github.com/bearyjd/snitchwatch/pull/260) ·
  [Failure display #264](https://github.com/bearyjd/snitchwatch/pull/264)
- Published as a prerelease. The next stable GUI tag was r16.1.
  [Candidate notes](https://github.com/bearyjd/snitchwatch/releases/tag/r16-candidate)

## r15.1 · 2026-10-24

- Restored allow as the default to avoid blocking routine DNS traffic. Deny remains an explicit opt-in and
  existing deny rules keep working. Hosts with a locally changed daemon default may need that setting
  updated to allow. The paired image uses Bazzite 44.20261023 with kernel 7.2.9.
- Learning mode collects activity during a learning session for review and lets users choose which suggested
  rules to apply. The GUI also shows friendly program names and limits desktop notifications to one per
  program and host per hour.
  [Learning #199](https://github.com/bearyjd/snitchwatch/pull/199) ·
  [Program names #193](https://github.com/bearyjd/snitchwatch/pull/193) ·
  [Notifications #190](https://github.com/bearyjd/snitchwatch/pull/190)
- Promotes the verified r15.1 candidate assets. The release was authorized based on prior r15 use. A
  separate r15.1 boot acceptance was pending at publication.
  [Candidate notes](https://github.com/bearyjd/snitchwatch/releases/tag/r15.1-candidate) ·
  [Release notes](https://github.com/bearyjd/snitchwatch/releases/tag/r15.1)

## r15 · 2026-10-22

- Moved packaged daemon communication to the system Unix socket. The paired image set unanswered traffic to
  deny by default. It allowed OS image updates and `systemd-resolved` DNS through always-on rules. Flatpak
  and fwupd updates needed a GUI verdict under that default.
  [#166](https://github.com/bearyjd/snitchwatch/pull/166)
- Recommended rules are bound to their service accounts by name, failed recommended installs are cleaned up,
  and obsolete recommendations have a removal list.
  [Service accounts #161](https://github.com/bearyjd/snitchwatch/pull/161) ·
  [Cleanup #149](https://github.com/bearyjd/snitchwatch/pull/149) ·
  [Obsolete rules #181](https://github.com/bearyjd/snitchwatch/pull/181)
- Repeated connection rows can collapse into a group. Rules and Profiles show the results of save, toggle,
  and delete actions, including refusals. Unanswered prompts log the program and destination with escaped
  control characters.
  [Connections #167](https://github.com/bearyjd/snitchwatch/pull/167) ·
  [Rules #163](https://github.com/bearyjd/snitchwatch/pull/163) ·
  [Profiles #169](https://github.com/bearyjd/snitchwatch/pull/169) ·
  [Prompt logs #186](https://github.com/bearyjd/snitchwatch/pull/186)
- Hardened private state files and configuration paths, and updated TLS certificate dependencies for
  RUSTSEC-2026-0382 and RUSTSEC-2026-0381.
  [Private state #168](https://github.com/bearyjd/snitchwatch/pull/168) ·
  [Config paths #180](https://github.com/bearyjd/snitchwatch/pull/180) ·
  [TLS #185](https://github.com/bearyjd/snitchwatch/pull/185)
- Includes the GUI changes previewed in r14-candidate and promotes the verified r15 candidate assets. r15
  was the next stable GUI release after r13.
  [Candidate notes](https://github.com/bearyjd/snitchwatch/releases/tag/r15-candidate) ·
  [Release notes](https://github.com/bearyjd/snitchwatch/releases/tag/r15)

## r14-candidate · 2026-10-14

- Added hierarchical connection browsing, filters, a connection inspector and map, plus rule actions from
  the monitor. Recommended rules were grouped by trust boundary.
  [Connection tree #137](https://github.com/bearyjd/snitchwatch/pull/137) ·
  [Filters #143](https://github.com/bearyjd/snitchwatch/pull/143) ·
  [Inspector #144](https://github.com/bearyjd/snitchwatch/pull/144) ·
  [Map #145](https://github.com/bearyjd/snitchwatch/pull/145) ·
  [Rule actions #141](https://github.com/bearyjd/snitchwatch/pull/141) ·
  [Recommendations #135](https://github.com/bearyjd/snitchwatch/pull/135)
- Legacy broad-DNS requests now receive an immediate refusal when consent is missing.
  [#132](https://github.com/bearyjd/snitchwatch/pull/132)
- The GUI bundle was published as a prerelease. The r14 image shipped separately.
  [Candidate notes](https://github.com/bearyjd/snitchwatch/releases/tag/r14-candidate)

## r13 · 2026-10-12

- Activating the broad `systemd-resolved` DNS recommendation now requires explicit consent. The GUI shows a
  disclosure and submits a bridge-issued ticket once the user confirms the specific action. Older bridges
  leave this option unavailable.
  [#128](https://github.com/bearyjd/snitchwatch/pull/128)
- The paired image defaulted to allow on unanswered prompts or loss of the GUI or daemon. Acceptance on the
  paired image covered IPv4 and IPv6 allow and deny verdicts, authorization, DNS consent, and migration and
  rollback.
  [Release notes](https://github.com/bearyjd/snitchwatch/releases/tag/r13)
- Promotes the verified r13 candidate assets. Two limitations at release were a delayed refusal reply for
  older clients and a recommended rule that could stay active in memory when OpenSnitch failed to save it.
  [Candidate notes](https://github.com/bearyjd/snitchwatch/releases/tag/r13-candidate) ·
  [Delayed refusal #129](https://github.com/bearyjd/snitchwatch/issues/129) ·
  [Failed save #130](https://github.com/bearyjd/snitchwatch/issues/130)

## v0.1.1 · 2026-10-06

- Added the bridge protocol support used by Kirigami’s external decision client. The GUI connects to the
  installed bridge and waits for an explicit authentication acknowledgement before handling verdicts.
  [External client #38](https://github.com/bearyjd/snitchwatch/pull/38) ·
  [Protocol release #40](https://github.com/bearyjd/snitchwatch/pull/40)
- Published a reproducible x86_64 bridge tarball with its systemd user unit, checksum, and build provenance.
  [Release notes](https://github.com/bearyjd/snitchwatch/releases/tag/v0.1.1)

## v0.1.0 · 2026-10-04

- First published x86_64 bridge tarball. It includes the headless bridge for OpenSnitch and its systemd user
  unit, with a recorded toolchain, checksum, and build provenance. A second build reproduced the same bytes.
  [Release notes](https://github.com/bearyjd/snitchwatch/releases/tag/v0.1.0)
