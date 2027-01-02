# Home Manager module: programs.hecate.seance. Seance, the terminal, and its settings.
# Not gated on the compositor: Seance runs on any Wayland desktop.
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.hecate.seance;
  toml = pkgs.formats.toml { };
  # Every key of the file, with what Seance does while it isn't set.
  key =
    type: default: description:
    lib.mkOption {
      type = lib.types.nullOr type;
      default = null;
      description = "${description} Unset, it is `${builtins.toJSON default}`.";
    };
  one = values: key (lib.types.enum values) (lib.head values);
  set = lib.filterAttrs (_: value: value != null) cfg.settings;
in
{
  options.programs.hecate.seance = {
    enable = lib.mkEnableOption ''
      Seance, the terminal (`hecate-seance`). This only installs it. hecate and its shell open it when nothing
      names another terminal
    '';

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.hecate-seance;
      defaultText = lib.literalExpression "inputs.hecate.packages.\${system}.hecate-seance";
      description = "The Seance package: the app, its desktop entry and icon.";
    };

    settings = lib.mkOption {
      default = { };
      example = {
        text_size = 32;
        bell = "sound";
      };
      description = ''
        Seance's settings, written to `~/.config/hecate-seance/defaults.toml`. What you change under
        Settings › terminal goes to `config.toml` beside it, which stays yours and wins.
      '';
      type = lib.types.submodule {
        options = {
          text_size = one [
            16
            32
            48
          ] "Text size in pixels, in whole steps of the pixel face.";
          cursor = one [
            "block"
            "bar"
            "line"
          ] "The cursor, until a program asks for another.";
          tab_line = one [
            "two"
            "always"
            "never"
          ] "When the tab line is there; `two` is from the second tab on.";
          status_line = one [
            "needed"
            "always"
          ] "When the status line is there; `needed` is in a mode of Seance's own and for a question.";
          new_tab = one [
            "same"
            "home"
          ] "The folder a new tab opens in: the same one, or your home.";
          command_marks = key lib.types.bool true "Mark each command in the margin (nushell).";
          suggestions = key (lib.types.enum [
            "typing"
            "asked"
            "never"
          ]) "typing" ''
            Suggestions while a nushell command is typed: as you type, only when asked with Tab or
            Ctrl+Space, or never, which leaves nushell its own menu. `never` is for new tabs: one
            that is already open then acts like `asked`.'';
          suggestion_details =
            key lib.types.bool true
              "The details beside the suggestions are open at first; Ctrl+Space shows or folds them.";
          suggestion_enter = one [
            "chosen"
            "run"
          ] "Enter in the suggestions: `chosen` takes the row once you moved in the list, `run` always runs the line.";
          scrollback = key (lib.types.ints.between 0 1000000) 10000 "Lines kept for each tab, in memory.";
          toast =
            key lib.types.bool true
              "A toast when a command ends that ran for longer than `toast_after`.";
          toast_after = key (lib.types.ints.between 0 86400) 10 "Seconds.";
          read_clipboard = one [
            "ask"
            "never"
          ] "A program that wants to read the clipboard.";
          write_clipboard = one [
            "yes"
            "ask"
            "never"
          ] "A program that wants to write the clipboard.";
          notifications = one [
            "away"
            "never"
          ] "Notifications of programs; `away` is when you aren't looking.";
          pictures = key lib.types.bool true "Let programs draw pictures.";
          bell = one [
            "mark"
            "sound"
            "nothing"
          ] "The bell: a mark on the tab, a mark and a sound, or nothing.";
          paste_lines = one [
            "run"
            "ask"
            "paste"
          ] "Ask before several lines are pasted: if they would run, always, or not at all.";
          one_process = key lib.types.bool true "All windows in one process.";
        };
      };
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];
    xdg.configFile."hecate-seance/defaults.toml" = lib.mkIf (set != { }) {
      source = toml.generate "hecate-seance-defaults.toml" set;
    };
  };
}
