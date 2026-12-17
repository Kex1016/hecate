# Pointer input for headless sway, which has no pointer of its own (swaymsg's cursor commands do
# nothing there): a zwlr_virtual_pointer client with absolute motion. After the haiiro W0-loader
# harness's vclick.py.
#   vpointer.py x y left|right|middle [x2 y2]   click, or press at x y, drag to x2 y2, release
#   vpointer.py x y move | x y scroll <n>
# Needs pywayland and the protocol generated into $VPGEN/protos (pywayland.scanner on
# wayland.xml + wlr-virtual-pointer-unstable-v1.xml). VP_SIZE=WxH is the layout size.
import os, sys, time
sys.path.insert(0, os.environ.get("VPGEN", "/tmp/vpgen"))
from pywayland.client import Display
from pywayland.protocol.wayland import WlSeat
from protos.wlr_virtual_pointer_unstable_v1 import ZwlrVirtualPointerManagerV1

W, H = (int(v) for v in os.environ.get("VP_SIZE", "1600x1000").split("x"))
d = Display(); d.connect()
reg = d.get_registry(); g = {}
def on_global(r, name, iface, ver):
    if iface == "wl_seat": g["seat"] = r.bind(name, WlSeat, 1)
    if iface == "zwlr_virtual_pointer_manager_v1": g["mgr"] = r.bind(name, ZwlrVirtualPointerManagerV1, 1)
reg.dispatcher["global"] = on_global
d.roundtrip()
vp = g["mgr"].create_virtual_pointer(g["seat"])
t = lambda: int(time.monotonic() * 1000) & 0xffffffff
def sync(pause):
    vp.frame(); d.flush(); d.roundtrip(); time.sleep(pause)
def move(x, y, pause=0.3):
    vp.motion_absolute(t(), int(x), int(y), W, H); sync(pause)
x, y, what = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
time.sleep(0.3)  # let clients bind the new pointer capability
move(x, y)
if what == "scroll":
    for _ in range(int(sys.argv[4])):
        vp.axis_source(0); vp.axis_discrete(t(), 0, 15.0, 1); sync(0.05)
elif what != "move":
    btn = {"left": 0x110, "right": 0x111, "middle": 0x112}[what]
    vp.button(t(), btn, 1); sync(0.15)
    if len(sys.argv) > 5:
        x2, y2 = int(sys.argv[4]), int(sys.argv[5])
        for i in range(1, 21):
            move(x + (x2 - x) * i / 20, y + (y2 - y) * i / 20, 0.05)
        time.sleep(float(os.environ.get("VP_HOLD", "0")))
    vp.button(t(), btn, 0); sync(0.3)
time.sleep(float(os.environ.get("VP_KEEP", "0.3")))
vp.destroy(); d.flush(); d.disconnect()
