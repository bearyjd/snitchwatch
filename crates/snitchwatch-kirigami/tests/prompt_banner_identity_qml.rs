//! What `PromptSlotBanner.qml` draws of a program and destination, rows from a
//! real `ConnectionsModel`, at four font sizes and several window sizes.
//!
//!   * Two destinations (or programs) that differ in what says who they are
//!     never look alike with an answer enabled: compared as rendered pixels.
//!   * With answers enabled, the program's first folder and file name and the
//!     host's registrable domain with the port (all of an address) are drawn,
//!     left to right whatever letters the names hold. A cut
//!     falls between whole characters and escapes, and a line says so; with
//!     no line for that, the answers are off instead.
//!   * Too long for that, the answers are off, a line points to Review, and
//!     Review works.
//!   * No answer moves, whoever holds.
//!   * The details that note sends the reader to name both in full.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QString, QUrl};

#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

const PROBE_URL: &str = "qrc:/prompt_banner_identity_probe.qml";
const DONE_MARKER: &str = "PROMPT_BANNER_IDENTITY_DONE";

const TEST: &str = "the_banner_never_lets_two_names_look_alike";
const SIZE_VAR: &str = "SNITCHWATCH_IDENTITY_TEST_PT";

// One process per font size: the application font is process-wide.
#[test]
fn the_banner_never_lets_two_names_look_alike() {
    if let Ok(size) = std::env::var(SIZE_VAR) {
        return at_point_size(size.parse().expect("point size"));
    }
    let exe = std::env::current_exe().expect("test binary");
    let mut failed = Vec::new();
    for size in [10, 12, 16, 24] {
        let run = std::process::Command::new(&exe)
            .args(["--exact", TEST, "--nocapture"])
            .env(SIZE_VAR, size.to_string())
            .output()
            .expect("run the child test");
        if !run.status.success() {
            failed.push(format!(
                "{size} pt:\n{}{}",
                String::from_utf8_lossy(&run.stdout),
                String::from_utf8_lossy(&run.stderr)
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn at_point_size(size: i32) {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut font = app.font();
    assert!(font.from_string(&QString::from(&format!("Sans Serif,{size}"))));
    app.pin_mut().set_application_font(&font);

    let mut engine = QQmlApplicationEngine::new();
    let root_ok = Arc::new(AtomicBool::new(false));
    let _guard = engine.as_mut().map(|engine| {
        let root_ok = root_ok.clone();
        engine.on_object_created(move |_engine, obj, _url| {
            root_ok.store(!obj.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            let qml = QML.replace("@PT@", &size.to_string());
            engine.load_data(&QByteArray::from(qml.as_str()), &QUrl::from(PROBE_URL));
        }
        if root_ok.load(Ordering::SeqCst) {
            app.pin_mut().exec();
        }
    });
    assert!(
        root_ok.load(Ordering::SeqCst),
        "probe failed to load:\n{captured}"
    );
    let errors: Vec<&str> = captured
        .lines()
        .filter(|line| !line.contains(DONE_MARKER))
        .filter(|line| {
            ["probe:", PROBE_URL, "PromptSlotBanner"]
                .iter()
                .any(|m| line.contains(m))
        })
        .take(40)
        .collect();
    assert!(
        errors.is_empty() && captured.contains(DONE_MARKER),
        "{}\n{}",
        errors.join("\n"),
        if errors.is_empty() { &captured } else { "" }
    );
}

const QML: &str = r##"
import QtQuick
import QtQuick.Controls as Controls
import QtTest
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: probe
    visible: true
    width: 500
    height: 640

    readonly property int pointSize: @PT@
    readonly property string shortened: "Full name: Review"
    readonly property string tooLong: "Too long: Review"
    property var failures: []
    property var steps: []
    property int step: 0
    property int ticks: 0
    property int stalls: 0
    property int holders: 0
    property int reviews: 0
    // Where the answers are, per window size; and the last of a pair.
    property var places: ({})
    property var last: null
    property var tally: ({ enabled: 0, disabled: 0, shortened: 0 })

    QtObject {
        id: feedStub
        property bool ok: true
        function submitVerdict(rowId, choice, scope, duration, bindable) { return true; }
        function appBoundRulesFor(rowId) { return true; }
        function decideLaterFor(rowId) { return true; }
        function decideLater(rowId) { return true; }
    }
    QtObject {
        id: statusStub
        property bool supported: true
        property bool held: true
        property string rowId: ""
        property string text: "app has been waiting for your answer for 1 min 5 s. 3 prompts are open;"
            + " this is the oldest. Until you answer, other new connections usually get the default."
    }
    ConnectionsModel { id: connModel }

    PromptSlotBanner {
        id: banner
        width: probe.width
        status: statusStub
        model: connModel
        bridgeFeed: feedStub
        armDelayMs: 1
        onReviewRequested: probe.reviews += 1
    }
    TestCase { id: tc; name: "identity"; when: false }

    function check(ok, what) { if (!ok && probe.failures.length < 30) probe.failures.push(what); }
    function find(item, match) {
        if (!item) return null;
        if (match(item)) return item;
        for (let i = 0; i < item.children.length; ++i) {
            const found = probe.find(item.children[i], match);
            if (found) return found;
        }
        return null;
    }
    function named(name) { return probe.find(banner, it => it.objectName === name); }
    function button(prefix) {
        return probe.find(banner, it => it.clicked !== undefined && it.visible && String(it.text).startsWith(prefix));
    }
    function rect(item) {
        const p = item.mapToItem(probe.contentItem, 0, 0);
        return { x: p.x, y: p.y, w: item.width, h: item.height };
    }
    function inside(item) {
        const r = probe.rect(item);
        return r.x >= -0.5 && r.y >= -0.5 && r.x + r.w <= probe.width + 0.5 && r.y + r.h <= probe.height + 0.5;
    }
    function escaped(text) {
        return text.replace(/\\/g, "\\\\").replace(/\u202e/g, "\\u{202e}").replace(/\u200b/g, "\\u{200b}");
    }
    // Where a cut may fall: between whole escapes and characters.
    function boundaries(text) {
        const at = { 0: true };
        let offset = 0;
        for (const atom of text.match(/\\u\{[0-9a-f]+\}|\\.|[\s\S]/g)) {
            offset += atom.length;
            at[offset] = true;
        }
        return at;
    }
    // What a label draws of `full`, checked against it; "" when it isn't drawn.
    function drawn(label, lead, full, at) {
        if (!label.visible) return "";
        probe.check(probe.inside(label), at + label.objectName + " outside " + JSON.stringify(probe.rect(label)));
        probe.check(label.contentWidth <= label.width + 0.5,
                    at + label.objectName + " is " + label.contentWidth + " of " + label.width + " wide");
        probe.check(label.contentHeight <= label.height + 0.5 && !label.truncated,
                    at + label.objectName + " is cut by Qt");
        // Without the marks that keep it left to right.
        const lines = label.text.replace(/\u200e/g, "").split("\n");
        probe.check(lines[0].startsWith(lead), at + label.objectName + " begins '" + lines[0] + "'");
        lines[0] = lines[0].slice(lead.length);
        // A cut program begins with its first folder; a destination has none.
        const first = lead === "" ? probe.folder(full) : "";
        const cut = lines[0].startsWith(first + "…");
        if (cut) lines[0] = lines[0].slice(first.length + 1);
        const shown = lines.join("");
        const rest = cut ? full.slice(first.length) : full;
        probe.check(rest.endsWith(shown) && (cut || shown === full),
                    at + label.objectName + " draws '" + shown + "' of '" + full + "'");
        let offset = full.length - shown.length;
        const allowed = probe.boundaries(full);
        for (const line of lines) {
            probe.check(allowed[offset] === true, at + label.objectName + " splits at '" + line + "'");
            offset += line.length;
        }
        return cut ? first + "…" + shown : shown;
    }
    // What a cut program must begin with: its first folder, two under /var,
    // none for a path that ends in a slash.
    function folder(path) {
        const first = path.endsWith("/") ? null : path.match(/^\/*(var\/+[^\/]+\/+|[^\/]+\/+)/);
        return first ? first[0] : "";
    }
    // Every character of each line is drawn after the one before it.
    function leftToRight(label, at) {
        probe.check(label.Accessible.name.indexOf("\u200e") < 0, at + "a mark in the accessible name");
        for (const line of label.text.split("\n")) {
            order.text = line;
            let last = -1;
            for (let i = 0; i < line.length; ++i) {
                const x = order.positionToRectangle(i).x;
                if (line[i] !== "\u200e") {
                    probe.check(x >= last, at + label.objectName + " draws '" + line + "' out of order at " + i);
                    if (x < last) return;
                    last = x;
                }
            }
        }
    }
    TextEdit { id: order; visible: false; textFormat: TextEdit.PlainText; font.bold: true }
    Text { id: ruler; visible: false; textFormat: Text.PlainText; font.bold: true }
    function measured(text) { ruler.text = text; return ruler.contentWidth; }

    // A holder; `c` gives the raw path and host, and what must be drawn of them.
    function holder(c, width, height, what) {
        const at = probe.pointSize + " pt " + (typeof width === "function" ? "" : width) + "x" + height + ", " + what + ": ";
        // Height 0 or 1: just enough for one or two lines of names.
        probe.steps.push({ run: () => { probe.width = typeof width === "function" ? width() : width; } });
        probe.steps.push({ run: () => {
            probe.height = height > 1 ? height : Math.ceil(banner.room - banner.identityRoom
                                                             + Kirigami.Units.smallSpacing + banner.lineHeight * (height + 1.5));
            // Off the names: a hover tooltip would be grabbed over them.
            tc.mouseMove(probe.contentItem, probe.width - 2, probe.height - 2);
            const id = "1:" + (++probe.holders);
            connModel.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: [
                { id: id, process: "app", processPath: c.path, dstHost: c.host, dstIp: "1.1.1.1",
                  dstPort: 443, protocol: "tcp", direction: "outgoing", action: null, bytesSent: 0,
                  bytesReceived: 0, startedAtMs: 1 }] }));
            statusStub.rowId = id;
        } });
        probe.steps.push({ ready: () => banner.armed && probe.ticks > 2, run: () => {
            const path = probe.escaped(c.path);
            const host = c.host.indexOf(":") >= 0 ? "[" + c.host + "]" : probe.escaped(c.host);
            const destination = host + ":443";
            const program = probe.named("holderProgram"), there = probe.named("holderDestination");
            const note = probe.named("holderNote") || { visible: false, text: "", truncated: false, contentHeight: 0, parent: banner, Accessible: { name: "" } };
            const allow = probe.button("Allow"), deny = probe.button("Deny"), review = probe.button("Review");
            if (!program || !there || !note || !allow || !deny || !review) {
                probe.check(false, at + "a part of the banner is missing");
                probe.last = null;
                return;
            }
            probe.check(program.Accessible.name === path, at + "program is named '" + program.Accessible.name + "'");
            probe.check(there.Accessible.name === "to " + destination,
                        at + "destination is named '" + there.Accessible.name + "'");
            probe.check(review.enabled, at + "Review is off");
            const enabled = allow.enabled;
            probe.check(deny.enabled === enabled, at + "Allow and Deny differ");
            if (height <= 1)
                probe.check(banner.identityLines === height + 1, at + "lines " + banner.identityLines);
            const size = probe.width + "x" + height;
            const where = [allow, deny, review].map(b => {
                const r = probe.rect(b);
                return Math.round(r.x) + "," + Math.round(r.y);
            }).join(" ");
            if (probe.places[size] === undefined) probe.places[size] = where;
            probe.check(probe.places[size] === where, at + "answers moved from " + probe.places[size] + " to " + where);
            const shownProgram = probe.drawn(program, "", path, at);
            const shownThere = probe.drawn(there, "→ ", destination, at);
            if (enabled) {
                probe.tally.enabled += 1;
                probe.check(probe.inside(allow) && probe.inside(deny), at + "enabled with an answer off the window");
                probe.check(shownThere.endsWith(c.domain), at + "enabled drawing '" + shownThere + "' of " + c.domain);
                probe.check(shownProgram.endsWith(c.file), at + "enabled drawing '" + shownProgram + "' of " + c.file);
                probe.check(shownProgram.startsWith(probe.folder(path)),
                            at + "enabled drawing '" + shownProgram + "' without " + probe.folder(path));
                const cut = shownProgram !== path || shownThere !== destination;
                probe.tally.shortened += cut ? 1 : 0;
                // Cut and said, or off.
                probe.check(note.visible === cut, at + "cut " + cut + ", note shown " + note.visible);
                if (cut) {
                    probe.check(note.text === probe.shortened && probe.inside(note) && !note.truncated,
                                at + "note '" + note.text + "'");
                }
            } else {
                probe.tally.disabled += 1;
                probe.check(shownProgram === "" && shownThere === "", at + "off, yet drawing a name");
                probe.check(note.visible && note.text === probe.tooLong && probe.inside(note)
                            && note.contentHeight <= note.parent.height + 0.5,
                            at + "no line about Review: " + note.visible + " '" + note.text + "'");
                probe.check(note.Accessible.name.indexOf(path) >= 0 && note.Accessible.name.indexOf(destination) >= 0,
                            at + "the note doesn't name them: " + note.Accessible.name);
                probe.check(probe.inside(review), at + "Review is off the window");
                const before = probe.reviews;
                tc.mouseClick(review);
                probe.check(probe.reviews === before + 1, at + "Review doesn't work");
            }
            probe.last = { enabled: enabled, image: tc.grabImage(program.parent), what: what };
        } });
    }

    // Two that differ only in what says who they are.
    function pair(name, make, width, height) {
        let first = null;
        probe.holder(make("trusted"), width, height, name + " trusted");
        probe.steps.push({ run: () => { first = probe.last; } });
        probe.holder(make("hostile"), width, height, name + " hostile");
        probe.steps.push({ run: () => {
            const second = probe.last;
            probe.check(first && second && !(first.enabled && second.enabled && first.image.equals(second.image)),
                        probe.pointSize + " pt " + width + "x" + height + ": " + name + " look alike with answers on");
        } });
    }

    function to(host, domain) { return { path: "/usr/bin/app", file: "app", host: host, domain: domain + ":443" }; }
    function by(path, file) { return { path: path, file: file, host: "example.com", domain: "example.com:443" }; }

    function installed(t) {
        return (t === "trusted" ? "" : "/tmp/.x") + "/var/lib/flatpak/app/com.valvesoftware.Steam/x86_64/stable/"
            + "c".repeat(64) + "/files/bin/steam";
    }

    readonly property var pairs: ({
        "the reported pair": t => {
            const own = t + "-" + "e".repeat(45) + ".com";
            return probe.to("a".repeat(45) + "." + "b".repeat(45) + "." + "c".repeat(45) + "." + own, own);
        },
        "co.uk": t => probe.to("x".repeat(60) + "." + "y".repeat(60) + "." + t + "-bank.co.uk", t + "-bank.co.uk"),
        "com.tr": t => probe.to("x".repeat(60) + "." + "y".repeat(60) + "." + t + "-bank.com.tr", t + "-bank.com.tr"),
        "a 63-character label": t => {
            const host = t[0] + "a".repeat(62) + ".com";
            return probe.to(host, host);
        },
        "punycode": t => {
            const own = (t === "trusted" ? "xn--80ak6aa92e" : "xn--80ak6aa92d") + ".com";
            return probe.to("x".repeat(60) + "." + "y".repeat(60) + "." + own, own);
        },
        "IPv6": t => {
            const host = (t === "trusted" ? "2001:db8" : "fd00:db8") + ":aaaa:bbbb:cccc:dddd:eeee:ffff";
            return probe.to(host, "[" + host + "]");
        },
        "a planted copy": t => probe.by(probe.installed(t), "steam"),
        "a planted copy, a long host": t => {
            const c = probe.by(probe.installed(t), "steam");
            c.host = "a".repeat(63) + "." + "b".repeat(63) + "." + "c".repeat(63) + "." + "d".repeat(45) + ".example.com";
            return c;
        },
        // The same under /var, where one folder of two is anyone's.
        "a planted copy under /var": t => probe.by((t === "trusted" ? "/var/lib" : "/var/tmp/.x")
            + "/flatpak/app/com.valvesoftware.Steam/x86_64/stable/" + "c".repeat(64) + "/files/bin/steam", "steam"),
        "a planted home": t => probe.by((t === "trusted" ? "/var/home/u/" : "/var/tmp/u/") + "d".repeat(400)
            + "/agent", "agent"),
        "a long directory": t => probe.by("/home/u/" + "d".repeat(400) + "/" + t + "-agent", t + "-agent"),
        "a long file name": t => probe.by("/usr/bin/" + t + "-" + "f".repeat(130), t + "-" + "f".repeat(130)),
        "a very long file name": t => probe.by("/usr/bin/" + t + "-" + "f".repeat(900), t + "-" + "f".repeat(900))
    })

    Component {
        id: pageComponent
        ConnectionsPage {
            anchors.fill: parent
            bridgeFeed: feedStub
            makeRuleController: MakeRuleController {}
            model: ConnectionsModel {}
        }
    }

    Component.onCompleted: {
        for (const height of [640, 400, 270, 1, 0]) {
            for (const width of [500, 484, 900]) {
                for (const name in probe.pairs)
                    probe.pair(name, probe.pairs[name], width, height);
            }
        }
        // A cut at every place inside an escape.
        for (let k = 0; k < 10; ++k) {
            const run = "\u202e".repeat(60) + "q".repeat(k);
            const path = "/opt/" + run + "/agent";
            probe.holder({ path: path, file: "agent", host: "example.com", domain: "example.com:443" },
                         500, 400, "escapes in the directory, " + k);
            const own = "example.com";
            probe.holder(probe.to("w".repeat(k) + "\u200b".repeat(30) + "." + own, own),
                         500, 400, "escapes in the host, " + k);
        }
        // What must show is short here, however long the rest: on where two
        // lines take names and note, off in one, which has none for the note.
        for (const height of [1, 0]) {
            probe.holder(probe.by("/opt/" + "d".repeat(200) + "/a", "a"), 500, height, "short ends, program");
            probe.holder(probe.to("x".repeat(60) + ".b.io", "b.io"), 500, height, "short ends, host");
            probe.steps.push({ run: () => {
                probe.check(probe.last.enabled === (height === 1),
                            probe.pointSize + " pt, " + (height + 1) + " lines: enabled " + probe.last.enabled);
            } });
        }
        // Letters written right to left turn nothing round, wherever they are.
        for (const [path, host] of [["/\u05d1/x/agent", "example.com"],
                                    ["/opt/\u05d1/1234/agent", "\u05d0.443-bank.com"],
                                    ["/opt/evil-miner/\u05d1/" + "y".repeat(300) + "/agent", "\u05d0.\u05d1.example.com"]]) {
            for (const height of [640, 1]) {
                probe.holder({ path: path, file: "agent", host: host, domain: ":443" }, 500, height, "right to left, " + path);
                probe.steps.push({ run: () => {
                    const at = probe.pointSize + " pt, " + path + " " + host + ": ";
                    for (const name of ["holderProgram", "holderDestination"])
                        if (probe.named(name).visible) probe.leftToRight(probe.named(name), at);
                } });
            }
        }
        // Scripts a font measures short are still laid out inside the width,
        // and answer. The widths leave a line's last few pixels in every place.
        const odd = "\ua4d5:\u094d".repeat(30);
        for (let width = 460; width <= 560; width += 4) {
            probe.holder({ path: "/opt/" + odd + "/a", file: "a", host: "example.com", domain: "example.com:443" },
                         width, 640, "mixed scripts, " + width + " wide");
            probe.steps.push({ run: () => probe.check(probe.last && probe.last.enabled,
                probe.pointSize + " pt, mixed scripts off at " + width + " wide") });
        }
        // Folders wider than a line can't be drawn: off, and said.
        probe.holder(probe.by("/var/" + "w".repeat(150) + "/" + "x".repeat(200) + "/agent", "agent"), 500, 640, "folders wider than a line");
        probe.steps.push({ run: () => probe.check(!probe.last.enabled
            && probe.named("holderNote").text === "Too long: Review",
            probe.pointSize + " pt, folders wider than a line: enabled " + probe.last.enabled
            + ", note '" + probe.named("holderNote").text + "'") });
        // A path with no file name is still drawn before it is answered.
        for (const [path, file] of [["/tmp/", "tmp/"], ["/usr/lib/x/", "x/"], ["/", "/"]]) {
            probe.holder(probe.by(path, file), 500, 640, "no file name, " + path);
            probe.steps.push({ run: () => probe.check(probe.last.enabled && probe.named("holderProgram").visible,
                probe.pointSize + " pt, " + path + ": enabled " + probe.last.enabled + ", program drawn "
                + probe.named("holderProgram").visible) });
        }
        // With one line, two names that fit it whole answer.
        for (let extra = 0; extra < 16; ++extra) {
            const host = "bbbbbbbbbbbbbbbbbbbb.io";
            probe.holder({ path: "/a", file: "a", host: host, domain: host + ":443" },
                         () => Math.ceil(probe.measured("/a") + probe.measured("\u2192 " + host + ":443")
                                         + Kirigami.Units.largeSpacing + Kirigami.Units.smallSpacing * 2) + 2 + extra,
                         0, "one line, " + extra + " to spare");
            probe.steps.push({ run: () => {
                probe.check(probe.last.enabled, probe.pointSize + " pt, " + extra + " to spare: off");
            } });
        }
        // So does a name drawn a few pixels wider than a font measures it.
        {
            const host = "bbbbbbbbbbbbbbbbbbbb.io";
            probe.holder({ path: "/a\u094d", file: "a\u094d", host: host, domain: host + ":443" },
                         () => Math.ceil(probe.measured("/a\u094d") + probe.measured("\u2192 " + host + ":443")
                                         + Kirigami.Units.largeSpacing + Kirigami.Units.smallSpacing * 2) + 4,
                         0, "one line, drawn wider than measured");
            probe.steps.push({ run: () => {
                probe.check(probe.last.enabled, probe.pointSize + " pt, drawn wider than measured: off");
            } });
        }
        // A pointer resting where a name appears, or on Deny, covers none.
        {
            const lengthy = probe.to(("x".repeat(60) + ".").repeat(3) + "example.com", "example.com");
            lengthy.path = "/opt/" + "d".repeat(400) + "/app";
            probe.holder(lengthy, 500, 640, "resting pointer");
        }
        for (const what of ["holderProgram", "holderDestination", "Deny"]) {
            let before = null;
            probe.steps.push({ run: () => {
                tc.mouseMove(probe.contentItem, probe.width - 2, probe.height - 2);
            } });
            probe.steps.push({ ready: () => probe.ticks > 40, run: () => {
                before = tc.grabImage(probe.named("holderProgram").parent);
                const on = what === "Deny" ? probe.button(what) : probe.named(what);
                // Off on this platform; a desktop's buttons have it.
                if (what === "Deny") on.hoverEnabled = true;
                tc.mouseMove(on, on.width / 2 - 4, on.height / 2);
                tc.mouseMove(on, on.width / 2, on.height / 2);
            } });
            probe.steps.push({ ready: () => probe.ticks > 100, run: () => {
                probe.check(before.equals(tc.grabImage(probe.named("holderProgram").parent)),
                            probe.pointSize + " pt: resting on " + what + " covers the names");
            } });
        }
        probe.steps.push({ run: () => {
            const t = probe.tally;
            probe.check(t.enabled > 40 && t.disabled > 10 && t.shortened > 20, "vacuous: " + JSON.stringify(t));
        } });
        // The details the note sends the reader to.
        if (probe.pointSize === 10) {
            let page = null;
            const c = probe.pairs["the reported pair"]("hostile");
            const deepPath = "/home/u/" + "d".repeat(400) + "/hostile-agent";
            probe.steps.push({ run: () => {
                statusStub.held = false;
                probe.width = 1600;
                probe.height = 900;
                page = pageComponent.createObject(probe.contentItem);
                page.model.setGroupedMode(false);
                page.model.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: [
                    { id: "1:full", process: "app", processPath: deepPath, dstHost: c.host, dstIp: "1.1.1.1",
                      dstPort: 443, protocol: "tcp", direction: "outgoing", action: null, bytesSent: 0,
                      bytesReceived: 0, startedAtMs: 1 }] }));
            } });
            probe.steps.push({ run: () => {
                const list = page.connectionList;
                list.forceLayout();
                const row = list.itemAtIndex(page.model.visibleRowIndex("1:full"));
                probe.check(row !== null, "no row to open");
                if (row) page.openInspector(row);
            } });
            probe.steps.push({ run: () => {
                const texts = [];
                const walk = item => {
                    if (item.visible && item.text !== undefined && item.truncated !== true) texts.push(String(item.text));
                    for (let i = 0; i < item.children.length; ++i) walk(item.children[i]);
                };
                walk(probe.contentItem);
                probe.check(texts.some(s => s.indexOf(deepPath) >= 0), "the details don't name the program in full");
                probe.check(texts.some(s => s.indexOf("wants to connect to " + c.host) >= 0),
                            "the details don't name the host in full");
            } });
        }
        ticker.running = true;
    }

    Timer {
        id: ticker
        interval: 20
        repeat: true
        onTriggered: {
            const next = probe.steps[probe.step];
            probe.ticks += 1;
            if (next && next.ready && !next.ready()) {
                if (++probe.stalls < 250) return;
                probe.check(false, "never ready at step " + probe.step);
            }
            probe.stalls = 0;
            probe.ticks = 0;
            try {
                if (next) next.run();
            } catch (e) {
                probe.check(false, "step " + probe.step + ": " + e);
                probe.step = probe.steps.length;
            }
            probe.step += 1;
            if (probe.step < probe.steps.length && probe.failures.length < 30) return;
            running = false;
            for (const failure of probe.failures) console.error("probe:", failure);
            console.warn("PROMPT_BANNER_IDENTITY_DONE");
            probe.visible = false;
            Qt.quit();
        }
    }
}
"##;
