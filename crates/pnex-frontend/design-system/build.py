#!/usr/bin/env python3
"""Build the claude.ai Design System files from the front's own styles.

The app's CSS is the single source (docs/architecture/design-system.md):
`style/tailwind.css` (@theme, light) and `style/dark.css` (dark overrides)
give the colour tokens, `style/fonts.css` the font files, `assets/` the
logos. Hand-written files (README.md, components/) are left alone.

Usage: python3 crates/pnex-frontend/design-system/build.py [--check]
"""

import base64
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
FRONT = HERE.parent
OUT = HERE / "project"

# Colour families shipped to the design system, in display order.
PREFIXES = ("ink", "slate", "line", "ground", "rail", "surface", "signal", "mark",
            "ok", "idle", "warn", "alarm", "family-", "gray-", "white")

USAGE = {
    "color-ink": "Text and the one filled main action of a screen.",
    "color-slate": "Secondary text, help.",
    "color-line": "Borders and separators.",
    "color-line-strong": "Field and secondary-button borders.",
    "color-ground": "App background (under a 16px dot grid on graphs).",
    "color-rail": "Side bar.",
    "color-surface": "Work surfaces: panels, cards, modals, graph nodes.",
    "color-signal": "Interactive, selected or live: links, focus, selection. Never decoration.",
    "color-signal-soft": "Selected row or tab ground, ghost-button hover.",
    "color-mark": "Where the user is in the navigation, nothing else.",
    "color-ok": "Normal state (round mark).",
    "color-idle": "Inactive state (round mark).",
    "color-warn": "Alert state (diamond mark).",
    "color-warn-text": "Alert text on surface.",
    "color-alarm": "Alarm state (triangle mark), destructive actions.",
    "color-white": "Plain white; becomes the dark surface in dark mode.",
}

FAMILY_USAGE = "Node family tone: colours only the icon tile of a graph node, never its state (D1111)."


def css_vars(block: str) -> dict:
    return dict(re.findall(r"--([a-z0-9-]+):\s*([^;]+);", block))


def block_of(css: str, opener: str) -> str:
    start = css.index(opener)
    return css[start:css.index("\n}", start)]


def value(raw: str):
    raw = raw.split("/*")[0].strip()
    ref = re.fullmatch(r"var\(--([a-z0-9-]+)\)", raw)
    if ref:
        return "{" + ref.group(1) + "}"
    if re.fullmatch(r"#[0-9a-fA-F]{3,8}|oklch\([0-9.% ]+\)", raw):
        return raw.lower()
    return None


def colors(tailwind: str, dark: str) -> list:
    light = css_vars(block_of(tailwind, "@theme {"))
    night = css_vars(block_of(dark, ':root[data-theme="dark"]'))
    tokens = []
    for name, raw in light.items():
        short = name.removeprefix("color-")
        if not name.startswith("color-") or not short.startswith(PREFIXES):
            continue
        entry = {"light": value(raw)}
        if name in night and value(night[name]):
            entry["dark"] = value(night[name])
        usage = USAGE.get(name) or (FAMILY_USAGE if short.startswith("family-") else
                                    "Steel gray scale (Tailwind gray-* retuned)." if short.startswith("gray-") else
                                    "Signal cyan scale (blue-* is refused)." if short.startswith("signal-") else "")
        tokens.append({"name": name, "value": entry, "usage": usage})
    # `white` lives in Tailwind's palette, only its dark override is ours.
    if "color-white" in night:
        tokens.append({"name": "color-white", "value": {"light": "#ffffff", "dark": value(night["color-white"])},
                       "usage": USAGE["color-white"]})
    return tokens


def fonts(fonts_css: str) -> list:
    out = []
    for face in re.findall(r"@font-face\s*\{([^}]*)\}", fonts_css):
        family = re.search(r'font-family:\s*"([^"]+)"', face).group(1)
        weight = re.search(r"font-weight:\s*(\d+)", face).group(1)
        data = re.search(r"url\(data:font/woff2;base64,([A-Za-z0-9+/=]+)\)", face).group(1)
        file = f"{family.replace(' ', '')}-{weight}.woff2"
        out.append(({"family": family, "file": f"fonts/{file}", "weight": weight, "style": "normal"},
                    base64.b64decode(data)))
    return out


# Tailwind v4 text scale (size px, line height px): the only sizes allowed by design_guard.
TYPE_SCALE = [("text-xs", 12, 16, "Help, badges, captions."), ("text-sm", 14, 20, "Body of the app: tables, forms, buttons."),
              ("text-base", 16, 24, "Reading text."), ("text-lg", 18, 28, "Panel titles."),
              ("text-xl", 20, 28, "Modal titles."), ("text-2xl", 24, 32, "Page title on phone."),
              ("text-3xl", 30, 36, "Page title.")]


def tokens_json(tailwind: str, dark: str, faces: list) -> dict:
    return {
        "name": "PneX",
        "version": 1,
        "meta": {"source": "code", "paths": {"tokens": ["crates/pnex-frontend/style/tailwind.css",
                                                         "crates/pnex-frontend/style/dark.css"],
                                              "fonts": ["crates/pnex-frontend/style/fonts.css"],
                                              "docs": ["docs/architecture/design-system.md"]}},
        "color": {"themes": [{"id": "light", "name": "Light"}, {"id": "dark", "name": "Dark"}],
                  "tokens": colors(tailwind, dark)},
        "type": {
            "fonts": [f for f, _ in faces],
            "families": {"sans": '"IBM Plex Sans", ui-sans-serif, system-ui, sans-serif',
                         "mono": '"IBM Plex Mono", ui-monospace, Menlo, Consolas, monospace'},
            "groups": [
                {"name": "Text", "family": "sans", "styles": [
                    {"name": n, "fontSize": f"{s}px", "lineHeight": f"{lh}px", "fontWeight": 400, "usage": u}
                    for n, s, lh, u in TYPE_SCALE]},
                {"name": "Code", "family": "mono", "styles": [
                    {"name": "mono-xs", "fontSize": "12px", "lineHeight": "16px", "fontWeight": 400,
                     "usage": "Code, keys and identifiers only (node kind, #id)."},
                    {"name": "mono-sm", "fontSize": "14px", "lineHeight": "20px", "fontWeight": 400,
                     "usage": "Code editors, values."}]},
            ],
        },
        "radius": {"tokens": [
            {"name": "radius-md", "value": "6px", "usage": "Controls: buttons, fields, graph nodes (rounded-md)."},
            {"name": "radius-lg", "value": "8px", "usage": "Surfaces: panels and modals (rounded-lg)."},
            {"name": "radius-full", "value": "9999px", "usage": "State dots and the floating + only."}]},
        "spacing": {"tokens": [
            {"name": "space-1", "value": "4px", "usage": "Icon to text gap."},
            {"name": "space-2", "value": "8px", "usage": "Inside a row, link elbow radius."},
            {"name": "space-3", "value": "12px", "usage": "Compact button padding, table cell."},
            {"name": "space-4", "value": "16px", "usage": "Button padding, graph dot grid."},
            {"name": "space-6", "value": "24px", "usage": "Section gap."}]},
    }


def main() -> int:
    style = FRONT / "style"
    tailwind = (style / "tailwind.css").read_text()
    dark = (style / "dark.css").read_text()
    faces = fonts((style / "fonts.css").read_text())
    files = {OUT / "tokens.json": (json.dumps(tokens_json(tailwind, dark, faces), indent=2, ensure_ascii=False) + "\n").encode()}
    for face, data in faces:
        files[OUT / face["file"]] = data
    files[OUT / "fonts-OFL.txt"] = (style / "fonts-OFL.txt").read_bytes()
    for logo in ("logo.png", "logo-light.png", "logo-mark.png"):
        files[OUT / "assets" / "Logos" / logo] = (FRONT / "assets" / logo).read_bytes()

    stale = [p for p, data in files.items() if not p.exists() or p.read_bytes() != data]
    if "--check" in sys.argv:
        for p in stale:
            print(f"stale: {p.relative_to(HERE)}")
        return 1 if stale else 0
    for p in stale:
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(files[p])
    print(f"{len(stale)} file(s) written under {OUT.relative_to(FRONT.parent.parent)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
