import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

SpinBox {
    id: number
    property bool seconds: false
    property bool automatic: false
    property string zeroText: qsTr("Автоматически")
    property string suffix: seconds ? qsTr(" с") : ""
    editable: true
    from: automatic ? 0 : 1
    to: 65535
    Layout.preferredWidth: automatic ? 180 : 118
    Layout.preferredHeight: 30
    textFromValue: function(n, locale) {
        if (number.automatic && !n)
            return number.zeroText;
        return n.toString() + number.suffix;
    }
    valueFromText: function(text, locale) {
        const n = parseInt(text, 10);
        return isNaN(n) ? (number.automatic ? 0 : number.value) : n;
    }
}
