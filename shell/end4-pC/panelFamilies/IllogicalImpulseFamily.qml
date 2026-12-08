import QtQuick
import Quickshell

import qs
import qs.modules.common
import qs.modules.ii.background
import qs.modules.ii.bar
import qs.modules.ii.equalizer
import qs.modules.ii.lock
import qs.modules.ii.mediaControls
import qs.modules.ii.notificationPopup
import qs.modules.ii.onScreenDisplay
import qs.modules.ii.overview
import qs.modules.ii.polkit
import qs.modules.ii.settings
import qs.modules.ii.regionSelector
import qs.modules.ii.screenTranslator
import qs.modules.ii.sessionScreen
import qs.modules.ii.sidebarRight
import qs.modules.ii.wallpaperSelector
import qs.modules.ii.idle
import qs.modules.ii.sharePicker
import qs.modules.ii.altTab
import qs.modules.ii.cakeosUpdater
import qs.modules.ii.claude
import qs.services

Scope {
    // Loaded in the background in this order (PanelLoader): what's on screen first, then the
    // lock screen and popups, then what only opens on demand.

    // On screen
    PanelLoader { id: background; panel: "background"; component: Background {} }
    PanelLoader { id: bar; panel: "bar"; component: Bar {} }

    // Tells hecate the shell is up once the background and bar are, which ends its login
    // splash (with the haiiro look there is none to see: it hands over with a cut); the
    // delay lets their first frames land first.
    Timer {
        interval: 300
        // A panel the native shell draws counts as up here.
        running: WM.compositor === "hecate" && (background.item !== null || background.drawnNatively)
            && (bar.item !== null || bar.drawnNatively) && !GlobalStates.startupLockPending
        onTriggered: Quickshell.execDetached(["hecate", "msg", "action", "splash-done"])
    }

    // Lock screen, notifications, OSD
    PanelLoader { panel: "lock"; component: Lock {} }
    PanelLoader { panel: "notify"; component: NotificationPopup {} }
    PanelLoader { panel: "osd"; component: OnScreenDisplay {} }
    PanelLoader { extraCondition: WM.compositor === "hecate"; panel: "idle"; component: HecateIdle {} }

    // On demand
    PanelLoader { panel: "polkit"; component: Polkit {} }
    PanelLoader { panel: "session"; component: SessionScreen {} }
    PanelLoader { extraCondition: WM.compositor === "hecate"; panel: "altTab"; component: AltTab {} }
    PanelLoader { extraCondition: WM.compositor === "hecate"; panel: "share"; component: SharePicker {} }
    PanelLoader { panel: "quick"; component: SidebarRight {} }
    PanelLoader { panel: "launcher"; component: Overview {} }
    // Claude is opt-in (claude.enable): Mod+/, Mod+Shift+/, the launcher's `?` and the
    // calendar and music cards exist only once it is on.
    PanelLoader { extraCondition: Config.options.claude.enable; panel: "claudeSessions"; component: Sessions {} }
    PanelLoader { extraCondition: Config.options.claude.enable; panel: "claudeAsk"; component: AskPanel {} }
    PanelLoader { extraCondition: Config.options.claude.enable; panel: "appleCards"; component: AppleCardsPanel {} }
    PanelLoader { extraCondition: Config.options.claude.enable; panel: "claudeFailToast"; component: FailToast {} }
    PanelLoader { panel: "media"; component: MediaControls {} }
    PanelLoader { panel: "eq"; component: EqualizerPopup {} }
    PanelLoader { panel: "region"; component: RegionSelector {} }
    PanelLoader { panel: "screenTranslator"; component: ScreenTranslator {} }
    PanelLoader { panel: "wallpaperSelector"; component: WallpaperSelector {} }
    PanelLoader { panel: "settings"; component: Settings {} }
    PanelLoader { extraCondition: Updates.cakeos; panel: "updater"; component: CakeosUpdater {} }
}
