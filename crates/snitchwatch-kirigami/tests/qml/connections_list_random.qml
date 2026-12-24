// A shadow list kept only from the model's signals must equal the model, inside
// every signal and after every batch, and equal a fresh rebuild.
import QtQuick
import QtQuick.Window
import com.snitchwatch.shell

Window {
    id: probe
    visible: true
    property var shadow: []
    property var failures: []
    property var live: []
    property var stats: ({ inserted: 0, removed: 0, moved: 0, changed: 0, resets: 0 })
    property int batch: 0
    property int nextId: 0
    property real seed: 20261223
    property bool clearing: false
    // ROLE_ID (0) up to ROLE_GROUP_TODAY (43).
    readonly property int roleCount: 44

    ConnectionsModel { id: model }

    function rnd(n) {
        // Park-Miller: exact in doubles, the same run every time.
        probe.seed = (probe.seed * 48271) % 2147483647;
        return probe.seed % n;
    }
    function pick(list) { return list[probe.rnd(list.length)]; }
    function fail(what) {
        if (probe.failures.length < 5) probe.failures.push("batch " + probe.batch + ": " + what);
    }
    function size() { return model.rowCount(model.index(-1, 0)); }
    function read(i, role) {
        const value = model.data(model.index(i, 0), role);
        // Headers leave some roles unset, but every entry has an id.
        if (role === 0 && value === undefined) probe.fail("row " + i + " has no id");
        return value;
    }
    function readRow(i) {
        const out = [];
        for (let r = 0; r < probe.roleCount; ++r) out.push(probe.read(i, r));
        return out;
    }
    function readAll() {
        const out = [];
        for (let i = 0; i < probe.size(); ++i) out.push(probe.readRow(i));
        return out;
    }
    function checkIds(where) {
        const n = probe.size();
        if (n !== probe.shadow.length) {
            probe.fail(where + ": " + probe.shadow.length + " shadow rows, " + n + " model rows");
            return;
        }
        for (let i = 0; i < n; ++i) {
            const id = probe.read(i, 0);
            if (id !== probe.shadow[i][0]) {
                probe.fail(where + ": row " + i + " shadow " + probe.shadow[i][0] + " model " + id);
                return;
            }
        }
    }
    function compare(where, fresh) {
        if (fresh.length !== probe.shadow.length) {
            probe.fail(where + ": " + probe.shadow.length + " shadow rows, " + fresh.length + " fresh");
            return;
        }
        for (let i = 0; i < fresh.length; ++i) {
            for (let r = 0; r < probe.roleCount; ++r) {
                if (fresh[i][r] !== probe.shadow[i][r]) {
                    probe.fail(where + ": row " + i + " (" + fresh[i][0] + ") role " + r + " shadow "
                               + probe.shadow[i][r] + " fresh " + fresh[i][r]);
                    return;
                }
            }
        }
    }

    Connections {
        target: model
        function onModelReset() {
            probe.stats.resets++;
            probe.shadow = probe.readAll();
        }
        function onRowsInserted(parent, first, last) {
            probe.stats.inserted++;
            for (let i = first; i <= last; ++i) probe.shadow.splice(i, 0, probe.readRow(i));
            probe.checkIds("after insert");
        }
        function onRowsRemoved(parent, first, last) {
            probe.stats.removed++;
            probe.shadow.splice(first, last - first + 1);
            probe.checkIds("after remove");
        }
        function onRowsMoved(parent, start, end, destination, row) {
            probe.stats.moved++;
            const block = probe.shadow.splice(start, end - start + 1);
            const at = row > start ? row - block.length : row;
            probe.shadow.splice(at, 0, ...block);
            probe.checkIds("after move");
        }
        function onDataChanged(topLeft, bottomRight, roles) {
            probe.stats.changed++;
            for (let i = topLeft.row; i <= bottomRight.row; ++i) {
                if (roles.length === 0) probe.shadow[i] = probe.readRow(i);
                else for (let k = 0; k < roles.length; ++k) probe.shadow[i][roles[k]] = probe.read(i, roles[k]);
            }
            probe.checkIds("after dataChanged");
        }
    }

    readonly property var programs: ["alpha", "beta", "gamma"]
    readonly property var domains: ["one.example", "two.example", "three.example"]
    // The last host does not parse (a label over 63 bytes), which makes its
    // domain header's rule button unavailable: a role that depends on rows
    // below it.
    readonly property var hosts: ["a", "b", "x".repeat(64)]
    function makeRow(id) {
        const program = probe.pick(probe.programs);
        const domain = probe.pick(probe.domains);
        const action = probe.pick(["allow", "allow", "deny", null]);
        return { id: id, process: program, processPath: "/usr/bin/" + program,
                 dstHost: probe.pick(probe.hosts) + "." + domain, dstIp: "10.0.0.1", dstPort: 443,
                 protocol: "tcp", direction: "outgoing", action: action,
                 bytesSent: 0, bytesReceived: 0, startedAtMs: 1000000 + probe.batch * 2000 + probe.rnd(1000) };
    }
    function insert(rows) { probe.send("insertConnectionRows", "rows", rows); }
    function send(action, key, value) {
        const message = { action: action };
        if (key) message[key] = value;
        model.bufferServerMessageJsonForTests(JSON.stringify(message));
    }
    function fresh(id) {
        const row = probe.makeRow(id);
        probe.live.push(row);
        return row;
    }
    function takeLive() { return probe.live.splice(probe.rnd(probe.live.length), 1)[0]; }
    // One random store change, buffered.
    function change() {
        const kind = probe.live.length < 12 ? 0 : probe.rnd(10);
        if (kind === 0 || (kind === 1 && probe.live.length < 60)) {
            // Event rows collapse into one row with a repeat count.
            const event = probe.rnd(3) === 0;
            const row = probe.fresh((event ? "event-" : "r") + (probe.nextId++));
            probe.insert([row]);
            if (event) {
                const again = Object.assign({}, row, { id: "event-" + (probe.nextId++),
                                                       startedAtMs: row.startedAtMs + 1 + probe.rnd(500) });
                probe.live.push(again);
                probe.insert([again]);
            }
        } else if (kind === 2) {
            const row = probe.pick(probe.live);
            row.action = probe.pick(["allow", "deny", null, "blocklist"]);
            probe.send("updateConnectionRows", "rows", [row]);
        } else if (kind === 3) {
            // A content-only change: nothing a header counts.
            const row = probe.pick(probe.live);
            row.dstPort = 1000 + probe.rnd(9000);
            row.matchedRule = "rule-" + probe.rnd(5);
            probe.send("updateConnectionRows", "rows", [row]);
        } else if (kind === 4) {
            // Regroup: the row changes its place, the program's counts do not.
            const row = probe.pick(probe.live);
            row.dstHost = probe.pick(probe.hosts) + "." + probe.pick(probe.domains);
            probe.send("updateConnectionRows", "rows", [row]);
        } else if (kind === 5 || kind === 1) {
            probe.send("removeConnectionRows", "ids", [probe.takeLive().id]);
        } else if (kind === 6) {
            const row = probe.pick(probe.live);
            probe.send("removeConnectionRows", "ids", [row.id]);
            probe.send("insertConnectionRows", "rows", [row]);
        } else if (kind === 7 || kind === 8) {
            probe.send("moveConnetionRows", "ids", [probe.pick(probe.live).id, probe.pick(probe.live).id]);
        } else if (probe.rnd(20) === 0) {
            probe.clearing = true;
            probe.send("clearConnectionRows");
            probe.live = [];
        } else {
            const row = probe.fresh("r" + (probe.nextId++));
            probe.insert([row]);
        }
    }
    // A user action between flushes.
    function userAction() {
        const program = "/usr/bin/" + probe.pick(probe.programs);
        const domain = probe.pick(probe.domains);
        const kind = probe.rnd(12);
        if (kind === 0) model.toggleProcessGroup(program);
        else if (kind === 1) model.toggleDomainGroup(program, domain);
        else if (kind === 2) model.toggleHostGroup(program, domain, probe.pick(probe.hosts) + "." + domain);
        else if (kind === 3) model.setPendingOnly(!model.filterPendingOnly);
        else if (kind === 4) model.setFilterQuery(probe.pick(["", "", "two.example", "alpha"]));
        else if (kind === 5) model.setDeniedOnly(!model.filterDeniedOnly);
    }
    function openAll() {
        for (const name of probe.programs) {
            const program = "/usr/bin/" + name;
            model.toggleProcessGroup(program);
            for (const domain of probe.domains) {
                model.toggleDomainGroup(program, domain);
                for (const host of probe.hosts) model.toggleHostGroup(program, domain, host + "." + domain);
            }
        }
    }

    Timer {
        interval: 0
        running: true
        onTriggered: {
            try {
                // Every program, domain and host, so that they can be opened.
                let n = 0;
                for (const program of probe.programs)
                    for (const domain of probe.domains)
                        for (const host of probe.hosts) {
                            const row = Object.assign(probe.fresh("seed" + (n++)), { process: program,
                                processPath: "/usr/bin/" + program, dstHost: host + "." + domain });
                            probe.insert([row]);
                        }
                model.flushResearchUpdates();
                probe.openAll();
                probe.stats = { inserted: 0, removed: 0, moved: 0, changed: 0, resets: 0 };
                let clears = 0, unexplained = 0;
                for (probe.batch = 1; probe.batch <= 400 && probe.failures.length === 0; ++probe.batch) {
                    probe.userAction();
                    probe.clearing = false;
                    const changes = 1 + probe.rnd(6);
                    for (let c = 0; c < changes; ++c) probe.change();
                    const before = probe.stats.resets;
                    model.flushResearchUpdates();
                    if (probe.clearing) ++clears;
                    else if (probe.stats.resets !== before) ++unexplained;
                    probe.compare("signals against the model", probe.readAll());
                    // Flat and back rebuilds the projection from nothing.
                    const kept = probe.shadow;
                    const stats = Object.assign({}, probe.stats);
                    model.setGroupedMode(false);
                    model.setGroupedMode(true);
                    const rebuilt = probe.shadow;
                    probe.shadow = kept;
                    probe.compare("signals against a fresh rebuild", rebuilt);
                    probe.shadow = rebuilt;
                    probe.stats = stats;
                    if (probe.clearing) probe.openAll();
                }
                const s = probe.stats;
                console.warn("LIST_RANDOM_STATS " + JSON.stringify(s) + " clears=" + clears
                             + " unexplained=" + unexplained + " rows=" + probe.size());
                if (unexplained > 0) probe.fail(unexplained + " flushes reset the model with no clear");
                if (probe.failures.length === 0 && (s.inserted < 20 || s.removed < 20 || s.moved < 5
                        || s.changed < 100 || clears < 1))
                    probe.fail("the run did not exercise every signal: " + JSON.stringify(s));
            } catch (e) {
                probe.fail("threw: " + e + " " + e.stack);
            }
            if (probe.failures.length === 0) console.warn("LIST_RANDOM_DONE");
            else console.warn("LIST_RANDOM_FAILURE " + probe.failures.join(" | "));
            Qt.quit();
        }
    }
}
