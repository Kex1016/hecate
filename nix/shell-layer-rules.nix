# Layer rules for the bundled shell. The compositor owns the look of the layers (frames, tint),
# so there is no blur here. The shell's panels, toasts and OSD pixelate in and out themselves
# (PixelTransition), so the compositor's own layer pixelate is off for every shell layer:
# with both, each panel would pixelate twice.
#
# Two namespaces, one set of rules: the QML shell's layers are `quickshell:<name>`, the native
# shell's (crates/hecate-shell, core/surfaces.rs) are `hecate-shell:<panel>`, or the namespace
# the panel gives a surface. A panel moves from one to the other without its rules changing.
let
  shells = [
    "quickshell"
    "hecate-shell"
  ];
  rule = shell: name: attrs: { match.namespace = "^${shell}:${name}$"; } // attrs;
in
builtins.concatMap (shell: [
  (rule shell ".*" {
    animation = "none";
    blur = false;
  })
  # The lock screen is the wallpaper layer (with the clock) showing through the transparent lock
  # surface.
  (rule shell "background" { show_when_locked = true; })
]) shells
