import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

// Known-malware addresses, opt-in. A finding can only ask for the rule editor. Off until the owner presses
// Enable, which is the only thing that makes the bridge contact the feeds.
// Findings are shown here and nowhere else: not in exports or support files.
Kirigami.ScrollablePage {
    id: page

    title: "Threat Feeds"
    property bool textTraceTitle: true
    required property ThreatFeedsController controller
    // "Deny this address": ask for the rule editor, prefilled. Nothing is
    // saved or sent from here; the user confirms with the editor's Save.
    signal denyDestinationRequested(string address, bool asNetwork)
    // Which finding's range choice is open: kept here, not in the delegate,
    // because every refresh rebuilds the delegates.
    property string rangeOpenFor: ""
    readonly property var status: controller.statusJson ? JSON.parse(controller.statusJson) : null
    readonly property var found: controller.findingsJson ? JSON.parse(controller.findingsJson) : null
    readonly property var findings: found ? found.findings : []
    readonly property bool enabledNow: Boolean(status && status.enabled)

    function when(ms) {
        return Number.isFinite(ms) ? new Date(ms).toLocaleString() : "never";
    }

    // The oldest a list may be and still be used (older bridges send none).
    readonly property int maxListDays: status && status.maxListAgeSecs ? Math.round(status.maxListAgeSecs / 86400) : 0

    function feedLine(feed) {
        // Past its age: dropped, not "still in use".
        if (feed.expired)
            return feed.name + ": the list is older than " + (maxListDays > 0 ? maxListDays + " days" : "its age limit")
                + " and is not being used" + (feed.lastUpdatedMs ? " (last updated " + when(feed.lastUpdatedMs) + ")" : "")
                + (feed.lastError ? ". " + feed.lastError : "");
        if (feed.lastError)
            return feed.name + ": " + feed.lastError
                + (feed.lastUpdatedMs ? " (list from " + when(feed.lastUpdatedMs) + " still in use)" : "");
        if (!feed.lastUpdatedMs)
            return feed.name + ": not downloaded yet";
        return feed.name + ": " + feed.entries + " entries, updated " + when(feed.lastUpdatedMs);
    }

    Component.onCompleted: controller.start()
    Component.onDestruction: controller.suspend()

    Timer {
        interval: 500
        repeat: true
        running: true
        onTriggered: page.controller.poll()
    }

    // Read-only refresh of what the bridge has seen so far.
    Timer {
        interval: 5000
        repeat: true
        running: page.enabledNow && !page.controller.busy
        onTriggered: page.controller.refresh()
    }

    ColumnLayout {
        spacing: Kirigami.Units.largeSpacing

        // Only a connected bridge that lacks the capability needs updating;
        // a dropped or restarting connection is only "not connected".
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsUnavailable"
            visible: !page.controller.available && page.controller.connected
            text: "This bridge doesn't support threat feeds. Update Snitchwatch."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsDisconnected"
            visible: !page.controller.available && !page.controller.connected
            text: "Not connected to the bridge."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsNotice"
            visible: page.controller.notice !== ""
            type: Kirigami.MessageType.Warning
            text: page.controller.notice
        }

        // Outside the pinned consent text: a saved choice was made for another
        // list of feeds, so nothing is downloaded until the user has seen this
        // one and enabled again.
        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsReconsent"
            visible: Boolean(page.status && page.status.reconsentRequired && !page.status.enabled)
            type: Kirigami.MessageType.Warning
            text: "The lists Snitchwatch downloads have changed since you turned threat feeds on. "
                + "Nothing is downloaded until you review the lists below and enable them again."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsNotPersistent"
            visible: Boolean(page.status && !page.status.persistent)
            text: "This bridge has nowhere to keep your choice, so threat feeds stay off."
        }

        Controls.Label {
            Layout.fillWidth: true
            visible: page.controller.available
            wrapMode: Text.WordWrap
            textFormat: Text.PlainText
            // consent-text-begin (pinned by tests/threat_feeds_consent.rs: a change needs a new THREAT_FEEDS_CONSENT_TEXT_ID)
            text: "Threat feeds check where your connections go against public lists of "
                + "addresses linked to malware. They are off until you turn them on. "
                + "Turning them on makes this computer download the lists below, about every "
                + (page.status ? Math.round(page.status.refreshIntervalSecs / 3600) : 6)
                + " hours. Each download is a plain HTTPS request with no account or cookie, "
                + "but the operators of the lists see your IP address, when you ask, and that "
                + "the request comes from Snitchwatch. "
                + "Only new connections are checked; nothing already recorded is scanned, "
                + "and nothing is blocked."
            // consent-text-end
        }

        Kirigami.Heading {
            level: 3
            text: "Lists it downloads"
            visible: Boolean(page.status)
        }

        Repeater {
            model: page.status ? page.status.feeds : []
            delegate: ColumnLayout {
                required property var modelData
                Layout.fillWidth: true
                spacing: 0
                Controls.Label {
                    Layout.fillWidth: true
                    objectName: "threatFeedsUrl"
                    wrapMode: Text.WrapAnywhere
                    textFormat: Text.PlainText
                    font.family: "monospace"
                    text: modelData.url
                }
                Controls.Label {
                    Layout.fillWidth: true
                    wrapMode: Text.WordWrap
                    textFormat: Text.PlainText
                    opacity: 0.7
                    text: modelData.terms
                }
                Controls.Label {
                    Layout.fillWidth: true
                    visible: page.enabledNow
                    objectName: "threatFeedsFeedLine"
                    wrapMode: Text.WordWrap
                    textFormat: Text.PlainText
                    text: page.feedLine(modelData)
                }
            }
        }

        GuardedButton {
            objectName: "threatFeedsEnable"
            text: "Enable threat feeds"
            visible: Boolean(page.status && !page.status.enabled && page.status.persistent)
            enabled: !page.controller.busy
            onClicked: page.controller.enable()
        }

        GuardedButton {
            objectName: "threatFeedsDisable"
            text: "Disable and forget lists and findings…"
            visible: page.enabledNow
            enabled: !page.controller.busy
            onClicked: page.disableDialog.open()
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsWarning"
            visible: page.enabledNow
            type: Kirigami.MessageType.Warning
            text: "A match is a lead, not proof. Many sites share one address, and "
                + "lists can be out of date, so a listed address may belong to a harmless "
                + "service. Nothing was blocked or changed."
        }

        Kirigami.Heading {
            level: 3
            text: "Findings"
            visible: page.enabledNow
        }

        Controls.Label {
            Layout.fillWidth: true
            objectName: "threatFeedsEmpty"
            visible: page.enabledNow && page.findings.length === 0
            wrapMode: Text.WordWrap
            textFormat: Text.PlainText
            text: "No connections to listed addresses so far. Findings are kept in memory only "
                + "(the latest " + (page.found ? page.found.cap : 200) + "), are lost when the "
                + "bridge restarts, and are never included in exports or support files."
        }

        Repeater {
            model: page.findings
            delegate: Kirigami.AbstractCard {
                required property var modelData
                Layout.fillWidth: true
                objectName: "threatFeedsFinding"
                // Worked out once per reply (`threat_feeds_controller::interpret`):
                // the exact address and, for a listed range, what choosing it
                // would cover. Nothing is computed per row here.
                readonly property var choices: modelData.choices
                    || {"address": "", "network": "", "networkText": ""}
                // One finding per (list, entry, program): not the address,
                // which changes as the same program reaches new ones.
                readonly property string findingKey: modelData.feedId + "|" + modelData.matchedEntry
                    + "|" + (modelData.connection.processPath || modelData.connection.process)
                readonly property bool rangeOpen: page.rangeOpenFor === findingKey
                contentItem: ColumnLayout {
                    spacing: 0
                    Controls.Label {
                        Layout.fillWidth: true
                        font.bold: true
                        wrapMode: Text.WrapAnywhere
                        textFormat: Text.PlainText
                        text: modelData.connection.process + " connected to "
                            + modelData.connection.dstIp + ":" + modelData.connection.dstPort
                            + (modelData.connection.dstHost ? " (" + modelData.connection.dstHost + ")" : "")
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        textFormat: Text.PlainText
                        text: "Listed by " + modelData.feedName + " as " + modelData.matchedEntry
                            + ", list updated " + page.when(modelData.listUpdatedMs)
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        wrapMode: Text.WordWrap
                        textFormat: Text.PlainText
                        opacity: 0.7
                        text: "Reported " + modelData.count + (modelData.count === 1 ? " time" : " times")
                            + ", first " + page.when(modelData.firstSeenMs)
                            + ", last " + page.when(modelData.lastSeenMs)
                            + (modelData.connection.action ? ". Your rules: " + modelData.connection.action : "")
                    }
                    RowLayout {
                        Layout.fillWidth: true
                        RoundedButton {
                            objectName: "threatFeedsDenyAddress"
                            visible: choices.address !== ""
                            text: "Deny this address\u2026"
                            icon.name: "dialog-cancel"
                            onClicked: page.denyDestinationRequested(choices.address, false)
                        }
                        RoundedButton {
                            objectName: "threatFeedsDenyRange"
                            visible: choices.network !== ""
                            text: "Deny the whole listed range\u2026"
                            onClicked: page.rangeOpenFor = rangeOpen ? "" : findingKey
                        }
                    }
                    Controls.Label {
                        Layout.fillWidth: true
                        objectName: "threatFeedsRangeNote"
                        visible: rangeOpen && choices.network !== ""
                        wrapMode: Text.WordWrap
                        textFormat: Text.PlainText
                        text: choices.networkText
                    }
                    RoundedButton {
                        objectName: "threatFeedsDenyRangeOpen"
                        visible: rangeOpen && choices.network !== ""
                        text: "Open the rule editor for this range"
                        onClicked: page.denyDestinationRequested(choices.network, true)
                    }
                }
            }
        }
    }

    // Findings live in memory only, so this cannot be undone.
    property alias disableDialog: disableDialog
    Kirigami.PromptDialog {
        id: disableDialog
        objectName: "threatFeedsDisableDialog"
        title: "Disable threat feeds?"
        subtitle: "This stops the downloads and deletes the saved lists and every "
            + "finding. Findings are kept in memory only, so they cannot be brought back."
        standardButtons: Kirigami.Dialog.Cancel
        customFooterActions: [
            Kirigami.Action {
                objectName: "threatFeedsDisableConfirm"
                text: "Disable and forget"
                icon.name: "edit-delete-remove"
                enabled: page.controller.available && !page.controller.busy
                onTriggered: {
                    disableDialog.close();
                    page.controller.disable();
                }
            }
        ]
    }
}
