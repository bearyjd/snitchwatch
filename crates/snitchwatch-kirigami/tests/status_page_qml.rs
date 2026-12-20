//! The unified Status page (O03): one read-only overview of the signals the
//! GUI already holds. Real `DaemonHealthModel` and `BlocklistsModel`, driven
//! through `applyServerMessageJson`; the bridge and traffic objects are
//! `QtObject` fakes with the properties the page reads. The page is given no
//! history object at all: its history row is fixed text plus a link, because
//! `HistoryController` state only exists between its own `start()` and
//! `suspend()` (see docs/superpowers/plans/2026-12-19-unified-status-page.md).
//!
//! Each scenario is read back as `{state, detail}` per row; the probe prints
//! one JSON line and quits (a watchdog timer ends the run regardless). Run
//! headless with `QT_QPA_PLATFORM=offscreen`.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use serde_json::Value;

#[allow(unused_imports)]
use snitchwatch_kirigami::blocklists_model as _;
#[allow(unused_imports)]
use snitchwatch_kirigami::daemon_health_model as _;

#[path = "../src/accessibility_test.rs"]
mod accessibility;
mod common;
use common::{capture_stderr, init_headless_qt_env};

const MARKER: &str = "STATUS_PAGE_RESULT";
const STATUS_PAGE: &str = include_str!("../qml/StatusPage.qml");
const STATUS_ROW: &str = include_str!("../qml/StatusRow.qml");

const QML: &str = r#"
import QtQuick
import QtQuick.Window
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 900; height: 1400
    property var opened: []
    property var results: ({})

    QtObject { id: bridge; property bool ok: false; property string linkState: "connecting"
               property string statusText: "SECRET-RUNTIME-ERROR" }
    QtObject { id: traffic; property bool statsReceived: false; property string daemonVersion: "" }
    DaemonHealthModel { id: health }
    // A summary sentence the page has never seen (a future "pending" or
    // "partial report" line): it must not read as Healthy.
    QtObject { id: fakeHealth; property bool hasProblem: false
               property string statusSummary: "Checking the daemon\u2026"
               property string monitorStatus: "" }
    BlocklistsModel { id: lists }

    readonly property var interactive: [Accessible.Button, Accessible.CheckBox,
        Accessible.RadioButton, Accessible.ComboBox, Accessible.EditableText,
        Accessible.Slider, Accessible.SpinBox, Accessible.MenuItem, Accessible.Link]

    function walk(root, out, seen) {
        if (!root || seen.has(root)) return out;
        seen.add(root);
        out.push(root);
        const kids = [];
        if (root.children) for (let i = 0; i < root.children.length; ++i) kids.push(root.children[i]);
        if (root.contentItem && root.contentItem !== root) kids.push(root.contentItem);
        for (const k of kids) walk(k, out, seen);
        return out;
    }
    function named(page, name) { return walk(page, [], new Set()).filter(i => i.objectName === name); }
    function text(page, name) {
        const found = named(page, name).filter(i => i.visible);
        return found.length === 1 ? String(found[0].text) : "(" + found.length + " items)";
    }
    function snap(page) {
        const out = {};
        for (const k of ["transport", "daemon", "monitor", "history", "blocklists"])
            out[k] = { state: text(page, "statusState_" + k), detail: text(page, "statusDetail_" + k),
                       link: named(page, "statusLink_" + k).filter(i => i.visible).length,
                       stateName: String(named(page, "statusState_" + k)[0].Accessible.name) };
        out.daemonNote = text(page, "statusNote_daemon");
        return out;
    }
    function make() {
        const c = Qt.createComponent("qrc:/qt/qml/com/snitchwatch/shell/qml/StatusPage.qml");
        if (c.status !== Component.Ready) throw new Error(c.errorString());
        const page = c.createObject(contentItem, { width: 900, height: 1400,
            bridge: bridge, daemonHealth: health, traffic: traffic, blocklists: lists });
        if (!page) throw new Error(c.errorString());
        page.openPage.connect(key => probe.opened.push(key));
        return page;
    }
    function report(checks, extra) {
        health.applyServerMessageJson(JSON.stringify(Object.assign({ action: "diagnosticsReport", checks: checks }, extra || {})));
    }
    function ok4() {
        return [{ kind: "daemon_reachable", status: { status: "ok" } },
                { kind: "firewall_running", status: { status: "ok" } },
                { kind: "nftables_support", status: { status: "ok" } },
                { kind: "ebpf_support", status: { status: "unknown" } }];
    }
    function setLists(rows, storage) {
        lists.applyServerMessageJson(JSON.stringify({ action: "setBlocklists", blocklists: rows, storage: storage }));
    }
    function row(id, enforcement, reason) {
        return { id: id, displayName: id, url: "https://example.invalid/" + id, entryCount: 3, status: "ok",
                 lastUpdatedIso8601: null, lastFailureReason: null, enforcement: enforcement,
                 enforcementReason: reason || null };
    }
    function bridgeIs(ok, link) { bridge.ok = ok; bridge.linkState = link; }

    Component.onCompleted: {
        try {
            const page = make();
            const r = results;
            r.initial = snap(page);

            for (const link of ["connecting", "connected", "retrying", "failed", "stopped", "from-the-future"]) {
                bridgeIs(link === "connected", link);
                r["link_" + link] = snap(page).transport;
            }
            bridge.ok = true; bridge.linkState = "connected";
            r.waiting = snap(page);

            report(ok4());
            r.healthy = snap(page);
            traffic.statsReceived = true; traffic.daemonVersion = "1.8.0";
            r.healthyStats = snap(page);
            bridge.ok = false; bridge.linkState = "retrying";
            r.healthyBridgeDown = snap(page);
            bridge.ok = true; bridge.linkState = "connected";

            page.daemonHealth = fakeHealth;
            r.unknownSummary = snap(page);
            page.daemonHealth = health;

            report([{ kind: "daemon_reachable", status: { status: "ok" } },
                    { kind: "firewall_running", status: { status: "failed", detail: "<b>SECRET-DETAIL</b>" } },
                    { kind: "nftables_support", status: { status: "ok" } }]);
            r.problem = snap(page);

            report(ok4(), { processMonitor: { fallback: "ebpf_did_not_start", reportedSecsAgo: 5, daemonText: "x" } });
            r.fallback = snap(page);
            r.fallbackModelLine = String(health.monitorStatus);

            setLists([row("a", "rule_installed")], { persistent: true });
            r.listsOk = snap(page).blocklists;
            setLists([row("a", "rule_installed"), row("b", "not_enforced", "Over the total blocklist size limit (x)")], { persistent: true });
            r.listsOverLimit = snap(page).blocklists;
            setLists([row("a", "not_enforced", "waiting")], { persistent: true });
            r.listsNotEnforced = snap(page).blocklists;
            setLists([row("a", "rule_installed")], { persistent: false });
            r.listsMemory = snap(page).blocklists;
            setLists([row("a", "rule_installed")], { persistent: true, unreadable: true });
            r.listsUnreadable = snap(page).blocklists;
            setLists([row("a", "rule_installed")], { persistent: true });
            lists.applyServerMessageJson(JSON.stringify({ action: "setBlocklistLeftovers", count: 2 }));
            r.listsLeftover = snap(page).blocklists;
            setLists([], { persistent: true });
            lists.applyServerMessageJson(JSON.stringify({ action: "setBlocklistLeftovers", count: 0 }));
            r.listsNone = snap(page).blocklists;

            // Navigation and names.
            const buttons = walk(page, [], new Set()).filter(i => i.visible && probe.interactive.indexOf(i.Accessible.role) >= 0);
            r.buttons = buttons.map(b => ({ name: b.Accessible.name, tabbable: b.activeFocusOnTab && b.focusPolicy !== Qt.NoFocus,
                                            key: b.objectName }));
            for (const b of buttons) {
                if (b.objectName !== "openSupportBundle") b.clicked();
            }
            r.opened = probe.opened;
            r.statusTextShown = walk(page, [], new Set()).some(i => typeof i.text === "string" && i.text.indexOf("SECRET") >= 0);
            console.warn("STATUS_PAGE_RESULT " + JSON.stringify(r));
        } catch (e) {
            console.warn("STATUS_PAGE_ERROR " + String(e));
        }
        Qt.quit();
    }
    Timer { interval: 15000; running: true; onTriggered: { console.warn("STATUS_PAGE_ERROR timeout"); Qt.quit(); } }
}
"#;

fn run_probe() -> Value {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    // As an assistive technology would; Controls fill in their accessible role
    // and name only then.
    assert!(
        accessibility::ffi::activate_accessibility(),
        "Qt's accessibility layer did not turn on"
    );
    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));
    let guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_, obj, _| {
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(
                &QByteArray::from(QML),
                &QUrl::from("qrc:/inline_status_page_probe.qml"),
            );
        }
        if root_ok.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);
    assert!(
        root_ok.load(Ordering::SeqCst),
        "probe failed to load: {captured}"
    );
    assert!(!captured.contains("STATUS_PAGE_ERROR"), "{captured}");
    assert!(!captured.contains("Error:"), "QML error: {captured}");
    let line = captured
        .lines()
        .find_map(|l| {
            l.split_once(MARKER)
                .map(|(_, rest)| rest.trim().to_string())
        })
        .unwrap_or_else(|| panic!("probe never reported: {captured}"));
    serde_json::from_str(&line).expect("probe JSON")
}

fn row<'a>(v: &'a Value, scenario: &str, key: &str) -> (&'a str, &'a str) {
    let r = if key.is_empty() {
        &v[scenario]
    } else {
        &v[scenario][key]
    };
    (
        r["state"]
            .as_str()
            .unwrap_or_else(|| panic!("{scenario}/{key}: {v}")),
        r["detail"].as_str().unwrap_or_default(),
    )
}

const DOWN: &str = "Not known while the background service is not connected.";
const WAITING: &str = "Waiting for complete daemon health information";
const NOT_REPORTED: &str = "Process monitor: not reported by opensnitchd";

// One test fn: a process can create only one QGuiApplication.
#[test]
fn the_page_says_what_each_signal_is_never_guesses_and_links_by_name() {
    let v = run_probe();

    // Nothing is claimed before the bridge is up.
    assert_eq!(
        row(&v, "initial", "transport"),
        (
            "Unknown",
            "Connecting to the Snitchwatch background service."
        ),
        "{v}"
    );
    assert_eq!(row(&v, "initial", "daemon"), ("Unknown", DOWN), "{v}");
    assert_eq!(
        row(&v, "initial", "monitor"),
        ("Unknown", NOT_REPORTED),
        "{v}"
    );
    assert_eq!(row(&v, "initial", "blocklists"), ("Unknown", DOWN), "{v}");
    assert_eq!(row(&v, "initial", "history").0, "See page", "{v}");

    // Transport: one fixed sentence per link token; an unknown token is unknown.
    for (link, state, detail) in [
        ("connecting", "Unknown", "Connecting to the Snitchwatch background service."),
        ("connected", "Healthy", "Connected to the Snitchwatch background service."),
        ("retrying", "Problem", "Can't reach the Snitchwatch background service; it keeps retrying."),
        ("failed", "Problem", "Couldn't start the connection to the Snitchwatch background service. Restart Snitchwatch to try again."),
        ("stopped", "Problem", "The connection to the Snitchwatch background service has ended. Restart Snitchwatch to connect again."),
        ("from-the-future", "Unknown", "The state of the connection to the background service is not known."),
    ] {
        assert_eq!(row(&v, &format!("link_{link}"), ""), (state, detail), "{link}: {v}");
    }

    // opensnitchd: waiting, healthy, stale-while-down, problem.
    assert_eq!(row(&v, "waiting", "daemon"), ("Unknown", WAITING), "{v}");
    assert_eq!(
        row(&v, "waiting", "blocklists"),
        ("Unknown", "No blocklist subscriptions reported."),
        "{v}"
    );
    assert_eq!(
        row(&v, "healthy", "daemon"),
        ("Healthy", "Daemon reachable; firewall checks passed"),
        "{v}"
    );
    assert_eq!(
        v["healthy"]["daemonNote"], "No statistics received from opensnitchd yet.",
        "{v}"
    );
    assert_eq!(
        v["healthyStats"]["daemonNote"], "Receiving statistics from opensnitchd 1.8.0.",
        "{v}"
    );
    assert_eq!(
        row(&v, "healthyBridgeDown", "daemon"),
        ("Unknown", DOWN),
        "{v}"
    );
    assert_eq!(
        row(&v, "problem", "daemon"),
        (
            "Problem",
            "Daemon or firewall issue reported \u{2014} see Daemon Health for details"
        ),
        "{v}"
    );
    assert_eq!(
        v["problem"]["daemonNote"], "(0 items)",
        "no stats note beside a problem: {v}"
    );
    assert_eq!(v["problem"]["daemon"]["link"], 1, "{v}");

    // Process monitor: the model's own line, never a named mode.
    assert_eq!(
        row(&v, "healthy", "monitor"),
        ("Unknown", NOT_REPORTED),
        "{v}"
    );
    let (state, detail) = row(&v, "fallback", "monitor");
    assert_eq!(state, "Warning", "{v}");
    assert_eq!(detail, v["fallbackModelLine"].as_str().unwrap(), "{v}");
    assert!(
        detail.starts_with("Process monitor: eBPF did not start"),
        "{v}"
    );

    // Blocklists.
    assert_eq!(
        row(&v, "listsOk", ""),
        ("Healthy", "1 blocklist subscribed; no problems reported."),
        "{v}"
    );
    for (scenario, needle) in [
        (
            "listsOverLimit",
            "Some blocklists are over the size limit and are not applied.",
        ),
        (
            "listsNotEnforced",
            "Some blocklists are not confirmed to be blocking.",
        ),
        (
            "listsMemory",
            "Subscriptions are kept in memory only and are not applied to the firewall.",
        ),
        (
            "listsUnreadable",
            "Saved blocklist subscriptions could not be read.",
        ),
        (
            "listsLeftover",
            "2 leftover blocklist rules in the firewall are not managed by this service.",
        ),
    ] {
        let (state, detail) = row(&v, scenario, "");
        assert_eq!(state, "Warning", "{scenario}: {v}");
        assert!(
            detail.contains(needle),
            "{scenario}: {detail:?} lacks {needle:?}"
        );
    }
    assert_eq!(
        row(&v, "listsNone", ""),
        ("Unknown", "No blocklist subscriptions reported."),
        "{v}"
    );

    // A summary this page does not know is Unknown, never Healthy.
    assert_eq!(
        row(&v, "unknownSummary", "daemon"),
        ("Unknown", "Checking the daemon\u{2026}"),
        "{v}"
    );
    assert_eq!(
        v["unknownSummary"]["daemonNote"], "(0 items)",
        "no stats note beside an unknown summary: {v}"
    );

    // History: fixed text, a link, and a pointer instead of a state word it
    // could never change (a permanent "Unknown" would read as a verdict).
    let (state, detail) = row(&v, "healthy", "history");
    assert_eq!(state, "See page", "{v}");
    assert_eq!(
        detail,
        "Recording state and coverage gaps are shown on the Connection History page, not here.",
        "{v}"
    );
    assert_eq!(v["healthy"]["history"]["link"], 1, "{v}");

    // The state word is announced with its heading, never bare.
    for (scenario, key, heading) in [
        ("healthy", "transport", "Background service connection"),
        ("healthy", "daemon", "opensnitchd (firewall daemon)"),
        ("healthy", "monitor", "Process monitor"),
        ("healthy", "history", "Connection history"),
        ("problem", "blocklists", "Blocklists"),
    ] {
        let state = v[scenario][key]["state"].as_str().unwrap();
        assert_eq!(
            v[scenario][key]["stateName"],
            format!("{heading}: {state}"),
            "{scenario}/{key}: {v}"
        );
    }

    // Every link is named, tabbable and opens its own page.
    let buttons = v["buttons"].as_array().expect("buttons");
    let names: Vec<&str> = buttons
        .iter()
        .map(|b| b["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Open Daemon Health",
            "Open Connection History",
            "Open Blocklists",
            "Create support bundle…"
        ],
        "{v}"
    );
    assert!(buttons.iter().all(|b| b["tabbable"] == true), "{v}");
    assert_eq!(
        v["opened"],
        serde_json::json!(["daemonHealth", "history", "blocklists"]),
        "{v}"
    );
    // The runtime's error text is never shown by this page.
    assert_eq!(v["statusTextShown"], false, "{v}");
}

#[test]
fn the_page_files_stay_read_only_and_markup_free() {
    let code = |s: &str| {
        s.lines()
            .map(|l| l.split("//").next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n")
    };
    for (name, src) in [("StatusPage", STATUS_PAGE), ("StatusRow", STATUS_ROW)] {
        let src = code(src);
        for forbidden in [
            "HistoryController",
            ".start(",
            "suspend(",
            "refresh(",
            "recheck(",
            "sendClientJson",
            "statusText",
            "StyledText",
            "RichText",
            "AutoText",
            "MarkdownText",
            "InlineMessage",
        ] {
            assert!(!src.contains(forbidden), "{name} must not use {forbidden}");
        }
    }
}
