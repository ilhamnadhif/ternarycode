"""Validate bundled icon coverage and compare static action labels across menus.

Run with uv run --no-project --with fonttools --with brotli python scripts/audit-icons.py
Dynamic icons and the meaning of each glyph still need visual review.
"""
from collections import Counter
import json
from pathlib import Path
import re

from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parents[1]
UI = ROOT / "src/ui"
FONTS = ROOT / "crates/tc-term/assets/fonts"


def check_font(path, codes, refs):
    with TTFont(path) as font:
        cmap = font.getBestCmap()
    missing = set(refs) - codes.keys()
    missing.update(name for name, code in codes.items() if code not in cmap)
    if missing:
        raise SystemExit(f"{path.name} missing {sorted(missing)}")
    duplicates = [hex(c) for c, n in Counter(codes.values()).items() if n > 1]
    if duplicates:
        raise SystemExit(f"{path.name} has aliases at {duplicates}")
    print(f"{path.name} — {len(codes)} glyphs, {len(refs)} literal references")


def menu(file, pattern):
    rows = re.findall(pattern, (UI / file).read_text())
    if not rows:
        raise SystemExit(f"Could not find any commands in {file}")
    labels = {}
    for icon, label in rows:
        if icon in labels and labels[icon] != label:
            raise SystemExit(f"{file} uses {icon} for {labels[icon]!r} and {label!r}")
        labels[icon] = label
    print(f"{file} — {len(rows)} named commands")
    return {label: icon for icon, label in rows}


def main():
    codes = {k: int(v, 16) for k, v in re.findall(
        r'pub const (\w+): &str = "\\u\{(\w+)\}"', (UI / "icon_codes.rs").read_text()
    )}
    refs = [key for path in (ROOT / "src").rglob("*.rs")
            for key in re.findall(r'icons::([A-Z][A-Z0-9_]+)', path.read_text())]
    check_font(FONTS / "Phosphor.ttf", codes, refs)
    fill = (ROOT / "scripts/build-fonts.py").read_text().split('FILL = """')[1].split('"""')[0].split()
    check_font(FONTS / "PhosphorFill.ttf", {k: codes[k] for k in fill}, fill)

    js = "\n".join(path.read_text() for path in (ROOT / "src/companion").glob("web*.js"))
    icons, _ = json.JSONDecoder().raw_decode(js.split("const icons=", 1)[1])
    refs = re.findall(r'(?:\bi\(|\b(?:icon|item)\("[^"]+",)"([A-Z_0-9]+)"', js)
    check_font(ROOT / "src/companion/icons.woff2", {k: ord(v) for k, v in icons.items()}, refs)
    for name in codes.keys() & icons.keys():
        if codes[name] != ord(icons[name]):
            raise SystemExit(f"{name} differs between desktop and Companion")

    palette = menu("palette.rs", r'add\(icons::(\w+), t\("([^"]+)"')
    editor = menu("ide_ui.rs", r'item\(ui, icons::(\w+), t\("([^"]+)"')
    for label in palette.keys() & editor.keys():
        if palette[label] != editor[label]:
            raise SystemExit(f"Inconsistent icons for {label!r}")


if __name__ == "__main__":
    main()
