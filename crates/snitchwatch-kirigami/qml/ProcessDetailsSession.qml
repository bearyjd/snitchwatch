import QtQuick
import com.snitchwatch.shell

ProcessDetailsController {
    id: session
    Component.onCompleted: start()

    property Timer timeoutPoll: Timer {
        interval: 250
        repeat: true
        running: session.settingsBusy || session.detailsBusy
        onTriggered: session.poll()
    }
}
