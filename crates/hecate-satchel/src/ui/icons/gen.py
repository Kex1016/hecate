# Writes art.rs from the portal icon set (project files portal-apps/icons/gen/): run it in a copy
# of that folder, `python3 -B gen.py > art.rs`.
import sys
sys.path.insert(0, '.')
import ui, filetypes as ft
names = ['folder','folder-open','archive','disk-image','text','document','pdf','code','config','image','video','audio','executable','unknown','drive-internal','drive-usb','drive-network','drive-phone','git','locked','trash','tag']
uinames = ['search','copy','paste','trash','settings','eject','lock','link','file','archive','image','play']
def rust_ident(n): return n.upper().replace('-','_')
out = ["//! Satchel's 16x16 icons, generated from the portal icon set (project files",
       "//! `portal-apps/icons/gen/`, `filetypes.py` and `ui.py`) by `icons/gen.py`. `#` is the outline",
       "//! in the text ink, `a` the family's accent, `m` muted, `.` nothing.", "",
       "use super::Accent;", ""]
for n in names:
    tok, rows = ft.get(n)
    out.append(f"pub const {rust_ident(n)}: (Accent, [&str; 16]) = (Accent::{(tok or 'muted').capitalize()}, [")
    for r in rows: out.append(f'    "{r}",')
    out.append("]);")
for n in uinames:
    tok, art = ui.A[n]
    rows = [r[:16].ljust(16,'.') for r in art.strip('\n').split('\n')]
    out.append(f"pub const UI_{rust_ident(n)}: (Accent, [&str; 16]) = (Accent::{(tok or 'muted').capitalize()}, [")
    for r in rows: out.append(f'    "{r}",')
    out.append("]);")
for b, art in ft.BADGE.items():
    rows = art.strip('\n').split('\n')
    out.append(f"pub const BADGE_{rust_ident(b)}: &[&str] = &[")
    for r in rows: out.append(f'    "{r}",')
    out.append("];")
out.append("pub const BROKEN_PAGE: [&str; 16] = [")
for r in ft.BROKEN_BASE: out.append(f'    "{r}",')
out.append("];")
print("\n".join(out))
