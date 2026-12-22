import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import org.kde.kirigami as Kirigami

ColumnLayout {
    id: scoped
    required property QtObject controller
    required property var status
    readonly property bool ready: Boolean(controller.available && controller.scopedAvailable
        && status && status.enabled)
    readonly property var preview: ready && controller.scopedJson ? JSON.parse(controller.scopedJson) : null
    readonly property bool continuing: Boolean(preview?.kind === "retention"
        && preview.days === status?.retentionDays)
    readonly property var choices: ready
        ? [7, 30, 90].filter(days => days < status.retentionDays)
            .map(days => ({text: days + " days", days: days}))
        : []
    readonly property bool canContinue: ready && controller.retentionContinuation > 0
        && controller.retentionContinuation === status.retentionDays
    readonly property string utcFormat: "YYYY-MM-DD HH:mm"

    visible: ready

    // Explicit UTC bounds avoid choosing between two local times at a
    // daylight-saving transition. Reject Date's calendar normalization.
    function parseUtc(text) {
        const parts = /^(\d{4})-(\d{2})-(\d{2}) (\d{2}):(\d{2})$/.exec(text.trim());
        if (!parts)
            return NaN;
        const year = Number(parts[1]);
        const month = Number(parts[2]) - 1;
        const day = Number(parts[3]);
        const hour = Number(parts[4]);
        const minute = Number(parts[5]);
        const date = new Date(Date.UTC(year, month, day, hour, minute));
        return date.getUTCFullYear() === year && date.getUTCMonth() === month
            && date.getUTCDate() === day && date.getUTCHours() === hour
            && date.getUTCMinutes() === minute ? date.getTime() : NaN;
    }

    function utcLabel(ms) {
        return new Date(ms).toISOString().replace("T", " ").slice(0, 16) + " UTC";
    }

    function previewText(shown) {
        if (!shown)
            return "";
        const scope = shown.kind === "range"
            ? "From " + utcLabel(shown.requestedFromMs) + " (included) to "
                + utcLabel(shown.requestedToMs) + " (excluded)."
            : "Keep " + shown.days + " days of history.";
        const count = shown.count === 1 ? "1 recorded event" : shown.count + " recorded events";
        const leftover = shown.leftover
            ? " The bridge may also finish cleaning up files from an earlier removal." : "";
        return scope + "\n\nThis preview counted " + count
            + ", including repeats. Confirm to apply this removal. Recording may pause during cleanup."
            + leftover;
    }

    onReadyChanged: {
        if (!ready) {
            rangeDialog.close();
            confirmDialog.close();
        }
    }
    onPreviewChanged: {
        if (preview)
            confirmDialog.open();
        else
            confirmDialog.close();
    }

    Flow {
        Layout.fillWidth: true
        spacing: Kirigami.Units.smallSpacing

        GuardedButton {
            objectName: "historyRangeDelete"
            text: "Delete a time range…"
            enabled: scoped.ready && !scoped.controller.busy
            onClicked: rangeDialog.open()
        }

        Controls.ComboBox {
            id: retention
            objectName: "historyShorterRetention"
            visible: scoped.choices.length > 0
            Accessible.name: "Shorter retention"
            textRole: "text"
            valueRole: "days"
            model: scoped.choices
            onModelChanged: currentIndex = 0
        }

        GuardedButton {
            objectName: "historyShorterRetentionPreview"
            text: "Preview shorter retention…"
            visible: scoped.choices.length > 0
            enabled: scoped.ready && !scoped.controller.busy && retention.currentIndex >= 0
            onClicked: scoped.controller.previewRetentionReduction(retention.currentValue)
        }

        GuardedButton {
            objectName: "historyContinueRetention"
            text: "Check for remaining retention cleanup…"
            visible: scoped.canContinue
            enabled: !scoped.controller.busy
            onClicked: scoped.controller.previewRetentionReduction(scoped.controller.retentionContinuation)
        }
    }

    Controls.Dialog {
        id: rangeDialog
        objectName: "historyRangeInputDialog"
        title: "Choose a time range to delete"
        modal: true
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent ? parent.width - 2 * Kirigami.Units.largeSpacing : 480, 520)
        readonly property double fromMs: scoped.parseUtc(fromField.text)
        readonly property double toMs: scoped.parseUtc(toField.text)
        readonly property bool ordered: Number.isFinite(fromMs) && Number.isFinite(toMs)
            && fromMs >= 0 && fromMs < toMs
        readonly property bool withinNow: ordered && toMs <= Date.now()
        onOpened: fromField.forceActiveFocus()

        contentItem: ColumnLayout {
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                text: "Use UTC dates and times. The start is included. The end is excluded and must be at or before now."
            }
            Controls.TextField {
                id: fromField
                objectName: "historyDeleteFrom"
                Layout.fillWidth: true
                Accessible.name: "Start in UTC (included)"
                placeholderText: "Start (UTC) · " + scoped.utcFormat
                maximumLength: 16
            }
            Controls.TextField {
                id: toField
                objectName: "historyDeleteTo"
                Layout.fillWidth: true
                Accessible.name: "End in UTC (excluded)"
                placeholderText: "End (UTC) · " + scoped.utcFormat
                maximumLength: 16
            }
            Controls.Label {
                Layout.fillWidth: true
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
                visible: (fromField.text.length > 0 || toField.text.length > 0) && !rangeDialog.withinNow
                text: rangeDialog.ordered ? "The end must be at or before now."
                    : "Enter real UTC dates in this format. The start must be before the end."
            }
        }

        footer: Controls.DialogButtonBox {
            GuardedButton {
                text: "Cancel"
                onClicked: rangeDialog.reject()
            }
            GuardedButton {
                objectName: "historyRangeDeletePreview"
                text: "Preview removal"
                enabled: scoped.ready && !scoped.controller.busy && rangeDialog.withinNow
                onClicked: {
                    const from = rangeDialog.fromMs;
                    const to = rangeDialog.toMs;
                    rangeDialog.accept();
                    scoped.controller.previewRangeDelete(from, to);
                }
            }
        }
    }

    Controls.Dialog {
        id: confirmDialog
        objectName: "historyScopedConfirmDialog"
        title: scoped.continuing ? "Confirm remaining retention cleanup"
            : scoped.preview?.kind === "retention" ? "Confirm shorter retention" : "Delete events in this time range?"
        modal: true
        closePolicy: Controls.Popup.CloseOnEscape
        parent: Controls.Overlay.overlay
        anchors.centerIn: parent
        width: Math.min(parent ? parent.width - 2 * Kirigami.Units.largeSpacing : 480, 520)
        onRejected: scoped.controller.cancelScoped()
        onClosed: Qt.callLater(() => {
            if (!confirmDialog.visible && scoped.preview)
                scoped.controller.cancelScoped();
        })

        contentItem: Controls.Label {
            objectName: "historyScopedPreviewText"
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: scoped.previewText(scoped.preview)
        }

        footer: Controls.DialogButtonBox {
            GuardedButton {
                objectName: "historyScopedCancel"
                text: "Cancel"
                onClicked: confirmDialog.reject()
            }
            GuardedButton {
                objectName: "historyScopedConfirm"
                text: scoped.continuing ? "Continue cleanup"
                    : scoped.preview?.kind === "retention" ? "Shorten retention" : "Delete events"
                enabled: scoped.ready && Boolean(scoped.preview) && !scoped.controller.busy
                onClicked: {
                    confirmDialog.accept();
                    scoped.controller.confirmScoped();
                }
            }
        }
    }
}
