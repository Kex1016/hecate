# The volume keys of the shell profile: the shell gets the press, and wpctl does when there is no
# shell to take it, when it refuses, and when it hangs. Each bind runs as hecate runs it (`sh -c`)
# with stand-ins that write down what they were asked.
{ pkgs }:
let
  inherit (pkgs) lib;
  shell = answer: pkgs.writeShellScriptBin "hecate-shell" answer;
  run =
    name: answer:
    let
      binds = import ../shell-binds.nix { shell = answer; };
      # the description is the name Settings › keybinds shows
      key =
        k:
        assert binds.${k}.allow_when_locked && binds.${k} ? description;
        binds.${k}.spawn_sh;
    in
    ''
      echo "== ${name}" >> log
      sh -c ${lib.escapeShellArg (key "XF86AudioRaiseVolume")}
      sh -c ${lib.escapeShellArg (key "XF86AudioLowerVolume")}
    '';
  wpctl = pkgs.writeShellScriptBin "wpctl" ''echo "wpctl $*" >> log'';
in
pkgs.runCommand "volume-keys"
  {
    nativeBuildInputs = [ wpctl ];
    want = ''
      == running
      shell msg audio increment
      shell msg audio decrement
      == down
      wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+ -l 1.0
      wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-
      == refusing
      wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+ -l 1.0
      wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-
      == hung
      wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+ -l 1.0
      wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-
    '';
    passAsFile = [ "want" ];
  }
  ''
    ${run "running" (shell ''echo "shell $*" >> log'')}
    ${run "down" "/nowhere"}
    ${run "refusing" (shell "exit 1")}
    ${run "hung" (shell "sleep 60")}
    diff -u "$wantPath" log
    touch $out
  ''
