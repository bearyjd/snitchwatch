// The History search (H03-3c): one search field in the chip grammar the
// Connections page uses, the chips it parsed, the time range and the status
// line. The text is the source of truth and goes to the controller as typed
// (`controller.setSearch`, debounced there); parsing, the limits and the wire
// filter are Rust's (history_filter.rs, history_search.rs), and the chips and
// the status come back in `controller.searchJson`. This file only draws them.
// Chips are read-only text: the controller gives no byte span to remove one
// in place, so the field is the editing surface, Add filter appends a term and
// Clear filter empties it. Shown only on a bridge with historyFilterV1
// (`controller.filterAvailable`); the page keeps its own fields otherwise.
import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: bar
    objectName: "historySearchBar"

    required property var controller
    readonly property var search: parse(controller.searchJson)
    // The controller has said something about the search (a status line).
    readonly property bool said: search !== null && search.text !== ""
    readonly property var kinds: ["app", "host", "port", "verdict", "answered", "proto", "rule"]
    property bool adding: false
    property string addError: ""
    property bool restoringSaved: false
    readonly property string query: field.text
    readonly property string rangeName: range.name
    readonly property double rangeFromMs: range.fromMs
    readonly property double rangeToMs: range.toMs
    readonly property bool validRange: range.problem === ""

    function showSaved(entry) {
        restoringSaved = true;
        range.restore(entry);
        field.text = entry.query;
        restoringSaved = false;
    }

    // Test seams: what the page asked of the controller.
    signal searchRequested(string text, string range, double fromMs, double toMs)
    signal olderRequested()

    visible: controller.available && controller.filterAvailable
    spacing: Kirigami.Units.smallSpacing

    function parse(json) {
        try {
            return json ? JSON.parse(json) : null;
        } catch (e) {
            return null;
        }
    }

    function sync() {
        if (restoringSaved)
            return;
        searchRequested(field.text, range.name, range.fromMs, range.toMs);
        controller.setSearch(field.text, range.name, range.fromMs, range.toMs);
    }

    // The words of a chip, and of the line that explains its problem.
    function chipText(chip) {
        const mark = chip.problem !== null ? "\u26A0 " : "";
        if (chip.kind === "text")
            return mark + chip.value;
        if (chip.kind === "app" || chip.kind === "host")
            return mark + chip.kind + " contains " + chip.value;
        return mark + chip.kind + ": " + chip.value;
    }
    function termText(chip) {
        return chip.kind === "text" ? chip.value : chip.kind + ":" + chip.value;
    }

    // Append `kind:value` to the text, quoting a value with whitespace. The
    // grammar has no escape for a quote, so such a value is refused; so is an
    // addition that would not fit (the field would cut it).
    function addTerm() {
        const value = addValue.text.trim();
        if (value === "") {
            addError = "Enter a value to add.";
            return;
        }
        if (value.indexOf("\"") >= 0) {
            addError = "A value can't contain a quote (\") in this search.";
            return;
        }
        const term = kinds[addKind.currentIndex] + ":" + (/\s/.test(value) ? "\"" + value + "\"" : value);
        const current = field.text.replace(/\s+$/, "");
        const next = current === "" ? term : current + " " + term;
        if (next.length > field.maximumLength) {
            addError = "That would make the search too long.";
            return;
        }
        field.text = next;
        addValue.text = "";
    }

    Component.onCompleted: {
        if (controller.filterAvailable)
            sync();
    }

    // The capability appears (first start, a reconnect, the page re-created):
    // the controller forgot the search, so tell it what the field says.
    Connections {
        target: bar.controller
        function onFilterAvailableChanged() {
            if (bar.controller.filterAvailable)
                bar.sync();
        }
    }

    Controls.Label {
        text: "Search history"
        textFormat: Text.PlainText
        Accessible.ignored: true
    }

    Controls.TextField {
        id: field
        objectName: "historySearchField"
        Layout.fillWidth: true
        Accessible.name: "Filter history"
        placeholderText: "app:firefox host:example.org verdict:deny"
        maximumLength: 1024
        onTextChanged: bar.sync()
    }

    Flow {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing

        GuardedButton {
            objectName: "historyClearFilter"
            visible: field.text !== ""
            text: "Clear filter"
            Accessible.name: "Clear filter"
            onClicked: {
                field.text = "";
                field.forceActiveFocus();
            }
        }

        GuardedButton {
            objectName: "historyAddToggle"
            text: bar.adding ? "Hide add filter" : "Add filter\u2026"
            Accessible.name: bar.adding ? "Hide the add filter form" : "Add a filter term"
            onClicked: {
                bar.adding = !bar.adding;
                bar.addError = "";
                if (bar.adding)
                    addValue.forceActiveFocus();
            }
        }
    }

    Flow {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing
        visible: bar.adding

        Controls.ComboBox {
            id: addKind
            objectName: "historyAddKind"
            Accessible.name: "Filter term kind"
            model: bar.kinds
        }

        Controls.TextField {
            id: addValue
            objectName: "historyAddValue"
            width: Kirigami.Units.gridUnit * 14
            Accessible.name: "Filter term value"
            placeholderText: "Value"
            maximumLength: 256
            onTextChanged: bar.addError = ""
            onAccepted: bar.addTerm()
        }

        GuardedButton {
            objectName: "historyAddTerm"
            text: "Add"
            Accessible.name: "Add this filter term"
            onClicked: bar.addTerm()
        }
    }

    Controls.Label {
        Layout.fillWidth: true
        objectName: "historyAddError"
        visible: bar.adding && bar.addError !== ""
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        color: Kirigami.Theme.negativeTextColor
        text: bar.addError
    }

    // What was typed, as the controller read it. Problems are shown, never
    // dropped: a term that does nothing it seems to must say so.
    Flow {
        id: chipFlow
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing
        visible: chips.count > 0

        Repeater {
            id: chips
            model: bar.search ? bar.search.chips : []
            delegate: Controls.Label {
                required property var modelData
                objectName: "historyChip"
                width: Math.min(implicitWidth, chipFlow.width)
                elide: Text.ElideRight
                Accessible.name: text
                textFormat: Text.PlainText
                text: bar.chipText(modelData)
                padding: Kirigami.Units.smallSpacing
                color: modelData.problem !== null ? Kirigami.Theme.neutralTextColor : Kirigami.Theme.textColor
                background: Rectangle {
                    radius: Theme.radiusSmall
                    color: Kirigami.Theme.alternateBackgroundColor
                    border.color: modelData.blocks ? Kirigami.Theme.negativeTextColor : Kirigami.Theme.disabledTextColor
                }
            }
        }
    }

    Repeater {
        model: bar.search ? bar.search.chips.filter(chip => chip.problem !== null) : []
        delegate: Controls.Label {
            required property var modelData
            objectName: "historyChipProblem"
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            color: Kirigami.Theme.neutralTextColor
            text: bar.termText(modelData) + " \u2014 " + modelData.problem
        }
    }

    Controls.Label {
        Layout.fillWidth: true
        objectName: "historySearchHelp"
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        color: Kirigami.Theme.disabledTextColor
        text: "Terms: app: host: port: verdict:allow or deny, answered: proto: rule:. "
            + "app: and host: terms are \"contains\" matches, case-insensitive for A-Z only, "
            + "not whole domains: host:example.org also matches notexample.org. "
            + "Several values of one term are alternatives; different terms must all match."
    }

    HistoryRangeBar {
        id: range
        Layout.fillWidth: true
        onEdited: bar.sync()
    }

    Controls.Label {
        Layout.fillWidth: true
        objectName: "historySearchStatus"
        visible: bar.said
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        text: bar.said ? bar.search.text : ""
    }

    Controls.Label {
        Layout.fillWidth: true
        objectName: "historySearchGaps"
        visible: bar.said && Boolean(bar.search.gapsNote)
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
        text: visible ? bar.search.gapsNote : ""
    }

    GuardedButton {
        objectName: "historySearchOlder"
        visible: bar.said && bar.search.canSearchOlder
        enabled: !bar.controller.busy
        text: "Search older"
        Accessible.name: "Search older"
        onClicked: {
            bar.olderRequested();
            bar.controller.older();
        }
    }
}
