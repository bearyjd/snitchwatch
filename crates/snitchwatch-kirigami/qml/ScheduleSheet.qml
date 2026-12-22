import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

SizedOverlaySheet {
    id: sheet
    objectName: "scheduleSheet"
    title: "Schedules"
    property QtObject profileModel
    property QtObject rulesModel
    required property bool bridgeConnected
    required property string bridgeSession
    readonly property var profile: bridgeConnected && profileJson ? JSON.parse(profileJson) : null
    readonly property var rules: bridgeConnected && rulesJson ? JSON.parse(rulesJson) : null
    property string profileJson: ""
    property string rulesJson: ""
    property var planned: null

    WeeklySchedule { id: calculator }

    function refreshEvidence() {
        if (!visible || !bridgeConnected) {
            profileJson = "";
            rulesJson = "";
            return;
        }
        profileJson = profileModel ? profileModel.profileScheduleJson() : "";
        rulesJson = rulesModel ? rulesModel.ruleScheduleJson() : "";
    }

    function queueRefresh() {
        if (visible)
            Qt.callLater(sheet.refreshEvidence);
    }

    function wallTime(ms, utc) {
        const date = new Date(ms);
        if (utc)
            return date.toISOString().slice(0, 16).replace("T", " ") + " UTC";
        const minutes = -date.getTimezoneOffset();
        const sign = minutes < 0 ? "−" : "+";
        const hh = String(Math.floor(Math.abs(minutes) / 60)).padStart(2, "0");
        const mm = String(Math.abs(minutes) % 60).padStart(2, "0");
        return Qt.formatDateTime(date, "ddd yyyy-MM-dd HH:mm") + " (UTC" + sign + hh + ":" + mm + ")";
    }

    function previewAt(now, weekday, start, end, utc) {
        const computed = calculator.forecast(now, weekday, start, end, utc);
        if (computed)
            computed.utc = utc;
        return computed;
    }

    onOpened: queueRefresh()
    onBridgeSessionChanged: {
        profileJson = "";
        rulesJson = "";
        queueRefresh();
    }
    onBridgeConnectedChanged: {
        if (!bridgeConnected) {
            profileJson = "";
            rulesJson = "";
        } else {
            queueRefresh();
        }
    }
    onClosed: {
        profileJson = "";
        rulesJson = "";
        planned = null;
    }
    Connections {
        target: sheet.profileModel
        function onModelReset() { sheet.queueRefresh(); }
    }
    Connections {
        target: sheet.rulesModel
        function onModelReset() { sheet.queueRefresh(); }
        function onListedChanged() { sheet.queueRefresh(); }
        function onNotShownTextChanged() { sheet.queueRefresh(); }
        function onCountHintTextChanged() { sheet.queueRefresh(); }
    }
    Timer {
        interval: 15000
        running: sheet.visible && sheet.bridgeConnected
        repeat: true
        onTriggered: sheet.refreshEvidence()
    }

    ColumnLayout {
        Layout.preferredWidth: sheet.preferredWidth
        spacing: Kirigami.Units.smallSpacing

        Kirigami.Heading {
            Layout.fillWidth: true
            level: 3
            text: "Current policy"
        }
        Controls.Label {
            objectName: "scheduleActiveProfile"
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: !sheet.profile ? "Current profile unavailable. Waiting for the bridge’s profile list."
                : !sheet.profile.active ? "No active profile was reported."
                : "Active profile: " + sheet.profile.active.name
                    + (sheet.profile.appliesRules ? "" : " (profile rules are not applied on this bridge)")
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            visible: Boolean(sheet.profile?.active)
            text: sheet.profile?.active?.hasMatchers
                ? "This profile has network matchers. The live profile list does not report its activation reason or a next switch time."
                : "This profile has no network matchers. The live profile list does not report its activation reason or a next switch time."
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: "A manual profile choice holds on the network where it was made. A different settled network clears the override and evaluates its matchers. If none match, the active profile stays in place."
        }

        Kirigami.Heading {
            Layout.fillWidth: true
            level: 3
            text: "Timed rules"
        }
        Controls.Label {
            objectName: "scheduleRuleStatus"
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: !sheet.rules ? "Current rule timings unavailable. Waiting for the bridge’s rule list."
                : sheet.rules.count === 0 ? "No upcoming expiry estimates in the available rule list."
                : "Estimated using each rule’s creation time and duration. The daemon’s timer can differ after a reload or sleep."
        }
        Repeater {
            model: sheet.rules ? sheet.rules.upcoming : []
            delegate: Controls.Label {
                required property var modelData
                objectName: "scheduleExpiry"
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: modelData.display + " · " + sheet.wallTime(modelData.atMs, false)
                    + " · " + modelData.duration + " from creation"
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            visible: Boolean(sheet.rules && (sheet.rules.uncertain > 0 || sheet.rules.once > 0
                || sheet.rules.untilRestart > 0 || sheet.rules.incompleteList
                || sheet.rules.count > sheet.rules.upcoming.length))
            text: {
                if (!sheet.rules)
                    return "";
                const notes = [];
                if (sheet.rules.uncertain > 0)
                    notes.push(sheet.rules.uncertain + " enabled rule(s) have no reliable upcoming date.");
                if (sheet.rules.once > 0)
                    notes.push(sheet.rules.once + " one-use rule(s) have no scheduled expiry.");
                if (sheet.rules.untilRestart > 0)
                    notes.push(sheet.rules.untilRestart + " run until the daemon restarts.");
                if (sheet.rules.incompleteList)
                    notes.push("The bridge’s list may be incomplete.");
                if (sheet.rules.count > sheet.rules.upcoming.length)
                    notes.push("Showing the earliest " + sheet.rules.upcoming.length + " estimates.");
                return notes.join(" ");
            }
        }

        Kirigami.Separator { Layout.fillWidth: true }
        Kirigami.Heading {
            Layout.fillWidth: true
            level: 3
            text: "Plan a weekly window"
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: "This preview lasts while the sheet is open. It sends no schedule to the bridge and has no precedence over manual or network profile choices."
        }
        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Controls.ComboBox {
                id: planProfile
                objectName: "scheduleProfile"
                Accessible.name: "Optional profile for the preview"
                textRole: "name"
                valueRole: "id"
                model: [{id: "", name: "No profile selected"}].concat(sheet.profile ? sheet.profile.choices : [])
                width: Math.min(implicitWidth, parent.width)
                contentItem: Controls.Label {
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    verticalAlignment: Text.AlignVCenter
                    text: planProfile.displayText
                }
                delegate: Controls.ItemDelegate {
                    id: profileEntry
                    required property var modelData
                    width: planProfile.width
                    contentItem: Controls.Label {
                        textFormat: Text.PlainText
                        elide: Text.ElideRight
                        text: profileEntry.modelData.name
                    }
                }
                onCurrentValueChanged: sheet.planned = null
            }
            Controls.ComboBox {
                id: weekday
                objectName: "scheduleWeekday"
                Accessible.name: "Start weekday"
                model: ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"]
                onCurrentIndexChanged: sheet.planned = null
            }
            Controls.ComboBox {
                id: zone
                objectName: "scheduleZone"
                Accessible.name: "Schedule time zone"
                model: ["System local time", "UTC"]
                onCurrentIndexChanged: sheet.planned = null
            }
        }
        Flow {
            Layout.fillWidth: true
            spacing: Kirigami.Units.smallSpacing
            Controls.TextField {
                id: starts
                objectName: "scheduleStart"
                Accessible.name: "Window start (24-hour time)"
                placeholderText: "Start (HH:mm)"
                maximumLength: 5
                onTextChanged: sheet.planned = null
            }
            Controls.TextField {
                id: ends
                objectName: "scheduleEnd"
                Accessible.name: "Window end (24-hour time)"
                placeholderText: "End (HH:mm)"
                maximumLength: 5
                onTextChanged: sheet.planned = null
            }
            GuardedButton {
                objectName: "schedulePreview"
                text: "Preview transitions"
                enabled: calculator.minute(starts.text) >= 0 && calculator.minute(ends.text) >= 0
                    && calculator.minute(starts.text) !== calculator.minute(ends.text)
                onClicked: sheet.planned = sheet.previewAt(
                    Date.now(), weekday.currentIndex, starts.text, ends.text, zone.currentIndex === 1)
            }
        }
        Controls.Label {
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: "An end earlier than the start falls on the next day. Local occurrences with a repeated or skipped clock time are omitted."
        }
        Controls.Label {
            objectName: "schedulePreviewState"
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            visible: Boolean(sheet.planned)
            text: !sheet.planned ? "" : (planProfile.currentIndex > 0 ? planProfile.currentText + " · " : "")
                + (sheet.planned.inWindow ? "Inside the planned window at preview time." : "Outside the planned window at preview time.")
                + (sheet.planned.skipped > 0 ? " The forecast omits local windows around a clock change." : "")
        }
        Repeater {
            model: sheet.planned ? sheet.planned.transitions : []
            delegate: Controls.Label {
                required property var modelData
                objectName: "scheduleTransition"
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: (modelData.starts ? "Window starts: " : "Window ends: ")
                    + sheet.wallTime(modelData.atMs, sheet.planned.utc)
            }
        }
    }
}
