# Keybind profile for the bundled shell (docs/keybinds.md, "shell" layer). end-4's Hyprland
# global shortcuts become calls into the shell's `shortcut` IPC target.
{ shell }:
let
  ipc = "${shell}/bin/hecate-shell";
  trigger = name: {
    spawn = [
      ipc
      "msg"
      "shortcut"
      "trigger"
      name
    ];
  };
  hold = name: {
    on_press.spawn = [
      ipc
      "msg"
      "shortcut"
      "press"
      name
    ];
    on_release.spawn = [
      ipc
      "msg"
      "shortcut"
      "release"
      name
    ];
    transparent = true;
  };
  sh = cmd: { spawn_sh = cmd; };
  # A volume key moves the volume by the step in Settings › sound. With the shell down, hung or
  # without an output, wpctl does it (nix/tests/volume-keys.nix).
  volume = description: function: change: {
    inherit description;
    spawn_sh = "timeout 1 ${ipc} msg audio ${function} || wpctl set-volume @DEFAULT_AUDIO_SINK@ ${change}";
    allow_when_locked = true;
  };
in
{
  # Super alone opens nothing; hold it to show workspace numbers. The launcher is on Mod+A.
  "Super_L" = hold "workspaceNumber";
  "Super_R" = hold "workspaceNumber";

  # The Alt+Tab switcher (panels/alt_tab.rs): signals on hecate's event stream rather than a
  # process per key press. Releasing Alt switches; the release still reaches the window.
  "Alt+Tab".signal = "alt-tab-next";
  "Alt+Shift+Tab".signal = "alt-tab-prev";
  "Alt+Escape".signal = "alt-tab-cancel";
  "Alt_L" = {
    on_release.signal = "alt-tab-commit";
    transparent = true;
  };
  "Alt_R" = {
    on_release.signal = "alt-tab-commit";
    transparent = true;
  };

  "Mod+V" = trigger "overviewClipboardToggle";
  "Mod+Period" = trigger "overviewEmojiToggle";
  "Mod+A" = trigger "searchToggle";
  # Claude: the ask panel and the sessions panel.
  "Mod+Slash" = trigger "claudeAskToggle";
  "Mod+Shift+Slash" = trigger "claudeSessionsToggle";
  "Mod+N" = trigger "sidebarRightToggle";
  # Opens the reply line of the popup under the pointer, or of the newest that takes one.
  "Mod+Y" = trigger "notificationReply";
  "Mod+M" = trigger "mediaControlsToggle";
  "Mod+J" = trigger "barToggle";
  "Ctrl+Alt+Delete" = trigger "sessionToggle";
  "Mod+Ctrl+T" = trigger "wallpaperSelectorToggle";
  "Mod+Ctrl+Alt+T" = trigger "wallpaperSelectorRandom";
  "Mod+Escape" = trigger "settingsToggle";
  # The keybind cheat sheet.
  "Mod+F1" = trigger "keysToggle";
  # Ley's VPN page: Tailscale machines, exit node, ssh (the remote-play plan's popup)
  "Mod+T" = trigger "tailscaleToggle";

  "Mod+Shift+S" = trigger "regionScreenshot";
  "Print" = trigger "regionScreenshot";
  # Capture on pads whose dongle sends it as a keyboard's Super+Print (GameSir, XInput mode):
  # the whole screen, as Capture does on a Switch.
  "Mod+Print" = trigger "padCapture";
  "Mod+Shift+A" = trigger "regionSearch";
  "Mod+Shift+X" = trigger "regionOcr";
  "Mod+Shift+T" = trigger "regionTranslate";
  "Mod+Ctrl+Shift+T" = trigger "screenTranslate";
  "Mod+Shift+Q" = trigger "regionAsk";
  "Mod+Shift+R" = trigger "regionRecord";
  "Mod+Alt+R" = trigger "regionRecord";
  "Mod+Shift+C" = trigger "regionPick";

  "Mod+L" = {
    spawn = [
      ipc
      "msg"
      "lock"
      "activate"
    ];
    allow_when_locked = true;
  };
  "Mod+Ctrl+R" = sh "systemctl --user restart hecate-shell";

  # Settings › power decides what it does. Until that is changed logind handles the button, and
  # without this bind it goes on doing so (services/login/buttons.rs).
  "XF86PowerOff" = {
    signal = "power-button";
    allow_when_locked = true;
    allow_when_inhibited = true;
  };

  # Window keys that the shell profile reassigns (docs/keybinds.md, conflicts).
  "Mod+F" = "toggle_fullscreen";
  "Mod+D" = "toggle_maximize";

  "Mod+Shift+N" = sh "playerctl next";
  "Mod+Shift+B" = sh "playerctl previous";
  "Mod+Shift+P" = sh "playerctl play-pause";
  "XF86AudioRaiseVolume" = volume "volume up" "increment" "5%+ -l 1.0";
  "XF86AudioLowerVolume" = volume "volume down" "decrement" "5%-";
  "Mod+Shift+M" = sh "wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle";
  "Mod+Alt+M" = sh "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle";
}
