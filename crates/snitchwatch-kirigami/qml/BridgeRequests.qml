import QtQuick

Item {
    id: requests
    visible: false
    required property var bridgeFeed
    required property var blocklists
    required property var rules
    required property var profiles
    required property var curatedDefaults
    required property var tray

    // Inbound routing (Task 13): model request signals carry a JSON-encoded
    // ClientMessage; the BridgeFeed deserializes and pushes each onto the
    // bridge's inbound pump — the same path a WS client frame takes.
    Connections {
        target: requests.blocklists
        function onSubscriptionRequested(json) {
            requests.bridgeFeed.sendClientJson(json);
        }
    }
    Connections {
        target: requests.rules
        function onRuleChangeRequested(json) {
            requests.bridgeFeed.sendClientJson(json);
        }
    }
    Connections {
        target: requests.profiles
        function onProfileChangeRequested(json) {
            requests.bridgeFeed.sendClientJson(json);
        }
    }
    Connections {
        target: requests.curatedDefaults
        function onCuratedChangeRequested(json) {
            requests.bridgeFeed.sendClientJson(json);
        }
    }
    Connections {
        target: requests.tray
        function onFilteringToggleRequested(json) {
            requests.bridgeFeed.sendClientJson(json);
        }
    }
}
