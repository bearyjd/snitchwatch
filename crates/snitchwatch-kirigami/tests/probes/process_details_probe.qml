import QtQuick
import QtQuick.Controls as Controls
import QtQuick.Layouts
import com.snitchwatch.shell

Controls.ApplicationWindow {
    id: root
    width: 720
    height: 500
    visible: true
    readonly property var overlayItem: Controls.Overlay.overlay

    QtObject {
        id: fake
        property bool available: false
        property bool settingsKnown: false
        property bool enabled: false
        property bool settingsBusy: false
        property bool detailsBusy: false
        property bool consentOpen: false
        property string settingsNotice: ""
        property string detailsNotice: ""
        property string detailsJson: ""
        property string detailsRow: ""
        property int confirmed: 0
        property int disabled: 0
        function openConsent() { consentOpen = true; }
        function cancelConsent() { consentOpen = false; }
        function confirmConsent() { confirmed++; consentOpen = false; settingsBusy = true; }
        function disable() { disabled++; detailsJson = ""; settingsBusy = true; }
        function refresh() {}
    }

    ColumnLayout {
        anchors.fill: parent
        ProcessDetailsSettings {
            id: settings
            Layout.fillWidth: true
            controller: fake
        }
        ProcessDetailsSection {
            id: section
            Layout.fillWidth: true
            controller: fake
            rowId: "ask-2"
            fresh: true
        }
    }

    function find(item, name) {
        if (item.objectName === name)
            return item;
        for (const child of item.children) {
            const found = find(child, name);
            if (found)
                return found;
        }
        return null;
    }

    function ok(condition, message) {
        if (!condition)
            throw new Error(message);
    }

    Timer {
        interval: 200
        running: true
        onTriggered: {
            try {
                root.ok(!settings.visible && !section.visible, "capability gate");
                fake.available = true;
                const toggle = root.find(settings, "processDetailsSwitch");
                root.ok(settings.visible && !toggle.enabled && !section.visible,
                    "wait for authoritative settings");
                fake.settingsKnown = true;
                toggle.click();
                root.ok(fake.consentOpen && fake.confirmed === 0 && !toggle.checked,
                    "a user gesture only brings up consent");
                const confirm = root.find(root.overlayItem, "processDetailsConsentConfirm");
                root.ok(confirm !== null, "explicit consent action");
                confirm.click();
                root.ok(fake.confirmed === 1 && !toggle.checked && !section.visible,
                    "wait for confirmation from bridge after accepting");
                fake.settingsBusy = false;
                fake.enabled = true;
                root.ok(toggle.checked && section.visible, "confirmed state");
                const disclosure = root.find(section, "processDetailsDisclosure");
                root.ok(disclosure.Accessible.name === "Expand process details", "named disclosure control");
                disclosure.click();
                root.ok(section.expanded && disclosure.Accessible.name === "Collapse process details",
                    "disclosure action expands the section");
                fake.detailsRow = "ask-1";
                fake.detailsJson = JSON.stringify({args: ["stale"], cwd: "/tmp/stale"});
                root.ok(section.details === null, "stale row must not render");
                fake.detailsRow = "ask-2";
                fake.detailsJson = JSON.stringify({
                    args: ["<b>literal [redacted]</b>"], cwd: "/home/test/<dir>", redactions: 1,
                    tree: [{path: "/bin/<app>", pid: 12}], treeOrder: "selfFirst", withheld: []
                });
                const arg = root.find(section, "processArgument");
                root.ok(arg && arg.textFormat === Text.PlainText && arg.text === "<b>literal [redacted]</b>",
                    "argument markup must stay literal");
                root.ok(root.find(section, "processWorkingDirectory").textFormat === Text.PlainText,
                    "working directory is literal");
                toggle.click();
                root.ok(fake.disabled === 1 && toggle.checked && section.details === null,
                    "hide pending details and wait for disable acknowledgement");
                fake.settingsBusy = false;
                fake.enabled = false;
                fake.settingsNotice = "Process details are off and cleared in this session. The change was not saved.";
                root.ok(!toggle.checked && !section.visible
                    && root.find(settings, "processDetailsSettingsNotice").text.includes("not saved"),
                    "an unsaved toggle remains visibly off for this session");
                console.warn("PROCESS_DETAILS_COMPLETE");
            } catch (error) {
                console.error("PROCESS_DETAILS_FAILED: " + error);
            }
            Qt.quit();
        }
    }
}
