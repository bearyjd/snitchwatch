import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: panel
    objectName: "savedInvestigations"

    required property QtObject controller
    required property HistorySearchBar searchBar
    required property bool historyEnabled

    property var entries: []
    property string notice: ""
    readonly property bool canSearch: historyEnabled && controller.available
        && controller.filterAvailable && searchBar.visible

    function accept(text) {
        const result = JSON.parse(text);
        notice = result.error || "";
        if (result.entries)
            entries = result.entries;
        return result;
    }

    Controls.Button {
        id: disclose
        objectName: "savedInvestigationsToggle"
        text: checked ? "Hide saved searches" : "Saved searches"
        checkable: true
        onToggled: {
            if (checked) {
                panel.entries = [];
                panel.accept(panel.controller.savedInvestigations());
            }
        }
    }

    ColumnLayout {
        visible: disclose.checked
        Layout.fillWidth: true

        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: "Save a name, search terms and a time range on this device. Search terms may identify apps or destinations. No connection records are copied."
        }
        Controls.Label {
            Layout.fillWidth: true
            visible: !panel.canSearch
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: panel.controller.available && panel.controller.filterAvailable
                ? "Turn on Connection History to open or save a search. You can still remove saved searches."
                : "Opening or saving searches requires a bridge with server-side History search. You can still remove saved searches."
        }

        Flow {
            Layout.fillWidth: true
            visible: panel.canSearch
            spacing: Kirigami.Units.smallSpacing
            Controls.TextField {
                id: nameField
                objectName: "savedInvestigationName"
                Accessible.name: "Name for the current search"
                placeholderText: "Name for the current search"
                maximumLength: 128
                selectByMouse: true
            }
            Controls.Button {
                objectName: "saveInvestigation"
                text: "Save current search"
                enabled: nameField.text.trim().length > 0 && panel.searchBar.validRange
                onClicked: {
                    const form = panel.searchBar;
                    const saved = panel.accept(panel.controller.saveInvestigation(nameField.text,
                        form.query, form.rangeName, form.rangeFromMs, form.rangeToMs));
                    if (!saved.error)
                        nameField.clear();
                }
            }
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: panel.notice.length > 0
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: panel.notice
        }

        Repeater {
            model: panel.entries
            delegate: ColumnLayout {
                id: saved
                Layout.fillWidth: true
                required property var modelData

                Controls.Label {
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    text: saved.modelData.name
                }
                Flow {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.smallSpacing
                    Controls.Button {
                        objectName: "openInvestigation"
                        text: "Open search"
                        Accessible.name: "Open saved search " + saved.modelData.name
                        enabled: panel.canSearch && !panel.controller.busy
                        onClicked: {
                            const result = panel.accept(panel.controller.reopenInvestigation(saved.modelData.name));
                            if (result.entry)
                                panel.searchBar.showSaved(result.entry);
                        }
                    }
                    Controls.Button {
                        objectName: "removeInvestigation"
                        text: "Remove saved search"
                        Accessible.name: "Remove saved search " + saved.modelData.name
                        onClicked: panel.accept(panel.controller.removeInvestigation(saved.modelData.name))
                    }
                }
            }
        }
        Controls.Label {
            visible: panel.entries.length === 0 && panel.notice.length === 0
            textFormat: Text.PlainText
            text: "No saved searches."
        }
    }
}
