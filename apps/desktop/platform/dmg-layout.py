#!/usr/bin/env python3
"""Source for dmg-layout.DS_Store, in which Finder finds the disk image's window, picture and icon places.
Run it on a Mac after a change, with ds_store 1.3.4 and mac_alias 2.2.4 from PyPI."""
import pathlib, plistlib, shutil, subprocess, tempfile
from ds_store import DSStore
from mac_alias import Alias

here = pathlib.Path(__file__).parent
picture = here / "dmg-background.tiff"

with tempfile.TemporaryDirectory() as folder:
    # The picture is found by the name of its volume and its path there, so both have to be the real ones.
    source = pathlib.Path(folder, "source")
    (source / ".background").mkdir(parents=True)
    shutil.copy(picture, source / ".background")
    image = pathlib.Path(folder, "layout.dmg")
    subprocess.run(["hdiutil", "create", "-quiet", "-srcfolder", source, "-volname", "Axial", "-fs", "HFS+", image], check=True)
    attached = subprocess.check_output(["hdiutil", "attach", "-plist", "-nobrowse", "-readonly", image])
    volume = next(entry["mount-point"] for entry in plistlib.loads(attached)["system-entities"] if "mount-point" in entry)
    try:
        background = Alias.for_file(f"{volume}/.background/{picture.name}").to_bytes()
    finally:
        subprocess.run(["hdiutil", "detach", "-quiet", volume], check=True)

with DSStore.open(str(here / "dmg-layout.DS_Store"), "w+") as store:
    store["."]["vSrn"] = ("long", 1)
    store["."]["icvl"] = (b"type", b"icnv")
    store["."]["bwsp"] = {
        "WindowBounds": "{{200, 120}, {720, 540}}",
        **dict.fromkeys(["ShowPathbar", "ShowSidebar", "ShowStatusBar", "ShowTabView", "ShowToolbar"], False),
    }
    store["."]["icvp"] = {
        "viewOptionsVersion": 1,
        "arrangeBy": "none",
        "iconSize": 128.0,
        "textSize": 16.0,
        "labelOnBottom": True,
        "showIconPreview": False,  # the guide is a dark page, which would vanish on the picture
        "showItemInfo": False,
        "gridSpacing": 100.0,
        "gridOffsetX": 0.0,
        "gridOffsetY": 0.0,
        "backgroundType": 2,
        "backgroundImageAlias": background,
        **dict.fromkeys(["backgroundColorRed", "backgroundColorGreen", "backgroundColorBlue"], 1.0),
    }
    store["Axial.app"]["Iloc"] = (168, 180)
    store["Applications"]["Iloc"] = (552, 180)
    store["If Axial won’t open.html"]["Iloc"] = (168, 372)
