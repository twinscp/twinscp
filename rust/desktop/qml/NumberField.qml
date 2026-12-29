import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

SpinBox {
    id: number
    property bool seconds: false
    property bool automatic: false
    editable: true
    from: automatic ? 0 : 1
    to: 65535
    Layout.preferredWidth: automatic ? 180 : 118
    Layout.preferredHeight: 30
    textFromValue: function(n, locale) {
        if (number.automatic && !n)
            return qsTr("Автоматически");
        return n.toString() + (number.seconds ? qsTr(" с") : "");
    }
    valueFromText: function(text, locale) {
        const n = parseInt(text, 10);
        return isNaN(n) ? (number.automatic ? 0 : number.value) : n;
    }
}
