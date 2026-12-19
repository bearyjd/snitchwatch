// The reverse pivot's banner: while the Connections list is scoped to one
// destination (model.destinationPivotKind / Key, set from a row or group's
// Actions menu), it says so and offers Clear pivot, a Tab stop that returns
// focus to the list. Which rows belong to the destination is decided in Rust
// (connections/destination_scope.rs). Zero height and hidden when off, so an
// idle filter bar gains nothing. The key is external text: PlainText.
import QtQuick
import QtQuick.Layouts
import org.kde.kirigami as Kirigami
import com.snitchwatch.shell

RowLayout {
    id: pivot
    objectName: "destinationPivotBar"
    property var model
    property Item returnFocusTo

    readonly property string kind: model ? model.destinationPivotKind : ""
    readonly property string key: model ? model.destinationPivotKey : ""
    readonly property bool active: kind !== ""
    // A domain-level group of IP-only rows is keyed by the address itself
    // (IPv4 dotted quad, or IPv6, which a domain name can never contain a colon in).
    readonly property bool keyIsAddress: /^\d{1,3}(\.\d{1,3}){3}$/.test(key) || key.indexOf(":") >= 0

    visible: active
    height: active ? implicitHeight : 0
    spacing: Kirigami.Units.smallSpacing

    SelectableText {
        objectName: "destinationPivotText"
        Layout.fillWidth: true
        text: "Apps that connected to " + (pivot.kind === "domain" && !pivot.keyIsAddress ? "the domain " : "") + pivot.key
              + ". Background and system connections are included."
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
    }
    RoundedButton {
        objectName: "clearPivotButton"
        text: "Clear pivot"
        activeFocusOnTab: true
        Accessible.name: "Clear the destination pivot for " + pivot.key
        onClicked: {
            pivot.model.setDestinationPivot("", "")
            if (pivot.returnFocusTo) pivot.returnFocusTo.forceActiveFocus()
        }
        // Space is the button's own; Enter is what a keyboard user expects too.
        Keys.onPressed: event => {
            if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter) {
                event.accepted = true
                clicked()
            }
        }
    }
}
