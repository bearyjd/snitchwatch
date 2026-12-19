// Rule editor (roadmap P2.1): write a new rule, or change one Snitchwatch
// may change.
//
// Conditions are ANDed: a connection matches when every condition does. Each
// condition offers only the match kinds the bridge accepts for its operand
// (`rules::editor::operands`). Every change is checked as the bridge will
// check it (`RuleEditorController.check`): problems block saving; warnings
// say what the rule does that may surprise; cautions say what replacing the
// old rule loosens, and saving over them takes a second click.
//
// The bridge checks again, refuses read-only rules, and answers the save.
// The sheet stays open until the firewall confirms it, and shows why when it
// doesn't. Renaming saves the rule under the new name first, then removes
// the old one.
//
// Every label is plain text: names, values and reasons can come from the
// firewall service. Checkboxes carry no text; their label sits beside them.
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

SizedOverlaySheet {
    id: sheet
    title: sheet.forProfile ? "New rule for this profile"
         : sheet.controller && sheet.controller.editingName.length > 0 ? "Edit rule"
         : sheet.cloning ? "Clone rule" : "New rule"
    preferredWidth: Kirigami.Units.gridUnit * 34

    property RuleEditorController controller
    // A profile's rule (issue #46): it lasts while its profile is active, is
    // on, never decides first and is logged, so those controls are hidden.
    readonly property bool forProfile: !!sheet.controller && sheet.controller.profileId.length > 0
    // `rules::editor::RuleDraft`.
    property var draft: ({ name: "", description: "", enabled: true, action: "deny",
                           duration: "always", precedence: false, nolog: false,
                           conditions: [] })
    readonly property var checked: sheet.controller && sheet.controller.checkJson
                                   ? JSON.parse(sheet.controller.checkJson)
                                   : ({ problems: [], warnings: [], cautions: [] })
    // `{ operands, durations }` from the controller.
    property var catalogue: ({ operands: [], durations: [] })
    property bool showAdvanced: false
    // The time is typed, not a preset; typing "1h" on the way to "1h30m"
    // mustn't switch to the "1 hour" preset and hide the field.
    property bool customDuration: false
    // Opened on a copy of a rule (`startClone`): a new rule, titled so.
    property bool cloning: false
    // Save was refused over cautions; the next click confirms them.
    property bool confirming: false
    readonly property bool renaming: !!sheet.controller
                                     && sheet.controller.editingName.length > 0
                                     && sheet.draft.name !== sheet.controller.editingName
    readonly property var actions: [
        { value: "deny", label: "Deny" },
        { value: "allow", label: "Allow" },
        { value: "reject", label: "Reject" }
    ]
    readonly property var kindLabels: ({ exact: "is", pattern: "matches the pattern",
                                         network: "is in the network" })

    // Open on a draft (JSON); returns whether it opened.
    function begin(draftJson) {
        if (!draftJson) return false;
        if (sheet.catalogue.operands.length === 0) {
            sheet.catalogue = JSON.parse(sheet.controller.catalogueJson());
        }
        sheet.draft = JSON.parse(draftJson);
        sheet.showAdvanced = sheet.draft.precedence || sheet.draft.nolog;
        sheet.customDuration = !sheet.catalogue.durations.some(function (d) {
            return d.value === sheet.draft.duration;
        });
        sheet.confirming = false;
        sheet.cloning = false;
        sheet.open();
        return true;
    }

    function startNew() {
        return !!sheet.controller && sheet.begin(sheet.controller.newRule());
    }

    // `formJson`: the simulator's prefill form for a connection.
    function startPrefill(formJson) {
        return !!sheet.controller && sheet.begin(sheet.controller.prefill(formJson));
    }

    // A new rule denying one destination (a threat-feed finding): an address,
    // or with `asNetwork` a listed range. Nothing is saved until Save.
    function startDenyDestination(text, asNetwork) {
        return !!sheet.controller && sheet.begin(sheet.controller.denyDestination(text, asNetwork));
    }

    // A new rule for profile `profileId` (the Profiles page).
    function startProfileRule(profileId) {
        return !!sheet.controller && sheet.begin(sheet.controller.newProfileRule(profileId));
    }

    // `editableJson`: `RulesModel.editableRuleJson`.
    function startEdit(editableJson) {
        return !!sheet.controller && sheet.begin(sheet.controller.load(editableJson));
    }

    // `cloneableJson`: `RulesModel.cloneableRuleJson`. Opens a new rule
    // with the rule's fields under a new name; nothing is saved until Save.
    function startClone(cloneableJson) {
        if (!sheet.controller || !sheet.begin(sheet.controller.startClone(cloneableJson))) {
            return false;
        }
        sheet.cloning = true;
        return true;
    }

    function update(changes) {
        sheet.draft = Object.assign({}, sheet.draft, changes);
        sheet.confirming = false;
        if (sheet.controller) sheet.controller.check(JSON.stringify(sheet.draft));
    }

    function setCondition(index, changes) {
        const list = sheet.draft.conditions.slice();
        list[index] = Object.assign({}, list[index], changes);
        sheet.update({ conditions: list });
    }

    function removeCondition(index) {
        const list = sheet.draft.conditions.slice();
        list.splice(index, 1);
        sheet.update({ conditions: list });
    }

    // The operands a condition's picker offers: all of them, except one the
    // connected daemon refuses (`refusedByNewerDaemon`, while the controller's
    // `refuseSourceNetwork` is set) unless this condition already uses it.
    function operandChoices(current) {
        const refusing = !!sheet.controller && sheet.controller.refuseSourceNetwork;
        return sheet.catalogue.operands.filter(function (o) {
            return !refusing || !o.refusedByNewerDaemon || o.operand === current;
        });
    }

    function operandInfo(operand) {
        return sheet.catalogue.operands.find(function (o) { return o.operand === operand; })
            || { operand: operand, kinds: ["exact"], help: "" };
    }

    // A changed operand keeps the value, takes its first offered kind if the
    // old one isn't offered, and defaults case-sensitivity on for paths.
    function chooseOperand(index, operand) {
        const kinds = sheet.operandInfo(operand).kinds;
        const kind = sheet.draft.conditions[index].kind;
        sheet.setCondition(index, {
            operand: operand,
            kind: kinds.indexOf(kind) >= 0 ? kind : kinds[0],
            caseSensitive: operand === "process.path" || operand === "process.parent.path"
        });
    }

    function addCondition() {
        const list = sheet.draft.conditions.concat([{ operand: "process.path", kind: "exact",
                                                       value: "", caseSensitive: true }]);
        sheet.update({ conditions: list });
    }

    function durationIndex() {
        const i = sheet.catalogue.durations.findIndex(function (d) {
            return d.value === sheet.draft.duration;
        });
        return i >= 0 && !sheet.customDuration ? i : sheet.catalogue.durations.length;
    }

    function chooseDuration(index) {
        const presets = sheet.catalogue.durations;
        sheet.customDuration = index >= presets.length;
        sheet.update({ duration: sheet.customDuration ? "30m" : presets[index].value });
    }

    function save() {
        if (!sheet.controller) return;
        const sent = sheet.controller.submit(JSON.stringify(sheet.draft), sheet.confirming);
        if (!sent && sheet.checked.problems.length === 0 && sheet.checked.cautions.length > 0) {
            sheet.confirming = true;
        }
    }

    // Closed after a save: its result stays, shown under the Rules page's
    // title (a renamed rule's note, say). Closed any other way while not
    // waiting: nothing is left to say.
    property bool closingSaved: false

    Connections {
        target: sheet.controller
        function onSaved() {
            sheet.closingSaved = true;
            sheet.close();
        }
        // The daemon's policy changed while open: re-check the draft so its
        // problems (and Save) follow; the operand pickers re-bind on their own.
        // Deferred: the change can be signalled from inside a controller call.
        function onRefuseSourceNetworkChanged() {
            Qt.callLater(function () {
                if (sheet.visible) sheet.controller.check(JSON.stringify(sheet.draft));
            });
        }
    }

    onClosed: {
        if (!sheet.closingSaved && sheet.controller && !sheet.controller.busy) {
            sheet.controller.statusText = "";
        }
        sheet.closingSaved = false;
    }

    Timer {
        interval: 1000
        repeat: true
        running: !!sheet.controller && sheet.controller.busy
        onTriggered: sheet.controller.poll()
    }

    ColumnLayout {
        Layout.preferredWidth: sheet.preferredWidth
        spacing: Kirigami.Units.largeSpacing

        Kirigami.FormLayout {
            Layout.fillWidth: true

            RowLayout {
                Kirigami.FormData.label: "Name"
                visible: !sheet.forProfile
                RoundedField {
                    objectName: "editorName"
                    Layout.fillWidth: true
                    Accessible.name: "Name"
                    text: sheet.draft.name
                    onTextEdited: sheet.update({ name: text })
                }
                RoundedButton {
                    objectName: "editorSuggestName"
                    text: "Suggest"
                    onClicked: sheet.update({
                        name: sheet.controller.suggestName(JSON.stringify(sheet.draft))
                    })
                }
            }
            RoundedComboBox {
                objectName: "editorAction"
                Kirigami.FormData.label: "Action"
                Accessible.name: Kirigami.FormData.label + ": " + displayText
                model: sheet.actions
                textRole: "label"
                currentIndex: sheet.actions.findIndex(function (a) {
                    return a.value === sheet.draft.action;
                })
                onActivated: function (index) {
                    sheet.update({ action: sheet.actions[index].value });
                }
            }
            RoundedComboBox {
                objectName: "editorDuration"
                Kirigami.FormData.label: "Lasts"
                Accessible.name: Kirigami.FormData.label + ": " + displayText
                visible: !sheet.forProfile
                model: sheet.catalogue.durations.map(function (d) { return d.label; })
                       .concat(["Custom time"])
                currentIndex: sheet.durationIndex()
                onActivated: function (index) {
                    sheet.chooseDuration(index);
                }
            }
            RoundedField {
                objectName: "editorCustomDuration"
                Kirigami.FormData.label: "Time"
                Accessible.name: Kirigami.FormData.label
                visible: sheet.customDuration && !sheet.forProfile
                placeholderText: "Such as 30s, 5m or 1h30m"
                text: sheet.draft.duration
                onTextEdited: sheet.update({ duration: text })
            }
            GuardedSwitch {
                objectName: "editorEnabled"
                Kirigami.FormData.label: "On"
                Accessible.name: Kirigami.FormData.label
                visible: !sheet.forProfile
                checked: sheet.draft.enabled
                onToggled: sheet.update({ enabled: checked })
            }
            RoundedField {
                objectName: "editorDescription"
                Kirigami.FormData.label: "Description"
                Accessible.name: Kirigami.FormData.label
                visible: !sheet.forProfile
                text: sheet.draft.description
                onTextEdited: sheet.update({ description: text })
            }
        }

        SelectableText {
            Layout.fillWidth: true
            textFormat: Text.PlainText
            text: "Conditions: the rule matches a connection when all of them match."
            font.bold: true
            wrapMode: Text.Wrap
        }

        // By count, not by array: retyping a value mustn't rebuild the rows.
        Repeater {
            model: sheet.draft.conditions.length

            ColumnLayout {
                id: conditionRow
                required property int index
                readonly property var condition: sheet.draft.conditions[index] || ({})
                readonly property var info: sheet.operandInfo(conditionRow.condition.operand)
                readonly property var choices: sheet.operandChoices(conditionRow.condition.operand)
                Layout.fillWidth: true
                spacing: 0

                RowLayout {
                    Layout.fillWidth: true
                    RoundedComboBox {
                        objectName: "editorOperand"
                        Accessible.name: "Condition " + (conditionRow.index + 1) + ": " + displayText
                        model: conditionRow.choices.map(function (o) {
                            return o.group + ": " + o.label;
                        })
                        currentIndex: conditionRow.choices.findIndex(function (o) {
                            return o.operand === conditionRow.condition.operand;
                        })
                        onActivated: function (i) {
                            sheet.chooseOperand(conditionRow.index, conditionRow.choices[i].operand);
                        }
                    }
                    RoundedComboBox {
                        objectName: "editorKind"
                        Accessible.name: "Condition " + (conditionRow.index + 1) + " matches: " + displayText
                        model: conditionRow.info.kinds.map(function (k) { return sheet.kindLabels[k]; })
                        currentIndex: conditionRow.info.kinds.indexOf(conditionRow.condition.kind)
                        onActivated: function (i) {
                            sheet.setCondition(conditionRow.index, { kind: conditionRow.info.kinds[i] });
                        }
                    }
                    RoundedField {
                        objectName: "editorValue"
                        Layout.fillWidth: true
                        Accessible.name: "Condition " + (conditionRow.index + 1) + " value"
                        text: conditionRow.condition.value || ""
                        onTextEdited: sheet.setCondition(conditionRow.index, { value: text })
                    }
                    RoundedButton {
                        objectName: "editorRemoveCondition"
                        icon.name: "list-remove"
                        text: "Remove"
                        Accessible.name: "Remove condition " + (conditionRow.index + 1)
                        display: Controls.AbstractButton.IconOnly
                        onClicked: sheet.removeCondition(conditionRow.index)
                    }
                }
                RowLayout {
                    Layout.fillWidth: true
                    visible: conditionRow.condition.kind !== "network"
                    RoundedCheckBox {
                        objectName: "editorCaseSensitive"
                        Accessible.name: "Condition " + (conditionRow.index + 1) + ": match upper and lower case exactly"
                        checked: !!conditionRow.condition.caseSensitive
                        onToggled: sheet.setCondition(conditionRow.index, { caseSensitive: checked })
                    }
                    SelectableText {
                        textFormat: Text.PlainText
                        text: "Match upper and lower case exactly"
                        wrapMode: Text.NoWrap
                    }
                }
                SelectableText {
                    objectName: "editorOperandHelp"
                    Layout.fillWidth: true
                    textFormat: Text.PlainText
                    text: conditionRow.info.help
                    color: Kirigami.Theme.disabledTextColor
                    wrapMode: Text.Wrap
                }
            }
        }

        RoundedButton {
            objectName: "editorAddCondition"
            text: "Add condition"
            icon.name: "list-add"
            onClicked: sheet.addCondition()
        }

        RoundedButton {
            objectName: "editorShowAdvanced"
            visible: !sheet.forProfile
            flat: true
            text: sheet.showAdvanced ? "Hide advanced options" : "Show advanced options"
            onClicked: sheet.showAdvanced = !sheet.showAdvanced
        }
        Kirigami.FormLayout {
            Layout.fillWidth: true
            visible: sheet.showAdvanced && !sheet.forProfile
            GuardedSwitch {
                objectName: "editorPrecedence"
                Kirigami.FormData.label: "Decide first"
                Accessible.name: Kirigami.FormData.label
                checked: sheet.draft.precedence
                onToggled: sheet.update({ precedence: checked })
            }
            GuardedSwitch {
                objectName: "editorNolog"
                Kirigami.FormData.label: "Don't log"
                Accessible.name: Kirigami.FormData.label
                checked: sheet.draft.nolog
                onToggled: sheet.update({ nolog: checked })
            }
        }

        Kirigami.Separator {
            Layout.fillWidth: true
        }

        Repeater {
            model: sheet.checked.problems
            SelectableText {
                objectName: "editorProblem"
                required property string modelData
                Layout.fillWidth: true
                textFormat: Text.PlainText
                text: modelData
                color: Kirigami.Theme.negativeTextColor
                wrapMode: Text.Wrap
            }
        }
        Repeater {
            model: sheet.checked.warnings
            SelectableText {
                objectName: "editorWarning"
                required property string modelData
                Layout.fillWidth: true
                textFormat: Text.PlainText
                text: modelData
                color: Kirigami.Theme.neutralTextColor
                wrapMode: Text.Wrap
            }
        }
        Repeater {
            model: sheet.checked.cautions
            SelectableText {
                objectName: "editorCaution"
                required property string modelData
                Layout.fillWidth: true
                textFormat: Text.PlainText
                text: modelData
                color: Kirigami.Theme.negativeTextColor
                wrapMode: Text.Wrap
            }
        }
        SelectableText {
            objectName: "editorRenameNote"
            visible: sheet.renaming
            Layout.fillWidth: true
            textFormat: Text.PlainText
            text: "Renaming saves the rule under its new name, then removes the old one. "
                + "Until then both exist; if removing fails, Snitchwatch says which rules are left."
            wrapMode: Text.Wrap
        }
        SelectableText {
            objectName: "editorStatus"
            visible: text.length > 0
            Layout.fillWidth: true
            textFormat: Text.PlainText
            text: sheet.controller ? sheet.controller.statusText : ""
            wrapMode: Text.Wrap
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Kirigami.Units.largeSpacing
            RoundedButton {
                objectName: "editorCancel"
                Layout.fillWidth: true
                text: "Cancel"
                onClicked: sheet.close()
            }
            RoundedButton {
                objectName: "editorSave"
                Layout.fillWidth: true
                enabled: !!sheet.controller && !sheet.controller.busy
                         && sheet.checked.problems.length === 0
                text: sheet.confirming ? "Save anyway" : "Save"
                icon.name: "document-save"
                onClicked: sheet.save()
            }
        }
    }
}
