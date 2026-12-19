// Filter chips for the search text's verdict: app: host: port: country: terms,
// and a kind + value row to add one. The text query stays the one source of
// truth: the chips are read from it (model.filterChipsJson) and add/remove
// write it back (model.addFilterChip / removeFilterChip), so the search field,
// the chips and the rows never disagree. What a term means, how a value is
// quoted and which terms are malformed is decided in Rust
// (connections/filter/chips.rs). A malformed term (port:abc, verdict:maybe,
// host:) is drawn with a warning and its reason, never dropped quietly.
// Each chip is a Tab stop; Enter, Space, Delete and Backspace remove it.
import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

ColumnLayout {
    id: chips
    property var model
    // The kind + value row is closed until asked for, to keep the bar short;
    // the filter bar's "Add filter" button opens it and takes focus back when
    // the last chip is removed.
    property bool adding: false
    property Item returnFocusTo
    visible: items.length > 0 || adding

    readonly property var items: parse(model ? model.filterText : "")
    readonly property var kinds: ["verdict", "app", "host", "port", "country"]

    function parse(query) {
        if (!model) return []
        try {
            return JSON.parse(model.filterChipsJson(query))
        } catch (e) {
            return []
        }
    }
    function label(chip) { return chip.kind + ":" + chip.value }
    // Move focus to the chip now at `index` (or the one before it), else to
    // the bar's Add filter button, so removing from the keyboard never drops focus.
    function refocus(index) {
        const n = rep.count
        if (n > 0) {
            rep.itemAt(Math.min(index, n - 1)).forceActiveFocus()
        } else {
            if (returnFocusTo) returnFocusTo.forceActiveFocus()
        }
    }
    // A timer on this item, not Qt.callLater from the delegate: the delegate
    // is destroyed by the removal, which would drop the call.
    Timer {
        id: refocusTimer
        property int index: 0
        interval: 0
        onTriggered: chips.refocus(index)
    }
    function refocusLater(index) {
        refocusTimer.index = index
        refocusTimer.restart()
    }
    function focusValue() { valueField.forceActiveFocus() }
    function add() {
        const why = model.addFilterChip(kindBox.currentText, valueField.text)
        error.text = why
        if (why === "") valueField.text = ""
    }

    spacing: Kirigami.Units.smallSpacing

    Flow {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing

        Repeater {
            id: rep
            model: chips.items
            delegate: RoundedButton {
                id: chip
                required property int index
                required property var modelData
                objectName: "filterChip"
                readonly property bool malformed: modelData.problem !== null
                readonly property string term: chips.label(modelData)
                text: (malformed ? "\u26A0 " : "") + term + " \u00D7"
                activeFocusOnTab: true
                Accessible.name: "Remove filter " + term + (malformed ? " (" + modelData.problem + ")" : "")
                onClicked: {
                    // Read before removing: the removal destroys this delegate.
                    const at = chip.index
                    const owner = chips
                    owner.model.removeFilterChip(at)
                    owner.refocusLater(at)
                }
                // Space is the button's own; Keys.onBackPressed is the Android
                // Back key, not Backspace, hence the explicit key test.
                Keys.onPressed: event => {
                    if (event.key === Qt.Key_Delete || event.key === Qt.Key_Backspace
                            || event.key === Qt.Key_Return || event.key === Qt.Key_Enter) {
                        event.accepted = true
                        clicked()
                    }
                }
            }
        }
    }

    // Why each malformed term does nothing it seems to. External text, so
    // PlainText.
    Repeater {
        model: chips.items.filter(c => c.problem !== null)
        delegate: SelectableText {
            required property var modelData
            objectName: "filterChipProblem"
            Layout.fillWidth: true
            text: chips.label(modelData) + " \u2014 " + modelData.problem
            textFormat: Text.PlainText
            wrapMode: Text.WordWrap
            color: Kirigami.Theme.neutralTextColor
        }
    }

    Flow {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing
        visible: chips.adding

        RoundedComboBox {
            id: kindBox
            objectName: "chipKind"
            model: chips.kinds
            currentIndex: 1
            Accessible.name: "Filter kind: " + displayText
        }
        RoundedField {
            id: valueField
            objectName: "chipValue"
            width: Kirigami.Units.gridUnit * 12
            placeholderText: "Value"
            Accessible.name: "Filter value"
            onTextEdited: error.text = ""
            onAccepted: chips.add()
        }
        RoundedButton {
            objectName: "chipAdd"
            text: "Add filter"
            onClicked: chips.add()
        }
    }

    SelectableText {
        id: error
        objectName: "chipError"
        Layout.fillWidth: true
        visible: chips.adding && text.length > 0
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
        color: Kirigami.Theme.negativeTextColor
    }
}
