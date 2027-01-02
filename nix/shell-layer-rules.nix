# Layer rules for the bundled shell. The compositor owns the look of the layers (frames, tint),
# so there is no blur here. The shell's panels, toasts and OSD pixelate in and out themselves
# (haiiro-iced's Pixelate), so the compositor's own layer pixelate is off for every shell layer:
# with both, each panel would pixelate twice.
#
# The shell's layers (crates/hecate-shell, core/surfaces.rs) are `hecate-shell:<panel>`, or the
# namespace the panel gives a surface.
let
  rule = name: attrs: { match.namespace = "^hecate-shell:${name}$"; } // attrs;
in
[
  (rule ".*" {
    animation = "none";
    blur = false;
  })
  # The lock screen is the wallpaper layer (with the clock) showing through the transparent lock
  # surface.
  (rule "background" { show_when_locked = true; })
  # The administrator's password goes to the dialog alone. The launcher and the other panels
  # keep the input method.
  (rule "polkit" { no_input_method = true; })
  # The share picker previews live screens and the region picker is up while one is chosen:
  # neither belongs in the picture.
  (rule "share" { no_capture = true; })
  (rule "region" { no_capture = true; })
  # The marks over a fullscreen window are for who sits here, not for a recording of it.
  (rule "senses" { no_capture = true; })
]
