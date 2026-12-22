pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: digest
    required property var summary
    visible: Boolean(summary)
    spacing: Kirigami.Units.smallSpacing

    function instant(ms) {
        return Qt.formatDateTime(new Date(ms), "yyyy-MM-dd HH:mm");
    }

    function duration(ms) {
        if (ms === 0)
            return "none";
        if (ms < 60000)
            return "under 1 minute";
        const minutes = Math.floor(ms / 60000);
        const hours = Math.floor(minutes / 60);
        return hours > 0 ? hours + " h " + (minutes % 60) + " min" : minutes + " min";
    }

    Kirigami.Heading {
        objectName: "activityDigestHeading"
        Layout.fillWidth: true
        level: 2
        text: "Activity Digest"
    }

    Controls.Label {
        Layout.fillWidth: true
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: digest.summary ? digest.instant(digest.summary.fromMs) + " to " + digest.instant(digest.summary.toMs)
                          + " (local time)" : ""
    }

    Controls.Label {
        objectName: "activityDigestCounts"
        Layout.fillWidth: true
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: digest.summary ? "Recorded connection rows · " + digest.summary.allowed + " allowed · "
                          + digest.summary.denied + " denied · " + digest.summary.blocklisted
                          + " blocklisted · " + digest.summary.unanswered + " unanswered. One row can represent several connections." : ""
    }

    Controls.Label {
        objectName: "activityDigestCoverage"
        Layout.fillWidth: true
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: digest.summary ? "Time marked recorded: " + digest.duration(digest.summary.recordedMs)
                          + " · Reported gap regions: " + digest.summary.gapRegions
                          + " (" + digest.duration(digest.summary.gapMs) + ")"
                          + " · Time without coverage evidence: " + digest.duration(digest.summary.uncoveredMs) : ""
    }

    Controls.Label {
        objectName: "activityDigestLimits"
        Layout.fillWidth: true
        visible: Boolean(digest.summary && (digest.summary.omitted > 0 || digest.summary.limited))
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: !digest.summary ? "" : (digest.summary.omitted > 0
              ? digest.summary.omitted + " duplicate, truncated or unreadable rows skipped. " : "")
              + (digest.summary.limited ? "The history scan was limited." : "")
    }

    Kirigami.Heading {
        Layout.fillWidth: true
        level: 3
        text: "Recorded rule evidence"
    }

    Controls.Label {
        objectName: "activityDigestPolicy"
        Layout.fillWidth: true
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: !digest.summary || digest.summary.ruleEvidenceRows === 0
            ? "Rule-version evidence is unavailable for this period."
            : digest.summary.ruleEvidenceRows + " rows include daemon-reported rule versions. "
              + (digest.summary.differentVersions.length === 0 ? "No different versions were found among tracked rules."
                                                            : "Different versions were observed for the rules below.")
    }

    Repeater {
        model: digest.summary ? digest.summary.differentVersions : []
        delegate: Controls.Label {
            objectName: "activityDigestRule"
            required property var modelData
            Layout.fillWidth: true
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            text: modelData.name + " · First and last observations: " + digest.instant(modelData.firstMs)
                  + " and " + digest.instant(modelData.lastMs)
        }
    }

    Controls.Label {
        Layout.fillWidth: true
        visible: Boolean(digest.summary && digest.summary.ruleEvidenceRows > 0)
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: "Times show when versions were observed. The evidence covers recorded rule fields and cannot date edits or track blocklist contents."
    }

    Controls.Label {
        Layout.fillWidth: true
        visible: Boolean(digest.summary && digest.summary.untrackedRuleRows > 0)
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: visible ? digest.summary.untrackedRuleRows + " rows were outside the rule-version tracking limit." : ""
    }

    Controls.Label {
        Layout.fillWidth: true
        visible: Boolean(digest.summary && digest.summary.moreObservations)
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        text: "Only a limited set of rule observations is shown."
    }
}
