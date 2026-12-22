// Glue between the main window, the Settings values and the standalone alert
// (LS redesign phase 1), kept out of main.qml.
//
// * Publishes the Settings default duration as `Durations.defaultToken`.
// * Tells Rust (`BridgeFeed.setSilentState`) the silent mode (the property
//   `settingsController.silentMode`; Rust lets a forced-mode override win when
//   the settings file could not be written): Allow/Deny make
//   `silent_mode.rs` answer prompts without asking (new ones at arrival,
//   waiting ones when the mode is switched).
// * Owns the alert, shown whenever silent mode is off ("Ask me"). It is its
//   own window, independent of the main window: it asks whether that window
//   is visible or hidden to the tray, and nothing is answered for the user.
import QtQuick
import com.snitchwatch.shell

Item {
    id: host

    // Injected by main.qml.
    property var settings: null
    property var bridgeFeed: null
    property var model: null
    // Fixed text the alert could not send; main.qml shows it.
    signal notice(string text)

    property alias alert: alertWindow
    property alias gamingDialog: gamingDialog
    // The alert is up and has keyboard focus: the user is looking at it.
    // main.qml hands it to NotificationController, which posts a desktop
    // notice for a prompt still waiting if this is false after the grace period.
    readonly property bool alertFocused: alertWindow.visible
        && alertWindow.activeFocusItem !== null
    readonly property string mode: host.settings ? host.settings.silentMode : ""

    // Gaming Mode gates presentation only. Selecting one row from the
    // tray never re-enables automatic presentation for its successor.
    readonly property bool gamingQuiet: game.remainingSeconds > 0
    readonly property bool asks: host.mode === "" || host.mode === "off"
    readonly property bool canReviewGamingPrompt: gamingQuiet && asks
        && Boolean(bridgeFeed?.ok) && alertWindow.rowId !== ""
        && alertWindow.rowId !== alertWindow.handledRowId
    readonly property string gamingMenuText: gamingQuiet
        ? "Gaming Mode (" + gamingDialog.remainingText + " left)…" : "Gaming Mode…"
    property string manualGamingRow: ""

    GamingSession { id: game }
    GamingModeDialog { id: gamingDialog; session: game }

    Timer {
        interval: 500
        repeat: true
        running: host.gamingQuiet
        onTriggered: game.tick()
    }

    function openGamingMode() {
        gamingDialog.open();
    }

    function reviewGamingPrompt() {
        if (!canReviewGamingPrompt)
            return;
        alertWindow.dismissedRowId = "";
        manualGamingRow = alertWindow.rowId;
        alertWindow.requestActivate();
    }

    onCanReviewGamingPromptChanged: if (!canReviewGamingPrompt) manualGamingRow = ""


    Binding {
        target: Durations
        property: "defaultToken"
        value: host.settings ? host.settings.defaultDuration : "forever"
    }

    function syncSilentState() {
        if (host.bridgeFeed !== null) {
            host.bridgeFeed.setSilentState(host.mode);
        }
    }
    onModeChanged: host.syncSilentState()
    Component.onCompleted: host.syncSilentState()

    // Learning-window expiry (phase L1): about once a minute, while the GUI
    // runs, Rust saves the window's running time and ends an expired one
    // (restoring the mode it replaced). A no-op when no window is running.
    // Exposed for the idle-wakeups probe (tests/idle_wakeups_qml.rs).
    property alias learningTimer: learningTimer
    Timer {
        id: learningTimer
        interval: 60000
        repeat: true
        running: host.settings !== null
        onTriggered: host.settings.tickLearning()
    }

    AlertWindow {
        id: alertWindow
        model: host.model
        bridgeFeed: host.bridgeFeed
        active: host.asks && (!host.gamingQuiet || (host.canReviewGamingPrompt
            && host.manualGamingRow === alertWindow.rowId))
        onRowIdChanged: {
            if (host.manualGamingRow !== alertWindow.rowId)
                host.manualGamingRow = "";
        }
        onExplained: text => host.notice(text)
    }
}
