// Profiles tab — view layer over ProfilesModel.
//
// Same list/detail shape as BlocklistsPage.qml/RulesPage.qml: a ListView of
// profiles bound to `ProfilesModel`, with a Kirigami.OverlaySheet detail
// view for rename / edit network matchers / activate / deactivate / delete.
//
// Network matchers are edited as a single comma-separated text field (the
// "simple string list editor" the design calls for) — `ProfilesModel`
// parses/joins the list on the Rust side (`profiles::parse_matchers`), so
// this page never touches individual matcher strings.
//
// create/rename/updateMatchers/deleteProfile/activateProfile/deactivateProfile
// are plain qinvokables on `ProfilesModel`; they emit `profileChangeRequested`
// with a JSON-encoded `ClientMessage` for the live bridge feed to forward —
// the same signal-out pattern `BlocklistsModel.subscribe`/`RulesModel.setEnabled`
// use (no bridge changes, no local optimistic mutation — the row reflects
// the server's next `SetProfiles`/`ProfileChanged` push).
import QtQuick
import QtQuick.Layouts
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ScrollablePage {
    id: page
    title: "Profiles"
    property bool textTraceTitle: true

    // Injected by the caller (main.qml) so the model's lifetime is owned there.
    property ProfilesModel model
    property QtObject scheduleRules
    property BridgeFeed scheduleBridge

    // Snapshot of the profile currently shown in the detail sheet.
    property string inspectId: ""
    property string inspectName: ""
    property string inspectMatchers: ""
    property bool inspectActive: false
    property bool confirmingDelete: false
    // The inspected profile's rules (`profiles::rules_view`), refreshed from
    // the model while the sheet is open.
    property var inspectRules: []
    // Reopen the inspector once the rule editor closes.
    property bool returnToInspector: false
    // Exposed for the headless probe (tests/profile_rules_qml.rs).
    ScheduleSheet {
        id: schedules
        profileModel: page.model
        rulesModel: page.scheduleRules
        bridgeConnected: page.scheduleBridge?.ok ?? false
        bridgeSession: page.scheduleBridge?.liveSession ?? ""
    }
    property alias scheduleSheet: schedules
    property alias inspectorSheet: inspector
    property alias ruleEditor: ruleEditor

    // Where the bridge keeps profiles (`SetProfiles.storage`, issue #46). Not
    // persistent until the bridge says so: no model, no message yet, or an
    // older bridge all mean "kept in memory only".
    readonly property bool storagePersistent: page.model ? page.model.storagePersistent : false
    readonly property string storageReason: page.model ? page.model.storageReason : ""
    readonly property string profileNote: page.model ? page.model.profileNote : ""
    // Whether the bridge applies the active profile's rules (issue #46 Part
    // 2); not until it says so, and never for an older one.
    readonly property bool appliesRules: page.model ? page.model.appliesRules : false
    readonly property string notAppliedReason: page.model ? page.model.notAppliedReason : ""

    // New-profile creation box lives in the page header, mirroring
    // BlocklistsPage's subscribe box placement.
    titleDelegate: RowLayout {
        Layout.fillWidth: true
        spacing: Kirigami.Units.largeSpacing

        Kirigami.Heading {
            property bool textTraceable: true
            text: page.title
            level: 1
            Layout.alignment: Qt.AlignVCenter
        }
        RoundedField {
            id: newProfileName
            Layout.fillWidth: true
            placeholderText: "New profile name…"
            Accessible.name: "New profile name"
        }
        GuardedButton {
            text: "Create"
            Accessible.name: "Create profile"
            icon.name: "list-add"
            enabled: newProfileName.text.trim().length > 0
            onClicked: {
                page.model.createProfile(newProfileName.text.trim(), "");
                newProfileName.text = "";
            }
        }
    }

    // Issue #46: the system Snitchwatch service applies the active profile's
    // rules; each rule then says whether the firewall installed it. Any
    // other service applies none, and says so in a warning keyed on
    // `!page.appliesRules`, with its reason in a PlainText label. Profiles
    // are saved only when the service says so (`SetProfiles.storage`);
    // otherwise another warning says they are lost on restart. Fixed-text
    // messages, none dismissable; data never goes in an InlineMessage
    // (issue #51).
    header: ColumnLayout {
        spacing: 0

        GuardedButton {
            objectName: "openSchedules"
            text: "Schedules…"
            visible: !!page.scheduleRules
            Layout.alignment: Qt.AlignLeft
            onClicked: schedules.open()
        }

        Kirigami.InlineMessage {
            objectName: "appliedNote"
            Layout.fillWidth: true
            type: Kirigami.MessageType.Information
            visible: page.appliesRules
            text: "Profiles are applied to the firewall: while a profile is active, Snitchwatch "
                + "installs its rules, and each rule shows whether the firewall accepted it. "
                + "Blocking rules and blocklists still win over a profile's allow."
        }
        Kirigami.InlineMessage {
            objectName: "notAppliedBanner"
            Layout.fillWidth: true
            type: Kirigami.MessageType.Warning
            visible: !page.appliesRules
            text: "Profiles are not applied to the firewall here: activating one installs "
                + "no firewall rules, so it changes nothing that is allowed or blocked."
        }
        SelectableText {
            objectName: "notAppliedReason"
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            visible: !page.appliesRules && page.notAppliedReason.length > 0
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: "Why: " + page.notAppliedReason
        }
        Kirigami.InlineMessage {
            objectName: "memoryOnlyStorageBanner"
            Layout.fillWidth: true
            type: Kirigami.MessageType.Warning
            visible: !page.storagePersistent
            text: "Profiles are kept in memory only, so they are lost when Snitchwatch's "
                + "background service restarts (for example on logout or reboot)."
        }
        SelectableText {
            objectName: "savedNote"
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            visible: page.storagePersistent
            wrapMode: Text.Wrap
            opacity: 0.7
            text: "Profiles are saved, so they are kept when Snitchwatch's background service "
                + "restarts."
        }
        SelectableText {
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            visible: page.storageReason.length > 0
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: "Details: " + page.storageReason
        }
        // Why the last create/rename/matcher change was refused (#116). The
        // reason comes from the bridge, so it sits in a PlainText label.
        SelectableText {
            objectName: "profileNote"
            Layout.fillWidth: true
            Layout.margins: Kirigami.Units.smallSpacing
            visible: page.profileNote.length > 0
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: page.profileNote
        }
    }

    FocusOrderListView {
        id: list
        model: page.model
        currentIndex: -1
        reuseItems: true

        footer: ProfileAuditSection {
            width: list.width
            model: page.model
        }

        Kirigami.PlaceholderMessage {
            parent: list
            anchors.centerIn: parent
            width: list.width - (Kirigami.Units.largeSpacing * 4)
            visible: (!page.model || page.model.count === 0) && !(list.footerItem && list.footerItem.expanded)
            icon.name: "preferences-system-network"
            text: "No profiles yet"
            explanation: "Create a profile above, e.g. \"At Home\" or \"Public Wi-Fi\", then set its network matchers to auto-activate it."
        }

        delegate: NavigableRow {
            id: row
            width: ListView.view ? ListView.view.width : implicitWidth
            highlighted: ListView.isCurrentItem
            focusPolicy: Qt.StrongFocus
            Accessible.name: row.isActive ? row.name + " (active)" : row.name
            Accessible.description: row.networkMatchers.length > 0 ? row.networkMatchers
                : "No network matchers (manual activation only)"

            required property string profileId
            required property string name
            required property string networkMatchers
            required property bool isActive

            // The texts the row draws, shared by its Labels and its Copy.
            readonly property string dotText: row.isActive ? "●" : "○"
            readonly property string matchersText: row.networkMatchers.length > 0
                ? row.networkMatchers : "No network matchers (manual activation only)"
            readonly property string activeText: "Active"

            onClicked: {
                list.currentIndex = row.index;
                page.openInspector(row);
            }

            // Right-click Copy of the row's text (mouse only; selectable-text plan, class C).
            RowCopyMenu {
                copyText: [row.dotText, row.name, row.matchersText]
                    .concat(row.isActive ? [row.activeText] : []).join("\n")
            }

            contentItem: RowLayout {
                spacing: Kirigami.Units.largeSpacing

                Controls.Label {
                    text: row.dotText
                    color: row.isActive ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.disabledTextColor
                    Layout.alignment: Qt.AlignVCenter
                }

                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: 0
                    Controls.Label {
                        textFormat: Text.PlainText
                        text: row.name
                        font.bold: true
                        elide: Text.ElideRight
                        Layout.fillWidth: true
                    }
                    Controls.Label {
                        textFormat: Text.PlainText
                        text: row.matchersText
                        opacity: 0.7
                        font: Kirigami.Theme.smallFont
                        elide: Text.ElideMiddle
                        Layout.fillWidth: true
                    }
                }

                Controls.Label {
                    visible: row.isActive
                    text: row.activeText
                    color: Kirigami.Theme.positiveTextColor
                    Layout.alignment: Qt.AlignVCenter
                }
            }
        }
    }

    function openInspector(row) {
        page.inspectId = row.profileId;
        page.inspectName = row.name;
        page.inspectMatchers = row.networkMatchers;
        page.inspectActive = row.isActive;
        page.confirmingDelete = false;
        page.refreshRules();
        inspector.open();
    }

    function refreshRules() {
        page.inspectRules = page.model && page.inspectId
            ? JSON.parse(page.model.rulesJson(page.inspectId)) : [];
    }

    // "Add rule…": the rule editor's profile mode, then back here.
    function addRule() {
        page.returnToInspector = true;
        inspector.close();
        if (!ruleEditor.startProfileRule(page.inspectId)) {
            page.returnToInspector = false;
            inspector.open();
        }
    }

    Connections {
        target: page.model
        function onModelReset() {
            page.refreshRules();
        }
    }

    RuleEditorController {
        id: ruleEditorController
        Component.onCompleted: startBridgeFeed()
    }
    RuleEditorSheet {
        id: ruleEditor
        controller: ruleEditorController
    }
    Connections {
        target: ruleEditor
        function onClosed() {
            if (!page.returnToInspector) return;
            page.returnToInspector = false;
            page.refreshRules();
            inspector.open();
        }
    }

    // Profile detail + rename + matcher editor + activate/deactivate/delete.
    // Kept as an OverlaySheet, same as BlocklistsPage/RulesPage's inspectors,
    // so it behaves identically at every width.
    SizedOverlaySheet {
        id: inspector
        title: page.inspectName
        // Focus goes into the sheet (Tab then reaches its first control, and
        // Escape closes it), on nothing that a held key could press.
        onOpened: inspector.contentItem.forceActiveFocus(Qt.TabFocusReason)

        ColumnLayout {
            Layout.preferredWidth: inspector.preferredWidth
            spacing: Kirigami.Units.largeSpacing

            Kirigami.FormLayout {
                Layout.fillWidth: true

                RoundedField {
                    id: renameField
                    Kirigami.FormData.label: "Name"
                    Accessible.name: "Profile name"
                    text: page.inspectName
                }
                GuardedButton {
                    Kirigami.FormData.label: " "
                    text: "Save name"
                    enabled: renameField.text.trim().length > 0 && renameField.text.trim() !== page.inspectName
                    onClicked: {
                        page.model.renameProfile(page.inspectId, renameField.text.trim());
                        page.inspectName = renameField.text.trim();
                    }
                }

                RoundedField {
                    id: matchersField
                    Kirigami.FormData.label: "Network matchers"
                    placeholderText: "Home*, Office-5G"
                    Accessible.name: "Network matchers"
                    text: page.inspectMatchers
                }
                GuardedButton {
                    Kirigami.FormData.label: " "
                    text: "Save matchers"
                    enabled: matchersField.text !== page.inspectMatchers
                    onClicked: {
                        page.model.updateMatchers(page.inspectId, matchersField.text);
                        page.inspectMatchers = matchersField.text;
                    }
                }

                SelectableText {
                    Kirigami.FormData.label: "Status"
                    textFormat: Text.PlainText
                    wrapMode: Text.NoWrap
                    text: page.inspectActive ? "Active" : "Inactive"
                    color: page.inspectActive ? Kirigami.Theme.positiveTextColor : Kirigami.Theme.neutralTextColor
                }
            }

            Kirigami.Separator {
                Layout.fillWidth: true
            }

            // The profile's rules and whether the firewall has them.
            SelectableText {
                textFormat: Text.PlainText
                wrapMode: Text.NoWrap
                text: "Rules"
                font.bold: true
            }
            SelectableText {
                objectName: "profileNoRules"
                Layout.fillWidth: true
                visible: page.inspectRules.length === 0
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: "No rules yet. Add one to make this profile change what is allowed or blocked."
            }
            Repeater {
                model: page.inspectRules
                ColumnLayout {
                    id: ruleRow
                    required property var modelData
                    Layout.fillWidth: true
                    spacing: 0
                    RowLayout {
                        Layout.fillWidth: true
                        // Right-click Copy of the rule (its conditions are elided, so both
                        // texts stay Labels; selectable-text plan, class B).
                        RowCopyMenu {
                            copyText: ruleRow.modelData.action + " " + ruleRow.modelData.conditions
                        }
                        Controls.Label {
                            objectName: "profileRuleAction"
                            textFormat: Text.PlainText
                            text: ruleRow.modelData.action
                            font.bold: true
                        }
                        Controls.Label {
                            objectName: "profileRuleConditions"
                            Layout.fillWidth: true
                            textFormat: Text.PlainText
                            text: ruleRow.modelData.conditions
                            elide: Text.ElideMiddle
                        }
                        GuardedButton {
                            objectName: "profileRuleRemove"
                            icon.name: "list-remove"
                            text: "Remove"
                            Accessible.name: "Remove rule: " + ruleRow.modelData.action + " "
                                + ruleRow.modelData.conditions
                            display: Controls.AbstractButton.IconOnly
                            onClicked: page.model.removeRule(page.inspectId, ruleRow.modelData.id)
                        }
                    }
                    SelectableText {
                        objectName: "profileRuleStatus"
                        textFormat: Text.PlainText
                        wrapMode: Text.NoWrap
                        text: ruleRow.modelData.status
                        color: ruleRow.modelData.installed ? Kirigami.Theme.positiveTextColor
                                                           : Kirigami.Theme.neutralTextColor
                    }
                    SelectableText {
                        objectName: "profileRuleReason"
                        Layout.fillWidth: true
                        visible: ruleRow.modelData.reason.length > 0
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        text: ruleRow.modelData.reason
                    }
                }
            }
            SelectableText {
                objectName: "profileEditorStatus"
                Layout.fillWidth: true
                visible: ruleEditorController.statusText.length > 0
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                text: ruleEditorController.statusText
            }
            GuardedButton {
                objectName: "profileAddRule"
                Layout.fillWidth: true
                text: "Add rule…"
                icon.name: "list-add"
                onClicked: page.addRule()
            }

            Kirigami.Separator {
                Layout.fillWidth: true
            }

            GuardedButton {
                Layout.fillWidth: true
                visible: !page.inspectActive
                text: "Activate"
                icon.name: "dialog-ok-apply"
                onClicked: {
                    page.model.activateProfile(page.inspectId);
                    page.inspectActive = true;
                }
            }
            GuardedButton {
                Layout.fillWidth: true
                visible: page.inspectActive
                text: "Deactivate"
                icon.name: "dialog-cancel"
                onClicked: {
                    page.model.deactivateProfile();
                    page.inspectActive = false;
                }
            }

            Kirigami.Separator {
                Layout.fillWidth: true
            }

            // Two-step confirmation kept inline (no separate dialog type
            // introduced) — mirrors RulesPage's existing button-row pattern.
            GuardedButton {
                Layout.fillWidth: true
                visible: !page.confirmingDelete
                text: "Delete profile"
                Accessible.name: "Delete profile " + page.inspectName
                icon.name: "edit-delete-remove"
                onClicked: {
                    page.confirmingDelete = true;
                    cancelDelete.forceActiveFocus(Qt.TabFocusReason);
                }
            }

            ColumnLayout {
                Layout.fillWidth: true
                visible: page.confirmingDelete
                spacing: Kirigami.Units.smallSpacing

                SelectableText {
                    Layout.fillWidth: true
                    text: "Delete this profile permanently?"
                    color: Kirigami.Theme.negativeTextColor
                    wrapMode: Text.Wrap
                }
                RowLayout {
                    Layout.fillWidth: true
                    spacing: Kirigami.Units.largeSpacing
                    GuardedButton {
                        id: cancelDelete
                        Layout.fillWidth: true
                        text: "Cancel"
                        Accessible.name: "Cancel deleting profile " + page.inspectName
                        onClicked: page.confirmingDelete = false
                    }
                    GuardedButton {
                        Layout.fillWidth: true
                        text: "Confirm delete"
                        Accessible.name: "Confirm deleting profile " + page.inspectName
                        icon.name: "edit-delete-remove"
                        onClicked: {
                            page.model.deleteProfile(page.inspectId);
                            page.confirmingDelete = false;
                            inspector.close();
                        }
                    }
                }
            }
        }
    }
}
