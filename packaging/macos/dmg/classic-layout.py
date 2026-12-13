#!/usr/bin/env python3
"""LightCraft Classic: write Finder's view of the disk image into the image itself, while it is mounted read-write.

The background is named by an alias made from the mounted file (its volume's creation date and file ids), which
Finder resolves wherever the image mounts, also beside other images of the same name. An alias written ahead of
time with made-up ids (`classic-layout.DS_Store`, the fallback) is not resolved by newer Finders: the window then
opens plain.

usage: classic-layout.py <mount point>      needs `pip install ds_store==1.3.3 mac_alias==2.2.3`
"""
import os, sys
from ds_store import DSStore
from mac_alias import Alias

mount = sys.argv[1]
out = os.path.join(mount, ".DS_Store")
if os.path.exists(out):
    os.remove(out)
with DSStore.open(out, "w+") as d:
    d["."]["bwsp"] = {
        "ShowStatusBar": False,
        "ShowToolbar": False,
        "ShowTabView": False,
        "ContainerShowSidebar": False,
        "ShowSidebar": False,
        "WindowBounds": "{{200, 528}, {660, 432}}",
    }
    d["."]["icvp"] = {
        "viewOptionsVersion": 1,
        "backgroundType": 2,
        "backgroundImageAlias": Alias.for_file(os.path.join(mount, ".background", "background.tiff")).to_bytes(),
        "backgroundColorRed": 1.0,
        "backgroundColorGreen": 1.0,
        "backgroundColorBlue": 1.0,
        "gridOffsetX": 0.0,
        "gridOffsetY": 0.0,
        "gridSpacing": 100.0,
        "arrangeBy": "none",
        "showIconPreview": True,
        "showItemInfo": False,
        "labelOnBottom": True,
        "textSize": 16.0,
        "iconSize": 128.0,
    }
    d["."]["vSrn"] = ("long", 1)
    d["LightCraft Classic.app"]["Iloc"] = (190, 186)
    d["Applications"]["Iloc"] = (470, 186)
