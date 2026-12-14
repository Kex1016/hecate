# hecate for the end-to-end shell test and its measurements only, never shipped: the headless
# backend gets a software renderer (so screencopy and grim work), any number of outputs of a
# chosen size, and a FIFO that types keys and moves and clicks the pointer through the seat
# (e2e-headless.patch). Without HECATE_E2E_* in the environment it is the plain compositor.
#
#   HECATE_E2E_RENDER=1        a GLES renderer on surfaceless EGL (Mesa llvmpipe)
#   HECATE_E2E_OUTPUTS=2       headless-1 .. headless-N
#   HECATE_E2E_SIZE=1920x1080  their mode
#   HECATE_E2E_KEYS=<fifo>     lines "<xkb keycode> 1|0", "B <button> 1|0", "M <x> <y>", "R <dx> <dy>"
{ hecate }:
hecate.overrideAttrs (old: {
  pname = "hecate-e2e";
  patches = (old.patches or [ ]) ++ [ ./e2e-headless.patch ];
})
