// The History time range (H03-3c): presets and a custom start and end. The
// range itself is resolved in Rust once per search (history_range.rs); this
// only turns the controls into the controller's arguments and refuses what
// the bridge would silently move or refuse, saying why. The custom span is in
// local time, `yyyy-MM-dd HH:mm`, the end not included (OD5). A problem sends
// an empty span (from = to = 0), which the controller treats as "do not
// search": a typo must never widen the search to everything.
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: range
    objectName: "historyRangeBar"

    // What the controller is asked for: "all", "hour", "day", "week" or
    // "custom" (then fromMs and toMs, 0 and 0 while there is a problem).
    property string name: "all"
    property double fromMs: 0
    property double toMs: 0
    property string problem: ""
    property bool restoring: false
    // The range or its custom ends were edited: the search must be sent again.
    signal edited()

    readonly property double dayMs: 86400000
    // The bridge allows an end up to a day past its clock; stay a minute inside
    // so a clock stepping back between pages cannot push a search past it.
    readonly property double marginMs: 60000
    readonly property string formatText: "yyyy-MM-dd HH:mm"

    spacing: Kirigami.Units.smallSpacing

    // A local `yyyy-MM-dd HH:mm` as milliseconds, NaN when it is not a real
    // date and time (2026-02-31 is not).
    function parseLocal(text) {
        const m = /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/.exec(String(text).trim());
        if (!m)
            return NaN;
        const y = Number(m[1]), mo = Number(m[2]) - 1, d = Number(m[3]), h = Number(m[4]), mi = Number(m[5]);
        const date = new Date(y, mo, d, h, mi);
        return date.getFullYear() === y && date.getMonth() === mo && date.getDate() === d
            && date.getHours() === h && date.getMinutes() === mi ? date.getTime() : NaN;
    }

    function evaluate() {
        name = preset.currentValue;
        fromMs = 0;
        toMs = 0;
        problem = "";
        if (name !== "custom")
            return;
        const from = parseLocal(fromField.text);
        const to = parseLocal(toField.text);
        if (isNaN(from) || isNaN(to))
            problem = "Enter the start and the end as " + formatText + " (local time).";
        else if (from < 0)
            problem = "The start must be in 1970 or later.";
        else if (to > Date.now() + dayMs - marginMs)
            problem = "The end can be at most a day ahead of now.";
        else if (from >= to)
            problem = "The start must be before the end (the end itself is not included).";
        else {
            fromMs = from;
            toMs = to;
        }
    }

    function restore(saved) {
        const index = preset.indexOfValue(saved.range);
        if (index < 0)
            return;
        restoring = true;
        preset.currentIndex = index;
        name = saved.range;
        fromMs = saved.fromMs;
        toMs = saved.toMs;
        problem = "";
        if (name === "custom") {
            // Preserve instants through a timezone change or a repeated
            // local hour. Do not parse the formatted display on restore.
            fromField.text = Qt.formatDateTime(new Date(fromMs), formatText);
            toField.text = Qt.formatDateTime(new Date(toMs), formatText);
        }
        restoring = false;
    }

    // A custom range opens on the last hour, so it is valid from the start.
    function fillCustom() {
        const now = Date.now();
        fromField.text = Qt.formatDateTime(new Date(now - 3600000), formatText);
        toField.text = Qt.formatDateTime(new Date(now), formatText);
    }

    Flow {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing

        Controls.Label {
            text: "Time range"
            textFormat: Text.PlainText
            Accessible.ignored: true
        }

        Controls.ComboBox {
            id: preset
            objectName: "historyRange"
            Accessible.name: "Time range"
            textRole: "label"
            valueRole: "value"
            model: [
                { label: "All recorded history", value: "all" },
                { label: "Last hour", value: "hour" },
                { label: "Last 24 hours", value: "day" },
                { label: "Last 7 days", value: "week" },
                { label: "Custom range\u2026", value: "custom" }
            ]
            onActivated: {
                if (currentValue === "custom" && fromField.text === "" && toField.text === "")
                    range.fillCustom();
                range.evaluate();
                range.edited();
            }
        }

        Controls.TextField {
            id: fromField
            objectName: "historyRangeFrom"
            visible: preset.currentValue === "custom"
            Accessible.name: "Range start (from, included)"
            placeholderText: range.formatText
            maximumLength: 16
            onTextChanged: {
                if (range.restoring)
                    return;
                range.evaluate();
                range.edited();
            }
        }

        Controls.TextField {
            id: toField
            objectName: "historyRangeTo"
            visible: preset.currentValue === "custom"
            Accessible.name: "Range end (to, not included)"
            placeholderText: range.formatText
            maximumLength: 16
            onTextChanged: {
                if (range.restoring)
                    return;
                range.evaluate();
                range.edited();
            }
        }
    }

    Controls.Label {
        Layout.fillWidth: true
        visible: preset.currentValue === "custom" && range.problem === ""
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        color: Kirigami.Theme.disabledTextColor
        text: "Local time. The start is included, the end is not."
    }

    Controls.Label {
        Layout.fillWidth: true
        objectName: "historyRangeProblem"
        visible: preset.currentValue === "custom" && range.problem !== ""
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        color: Kirigami.Theme.negativeTextColor
        text: range.problem
    }
}
