import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

// Known-malware addresses, opt-in and read-only. Off until the owner presses
// Enable, which is the only thing that makes the bridge contact the feeds.
// Findings are shown here and nowhere else: not in exports or support files.
Kirigami.ScrollablePage {
    id: page

    title: "Threat Feeds"
    property bool textTraceTitle: true
    required property ThreatFeedsController controller
    readonly property var status: controller.statusJson ? JSON.parse(controller.statusJson) : null
    readonly property var found: controller.findingsJson ? JSON.parse(controller.findingsJson) : null
    readonly property var findings: found ? found.findings : []
    readonly property bool enabledNow: Boolean(status && status.enabled)

    function when(ms) {
        return Number.isFinite(ms) ? new Date(ms).toLocaleString() : "never";
    }

    function feedLine(feed) {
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

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsUnavailable"
            visible: !page.controller.available
            text: "This bridge doesn't support threat feeds. Update Snitchwatch."
        }

        Kirigami.InlineMessage {
            Layout.fillWidth: true
            objectName: "threatFeedsNotice"
            visible: page.controller.notice !== ""
            type: Kirigami.MessageType.Warning
            text: page.controller.notice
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
            text: "Threat feeds check where your connections go against public lists of "
                + "addresses linked to malware. They are off until you turn them on. "
                + "Turning them on makes this computer download the lists below, about every "
                + (page.status ? Math.round(page.status.refreshIntervalSecs / 3600) : 6)
                + " hours. Each download is a plain request that sends no identifier of yours. "
                + "Only new connections are checked; nothing already recorded is scanned, "
                + "and nothing is blocked."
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
            text: "Disable and forget lists and findings"
            visible: page.enabledNow
            enabled: !page.controller.busy
            onClicked: page.controller.disable()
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
                        text: "Seen " + modelData.count + (modelData.count === 1 ? " time" : " times")
                            + ", first " + page.when(modelData.firstSeenMs)
                            + ", last " + page.when(modelData.lastSeenMs)
                            + (modelData.connection.action ? ". Your rules: " + modelData.connection.action : "")
                    }
                }
            }
        }
    }
}
