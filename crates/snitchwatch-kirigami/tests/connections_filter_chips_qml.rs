//! The filter chips (`ConnectionsFilterChips.qml`) follow the search text and
//! write it back: typing a query shows one chip per verdict/app/host/port/country
//! term, a malformed term is shown with its reason, removing a chip by click or
//! by Delete/Backspace/Enter (real key events through QtTest) edits the text
//! and the rows, and the add row quotes a value with a space. Failures are
//! thrown against the probe's URL, which the stderr capture turns into an
//! assertion. Run headless with `QT_QPA_PLATFORM=offscreen`.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/connections_filter_chips_probe.qml";
const DONE_MARKER: &str = "CHIPS_PROBE_DONE";

#[test]
fn chips_follow_the_text_and_edit_it() {
    init_headless_qt_env();
    // Demo mode must be off for the "inert" assertion below.
    std::env::remove_var("SNITCHWATCH_DEMO");

    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));

    let qml = r#"
import QtQuick
import QtQuick.Window
import QtTest
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    width: 900
    height: 600
    property var failures: []
    property int phase: 0
    property bool stepping: false
    property int stalls: 0
    readonly property real future: Date.now() + 3600000

    ConnectionsModel { id: model }
    ConnectionsHeader { id: hdr; width: parent.width; model: model; title: "Connections" }
    ConnectionsFilterBar { id: bar; y: 100; width: parent.width; model: model }
    TestCase { id: tc; name: "chips"; when: false; windowShown: true }

    function row(id, process, host, port, action) {
        return { id: id, process: process, processPath: null, dstHost: host,
                 dstIp: "8.8.8.8", dstPort: port, protocol: "tcp", direction: "outgoing",
                 action: action, bytesSent: 0, bytesReceived: 0, startedAtMs: probe.future };
    }
    function expect(ok, what) { if (!ok) probe.failures.push(what); }
    function find(item, pred) {
        if (pred(item)) return item;
        const kids = item.children || [];
        for (let i = 0; i < kids.length; ++i) {
            const f = probe.find(kids[i], pred);
            if (f) return f;
        }
        return null;
    }
    function all(item, pred, out) {
        if (pred(item)) out.push(item);
        const kids = item.children || [];
        for (let i = 0; i < kids.length; ++i) probe.all(kids[i], pred, out);
        return out;
    }
    function named(name) { return probe.find(bar, it => it.objectName === name); }
    function chipItems() {
        // Repeater children order is not guaranteed; sort by index.
        return probe.all(bar, it => it.objectName === "filterChip", []).sort((a, b) => a.index - b.index);
    }
    function terms() { return probe.chipItems().map(c => c.term); }
    function searchField() {
        return probe.find(hdr, it => it.placeholderText !== undefined && it.text !== undefined);
    }

    Timer {
        interval: 50
        running: true
        repeat: true
        onTriggered: {
            // `keyClick` waits for an active window and runs events meanwhile,
            // so this timer could start a step inside the one still running.
            if (probe.stepping) return;
            if (!probe.active) {
                probe.requestActivate();
                if (++probe.stalls < 600) return;
                stop();
                Qt.quit();
                throw new Error("chips probe: the window never became active");
            }
            probe.stepping = true;
            let done = false;
            try {
                const search = probe.searchField();
                if (probe.phase === 0) {
                    model.setGroupedMode(false);
                } else if (probe.phase === 1) {
                    model.applyServerMessageJson(JSON.stringify({
                        action: "insertConnectionRows",
                        rows: [probe.row("g443", "firefox", "github.com", 443, "allow"),
                               probe.row("g80", "firefox", "github.com", 80, "allow"),
                               probe.row("s443", "slack", "slack.com", 443, "allow"),
                               probe.row("den", "curl", "x.example", 8080, "deny")]
                    }));
                } else if (probe.phase === 2) {
                    probe.expect(model.count === 4, "rows: " + model.count);
                    probe.expect(probe.chipItems().length === 0, "chips with no query");
                    // Typing makes chips; free text is not a chip.
                    search.text = "firefox host:github port:443 verdict:allow";
                    probe.expect(JSON.stringify(probe.terms()) === JSON.stringify(["host:github", "port:443", "verdict:allow"]),
                                 "chips: " + JSON.stringify(probe.terms()));
                    probe.expect(model.count === 1, "firefox github 443 allow: " + model.count);
                    // Removing a chip by click edits the text and the rows.
                    const port = probe.chipItems()[1];
                    probe.expect(port.Accessible.name.indexOf("Remove filter port:443") === 0, "name: " + port.Accessible.name);
                    port.clicked();
                    probe.expect(model.filterText === "firefox host:github verdict:allow", "text after click: " + model.filterText);
                    probe.expect(search.text === model.filterText, "search field out of step: " + search.text);
                    probe.expect(model.count === 2, "rows after removing the port: " + model.count);
                    // A malformed term is shown with its reason and still removable.
                    model.setFilterQuery("port:abc");
                    let chips = probe.chipItems();
                    probe.expect(chips.length === 1 && chips[0].malformed, "port:abc not shown as malformed");
                    probe.expect(probe.named("filterChipProblem") !== null
                                 && probe.named("filterChipProblem").text.indexOf("not a port number") >= 0,
                                 "no reason shown for port:abc");
                    probe.expect(model.count === 0, "port:abc matches nothing: " + model.count);
                    model.setFilterQuery("host:");
                    chips = probe.chipItems();
                    probe.expect(chips.length === 1 && chips[0].malformed, "empty host: not shown");
                    probe.expect(model.count === 4, "host: still ignored for matching: " + model.count);
                    // A country: term that can match nothing is flagged on the chip,
                    // not only in the summary line (a bad code, or no GeoIP database).
                    model.setFilterQuery("country:XYZ");
                    chips = probe.chipItems();
                    probe.expect(chips.length === 1 && chips[0].malformed, "country:XYZ not shown as malformed");
                    probe.expect(probe.named("filterChipProblem") !== null
                                 && probe.named("filterChipProblem").text.indexOf("two-letter") >= 0,
                                 "no reason shown for country:XYZ");
                    probe.expect(model.count === 0, "country:XYZ matches nothing: " + model.count);
                    // Whatever the database state, a well-formed code is flagged exactly
                    // when the filter's own summary says it matches nothing.
                    model.setFilterQuery("country:DE");
                    chips = probe.chipItems();
                    probe.expect(chips.length === 1
                                 && chips[0].malformed === (model.filterSummary.indexOf("GeoIP") >= 0),
                                 "country:DE chip disagrees with the summary: " + model.filterSummary);
                    // Keyboard: Tab-focusable, and Delete / Backspace / Enter remove.
                    model.setFilterQuery("app:curl host:x.example port:8080");
                    probe.expect(probe.chipItems().length === 3, "three chips");
                    probe.expect(probe.chipItems().every(c => c.activeFocusOnTab), "a chip is not a Tab stop");
                    probe.chipItems()[0].forceActiveFocus();
                    probe.expect(probe.chipItems()[0].activeFocus, "chip did not take focus");
                    tc.keyClick(Qt.Key_Delete);
                    probe.expect(model.filterText === "host:x.example port:8080", "Delete: " + model.filterText);
                } else if (probe.phase === 3) {
                    // Focus moved on to a remaining chip after the removal.
                    const first = probe.chipItems()[0];
                    probe.expect(first.activeFocus, "focus lost after removing a chip ");
                    tc.keyClick(Qt.Key_Backspace);
                    probe.expect(model.filterText === "port:8080", "Backspace: " + model.filterText);
                } else if (probe.phase === 4) {
                    probe.chipItems()[0].forceActiveFocus();
                    tc.keyClick(Qt.Key_Return);
                    probe.expect(model.filterText === "", "Enter: " + model.filterText);
                    probe.expect(search.text === "", "search field not cleared");
                } else if (probe.phase === 5) {
                    // The add row is closed until asked for.
                    probe.expect(!probe.named("chipValue").visible, "the add row is open by default");
                    probe.named("chipAddToggle").clicked();
                    probe.expect(probe.named("chipValue").visible, "the add row did not open");
                    // A value with a space is quoted and round-trips.
                    probe.named("chipValue").text = "my app";
                    probe.named("chipAdd").clicked();
                    probe.expect(model.filterText === "app:\"my app\"", "add quoted: " + model.filterText);
                    probe.expect(JSON.stringify(probe.terms()) === JSON.stringify(["app:my app"]), "chip for quoted: " + JSON.stringify(probe.terms()));
                    probe.expect(probe.named("chipValue").text === "", "value not cleared after add");
                    // A refused value is explained, nothing is added.
                    probe.named("chipValue").text = "say \"hi\"";
                    probe.named("chipAdd").clicked();
                    probe.expect(probe.named("chipError").visible && probe.named("chipError").text.indexOf("quote") >= 0,
                                 "no error for a quote: " + probe.named("chipError").text);
                    probe.expect(model.filterText === "app:\"my app\"", "refused add changed the text");
                    probe.chipItems()[0].clicked();
                    probe.expect(model.filterText === "", "removing the quoted chip: " + model.filterText);
                    done = true;
                }
                probe.phase++;
            } catch (e) {
                probe.failures.push("phase " + probe.phase + " threw: " + e);
                done = true;
            }
            probe.stepping = false;
            if (done) {
                stop();
                try {
                    if (probe.failures.length > 0) {
                        throw new Error("chips probe: " + probe.failures.join("; "));
                    }
                    console.warn("CHIPS_PROBE_DONE");
                } finally {
                    Qt.quit();
                }
            }
        }
    }
}
"#;

    let guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_engine, obj, _url| {
            // SAFETY: pointer only tested for null, never dereferenced.
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });

    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(&QByteArray::from(qml), &QUrl::from(PROBE_URL));
        }
        if let Some(app) = app.as_mut() {
            app.exec();
        }
    });
    drop(guard);

    assert!(
        root_ok.load(Ordering::SeqCst),
        "probe root was null:\n{captured}"
    );
    let bad: Vec<&str> = captured
        .lines()
        .filter(|l| l.contains(PROBE_URL))
        .filter(|l| !l.contains(DONE_MARKER))
        .collect();
    assert!(bad.is_empty(), "chips probe failed:\n{}", bad.join("\n"));
    assert!(
        captured.contains(DONE_MARKER),
        "probe never finished; stderr:\n{captured}"
    );
}
