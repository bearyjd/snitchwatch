// Snitchwatch — Kirigami shell entry point.
//
// The application window and page stack. App identity is bound from the Rust
// `AppInfo` QObject (no hardcoded strings in QML).
import QtQuick
import QtQuick.Window
import QtQuick.Layouts
import QtQuick.Controls as Controls
import Qt.labs.platform as Labs
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    title: appInfo.appName
    width: 900
    height: 640
    minimumWidth: 500
    minimumHeight: 400

    // Rust-owned application identity (Task 5 proof of the Rust->QML binding).
    AppInfo {
        id: appInfo
    }

    // Live-wiring hub (Task 13). Owns the app-level bridge status surface and is
    // the single inbound sink the models' request signals feed. The external
    // bridge client is started in `main.rs` before this QML loads; `refresh()`
    // reflects its reconnecting service state.
    BridgeFeed {
        id: bridgeFeed
    }
    // Who holds opensnitchd's single prompt slot (PromptSlotBanner below).
    PromptSlotStatus {
        id: promptSlotStatus
    }
    // Banner tick, only while the window is shown (ShownTicker.qml).
    ShownTicker { id: shownTicker; window: root; feed: bridgeFeed; slot: promptSlotStatus }
    readonly property alias shownTickerRef: shownTicker
    readonly property alias alertHostRef: alertHost
    // QML ids are lexical names, not properties on `root`. Components below
    // need explicitly named root properties to inject these objects without
    // accidentally self-binding a same-named page property.
    property var bridgeFeedRef: bridgeFeed
    property var daemonRefs: ({ stats: trafficModel, health: daemonHealthModel })
    // Exposed for the headless probe (tests/honest_ui_main_banner_qml.rs).
    property alias bridgeStatusLabel: bridgeStatusLabel

    // Core-loop connection model (Task 6). Owned here so its lifetime spans the
    // window; pages bind to it. Its live outbound feed is started in the
    // window's Component.onCompleted via startBridgeFeed().
    ConnectionsModel {
        id: connectionsModel
    }
    property var connectionsModelRef: connectionsModel
    // For page components, whose own `geoModel` property would shadow the id.
    property var geoModelRef: geoModel
    // Page navigation that first pops any pushed page (see StackNav.qml).
    StackNav {
        id: nav
        stack: root.pageStack
    }

    // "Make a rule…" requests (PR #111 review, OQ1). Owned here, not by the
    // Connections page: the drawer's pageStack.replace destroys that page, and
    // a request's outcome must still arrive. The notice is fixed text only.
    MakeRuleController {
        id: makeRuleController
        Component.onCompleted: startBridgeFeed()
    }
    property var makeRuleControllerRef: makeRuleController
    // Page replacement must not destroy an admitted local Save or its outcome.
    AnalysisExportController { id: analysisExportController; objectName: "analysisExportController"; Component.onCompleted: startBridgeFeed() }
    AnalysisExportSheet { id: analysisExportSheet; controller: analysisExportController; windowShown: shownTicker.shown }
    PromptReviewSheet { id: promptReviewSheet; model: root.connectionsModelRef; bridgeFeed: root.bridgeFeedRef; answers: promptSlotBanner; onExplained: text => root.showPassiveNotification(text, "long") }
    readonly property alias analysisExport: analysisExportSheet
    MakeRuleOutcomes {
        controller: makeRuleController
        shownInPlace: function (rowId) {
            const page = root.pageStack.currentItem;
            return !!page && !!page.makeRuleSheet && page.makeRuleSheet.shows(rowId);
        }
        onNotice: text => root.showPassiveNotification(text, "long")
    }

    // Per-country geographic breakdown (Geo panel). Same lifetime/ownership
    // shape as connectionsModel; outbound feed started alongside the others
    // below via startBridgeFeed().
    GeoModel {
        id: geoModel
    }

    // Blocklists tab models (Task 9). Outbound feeds started alongside the
    // others below; the subscribe/unsubscribe request signal is routed to the
    // bridge inbound via the Connections block further down.
    BlocklistsModel {
        id: blocklistsModel
    }
    BlocklistEntriesModel {
        id: blocklistEntriesModel
    }

    // Rules tab model (Task 10). Outbound feed started below; rule-change
    // request signal routed to the bridge inbound via the Connections block.
    RulesModel {
        id: rulesModel
    }

    // Traffic tab model (Task 11). Outbound feed started alongside the
    // others below; read-only (no request signal to route back).
    TrafficModel {
        id: trafficModel
    }
    // Profiles tab model (switchable "At Home"/"Public Wi-Fi"/"Office"
    // firewall profiles, with network-based auto-activation on the bridge
    // side). Outbound feed started below; profile-change request signal
    // routed to the bridge inbound via the Connections block further down.
    ProfilesModel {
        id: profilesModel
    }
    // Recommended background-service rules (prompt-slot D): opt-in rules the
    // bridge adds and removes; the request signal is routed below.
    CuratedDefaultsModel {
        id: curatedDefaultsModel
    }

    Connections {
        target: bridgeFeed
        function onOkChanged() {
            profilesModel.refreshAuditSession();
            if (!bridgeFeed.ok) { curatedDefaultsModel.resetBridgeSession(); trafficModel.resetDaemonStats(); }
        }
    }
    Connections { target: daemonHealthModel; function onDaemonDownChanged() { trafficModel.setDaemonDown(daemonHealthModel.daemonDown); } }

    // First-run onboarding wizard (Task 12). Owns daemon-detection state; the
    // onboarding page itself is pushed/popped below based on `state`.
    WizardController {
        id: wizardController
    }

    ProcessDetailsSession { id: processDetailsControl }

    // Settings & Diagnostics (Tasks 15, 16). Autostart toggle + crash-log
    // viewer; both are plain-file-backed, no bridge dependency.
    SettingsController {
        id: settingsController
    }
    // The rule buttons' states depend on the default duration; the model
    // re-reads it (once) when Settings publish a change.
    Connections {
        target: settingsController
        function onDefaultDurationChanged() { connectionsModel.refreshLevelRuleDuration(); }
    }

    // Desktop notification dispatch (Task 17). `windowActive` is a live
    // binding so the 5-second-grace-period check in Rust always sees this
    // window's current active state, not a stale snapshot.
    NotificationController {
        id: notificationController
        windowActive: root.active
        // A prompt of this session is asked by the alert; if the alert is not
        // the active window after the grace period, a notice is the fallback.
        alertActive: alertHost.alertFocused
    }

    // Tray icon state feed (Task 18). The actual `SystemTrayIcon` is declared
    // further down; this object only derives its tooltip/menu-label text from
    // the bridge's `TrayState`.
    TrayController {
        id: trayController
    }

    // Component B's privileged-tier scanner report (Phase 6). No bridge
    // dependency — triggers an on-demand pkexec-gated deep scan and exposes
    // its JSON report; see scanner_controller.rs's module doc.
    ScannerController {
        id: scannerController
    }

    // Learning mode's review page state (L4b). Lives here so a running batch
    // survives navigating away; it reads nothing until the page asks.
    LearningReviewController {
        id: learningReviewController
    }

    // Daemon/kernel readiness diagnostics (Task 8/9). Polls the bridge for
    // opensnitchd reachability and kernel prerequisite health; the banner
    // and DaemonHealthPage below both bind to this.
    DaemonHealthModel {
        id: daemonHealthModel
        Component.onCompleted: startBridgeFeed()
    }

    // Deny-mode status from the tower helper's snapshot, display only; the
    // Daemon Health page refreshes it while shown.
    DenyStatusModel {
        id: denyStatusModel
    }

    // Guards against pushing the onboarding page more than once and against
    // popping when it was never pushed (e.g. "Continue anyway" already
    // dismissed it before a stray stateChanged fires).
    property bool onboardingShown: false

    Component {
        id: onboardingPageComponent
        OnboardingPage {
            controller: wizardController
            onDismissed: {
                root.onboardingShown = false;
                root.pageStack.pop();
            }
        }
    }

    // Show the wizard only when detection actually finds a problem — the
    // controller's optimistic default (`connected`) means a healthy daemon
    // never triggers this at all (no `stateChanged` fires if probe() confirms
    // the default). Never blocks the window permanently: `OnboardingPage`'s
    // "Continue anyway" button and this same handler's pop-on-connected path
    // both let the user past it.
    Connections {
        target: wizardController
        function onStateChanged() {
            if (wizardController.state !== "connected" && !root.onboardingShown) {
                root.onboardingShown = true;
                nav.push(onboardingPageComponent);
            } else if (wizardController.state === "connected" && root.onboardingShown) {
                root.onboardingShown = false;
                root.pageStack.pop();
            }
        }
    }

    // Task 13 live wiring. The bridge is already started (main.rs); here we (a)
    // reflect its status into the banner, and (b) start each model's outbound
    // feed task. startBridgeFeed()/refresh() are no-ops when the bridge failed
    // to start, so a degraded bridge still yields a working (if empty) window.
    Component.onCompleted: {
        bridgeFeed.refresh();
        bridgeFeed.startBridgeFeed();
        connectionsModel.startBridgeFeed();
        blocklistsModel.startBridgeFeed();
        blocklistEntriesModel.startBridgeFeed();
        rulesModel.startBridgeFeed();
        trafficModel.startBridgeFeed();
        profilesModel.startBridgeFeed();
        curatedDefaultsModel.startBridgeFeed();
        geoModel.startBridgeFeed();
        wizardController.probe();
        settingsController.refreshPreferences();
        notificationController.startBridgeFeed();
        // A second launch while QML was loading is answered (raised) here.
        notificationController.startRaiseFeed();
        trayController.startBridgeFeed();
        promptSlotStatus.startBridgeFeed();
        // SNITCHWATCH_DEMO=1 only (the model ignores the call otherwise).
        if (appInfo.demoMode) {
            connectionsModel.loadDemoRows();
            geoModel.loadDemoRows();
            curatedDefaultsModel.loadDemoGroups();
            profilesModel.loadAuditDemo();
        }
    }

    // Review screenshots (demo mode only); see ScreenshotRunner.qml.
    ScreenshotRunner {
        window: root
        dir: appInfo.screenshotDir
        alertWindow: alertHost.alert
        historyController: historyController
        pages: ({
            connections: connectionsPageComponent,
            rules: rulesPageComponent,
            blocklists: blocklistsPageComponent,
            curatedGroups: curatedGroupsPageComponent,
            recommendedRules: recommendedRulesPageComponent,
            about: aboutPageComponent,
            silentMode: silentModePageComponent,
            history: historyPageComponent,
            changes: changesPageComponent,
            profiles: profilesPageComponent
        })
    }

    // Standalone alerts and presentation preferences.
    AlertHost {
        id: alertHost
        settings: settingsController
        bridgeFeed: bridgeFeed
        model: connectionsModel
        onNotice: text => root.showPassiveNotification(text, "long")
    }

    // First-run step asking how new connections are treated when nobody is
    // asked. Shown once, while nothing has been chosen yet.
    property bool silentStepShown: false
    Component {
        id: silentModePageComponent
        SilentModePage {
            settings: settingsController
            onDone: {
                root.silentStepShown = false;
                // Offer the rule groups next, only when the bridge sends them.
                if (curatedDefaultsModel.grouped) {
                    nav.replace(curatedGroupsPageComponent);
                } else {
                    root.pageStack.pop();
                }
            }
            onReviewRecommendedRules: {
                root.silentStepShown = false;
                nav.replace(recommendedRulesPageComponent);
            }
        }
    }
    Component {
        id: curatedGroupsPageComponent
        CuratedGroupsPage {
            model: curatedDefaultsModel
            onDone: root.pageStack.pop()
        }
    }
    Connections {
        target: settingsController
        function onPreferencesLoadedChanged() {
            if (settingsController.silentMode === "" && !appInfo.demoMode && !root.silentStepShown) {
                root.silentStepShown = true;
                nav.push(silentModePageComponent);
            }
        }
    }

    BridgeRequests {
        bridgeFeed: root.bridgeFeedRef
        blocklists: blocklistsModel
        rules: rulesModel
        profiles: profilesModel
        curatedDefaults: curatedDefaultsModel
        tray: trayController
    }

    // App-level bridge status. Hidden while the bridge is healthy; otherwise
    // one fixed sentence for the link state the Rust runtime reports
    // (`bridgeFeed.linkState`: connecting, retrying, failed or stopped), so the
    // banner never claims the client keeps retrying while it is only starting
    // or after it gave up. Floats above pageStack so it's visible on any tab.
    // `statusText` carries the bridge runtime's own error message, so it sits
    // in a PlainText label under the fixed-text message, never in it (issue
    // #51: InlineMessage renders its text as markup), and the sentence is
    // never chosen from it.
    ColumnLayout {
        id: bridgeBanner
        z: 999; property bool textTraceable: true
        anchors {
            top: parent.top
            left: parent.left
            right: parent.right
            margins: Kirigami.Units.smallSpacing
        }
        visible: !bridgeFeed.ok
        spacing: 0

        Kirigami.InlineMessage {
            objectName: "bridgeMessage-connecting"
            Layout.fillWidth: true
            visible: bridgeFeed.linkState === "connecting"
            type: Kirigami.MessageType.Information
            text: "Snitchwatch is connecting to its background service."
        }
        Kirigami.InlineMessage {
            objectName: "bridgeMessage-retrying"
            Layout.fillWidth: true
            visible: bridgeFeed.linkState === "retrying"
            type: Kirigami.MessageType.Warning
            text: "Snitchwatch can't reach its background service. It keeps retrying."
        }
        Kirigami.InlineMessage {
            objectName: "bridgeMessage-failed"
            Layout.fillWidth: true
            visible: bridgeFeed.linkState === "failed"
            type: Kirigami.MessageType.Error
            text: "Snitchwatch couldn't start its connection to the background service. Restart Snitchwatch to try again."
        }
        Kirigami.InlineMessage {
            objectName: "bridgeMessage-stopped"
            Layout.fillWidth: true
            visible: bridgeFeed.linkState === "stopped"
            type: Kirigami.MessageType.Error
            text: "Snitchwatch's connection to its background service has ended. Restart Snitchwatch to connect again."
        }
        Rectangle {
            Layout.fillWidth: true
            implicitHeight: bridgeStatusLabel.implicitHeight + Kirigami.Units.smallSpacing * 2
            color: Kirigami.Theme.backgroundColor

            Controls.Label {
                id: bridgeStatusLabel
                anchors.fill: parent
                anchors.margins: Kirigami.Units.smallSpacing
                wrapMode: Text.Wrap
                textFormat: Text.PlainText; property bool textTraceable: false
                text: bridgeFeed.statusText
            }
        }
    }

    // Daemon/kernel readiness banner — distinct from bridgeBanner above:
    // bridgeBanner covers the bridge PROCESS failing to start; this covers
    // the bridge running fine but opensnitchd/kernel prerequisites not
    // being met. See docs/superpowers/specs/2026-07-14-daemon-kernel-diagnostics-design.md.
    Kirigami.InlineMessage {
        id: daemonHealthBanner
        z: 999; property bool textTraceable: true
        anchors {
            top: bridgeBanner.visible ? bridgeBanner.bottom : parent.top
            left: parent.left
            right: parent.right
            margins: Kirigami.Units.smallSpacing
        }
        type: Kirigami.MessageType.Warning
        visible: daemonHealthModel.hasProblem
        text: daemonHealthModel.statusSummary
        actions: [
            Kirigami.Action {
                text: "Details"
                onTriggered: nav.replaceMain(daemonHealthPageComponent)
            }
        ]
    }

    // Pending-decision-exposure warning — distinct from both banners above:
    // this covers neither the bridge nor opensnitchd being unhealthy, but a
    // known *upstream* opensnitchd limitation (evilsocket/opensnitch#1644):
    // its AskRule dispatch serializes on a single global flag, so while any
    // one decision is outstanding, every other new connection silently gets
    // the daemon's DefaultAction applied with no signal Snitchwatch can
    // observe. This banner only narrows the exposure window (by prompting
    // the user to respond) — it cannot detect or close it. See
    // docs/superpowers/plans/2026-08-05-pending-decision-exposure-warning.md.
    Kirigami.InlineMessage {
        id: pendingExposureBanner
        z: 999; property bool textTraceable: true
        anchors {
            top: daemonHealthBanner.visible ? daemonHealthBanner.bottom
                : (bridgeBanner.visible ? bridgeBanner.bottom : parent.top)
            left: parent.left
            right: parent.right
            margins: Kirigami.Units.smallSpacing
        }
        type: Kirigami.MessageType.Warning
        readonly property int pendingAgeThresholdSecs: 10
        // opensnitchd caps a single AskRule at 120s and unconditionally
        // clears isAsking once that fires (vendor/opensnitch/daemon/ui/
        // client.go:366, main.go:458-459) — past that, the exposure window
        // this banner warns about is already closed even though a row can
        // stay "pending" in Snitchwatch's own cache indefinitely on a bridge
        // older than #39 (such as the published v0.1.1 tarball), which has no
        // reaper for a cancelled/dropped verdict oneshot. Newer bridges remove
        // the row when the ask is cancelled; this ceiling stays for the older
        // ones. Without this ceiling the banner would count up forever and
        // its claim would go from true to false with no visible change —
        // worse than no banner, since it trains the user to ignore a real
        // warning.
        readonly property int pendingAgeCeilingSecs: 120
        readonly property int pendingAgeSecs: root.connectionsModelRef.oldestPendingAgeSecs
        readonly property int pendingCount: root.connectionsModelRef.pendingCount
        // A bridge that reports the prompt slot gets PromptSlotBanner instead.
        visible: !promptSlotStatus.supported
            && pendingAgeSecs >= pendingAgeThresholdSecs && pendingAgeSecs < pendingAgeCeilingSecs
        // Deliberately does not say "silently allowed": that's only true
        // under DefaultAction: allow. The packaged configs ship `allow`
        // (CLAUDE.md's settled decision #5, owner decision 2026-10-25), but
        // an operator may opt in to `deny`, where the real effect is
        // "silently denied" (a legitimate connection blackholed with no
        // signal). Neither direction is
        // hardcoded here since the configured default isn't threaded to the
        // UI (Codex review finding); "allowed or denied" stays accurate
        // regardless of DefaultAction.
        text: (pendingCount > 1
                ? (pendingCount + " decisions are pending (oldest " + pendingAgeSecs + "s)")
                : ("A decision has been pending for " + pendingAgeSecs + "s"))
            + ". Until you respond, other new connections may be silently allowed or denied"
            + " without your review — this is a known opensnitchd limitation, not a"
            + " Snitchwatch bug."
    }

    // Prompt-slot plan part A and #78: which prompt holds the slot, what it
    // costs, and that a pause can't get past it (older bridges: the above).
    PromptSlotBanner {
        id: promptSlotBanner
        z: 999
        anchors {
            top: daemonHealthBanner.visible ? daemonHealthBanner.bottom
                : (bridgeBanner.visible ? bridgeBanner.bottom : parent.top)
            left: parent.left
            right: parent.right
            margins: Kirigami.Units.smallSpacing
        }
        status: promptSlotStatus
        model: root.connectionsModelRef
        bridgeFeed: root.bridgeFeedRef
        onExplained: text => root.showPassiveNotification(text, "long")
        onReviewRequested: rowId => promptReviewSheet.show(rowId)
    }

    // Learning mode (phase L2): on every page while a window runs, below the
    // banners above.
    LearningBanner {
        id: learningBanner
        z: 998
        anchors {
            top: promptSlotBanner.visible ? promptSlotBanner.bottom
                : (pendingExposureBanner.visible ? pendingExposureBanner.bottom
                : (daemonHealthBanner.visible ? daemonHealthBanner.bottom
                : (bridgeBanner.visible ? bridgeBanner.bottom : parent.top)))
            left: parent.left
            right: parent.right
            margins: Kirigami.Units.smallSpacing
        }
        settings: settingsController
        onReviewRequested: nav.replaceMain(learningReviewPageComponent)
    }

    // Keeps oldestPendingAgeSecs (and so pendingExposureBanner above) and
    // the held-back notice counts live; see PendingAgeTicker.qml. At window
    // scope, not inside the banner it drives (invisible exactly when its
    // ticks matter most).
    PendingAgeTicker { connections: root.connectionsModelRef }

    // Page components, swapped into pageStack by the drawer actions below.
    Component {
        id: connectionsPageComponent
        ConnectionsPage {
            processDetailsController: processDetailsControl
            demoProcessDetails: appInfo.demoMode
            model: root.connectionsModelRef
            geoModel: root.geoModelRef
            bridgeFeed: root.bridgeFeedRef
            makeRuleController: root.makeRuleControllerRef
            onAnalysisExportRequested: analysisExportSheet.open()

            // Rule-match diagnostics "Show rule" jump (Parity 4): navigate to
            // the Rules tab and open the matched rule's detail sheet
            // directly, using the page instance `nav.replaceMain` returns
            // rather than a separate lookup/scroll step.
            onShowRuleRequested: function(ruleName) {
                const rulesPage = nav.replaceMain(rulesPageComponent);
                rulesPage.openRuleByName(ruleName);
            }

            // "Simulate this connection": same route, to the Simulate sheet,
            // prefilled with what the inspected row carries.
            onSimulateConnectionRequested: function(prefillJson) {
                const rulesPage = nav.replaceMain(rulesPageComponent);
                rulesPage.openSimulator(prefillJson);
            }
        }
    }
    Component {
        id: blocklistsPageComponent
        BlocklistsPage {
            model: blocklistsModel
            entriesModel: blocklistEntriesModel
            listLoadWarning: daemonHealthModel.listLoadWarning
        }
    }
    Component {
        id: rulesPageComponent
        RulesPage {
            model: rulesModel
            curatedModel: curatedDefaultsModel
        }
    }
    Component {
        id: hostFirewallPageComponent
        HostFirewallPage {
            controller: hostFirewallController
            Component.onCompleted: controller.start()
        }
    }
    FirewallController { id: hostFirewallController }
    HistoryController { id: historyController }
    HistoryController { id: changesHistoryController }
    Component {
        id: changesPageComponent
        ChangesPage {
            id: changesPage
            routeActive: root.pageStack.currentItem === changesPage
            history: changesHistoryController
            bridgeConnected: bridgeFeed.ok
            onHistoryRequested: nav.replaceMain(historyPageComponent)
            onDraftRequested: prefillJson => root.openRuleEditor(prefillJson)
        }
    }

    Component {
        id: historyPageComponent
        HistoryPage {
            controller: historyController
            liveFirewallJson: hostFirewallController.liveError ? "" : hostFirewallController.liveJson
        }
    }
    ThreatFeedsController { id: threatFeedsController }

    Component {
        id: threatFeedsPageComponent
        ThreatFeedsPage { controller: threatFeedsController; onDenyDestinationRequested: (address, asNetwork) => { if (!nav.replaceMain(rulesPageComponent).openDenyDestination(address, asNetwork)) root.showPassiveNotification("Snitchwatch can't make a rule for that address.", "long"); } }
    }
    Component {
        id: trafficPageComponent
        TrafficPage {
            model: trafficModel
        }
    }
    Component {
        id: profilesPageComponent
        ProfilesPage {
            model: profilesModel
            scheduleRules: rulesModel
            scheduleBridge: bridgeFeed
        }
    }
    Component {
        id: recommendedRulesPageComponent
        RecommendedRulesPage {
            model: curatedDefaultsModel
        }
    }
    Component {
        id: diagnosticsPageComponent
        DiagnosticsPage {
            processDetailsController: processDetailsControl
            demoProcessDetails: appInfo.demoMode
            controller: settingsController
            geoModel: root.geoModelRef
        }
    }
    Component {
        id: geoPageComponent
        GeoPage {
            model: geoModel
        }
    }
    Component {
        id: scannerPageComponent
        ScannerPage {
            controller: scannerController
        }
    }
    Component {
        id: learningReviewPageComponent
        LearningReviewPage {
            controller: learningReviewController
            settings: settingsController
        }
    }
    Component {
        id: daemonHealthPageComponent
        DaemonHealthPage {
            model: daemonHealthModel
            denyStatus: denyStatusModel
        }
    }
    Component {
        id: statusPageComponent
        StatusPage {
            bridge: bridgeFeed
            daemonHealth: daemonHealthModel
            traffic: trafficModel
            blocklists: blocklistsModel
            onOpenPage: key => root.globalDrawer.openPage(key)
        }
    }
    Component {
        id: aboutPageComponent
        AboutPage { daemonConnected: bridgeFeed.ok && !daemonHealthModel.daemonDown && trafficModel.statsReceived; daemonVersion: trafficModel.daemonVersion }
    }
    // A new prompt does NOT raise this window. The alert (AlertHost.qml ->
    // AlertWindow.qml) is its own window, independent of this one: in "Ask me"
    // it asks whether this window is shown or hidden to the tray (if the alert
    // is still not the active window after 5 s, NotificationController posts
    // a desktop notice for the prompt), and in
    // "Allow/Deny and record" the prompt is answered silently, so raising the
    // main window for it would be the interruption silent mode exists to avoid.
    // `raiseAndActivate()` below is still how the tray and a notification's
    // "Review" action bring this window back.

    // The rule editor for a connection (P2.1): go to the Rules tab and open
    // the editor prefilled from the simulator's prefill form
    // (`ConnectionsModel.simulationPrefillJson`), the way "Simulate this
    // connection" opens the Simulate sheet. Returns whether it opened.
    function openRuleEditor(prefillJson) {
        const rulesPage = nav.replaceMain(rulesPageComponent);
        return rulesPage.openEditor(prefillJson);
    }

    // Shared raise/focus helper (Task 7 requirement 1). Used by the tray and
    // by the "Review" action on a desktop notification (Task 17): one place
    // that needs the manual fullscreen-focus verification (2026-07-11, real
    // Plasma Wayland session; see the 2026-07-04 plan's Task 7 checklist).
    // Under the compositor's focus-stealing prevention it may be refused.
    function raiseAndActivate() {
        if (root.visibility === Window.Minimized || root.visibility === Window.Hidden)
            root.showNormal();
        root.raise();
        root.requestActivate();
    }

    // Task 17's fallback path: the user clicked "Review" on a desktop
    // notification. Bring the window back.
    Connections {
        target: notificationController
        function onReviewRequested() {
            root.raiseAndActivate();
        }
        // A second launch (single_instance.rs): show this window instead.
        function onRaiseRequested() {
            root.raiseAndActivate();
        }
    }

    // SNITCHWATCH_TEXT_TRACE=1 only: logs on-screen text changes (TextTrace.qml).
    Loader {
        objectName: "textTraceLoader"
        active: appInfo.textTrace
        sourceComponent: TextTrace {
            target: root.contentItem
            overlay: Controls.Overlay.overlay
            trayTooltip: trayController.tooltip
        }
    }

    // Task 18 tray icon. `Qt.labs.platform.SystemTrayIcon` (verified present
    // at /usr/lib64/qt6/qml/Qt/labs/platform in this environment) renders via
    // the platform's StatusNotifierItem support on Plasma — no cxx-qt/KDE
    // Frameworks binding layer needed.
    Labs.SystemTrayIcon {
        id: trayIcon
        visible: true
        icon.name: "security-high"
        tooltip: trayController.tooltip

        onActivated: function (reason) {
            if (reason === Labs.SystemTrayIcon.Trigger) {
                if (root.visible && !analysisExportController.saving) root.hide();
                else root.raiseAndActivate();
            }
        }

        // Flat menu in TrayMenu.qml: a nested submenu doesn't survive the
        // StatusNotifierItem/dbusmenu export on Plasma.
        menu: TrayMenu {
            controller: trayController
            window: root
            gamingHost: alertHost
            windowDismissalAllowed: !analysisExportController.saving
        }
    }

    // Close-to-tray (Task 18), matching `snitchwatch-tauri`'s
    // `on_window_event`/`CloseRequested` handler: closing the window hides it
    // instead of quitting, since the tray icon is the only way back in
    // otherwise. `Qt.quit()` above (tray menu) is the actual exit path.
    // A hidden window changes nothing about prompts: the alert is its own
    // window and still asks in "Ask me" mode.
    onClosing: function (close) {
        close.accepted = false;
        if (!analysisExportController.saving) root.hide();
    }

    // One entry per page, in GlobalDrawer.qml; it routes through `nav`.
    globalDrawer: GlobalDrawer {
        title: appInfo.appName
        nav: nav
        window: root
        pages: ({
            connections: connectionsPageComponent,
            geo: geoPageComponent,
            rules: rulesPageComponent,
            hostFirewall: hostFirewallPageComponent,
            history: historyPageComponent,
            changes: changesPageComponent,
            threatFeeds: threatFeedsPageComponent,
            blocklists: blocklistsPageComponent,
            traffic: trafficPageComponent,
            profiles: profilesPageComponent,
            recommendedRules: recommendedRulesPageComponent,
            learningReview: learningReviewPageComponent,
            scanner: scannerPageComponent,
            diagnostics: diagnosticsPageComponent,
            status: statusPageComponent,
            daemonHealth: daemonHealthPageComponent,
            about: aboutPageComponent
        })
    }

    pageStack.initialPage: nav.createPage(connectionsPageComponent)
}
