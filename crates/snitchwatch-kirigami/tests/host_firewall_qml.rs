//! Exercise the drawer route and page states without contacting firewalld.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
#[allow(unused_imports)]
use snitchwatch_kirigami::bridge_bindings as _;

mod common;
use common::{capture_stderr, init_headless_qt_env};

#[test]
fn drawer_opens_host_firewall_and_renders_unavailable_stale_and_diff_states() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let qml = r#"
import QtQuick
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    width: 900; height: 720; visible: true

    pageStack.initialPage: Kirigami.Page { title: "Connections" }
    FirewallController { id: firewall }
    StackNav { id: nav; stack: root.pageStack }
    globalDrawer: GlobalDrawer {
        id: drawer
        window: root
        nav: nav
        pages: ({hostFirewall: firewallPage})
    }
    Component {
        id: firewallPage
        HostFirewallPage { controller: firewall }
    }

    function find(item, name) {
        if (item.objectName === name) return item;
        for (const child of item.children) {
            const result = find(child, name);
            if (result) return result;
        }
        return null;
    }

    function zone(name, active, services) {
        return { name, active, services, description: "", target: "default",
            interfaces: active ? ["enp1s0"] : [], sources: [], ports: [],
            forward: false, masquerade: false, rich_rules: [], forward_ports: [] };
    }

    Timer {
        interval: 400
        running: true
        onTriggered: {
            try {
                const entry = drawer.actions.find(item => item.text === "Host Firewall");
                if (!entry) throw new Error("Drawer action missing");
                entry.trigger();

                const page = root.pageStack.currentItem;
                if (!page || page.title !== "Host Firewall") throw new Error("Wrong page opened");

                const refresh = root.find(page, "firewallRefresh");
                const authorization = root.find(page, "firewallSavedAuthorization");
                if (!refresh || refresh.text !== "Refresh Live" || !authorization || authorization.visible)
                    throw new Error("Live refresh action is missing");
                page.selectScope("saved");
                if (firewall.busy || page.saved || refresh.text !== "Load Saved" || !authorization.visible)
                    throw new Error("Entering Saved should wait for an explicit load");
                page.selectScope("live");

                firewall.liveError = "firewalld is unavailable.";
                const status = root.find(page, "firewallStatus");
                if (!status || !status.visible || status.text !== firewall.liveError)
                    throw new Error("Unavailability is hidden");

                firewall.liveJson = JSON.stringify({ default_zone: "public", zones: [
                    root.zone("other", false, []), root.zone("public", false, []),
                    root.zone("work", true, ["https"])], policies: [], services: [],
                    policy_available: false });
                if (page.zones.map(zone => zone.name).join(",") !== "work,public,other")
                    throw new Error("Active and default zones were not prioritized");
                if (!status.text.startsWith("Showing stale firewall data."))
                    throw new Error("Retained data is not marked stale");
                const policyStatus = root.find(page, "firewallPolicyStatus");
                if (!policyStatus || !policyStatus.visible || !policyStatus.text.includes("API"))
                    throw new Error("Unsupported policy inventory is not indicated");

                firewall.liveError = "";
                firewall.savedJson = JSON.stringify({ default_zone: "", zones: [
                    root.zone("work", false, ["ssh"]), root.zone("public", false, [])],
                    policies: [], services: [], policy_available: true });
                const details = root.find(page, "firewallZoneDetails");
                const serviceDiff = details.differences.find(change => change.label === "Services");
                if (!serviceDiff || serviceDiff.live[0] !== "https" || serviceDiff.saved[0] !== "ssh")
                    throw new Error("Scope difference is missing");
                const editor = root.find(page, "firewallEditor");
                const portPreview = editor.previewStates({
                    change: {operation: "add", entry: {port: {port: "443-446", protocol: "tcp"}}},
                    zone: {ports: [{port: "440-444", protocol: "tcp"}, {port: "443", protocol: "udp"}]}
                });
                if (!portPreview.includes("440-444/tcp") || portPreview.includes("443/udp")
                    || !portPreview.includes("Entire request covered"))
                    throw new Error("Partial port coverage is misrepresented");
                page.selectScope("saved");
                if (page.scope !== "saved" || page.selectedZone.name !== "public")
                    throw new Error("Saved zone inventory is missing");
                if (refresh.text !== "Refresh Saved")
                    throw new Error("Saved refresh action is missing");
                firewall.savedStale = true;
                if (!status.visible || !status.text.startsWith("Showing stale Saved data.")
                    || details.canCompare || editor.savedAvailable || page.selectedZone.name !== "public")
                    throw new Error("Stale Saved data should remain visible without comparisons or edits");
                console.warn("HOST_FIREWALL_COMPLETE");
            } catch (error) {
                console.warn("HOST_FIREWALL_FAILED: " + error);
            } finally { Qt.quit(); }
        }
    }
}
"#;

    let guard = engine.as_mut().map(|engine| {
        let loaded = loaded.clone();
        engine.on_object_created(move |_, object, _| {
            loaded.store(!object.is_null(), Ordering::SeqCst);
        })
    });
    let captured = capture_stderr(|| {
        if let Some(engine) = engine.as_mut() {
            engine.load_data(
                &QByteArray::from(qml),
                &QUrl::from("qrc:/host_firewall_probe.qml"),
            );
        }
        if loaded.load(Ordering::SeqCst) {
            if let Some(app) = app.as_mut() {
                app.exec();
            }
        }
    });
    drop(guard);

    assert!(loaded.load(Ordering::SeqCst), "{captured}");
    assert!(captured.contains("HOST_FIREWALL_COMPLETE"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
    assert!(!captured.contains("ReferenceError"), "{captured}");
}
