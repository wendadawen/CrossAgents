"""Generate and check Android launcher resources with the project's Tauri CLI."""

import json
import math
from pathlib import Path
import subprocess
import tempfile
import xml.etree.ElementTree as ET

from PIL import Image


MOBILE = Path(__file__).resolve().parents[1]
ROOT = MOBILE.parents[1]
BRAND_MARK = ROOT / "docs/brand/crossagents-mark.svg"
DEFAULT_ICON = ROOT / "apps/gui/public-pwa/icon-512.png"
ANDROID_MAIN = MOBILE / "src-tauri/gen/android/app/src/main"
ANDROID = "{http://schemas.android.com/apk/res/android}"
SVG = "http://www.w3.org/2000/svg"
BACKGROUND = "#FFFFFF"
LAYER_DP = 108
SAFE_RADIUS_DP = 33
DENSITIES = {"mdpi": 1, "hdpi": 1.5, "xhdpi": 2, "xxhdpi": 3, "xxxhdpi": 4}


def make_icon_manifest(directory):
    # The mark must fit inside the 66dp-diameter circle in a 108dp adaptive layer.
    # Expand the SVG viewBox concentrically so Tauri rasterizes each density directly.
    # Tauri 2.12.6 does not apply android_fg_scale to a custom foreground.
    ET.register_namespace("", SVG)
    mark = ET.parse(BRAND_MARK)
    svg = mark.getroot()
    x, y, width, height = map(float, svg.attrib["viewBox"].split())
    if width != height or width <= 0:
        raise ValueError("Expected a square shared brand mark")
    padding = width * 3 / 8
    svg.set("viewBox", f"{x - padding:g} {y - padding:g} {width + 2 * padding:g} {height + 2 * padding:g}")
    foreground = directory / "android-foreground.svg"
    mark.write(foreground, encoding="utf-8", xml_declaration=True)

    manifest = directory / "icon.json"
    manifest.write_text(json.dumps({
        "default": str(DEFAULT_ICON),
        "android_fg": foreground.name,
        "bg_color": BACKGROUND,
    }), encoding="utf-8")
    return manifest


def check_foreground(path, size):
    with Image.open(path) as source:
        image = source.convert("RGBA")
    if image.size != (size, size):
        raise ValueError(f"{path}: expected {size}x{size}, got {image.size}")

    alpha = image.getchannel("A")
    if not alpha.getbbox():
        raise ValueError(f"{path}: empty foreground")

    center = size / 2
    # Include even the antialiased edge of the mark, in 108dp layer coordinates.
    radius = max(
        math.hypot(x + 0.5 - center, y + 0.5 - center)
        for y in range(size)
        for x in range(size)
        if alpha.getpixel((x, y))
    ) * LAYER_DP / size
    if radius > SAFE_RADIUS_DP:
        raise ValueError(f"{path}: foreground radius {radius:.2f}dp exceeds {SAFE_RADIUS_DP}dp")
    print(f"{path.parent.name}: {size}x{size}, foreground radius {radius:.2f}dp")


def verify_launcher(main):
    resources = main / "res"
    app = ET.parse(main / "AndroidManifest.xml").getroot().find("application")
    launcher = "@mipmap/ic_launcher"
    if (
        app is None
        or app.get(ANDROID + "icon") != launcher
        or app.get(ANDROID + "roundIcon", launcher) != launcher
    ):
        raise ValueError("Android application must use the adaptive launcher for every mask")

    adaptive = ET.parse(resources / "mipmap-anydpi-v26/ic_launcher.xml").getroot()
    layers = {layer.tag: layer.get(ANDROID + "drawable") for layer in adaptive}
    if (
        adaptive.tag != "adaptive-icon"
        or layers.get("foreground") != "@mipmap/ic_launcher_foreground"
        or layers.get("background") != "@color/ic_launcher_background"
    ):
        raise ValueError("Adaptive launcher does not reference the generated foreground and background")

    colors = ET.parse(resources / "values/ic_launcher_background.xml").getroot()
    if colors.findtext("color[@name='ic_launcher_background']") != BACKGROUND:
        raise ValueError("Adaptive launcher background must be solid brand white")

    for density, scale in DENSITIES.items():
        mipmap = resources / f"mipmap-{density}"
        check_foreground(mipmap / "ic_launcher_foreground.png", int(LAYER_DP * scale))


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="crossagents-android-icon-") as directory:
        manifest = make_icon_manifest(Path(directory))
        subprocess.run(["npm", "run", "tauri", "--", "icon", str(manifest)], cwd=MOBILE, check=True)
        verify_launcher(ANDROID_MAIN)
