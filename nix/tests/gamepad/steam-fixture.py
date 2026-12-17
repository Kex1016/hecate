"""Writes the gamepad VM test's Steam folder (what ~/.local/share/Steam looks like to the
games service, G4): text VDF manifests and local config, the binary shortcuts.vdf of a
non-Steam game, and placeholder art in appcache/librarycache/<appid>/ like the mockup's.

  python3 steam-fixture.py <out dir>      also writes <out dir>/games.json (what fakes.py reads)
"""

import json
import os
import struct
import sys

from PIL import Image, ImageDraw

USER = "12345678"
# appid: name, proton, last played (unix), playtime minutes, installed size.
GAMES = {
    "400100": ("Lantern Hollow", False, 1765300000, 1260),
    "400200": ("Driftline", True, 1765200000, 340),
    "400300": ("Pocket Orbit", False, 1764900000, 75),
    "400400": ("Saltmarsh Keeper", True, 1760000000, 12),
}
# A non-Steam game in shortcuts.vdf: its app id is Steam's (crc-based, unsigned 32-bit).
SHORTCUT = {"appid": 3141592653, "name": "Tiny Kart (non-Steam)", "exe": '"/run/current-system/sw/bin/fake-game"'}

# haiiro-ish inks so the placeholders read like the mockup's covers.
INKS = [(0xEB, 0x6F, 0x92), (0x9C, 0xCF, 0xD8), (0xF6, 0xC1, 0x77), (0xC4, 0xA7, 0xE7), (0x31, 0x74, 0x8F)]


def vdf(obj, indent=0):
    pad = "\t" * indent
    out = ""
    for key, value in obj.items():
        if isinstance(value, dict):
            out += f'{pad}"{key}"\n{pad}{{\n{vdf(value, indent + 1)}{pad}}}\n'
        else:
            out += f'{pad}"{key}"\t\t"{value}"\n'
    return out


def binary_vdf(obj):
    out = b""
    for key, value in obj.items():
        k = key.encode() + b"\0"
        if isinstance(value, dict):
            out += b"\x00" + k + binary_vdf(value) + b"\x08"
        elif isinstance(value, int):
            out += b"\x02" + k + struct.pack("<I", value & 0xFFFFFFFF)
        else:
            out += b"\x01" + k + value.encode() + b"\0"
    return out


def art(path, size, ink, text, transparent=False):
    w, h = size
    img = Image.new("RGBA", size, (0, 0, 0, 0) if transparent else (0x19, 0x17, 0x24, 255))
    d = ImageDraw.Draw(img)
    if not transparent:
        # Diagonal bands: enough structure for a dither to show, nothing that needs a font file.
        for i in range(-h, w, 48):
            d.polygon([(i, h), (i + 24, h), (i + 24 + h, 0), (i + h, 0)], fill=ink + (255,))
        d.rectangle([w // 10, h // 3, w - w // 10, h // 3 + h // 6], fill=(0x19, 0x17, 0x24, 255))
    d.text((w // 10 + 8, h // 3 + 8), text, fill=(0xE0, 0xDE, 0xF4, 255))
    img.convert("RGBA" if transparent else "RGB").save(path)


def main():
    out = sys.argv[1]
    apps = os.path.join(out, "steamapps")
    cache = os.path.join(out, "appcache", "librarycache")
    config = os.path.join(out, "userdata", USER, "config")
    for d in (apps, cache, config, os.path.join(out, "config")):
        os.makedirs(d, exist_ok=True)

    with open(os.path.join(apps, "libraryfolders.vdf"), "w") as f:
        f.write(vdf({"libraryfolders": {"0": {
            "path": "/home/alice/.local/share/Steam",
            "label": "",
            "apps": {appid: "1000000000" for appid in GAMES},
        }}}))
    for i, (appid, (name, proton, last, playtime)) in enumerate(GAMES.items()):
        installdir = name.replace(" ", "")
        with open(os.path.join(apps, f"appmanifest_{appid}.acf"), "w") as f:
            f.write(vdf({"AppState": {
                "appid": appid,
                "universe": "1",
                "name": name,
                "StateFlags": "4",
                "installdir": installdir,
                "LastUpdated": str(last - 86400),
                "LastPlayed": str(last),
                "SizeOnDisk": "1000000000",
            }}))
        os.makedirs(os.path.join(apps, "common", installdir), exist_ok=True)
        d = os.path.join(cache, appid)
        os.makedirs(d, exist_ok=True)
        ink = INKS[i % len(INKS)]
        art(os.path.join(d, "library_600x900.jpg"), (600, 900), ink, name)
        art(os.path.join(d, "library_hero.jpg"), (1920, 620), ink, name)
        art(os.path.join(d, "logo.png"), (640, 360), ink, name, transparent=True)

    with open(os.path.join(out, "config", "loginusers.vdf"), "w") as f:
        f.write(vdf({"users": {str(76561197960265728 + int(USER)): {
            "AccountName": "alice", "PersonaName": "alice", "MostRecent": "1",
        }}}))
    with open(os.path.join(config, "localconfig.vdf"), "w") as f:
        f.write(vdf({"UserLocalConfigStore": {"Software": {"Valve": {"Steam": {"apps": {
            appid: {"LastPlayed": str(last), "Playtime": str(playtime)}
            for appid, (_, _, last, playtime) in GAMES.items()
        }}}}}}))
    with open(os.path.join(config, "shortcuts.vdf"), "wb") as f:
        f.write(binary_vdf({"shortcuts": {"0": {
            "appid": SHORTCUT["appid"],
            "AppName": SHORTCUT["name"],
            "Exe": SHORTCUT["exe"],
            "StartDir": '"/home/alice"',
            "icon": "",
            "LaunchOptions": "",
            "LastPlayTime": 1765250000,
            "tags": {},
        }}}) + b"\x08")

    with open(os.path.join(out, "games.json"), "w") as f:
        json.dump({appid: {"name": n, "proton": p} for appid, (n, p, _, _) in GAMES.items()}, f, indent=1)


if __name__ == "__main__":
    main()
