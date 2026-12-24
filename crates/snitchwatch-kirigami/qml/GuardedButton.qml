// A button that ignores an auto-repeat of a key that clicks: Space, and under
// some platform themes Return, Enter or Select. Qt's button clicks on the
// release of an auto-repeat, and takes an auto-repeated press as its own, so a key
// still held while the focus arrives, a dialog opens or the rows are replaced
// would press it. Used for what cannot be taken back: Apply, Start and Stop
// learning, Cancel, "Yes, delete" and a prompt's answers. A held key's own
// final release still clicks it once. A button that
// sets `returnActivates` (the learning banner's Stop learning and Review) is
// also clicked by a fresh Return or Enter press; an auto-repeated one never.
import QtQuick
import com.snitchwatch.shell

RoundedButton {
    id: button
    property bool returnActivates: false
    Keys.priority: Keys.BeforeItem
    Keys.onPressed: event => {
        if (button.returnActivates && (event.key === Qt.Key_Return || event.key === Qt.Key_Enter)) {
            if (!event.isAutoRepeat && button.enabled) {
                button.clicked();
            }
            event.accepted = true;
            return;
        }
        if (event.isAutoRepeat && Theme.clickKeys.includes(event.key)) {
            event.accepted = true;
        }
    }
    Keys.onReleased: event => {
        if (event.isAutoRepeat && Theme.clickKeys.includes(event.key)) {
            event.accepted = true;
        }
    }
}
