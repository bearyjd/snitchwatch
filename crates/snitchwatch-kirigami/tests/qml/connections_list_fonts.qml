// Whatever the font and the list's width, a header or row that offers an answer
// never cuts its host or program name while anything else shares its line,
// never cuts the unverified marker, keeps a path's end, and paints no text over
// another: on the real ConnectionsPage and ConnectionsModel.
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: probe
    visible: true
    width: 1400
    height: 12000

    readonly property real gu: Kirigami.Units.gridUnit
    // List widths, from the split's minimum up.
    property real want: 18 * probe.gu
    readonly property real last: SWEEP_LAST
    property var failures: ({})
    property int widths: 0
    property int headers: 0
    readonly property var list: page.connectionList
    Component.onCompleted: {
        MapBandState.collapsed = true;
        model.setGroupedMode(true);
        model.applyServerMessageJson(JSON.stringify({ action: "insertConnectionRows", rows: [
            probe.row("p1", "/opt/very-long-vendor-directory/network-synchronisation-daemon-helper",
                      "telemetry-ingest.eu-central-1.collector.example-analytics.com"),
            probe.row("b1", "/usr/bin/network-synchronisation-daemon-helper", "api.example-analytics.com"),
            probe.row("s1", "/usr/bin/curl", "api.example.org"),
            probe.row("t1", "/tmp/curl", "api.example.org"),
            probe.row("b2", "/tmp/network-synchronisation-daemon-helper", "api.example-analytics.com"),
            probe.row("u1", "/tmp/cache/build-output/scratch/auto-updater-with-a-long-name", "example.org"),
            probe.row("v1", "/home/u/.local/share/claude/versions/2.1.308", "api.example.org"),
            probe.row("c1", "/opt/chromium/chromium", "api.example.org")] }));
    }

    ConnectionsModel { id: model }
    ConnectionsPage { id: page; anchors.fill: parent; model: model }

    function row(id, path, host) {
        return { id: id, process: path.split("/").pop(), processPath: path, dstHost: host,
                 dstIp: "10.0.0.1", dstPort: 443, protocol: "tcp", direction: "outgoing",
                 action: null, bytesSent: 0, bytesReceived: 0, startedAtMs: 1000 };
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

    TextMetrics { id: metrics }
    function painted(label) {
        if (!label.truncated) return label.text;
        metrics.font = label.font;
        metrics.elide = label.elide;
        metrics.elideWidth = Math.ceil(label.width);
        metrics.text = label.text;
        return metrics.elidedText;
    }
    // No text paints past its box or over another, and no marker is cut.
    function inspectText(owner, kind) {
        const texts = [];
        probe.visit(owner, it => { if (it.paintedWidth !== undefined && it.text !== "") texts.push(it); });
        for (let i = 0; i < texts.length; ++i) {
            const it = texts[i], a = probe.rect(it, owner);
            // Elided text can measure a fraction over its box at large sizes.
            if (it.paintedWidth > it.width + 2) probe.fail(kind + ": text paints past its box");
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
    function inspect(owner) {
        const kind = owner.isGroupHeader ? "level " + owner.groupLevel : "leaf";
        const buttons = [];
        let own = null, program = null, counts = [];
        probe.visit(owner, it => {
            if (it.clicked !== undefined && it.text !== undefined) buttons.push(it);
            if (it.programUnverified !== undefined && it.objectName !== "groupProgramLabel") own = it;
            if (it.objectName === "groupProgramLabel") program = it;
            if (/^\d+ (connections?|pending)$/.test(String(it.text)) && it.objectName !== "verdictCount") counts.push(it);
        });
        const [name, tail] = [own.children[0], own.children[1]];
        const owned = program ? [program.children[0], program.children[1]] : [];
        probe.headers++;
        probe.inspectText(owner, kind);
        for (const b of buttons) {
            const a = probe.rect(b, owner);
            if (a.x < -1 || a.y < -1 || a.r > owner.width + 1 || a.b > owner.height + 1)
                probe.fail(kind + ": a button outside its row");
        }
        // A name, of a host or a program, may only be cut with its line to
        // itself.
        const alone = (label, others, what) => {
            if (!label || !label.truncated) return;
            const mine = probe.rect(label, owner);
            for (const other of others) {
                if (!other || !other.visible) continue;
                const at = probe.rect(other, owner);
                if (at.y < mine.b - 1 && mine.y < at.b - 1)
                    probe.fail(kind + ": " + what + " is cut beside \"" + String(other.text).replace(/\d+/, "N") + "\"");
            }
        };
        alone(name, buttons.concat(counts, owned, [tail]), owner.groupLevel > 0 && owner.isGroupHeader ? "the host" : "the program");
        alone(owned[0], buttons.concat(counts, [name, owned[1]]), "the header's program");
        // A program's path may be shortened, but keeps its end.
        for (const label of [tail, owned[1]]) {
            if (!label || !label.visible) continue;
            const shown = probe.painted(label);
            if (shown.indexOf("/") < 0) probe.fail(kind + ": the program's path reads as a name");
            // Three characters: at 30 px on the narrowest list, a row's path has
            // some 130 px.
            if (shown.slice(-3) !== label.text.slice(-3)) probe.fail(kind + ": the end of the program's path is cut");
        }
    }
    // Two ticks at each width: one to lay out, one to inspect.
    Timer {
        interval: 25; repeat: true; running: true
        property int still: 0
        property string last: ""
        // A probe that cannot settle fails rather than hangs.
        property int idle: 0
        onTriggered: {
            try {
                if (++idle > 400) {
                    running = false;
                    console.warn("SWEEP_FAILURE no progress at " + probe.list.width);
                    Qt.quit();
                    return;
                }
                probe.width = Math.ceil(probe.want + 22 * probe.gu + 6);
                let now = String(probe.list.width);
                for (const d of probe.list.contentItem.children) now += " " + d.y + "," + d.height;
                still = now === last ? still + 1 : 0;
                last = now;
                if (still < 2) return;
                still = 0;
                if (probe.list.count < 25) {
                    probe.list.forceLayout();
                    for (const d of Array.from(probe.list.contentItem.children)) {
                        if (!d.visible || !d.isGroupHeader || d.expanded) continue;
                        if (d.groupLevel === 0) model.toggleProcessGroup(d.groupKey);
                        else if (d.groupLevel === 1) model.toggleDomainGroup(d.groupParentKey, d.groupKey);
                        else model.toggleHostGroup(d.groupProcessKey, d.groupParentKey, d.groupKey);
                        return;
                    }
                }
                for (const d of probe.list.contentItem.children)
                    if (d.visible && (d.isGroupHeader ? d.groupPending > 0 : d.pending)) probe.inspect(d);
                idle = 0;
                probe.widths++;
                probe.want += SWEEP_STEP;
                if (probe.want <= probe.last) {
                    // For a hang: the width being laid out.
                    console.warn("SWEEP_AT width " + probe.want + " font " + Qt.application.font.pixelSize + "px "
                        + Qt.application.font.family);
                    return;
                }
                running = false;
                console.warn("SWEEP widths=" + probe.widths + " headers=" + probe.headers + " gridUnit=" + probe.gu);
                for (const what in probe.failures) {
                    const at = Array.from(new Set(probe.failures[what]));
                    console.warn("SWEEP_FAILURE " + what + " @ " + at.length + " widths " + at[0] + ".." + at[at.length - 1]);
                }
                console.warn("SWEEP_DONE");
                Qt.quit();
            } catch (e) {
                running = false;
                console.warn("SWEEP_FAILURE " + e + " " + e.stack);
                Qt.quit();
            }
        }
    }
}
