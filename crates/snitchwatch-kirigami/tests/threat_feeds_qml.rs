//! Exercise the Threat Feeds drawer entry and page without a bridge: the
//! unsupported state, the consent view (exact URLs, nothing fetched), and the
//! findings view with its false-positive warning and its one action, which
//! only asks for the rule editor.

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
fn threat_feeds_page_is_honest_in_every_state() {
    init_headless_qt_env();
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let loaded = Arc::new(AtomicBool::new(false));
    let qml = r#"
import QtQuick
import QtQuick.Controls as Controls
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

Kirigami.ApplicationWindow {
    id: root
    width: 900; height: 720; visible: true

    pageStack.initialPage: Kirigami.Page { title: "Connections" }
    ThreatFeedsController { id: threatController }
    StackNav { id: nav; stack: root.pageStack }
    globalDrawer: GlobalDrawer {
        id: drawer
        window: root
        nav: nav
        pages: ({threatFeeds: threatPage})
    }
    Component {
        id: threatPage
        ThreatFeedsPage { controller: threatController }
    }
    function find(item, name) {
        if (item.objectName === name) return item;
        for (const child of item.children) {
            const result = find(child, name);
            if (result) return result;
        }
        return null;
    }
    function count(item, name) {
        let n = item.objectName === name ? 1 : 0;
        for (const child of item.children) n += count(child, name);
        return n;
    }
    function need(cond, message) { if (!cond) throw new Error(message); }

    Timer {
        interval: 400
        running: true
        onTriggered: {
            try {
                const entry = drawer.actions.find(item => item.text === "Threat Feeds");
                root.need(entry, "Threat Feeds action missing");
                entry.trigger();
                const page = root.pageStack.currentItem;
                root.need(page.title === "Threat Feeds", "wrong page " + page.title);
                // Not connected: say so, and do not tell the user to update.
                root.need(root.find(page, "threatFeedsDisconnected").visible, "disconnected not shown");
                root.need(!root.find(page, "threatFeedsUnavailable").visible, "update advice while disconnected");
                // An older bridge: an honest unavailable state, no controls.
                threatController.connected = true;
                root.need(root.find(page, "threatFeedsUnavailable").visible, "unavailable not shown");
                root.need(!root.find(page, "threatFeedsDisconnected").visible, "disconnected shown while connected");
                root.need(!root.find(page, "threatFeedsEnable").visible, "enable offered without support");

                // Supported and off: the exact URLs, an explicit Enable, no findings.
                threatController.available = true;
                threatController.statusJson = JSON.stringify({enabled:false, persistent:true,
                    consentTextId:"threat-feeds-v1", refreshIntervalSecs:21600, feeds:[
                    {id:"a", name:"Feed A", url:"https://a.example/list.txt", terms:"Terms A",
                     entries:0, lastUpdatedMs:null, lastAttemptMs:null, lastError:null},
                    {id:"b", name:"Feed B", url:"https://b.example/drop.json", terms:"Terms B",
                     entries:0, lastUpdatedMs:null, lastAttemptMs:null, lastError:null}]});
                root.need(!root.find(page, "threatFeedsUnavailable").visible, "unavailable stays");
                root.need(!root.find(page, "threatFeedsDisconnected").visible, "disconnected stays");
                root.need(root.count(page, "threatFeedsUrl") === 2, "both URLs must be listed before consent");
                root.need(root.find(page, "threatFeedsEnable").visible, "enable must be offered");
                root.need(!root.find(page, "threatFeedsDisable").visible, "disable shown while off");
                root.need(!root.find(page, "threatFeedsWarning").visible, "warning shown while off");
                root.need(root.count(page, "threatFeedsFinding") === 0, "findings shown while off");

                // A bridge that cannot keep the choice offers no Enable.
                threatController.statusJson = JSON.stringify({enabled:false, persistent:false,
                    consentTextId:"threat-feeds-v1", refreshIntervalSecs:21600, feeds:[]});
                root.need(root.find(page, "threatFeedsNotPersistent").visible, "not-persistent note missing");
                root.need(!root.find(page, "threatFeedsEnable").visible, "enable offered without storage");

                // A choice made for another list of feeds: off, and says why
                // (outside the pinned consent text).
                root.need(!root.find(page, "threatFeedsReconsent").visible, "reconsent note without a reason");
                threatController.statusJson = JSON.stringify({enabled:false, persistent:true,
                    reconsentRequired:true, feedsDigest:"d", maxListAgeSecs:259200,
                    consentTextId:"threat-feeds-v1", refreshIntervalSecs:21600, feeds:[
                    {id:"a", name:"Feed A", url:"https://a.example/list.txt", terms:"Terms A",
                     entries:0, lastUpdatedMs:null, lastAttemptMs:null, lastError:null}]});
                root.need(root.find(page, "threatFeedsReconsent").visible, "re-consent note missing");
                root.need(root.find(page, "threatFeedsEnable").visible, "enable must be offered again");
                root.need(root.count(page, "threatFeedsUrl") === 1, "the new list must be shown");

                // An expired list says so, and is not "still in use".
                threatController.statusJson = JSON.stringify({enabled:true, persistent:true,
                    reconsentRequired:false, maxListAgeSecs:259200,
                    consentTextId:"threat-feeds-v1", refreshIntervalSecs:21600, feeds:[
                    {id:"a", name:"Feed A", url:"https://a.example/list.txt", terms:"Terms A",
                     entries:0, expired:true, lastUpdatedMs:1700000000000, lastAttemptMs:1700000000000,
                     lastError:"Couldn't download the list"},
                    {id:"b", name:"Feed B", url:"https://b.example/drop.json", terms:"Terms B",
                     entries:0, expired:false, lastUpdatedMs:1700000000000, lastAttemptMs:1700000000000,
                     lastError:null}]});
                root.need(!root.find(page, "threatFeedsReconsent").visible, "re-consent note while on");
                const aged = [];
                (function walk(item) {
                    if (item.objectName === "threatFeedsFeedLine") aged.push(item.text);
                    for (const child of item.children) walk(child);
                })(page);
                root.need(aged[0].indexOf("older than 3 days and is not being used") >= 0
                    && aged[0].indexOf("still in use") < 0, "expired line: " + aged[0]);
                root.need(aged[1].indexOf("0 entries") >= 0 && aged[1].indexOf("older than") < 0,
                    "a valid empty list is not an error: " + aged[1]);

                // On, nothing found yet.
                const status = {enabled:true, persistent:true, consentTextId:"threat-feeds-v1",
                    refreshIntervalSecs:21600, feeds:[
                    {id:"a", name:"Feed A", url:"https://a.example/list.txt", terms:"Terms A",
                     entries:3, lastUpdatedMs:1700000000000, lastAttemptMs:1700000000000, lastError:null},
                    {id:"b", name:"Feed B", url:"https://b.example/drop.json", terms:"Terms B",
                     entries:0, lastUpdatedMs:null, lastAttemptMs:1700000000000, lastError:"Couldn't download the list"}]};
                threatController.statusJson = JSON.stringify(status);
                threatController.findingsJson = JSON.stringify({findings:[], cap:200});
                root.need(root.find(page, "threatFeedsEmpty").visible, "empty state missing");
                root.need(root.find(page, "threatFeedsEmpty").text.indexOf("never included in exports") >= 0,
                    "local-only note missing");
                root.need(root.find(page, "threatFeedsWarning").visible, "false-positive warning missing");
                root.need(root.find(page, "threatFeedsDisable").visible, "disable missing");
                root.need(!root.find(page, "threatFeedsEnable").visible, "enable shown while on");
                // Disable is destructive: one click asks first and does nothing yet.
                root.need(!page.disableDialog.visible, "confirmation open before any click");
                root.find(page, "threatFeedsDisable").clicked();
                root.need(page.disableDialog.visible, "disable did not ask for confirmation");
                root.need(!threatController.busy, "disable was sent before the confirmation");
                root.need(page.disableDialog.customFooterActions.length === 1
                    && page.disableDialog.customFooterActions[0].text === "Disable and forget",
                    "the confirmation must name what it does");
                page.disableDialog.close();
                const lines = [];
                (function walk(item) {
                    if (item.objectName === "threatFeedsFeedLine") lines.push(item.text);
                    for (const child of item.children) walk(child);
                })(page);
                root.need(lines.length === 2 && lines[1].indexOf("Couldn't download the list") >= 0,
                    "per-feed state missing: " + lines.join("|"));

                // A finding, read-only: text only, no action buttons.
                threatController.findingsJson = JSON.stringify({cap:200, findings:[{id:1, feedId:"a",
                    feedName:"Feed A", matchedEntry:"203.0.113.77", listUpdatedMs:1700000000000,
                    firstSeenMs:1700000001000, lastSeenMs:1700000002000, count:2,
                    connection:{process:"curl", processPath:"/usr/bin/curl", dstIp:"203.0.113.77",
                    dstHost:"<b>c2.example</b>", dstPort:443, protocol:"tcp", action:"allow"},
                    choices:{address:"203.0.113.77", network:"", networkText:""}}]});
                root.need(root.count(page, "threatFeedsFinding") === 1, "finding not shown");
                const card = root.find(page, "threatFeedsFinding");
                const texts = [];
                (function walk(item) {
                    // A button's own text is fixed words, set in this file.
                    if (item.objectName.indexOf("threatFeedsDeny") === 0) return;
                    if (item.text !== undefined && item.textFormat !== undefined) {
                        texts.push(item.text);
                        root.need(item.textFormat === Text.PlainText || item.objectName === "",
                            "finding text must be plain: " + item);
                    }
                    for (const child of item.children) walk(child);
                })(card);
                const joined = texts.join("\n");
                root.need(joined.indexOf("curl connected to 203.0.113.77:443") >= 0, "summary: " + joined);
                root.need(joined.indexOf("Feed A as 203.0.113.77") >= 0, "feed and entry: " + joined);
                root.need(joined.indexOf("Reported 2 times") >= 0, "count: " + joined);
                root.need(joined.indexOf("<b>c2.example</b>") >= 0, "host must stay literal text");
                // One action only: open the rule editor on the exact address.
                // A single-address entry offers no range.
                const denied = [];
                page.denyDestinationRequested.connect(function (address, asNetwork) {
                    denied.push(address + "|" + asNetwork);
                });
                let buttons = 0;
                (function walk(item) {
                    if (item.pressed !== undefined && item.display !== undefined && item.visible) { buttons += 1; return; }
                    for (const child of item.children) walk(child);
                })(card);
                root.need(buttons === 1, "a single-address finding offers one button; found " + buttons);
                root.need(!root.find(card, "threatFeedsDenyRange").visible, "range offered for one address");
                const deny = root.find(card, "threatFeedsDenyAddress");
                root.need(deny.visible && deny.text === "Deny this address\u2026", "deny button: " + deny.text);
                root.need(denied.length === 0, "denied before any click");
                deny.clicked();
                root.need(denied.length === 1 && denied[0] === "203.0.113.77|false", "emitted " + denied);
                root.need(!threatController.busy, "the page sent something");

                // A listed range: the exact address stays the default; the range
                // says what it covers before it can be chosen.
                const rangeFinding = function (id, ip, text) {
                    // `choices` comes with the reply, worked out once in Rust.
                    return {id:id, feedId:"b", feedName:text, matchedEntry:"198.51.100.0/24",
                        listUpdatedMs:1700000000000, firstSeenMs:1700000001000,
                        lastSeenMs:1700000002000, count:1,
                        connection:{process:text, processPath:"", dstIp:ip, dstHost:"",
                        dstPort:443, protocol:"tcp", action:""},
                        choices:{address:ip, network:"198.51.100.0/24", networkAddresses:"256",
                        networkFindings:2, networkText:"198.51.100.0/24 covers 256 addresses. "
                        + "2 of the findings listed here fall inside it. Nothing is blocked until "
                        + "you save the rule in the editor."}};
                };
                const hostile = "<a href=\"file:///etc/passwd\">x</a><img src=\"http://x/\">";
                threatController.findingsJson = JSON.stringify({cap:200, findings:[
                    rangeFinding(1, "198.51.100.9", hostile), rangeFinding(2, "198.51.100.77", "curl")]});
                root.need(root.count(page, "threatFeedsFinding") === 2, "two findings expected");
                const first = root.find(page, "threatFeedsFinding");
                const rangeButton = root.find(first, "threatFeedsDenyRange");
                root.need(rangeButton.visible, "range not offered for a range entry");
                root.need(!root.find(first, "threatFeedsRangeNote").visible, "range note before it was asked for");
                rangeButton.clicked();
                const note = root.find(first, "threatFeedsRangeNote");
                root.need(note.visible && note.textFormat === Text.PlainText, "range note missing");
                root.need(note.text.indexOf("198.51.100.0/24 covers 256 addresses") === 0, "note: " + note.text);
                root.need(note.text.indexOf("2 of the findings listed here") >= 0, "note: " + note.text);
                root.need(note.text.indexOf("Nothing is blocked until you save") >= 0, "note: " + note.text);
                root.need(denied.length === 1, "choosing the range emitted before its confirmation");
                // The page refreshes every few seconds and a finding's count
                // moves: that must not close a choice the user is making.
                threatController.findingsJson = JSON.stringify({cap:200, findings:[
                    Object.assign(rangeFinding(1, "198.51.100.9", hostile), {count: 3, lastSeenMs: 1700000009000}),
                    rangeFinding(2, "198.51.100.77", "curl")]});
                const again = root.find(page, "threatFeedsFinding");
                root.need(root.find(again, "threatFeedsRangeNote").visible
                    && root.find(again, "threatFeedsDenyRangeOpen").visible,
                    "a refresh closed the range choice");
                root.find(again, "threatFeedsDenyRangeOpen").clicked();
                root.need(denied.length === 2 && denied[1] === "198.51.100.0/24|true", "emitted " + denied);
                root.find(again, "threatFeedsDenyAddress").clicked();
                root.need(denied[2] === "198.51.100.9|false", "exact is not the range: " + denied);
                // Hostile text from a feed or a connection stays literal text.
                const shown = [];
                (function walk(item) {
                    // A button's own text is fixed words, set in this file.
                    if (item.objectName.indexOf("threatFeedsDeny") === 0) return;
                    if (item.text !== undefined && item.textFormat !== undefined) {
                        shown.push(item.text);
                        root.need(item.textFormat === Text.PlainText, "rich text for " + item.text);
                    }
                    for (const child of item.children) walk(child);
                })(again);
                root.need(shown.join("\n").indexOf(hostile) >= 0, "hostile text was changed");
                console.warn("THREAT_FEEDS_COMPLETE");
            } catch (error) {
                console.warn("THREAT_FEEDS_FAILED " + error);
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
                &QUrl::from("qrc:/threat_feeds_probe.qml"),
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
    assert!(captured.contains("THREAT_FEEDS_COMPLETE"), "{captured}");
    assert!(!captured.contains("TypeError"), "{captured}");
    assert!(!captured.contains("ReferenceError"), "{captured}");
    assert!(!captured.contains("Binding loop detected"), "{captured}");
}
