// However narrow the list, a row or header that offers an answer shows who is
// asking and where to, with every button reachable: on the real
// ConnectionsPage and ConnectionsModel.
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: probe
    visible: true
    width: 1400
    height: 700

    readonly property real gu: Kirigami.Units.gridUnit
    readonly property string program: "/opt/very-long-vendor-directory/network-synchronisation-daemon-helper"
    readonly property string longPath: "/tmp/cache/build-output/scratch/auto-updater-with-a-long-name"
    // Unverified: named from the path's shape, and by a desktop file.
    readonly property string versioned: "/home/u/.local/share/claude/versions/2.1.308"
    readonly property string desktopNamed: "/opt/chromium/chromium"
    readonly property string longHost: "telemetry-ingest.eu-central-1.collector.example-analytics.com"
    property var failures: ({})
    property var widths: []
    property int step: 0
    property int ticks: 0
    property string shape: ""
    property var steps: []
    readonly property var list: page.connectionList
    Component.onCompleted: MapBandState.collapsed = true

    QtObject {
        id: feedStub
        property bool ok: true
        function appBoundRulesFor() { return true; }
        function submitVerdict() { return true; }
        function decideLaterFor() { return true; }
        function decideLater() { return true; }
    }
    ConnectionsModel { id: model }
    ConnectionsPage { id: page; anchors.fill: parent; model: model; bridgeFeed: feedStub }
    TextMetrics { id: metrics }
    FontMetrics { id: font }

    function row(id, path, host, action) {
        return { id: id, process: path.split("/").pop(), processPath: path, dstHost: host,
                 dstIp: "10.0.0.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: action || null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1000 };
    }
    function apply(action, extra) {
        model.applyServerMessageJson(JSON.stringify(Object.assign({ action: action }, extra)));
    }
    function live(action, extra) {
        model.bufferServerMessageJsonForTests(JSON.stringify(Object.assign({ action: action }, extra)));
        model.flushResearchUpdates();
        probe.list.forceLayout();
    }
    function fail(what) { probe.failures[what] = (probe.failures[what] || []).concat([Math.round(probe.list.width)]); }
    function visit(item, run) {
        run(item);
        for (const child of item.children) if (child.visible) probe.visit(child, run);
    }
    function rect(item, owner) {
        const at = item.mapToItem(owner, 0, 0);
        return { x: at.x, y: at.y, r: at.x + item.width, b: at.y + item.height };
    }
    function inside(item, owner) {
        const a = probe.rect(item, owner);
        return a.x > -1 && a.y > -1 && a.r < owner.width + 1 && a.b < owner.height + 1;
    }
    function overlap(a, b, owner) {
        const p = probe.rect(a, owner), q = probe.rect(b, owner);
        return p.x < q.r - 1 && q.x < p.r - 1 && p.y < q.b - 1 && q.y < p.b - 1;
    }
    // What `label` paints: its text elided to its own width.
    function painted(label) {
        if (label.wrapMode !== Text.NoWrap && !label.truncated) return label.text;
        metrics.font = label.font;
        metrics.elide = label.elide;
        metrics.elideWidth = Math.ceil(label.width);
        metrics.text = label.text;
        return metrics.elidedText;
    }

    // A header's title is one line of name, count and pending chip, and its
    // buttons one line: beside the title or right under it. A domain or host
    // header that answers for a program names it.
    function inspectHeader(owner, buttons) {
        const pending = owner.groupPending > 0;
        const kind = probe.shape + " header level " + owner.groupLevel + (pending ? "" : " settled");
        let name = null, program = null, total = null, badge = null;
        probe.visit(owner, it => {
            if (it.programUnverified !== undefined && it.objectName !== "groupProgramLabel") name = it.children[0];
            if (it.objectName === "groupProgramLabel") program = it;
            if (/^\d+ connections?$/.test(String(it.text))) total = it;
            if (/^\d+ pending$/.test(String(it.text)) && it.objectName !== "verdictCount") badge = it;
        });
        if (!total || (pending && !badge)) return probe.fail(kind + ": no count or pending chip");
        const box = it => probe.rect(it, owner);
        const mid = it => (box(it).y + box(it).b) / 2;
        const sameLine = (a, b) => Math.abs(mid(a) - mid(b)) < 4;
        // At the usual font, every width here from 500 up holds one button line.
        const usual = font.height < 24;
        const roomy = usual && Math.round(probe.list.width) >= 500;
        if (roomy && buttons.some(b => !sameLine(b, buttons[0]))) probe.fail(kind + ": the buttons take two lines");
        if (roomy && !pending && !(mid(name) > box(buttons[0]).y && mid(name) < box(buttons[0]).b))
            probe.fail(kind + ": a settled header takes a second line");
        // The count, then the chip, after the name; straight after it when the
        // buttons are on a line of their own.
        const last = program && program.visible ? program : name.parent;
        // A name too long to leave the counts room keeps the line to itself.
        const fits = name.parent.implicitWidth + (program && program.visible ? program.implicitWidth : 0)
            + 12 * probe.gu <= name.parent.parent.width;
        if (roomy && fits && !sameLine(total, name))
            probe.fail(kind + ": the count is not on the name's line, name " + Math.round(name.parent.implicitWidth)
                + " title " + Math.round(name.parent.parent.width));
        if (sameLine(total, name)) {
            let end = 0;
            probe.visit(last, it => {
                if (it.paintedWidth !== undefined) end = Math.max(end, box(it).x + Math.min(it.width, it.paintedWidth));
            });
            if (box(total).x < end - 1) probe.fail(kind + ": the count is before the name");
            if (box(buttons[0]).y > box(name).b && box(total).x - end > 2 * probe.gu)
                probe.fail(kind + ": the count is far from the name");
        }
        if (badge && sameLine(badge, total) && box(badge).x < box(total).r - 1)
            probe.fail(kind + ": the chip is before the count");
        for (const b of buttons)
            for (const it of [total, badge, program])
                if (it && it.visible && probe.overlap(b, it, owner)) probe.fail(kind + ": button over the title");
        if (!pending || owner.groupLevel === 0) return;
        const base = String(owner.ruleProgram).split("/").pop();
        if (!program || !program.visible) return probe.fail(kind + ": the program is not named");
        if (program.text.indexOf(base) < 0) probe.fail(kind + ": named " + program.text);
        if (!probe.inside(program, owner)) probe.fail(kind + ": the program's name is outside its row");
        if (program.width < Math.min(program.implicitWidth, 3 * probe.gu) - 1)
            probe.fail(kind + ": the program's name is cut to nothing");
        if (probe.overlap(program, name, owner)) probe.fail(kind + ": the program's name over the header's");
        for (const b of buttons)
            if (/^(Allow|Deny)/.test(String(b.text))
                    && String(b.Accessible.name).indexOf(" (" + owner.ruleProgram + ") to " + owner.programLabel) < 0)
                probe.fail(kind + ": " + String(b.text).split(" (")[0] + " does not say which program and where");
    }

    // Who is asking: the bare name only for a program in the system's own
    // directories (here /usr/bin), else with the end of its path; the answer
    // buttons' names carry the whole path.
    function inspectIdentity(owner, kind, name, buttons) {
        const sub = owner.isGroupHeader && owner.groupLevel > 0;
        const path = String(sub ? owner.ruleProgram : owner.programPathFull);
        for (const b of buttons) {
            if (!/^(Allow|Deny|Decide later)/.test(String(b.text))) continue;
            const said = String(b.Accessible.name), what = String(b.text).split(" (")[0];
            if (said.indexOf("(" + path + ")") < 0) probe.fail(kind + ": " + what + " does not name the file");
            if (owner.isGroupHeader) continue;
            // Inline Allow and Deny cover this destination only; Decide later all of them.
            const later = what === "Decide later";
            if (later ? said.indexOf(" to ") >= 0 : said.indexOf(" to " + owner.host) < 0)
                probe.fail(kind + ": " + what + (later ? " names a destination" : " does not say where"));
        }
        let labels = [name, name && name.parent.children[1]];
        if (sub) probe.visit(owner, it => {
            if (it.objectName === "groupProgramLabel") labels = [it.children[0], it.children[1]];
        });
        labels = labels.filter(l => l && l.visible && l.text !== undefined);
        if (labels.length === 0) return;
        const said = labels.map(l => String(l.text)).join(" ");
        if (path.indexOf("/usr/bin/") === 0) {
            if (said.indexOf("/") >= 0) probe.fail(kind + ": a system program shows its path");
            return;
        }
        if (said.indexOf(path.split("/").slice(-2).join("/")) < 0)
            return probe.fail(kind + ": the same name as a system program");
        const tail = probe.painted(labels[labels.length - 1]);
        if (tail.indexOf("/") < 0) probe.fail(kind + ": the path reads as a name");
        if (tail.indexOf(path.slice(-4)) < 0) probe.fail(kind + ": the end of the program's path is cut");
    }

    // No text paints past its box or over another, and no marker is cut.
    function inspectText(owner, kind) {
        const texts = [];
        probe.visit(owner, it => { if (it.paintedWidth !== undefined && it.text !== "") texts.push(it); });
        for (let i = 0; i < texts.length; ++i) {
            const it = texts[i], a = probe.rect(it, owner);
            if (it.paintedWidth > it.width + 1) probe.fail(kind + ": text paints past its box");
            if (/ \?$/.test(it.text) && probe.painted(it).slice(-1) !== "?")
                probe.fail(kind + ": the unverified marker is cut");
            for (let j = i + 1; j < texts.length; ++j) {
                const b = probe.rect(texts[j], owner);
                if (a.x < b.x + texts[j].paintedWidth - 1 && b.x < a.x + it.paintedWidth - 1
                        && a.y < b.b - 1 && b.y < a.b - 1)
                    probe.fail(kind + ": text over text");
            }
        }
    }
    // A path's end is shortened only when nothing on its line is left free.
    function inspectTail(owner, kind, part) {
        const tail = part.children[1];
        if (!tail.visible || !tail.truncated) return;
        const line = probe.rect(tail, owner);
        let free = part.parent.width, items = 0;
        for (const it of part.parent.children) {
            if (!it.visible || it.width === 0) continue;
            const at = probe.rect(it, owner);
            if (at.y < line.b - 1 && line.y < at.b - 1) { free -= it.width; items++; }
        }
        if (tail.x + tail.width < part.width - 2 || free - (items - 1) * Kirigami.Units.largeSpacing > 2 * probe.gu)
            probe.fail(kind + ": a path's end is cut beside free width");
    }
    function inspectRow(owner) {
        const buttons = [];
        let name = null, host = null;
        probe.visit(owner, it => {
            if (it.clicked !== undefined && it.text !== undefined) buttons.push(it);
            if (it.objectName === "hostLabel") host = it;
            if (it.programUnverified !== undefined)
                probe.inspectTail(owner, probe.shape + (owner.isGroupHeader ? " header" : " leaf"), it);
            if (it.programUnverified !== undefined && it.objectName !== "groupProgramLabel") name = it.children[0];
        });
        probe.inspectText(owner, (probe.shape + " " + (owner.isGroupHeader ? "header level " + owner.groupLevel : "leaf")));
        if (owner.isGroupHeader) probe.inspectHeader(owner, buttons);
        if (!buttons.some(b => /^(Allow|Deny|Decide later)/.test(String(b.text)))) return false;
        const kind = (probe.shape + " " + (owner.isGroupHeader ? "header level " + owner.groupLevel : "leaf"));
        probe.inspectIdentity(owner, kind, name, buttons);
        if (!owner.isGroupHeader && name.truncated)
            for (const b of buttons)
                if (probe.rect(b, owner).y < probe.rect(name, owner).b - 1
                        && probe.rect(name, owner).y < probe.rect(b, owner).b - 1)
                    probe.fail(kind + ": the name is cut beside " + String(b.text).split(" (")[0]);
        for (const b of buttons) {
            if (!probe.inside(b, owner)) probe.fail(kind + ": " + String(b.text).split(" (")[0] + " outside its row");
            for (const other of buttons)
                if (other !== b && probe.overlap(b, other, owner))
                    probe.fail(kind + ": buttons overlap");
        }
        const who = [{ label: name, min: 8, what: "who is asking" }];
        if (!owner.isGroupHeader) who.push({ label: host, min: 11, what: "where to" });
        for (const w of who) {
            const whole = w.label && w.label.wrapMode !== Text.NoWrap && !w.label.truncated;
            if (!w.label || w.label.width < Math.min(w.label.implicitWidth, (whole ? 8 : w.min) * probe.gu) - 1) {
                probe.fail(kind + ": " + w.what + " is cut to " + (w.label ? Math.round(w.label.width / probe.gu) : 0) + " units");
                continue;
            }
            if (!probe.inside(w.label, owner)) probe.fail(kind + ": " + w.what + " outside its row");
            for (const b of buttons)
                if (probe.overlap(b, w.label, owner)) probe.fail(kind + ": button over " + w.what);
        }
        // The end of a host survives a cut.
        const at = !owner.isGroupHeader ? host : owner.groupLevel > 0 ? name : null;
        if (at && at.width > 0) {
            const end = !owner.isGroupHeader ? owner.host.slice(-12) + ":443" : String(at.text).slice(-12);
            if (probe.painted(at).indexOf(end) < 0) probe.fail(kind + ": the end of the host is cut");
        }
        return true;
    }

    // One step to show each row and, once laid out, one to inspect it.
    function inspect(expected) {
        let answering = 0;
        const steps = [];
        for (let i = 0; i < probe.list.count; ++i) {
            steps.push(() => probe.list.positionViewAtIndex(i, ListView.Contain));
            steps.push(() => {
                const owner = probe.list.itemAtIndex(i);
                if (owner && probe.inspectRow(owner)) answering++;
            });
        }
        steps.push(() => {
            if (answering < expected) probe.fail(probe.shape + ": only " + answering + " rows offered an answer");
        });
        probe.steps.splice(probe.step, 0, ...steps);
    }

    function add(run) { probe.steps.push(run); }

    function fill(grouped) {
        probe.add(() => {
            probe.shape = grouped ? "grouped" : "flat";
            model.setGroupedMode(grouped);
            probe.apply("clearConnectionRows", {});
            const rows = [probe.row("p1", probe.program, probe.longHost),
                          probe.row("p2", probe.program, probe.longHost),
                          probe.row("p3", probe.program, probe.longHost),
                          probe.row("u1", probe.longPath, "api." + probe.longHost),
                          probe.row("v1", probe.versioned, "api.example.org"),
                          probe.row("c1", probe.desktopNamed, "api.example.org"),
                          probe.row("s1", "/usr/bin/curl", "api.example.org"),
                          probe.row("t1", "/tmp/curl", "api.example.org"),
                          probe.row("w1", "/tmp/network-synchronisation-daemon-helper", "api.example.org"),
                          probe.row("l1", "/usr/bin/" + "very-long-program-name-".repeat(2) + "end", "a.example"),
                          probe.row("d1", "/usr/bin/wget", "mirror." + probe.longHost, "allow")];
            probe.apply("insertConnectionRows", { rows: rows });
        });
        if (grouped) probe.expandAll();
    }

    function expandAll() {
        for (const level of [0, 1, 2]) probe.add(() => {
            probe.list.forceLayout();
            const todo = [];
            for (let i = 0; i < probe.list.count; ++i) {
                probe.list.positionViewAtIndex(i, ListView.Contain);
                probe.list.forceLayout();
                const d = probe.list.itemAtIndex(i);
                if (d && d.isGroupHeader && d.groupLevel === level && !d.expanded)
                    todo.push([d.groupKey, d.groupParentKey, d.groupProcessKey]);
            }
            for (const t of todo) {
                if (level === 0) model.toggleProcessGroup(t[0]);
                else if (level === 1) model.toggleDomainGroup(t[1], t[0]);
                else model.toggleHostGroup(t[2], t[1], t[0]);
            }
        });
    }

    // The window's narrowest and widest compact widths, then beside the inspector.
    function sweep(grouped) {
        probe.fill(grouped);
        // The list's own widths: its split minimum, the window's minimum and up.
        for (const want of [18 * probe.gu, 422, 500, 640, 700, 800, 45 * probe.gu, 858, 56 * probe.gu, 1080]) {
            // Beside it, the inspector column.
            probe.add(() => { probe.width = Math.ceil(want + 22 * probe.gu + 6); });
            probe.add(() => {
                probe.widths.push(Math.round(probe.list.width));
                probe.inspect(grouped ? 8 : 4);
            });
        }
    }

    // The reader's row stays put while rows above it grow and shrink: flat,
    // as the app applies each message, and grouped, through its buffer.
    function keepsPlace(grouped) {
        const mode = grouped ? "scrolled grouped" : "scrolled flat";
        const at = (i, action) => {
            const row = probe.row("k" + i, probe.program, grouped ? probe.longHost : i + "." + probe.longHost, action);
            row.dstPort = 1000 + i;
            return row;
        };
        probe.add(() => {
            probe.width = Math.ceil(40 * probe.gu);
            probe.shape = mode;
            model.setGroupedMode(grouped);
            model.flushResearchUpdates();
            probe.apply("clearConnectionRows", {});
            const rows = [];
            for (let i = 0; i < 60; ++i) rows.push(at(i));
            probe.apply("insertConnectionRows", { rows: rows });
        });
        if (grouped) probe.expandAll();
        let id = "", offset = 0;
        const top = () => probe.list.itemAtIndex(probe.list.indexAt(1, probe.list.contentY + 1));
        const note = () => { const d = top(); id = d.rowId; offset = d.y - probe.list.contentY; };
        const expectHeld = what => {
            probe.list.forceLayout();
            let seen = null;
            for (const d of probe.list.contentItem.children) if (d.rowId === id && d.visible) seen = d;
            const now = seen ? Math.round(seen.y - probe.list.contentY) : null;
            if (now !== Math.round(offset))
                probe.fail(mode + ", " + what + ": " + id + " moved from " + Math.round(offset) + " to " + now);
        };
        const change = (i, action) => (grouped ? probe.live : probe.apply)("updateConnectionRows", { rows: [at(i, action)] });
        probe.add(() => {
            probe.list.positionViewAtIndex(grouped ? 30 : 25, ListView.Beginning);
            probe.list.forceLayout();
            probe.list.contentY += 7;
        });
        probe.add(note);
        probe.add(() => { for (let i = 0; i < 25; ++i) change(i, "allow"); });
        probe.add(() => expectHeld("rows above answered"));
        probe.add(note);
        probe.add(() => { for (let i = 0; i < 25; ++i) change(i, null); });
        probe.add(() => expectHeld("rows above pending again"));
        probe.add(note);
        probe.add(() => change(Number(id.slice(1)), "allow"));
        probe.add(() => expectHeld("the top row answered"));
    }

    // Each step waits until the list holds still.
    function signature() {
        let out = probe.list.width + " " + probe.list.contentHeight + " " + probe.list.count;
        for (const d of probe.list.contentItem.children) if (d.visible) out += " " + d.y + "," + d.height;
        return out;
    }
    Timer {
        interval: 20; repeat: true; running: true
        property string last: ""
        property int still: 0
        onTriggered: {
            try {
                if (probe.steps.length === 0) {
                    
                    probe.sweep(true);
                    probe.sweep(false);
                    probe.keepsPlace(false);
                    probe.keepsPlace(true);
                    return;
                }
                const now = probe.signature();
                still = now === last ? still + 1 : 0;
                last = now;
                if (still < 3 && ++probe.ticks < 100) return;
                probe.ticks = 0;
                still = 0;
                if (probe.step >= probe.steps.length) {
                    running = false;
                    console.warn("NARROW_WIDTHS gridUnit=" + probe.gu + " list=" + probe.widths.join(","));
                    for (const what in probe.failures)
                        console.warn("NARROW_FAILURE " + what + " @ " + Array.from(new Set(probe.failures[what])).join(","));
                    console.warn("NARROW_DONE");
                    Qt.quit();
                    return;
                }
                // For a hang: the last step begun, and where.
                console.warn("NARROW_AT step " + probe.step + " " + probe.shape + " width " + Math.round(probe.list.width)
                    + " font " + Qt.application.font.pixelSize + "px " + Qt.application.font.family);
                probe.steps[probe.step++]();
            } catch (e) {
                running = false;
                console.warn("NARROW_FAILURE step " + probe.step + " " + e + " " + e.stack);
                Qt.quit();
            }
        }
    }
}
