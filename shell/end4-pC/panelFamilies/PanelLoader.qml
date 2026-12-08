import QtQuick
import Quickshell

import qs.modules.common

// Panels load in the background, between frames (activeAsync), in the order the family lists
// them: `active` built every panel in one go on the UI thread, so nothing showed until the last
// one (settings, overview, ...) was ready.
//
// `panel` names it for the move to the native shell: while the name is in the config's
// `nativeShell.panels`, hecate-shell draws it and this loader stays empty (its IPC targets go with
// it, so `hecate-shell msg` reaches the native one).
LazyLoader {
    property bool extraCondition: true
    property string panel: ""
    readonly property bool drawnNatively: panel !== "" && Config.ready
        && Config.options.nativeShell.panels.indexOf(panel) !== -1
    activeAsync: Config.ready && extraCondition && !drawnNatively
}
