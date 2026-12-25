"""Draws Fenestra's colour icons and wallpapers. All of it is original art.

Run from the repo root:  python3 tools/make_art.py
Needs: pip install cairosvg pillow numpy
"""
import os
import sys

import cairosvg
import numpy as np
from PIL import Image, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ICONS = os.path.join(ROOT, "crates/fenestra-app/assets/icons")
WALLS = os.path.join(ROOT, "crates/fenestra-app/assets/wallpapers")
os.makedirs(ICONS, exist_ok=True)
os.makedirs(WALLS, exist_ok=True)


def grad(gid, a, b, x1=0, y1=0, x2=0, y2=1):
    return f'<linearGradient id="{gid}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"><stop offset="0" stop-color="{a}"/><stop offset="1" stop-color="{b}"/></linearGradient>'


def page(body, defs="", paper="#ffffff", edge="#c9ccd3"):
    """A sheet with a folded corner, for file icons."""
    return f'''{defs}
<path d="M14 4h24l14 14v40a3 3 0 0 1-3 3H14a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3z" fill="{paper}" stroke="{edge}" stroke-width="1.5"/>
<path d="M38 4v11a3 3 0 0 0 3 3h11" fill="#e9ebef" stroke="{edge}" stroke-width="1.5" stroke-linejoin="round"/>
{body}'''


FOLDER = (
    grad("fb", "#e3a33a", "#d18c22")
    + grad("ff", "#ffd978", "#f4b43f")
)
FOLDER_BODY = '''<path d="M6 14a4 4 0 0 1 4-4h14l5 5h25a4 4 0 0 1 4 4v4H6z" fill="url(#fb)"/>
<rect x="6" y="20" width="52" height="36" rx="4" fill="url(#ff)"/>
<rect x="6" y="20" width="52" height="3" rx="1.5" fill="#fff2c4" opacity=".7"/>'''

ICON_SVG = {
    # Start button: two offset panes, the Fenestra mark.
    "logo": f'''<defs>{grad("lb", "#8fd8ff", "#46a8f5")}{grad("lf", "#2a93f5", "#0b4fbf", 0, 0, 1, 1)}</defs>
<rect x="6" y="6" width="36" height="36" rx="8" fill="url(#lb)"/>
<rect x="20" y="20" width="38" height="38" rx="8" fill="url(#lf)"/>
<rect x="26" y="27" width="26" height="4" rx="2" fill="#ffffff" opacity=".85"/>''',
    "explorer": f'''<defs>{FOLDER}{grad("es", "#3c4a5c", "#222b36")}</defs>{FOLDER_BODY}
<rect x="22" y="31" width="20" height="16" rx="3" fill="url(#es)"/>
<circle cx="27" cy="36" r="1.6" fill="#4ade80"/><rect x="31" y="35" width="8" height="2" rx="1" fill="#9fb3c8"/>
<circle cx="27" cy="42" r="1.6" fill="#4ade80"/><rect x="31" y="41" width="8" height="2" rx="1" fill="#9fb3c8"/>''',
    "folder": f'<defs>{FOLDER}</defs>{FOLDER_BODY}',
    "terminal": f'''<defs>{grad("tb", "#3a3d45", "#17181c")}</defs>
<rect x="5" y="8" width="54" height="48" rx="7" fill="url(#tb)"/>
<rect x="5" y="8" width="54" height="10" rx="7" fill="#4a4e58"/><rect x="5" y="14" width="54" height="4" fill="#4a4e58"/>
<circle cx="12" cy="13" r="2" fill="#ff6b6b"/><circle cx="18" cy="13" r="2" fill="#ffc861"/><circle cx="24" cy="13" r="2" fill="#4ade80"/>
<path d="M15 28l9 7-9 7" fill="none" stroke="#7ee3a5" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"/>
<rect x="28" y="40" width="16" height="3.5" rx="1.75" fill="#e8eaf0"/>''',
    "taskmgr": f'''<defs>{grad("mb", "#2ad4b6", "#0d8f8a", 0, 0, 1, 1)}</defs>
<rect x="5" y="5" width="54" height="54" rx="12" fill="url(#mb)"/>
<path d="M14 42a18 18 0 0 1 36 0" fill="none" stroke="#ffffff" stroke-opacity=".35" stroke-width="5" stroke-linecap="round"/>
<path d="M14 42a18 18 0 0 1 26-16" fill="none" stroke="#ffffff" stroke-width="5" stroke-linecap="round"/>
<path d="M32 42l9-11" stroke="#ffe27a" stroke-width="3.5" stroke-linecap="round"/><circle cx="32" cy="42" r="4" fill="#ffffff"/>''',
    "settings": f'''<defs>{grad("sb", "#9a8cff", "#5a45d6", 0, 0, 1, 1)}</defs>
<g transform="translate(32 32)">
<path fill="url(#sb)" d="{" ".join(
        f"M{x1:.2f} {y1:.2f}L{x2:.2f} {y2:.2f}L{x3:.2f} {y3:.2f}L{x4:.2f} {y4:.2f}Z"
        for (x1, y1, x2, y2, x3, y3, x4, y4) in [
            (
                22 * np.cos(a - 0.22), 22 * np.sin(a - 0.22),
                28 * np.cos(a - 0.16), 28 * np.sin(a - 0.16),
                28 * np.cos(a + 0.16), 28 * np.sin(a + 0.16),
                22 * np.cos(a + 0.22), 22 * np.sin(a + 0.22),
            )
            for a in [i * np.pi / 4 for i in range(8)]
        ]
    )}"/>
<circle r="22" fill="url(#sb)"/><circle r="9" fill="#ffffff"/><circle r="9" fill="none" stroke="#3b2bb0" stroke-opacity=".25" stroke-width="2"/></g>''',
    "notepad": f'''<defs>{grad("nb", "#5ab4ff", "#1f78e0")}</defs>
<rect x="10" y="6" width="40" height="52" rx="5" fill="#ffffff" stroke="#c5cbd6" stroke-width="1.5"/>
<path d="M10 11a5 5 0 0 1 5-5h30a5 5 0 0 1 5 5v7H10z" fill="url(#nb)"/>
<rect x="16" y="26" width="26" height="3" rx="1.5" fill="#9aa6b8"/><rect x="16" y="33" width="26" height="3" rx="1.5" fill="#9aa6b8"/>
<rect x="16" y="40" width="16" height="3" rx="1.5" fill="#9aa6b8"/>
<g transform="rotate(40 46 42)"><rect x="42" y="22" width="8" height="30" rx="2" fill="#ff9d3d"/><rect x="42" y="22" width="8" height="5" rx="2" fill="#f26b5b"/><path d="M42 52h8l-4 7z" fill="#f6d7a7"/><path d="M45 57h2l-1 2z" fill="#333"/></g>''',
    "photos": f'''<defs>{grad("pb", "#ffb26b", "#ff5f8f", 0, 0, 1, 1)}</defs>
<rect x="5" y="9" width="54" height="46" rx="8" fill="url(#pb)"/>
<circle cx="44" cy="22" r="5" fill="#fff4c2"/>
<path d="M5 47l15-17 11 12 7-7 21 18v2a8 8 0 0 1-8 8H13a8 8 0 0 1-8-8z" fill="#ffffff" opacity=".9"/>''',
    "server": f'''<defs>{grad("rb", "#5b6b80", "#2c3644")}</defs>
<rect x="8" y="10" width="48" height="19" rx="4" fill="url(#rb)"/><rect x="8" y="34" width="48" height="19" rx="4" fill="url(#rb)"/>
<circle cx="16" cy="19.5" r="2.5" fill="#4ade80"/><circle cx="16" cy="43.5" r="2.5" fill="#4ade80"/>
<rect x="24" y="18" width="24" height="3" rx="1.5" fill="#a9b8cc"/><rect x="24" y="42" width="24" height="3" rx="1.5" fill="#a9b8cc"/>''',
    "drive": f'''<defs>{grad("db", "#e6eaf0", "#b9c2cf")}</defs>
<rect x="6" y="20" width="52" height="24" rx="5" fill="url(#db)" stroke="#8d98a8" stroke-width="1.5"/>
<rect x="12" y="35" width="30" height="3" rx="1.5" fill="#7c8797"/><circle cx="50" cy="36.5" r="2.5" fill="#22c55e"/>''',
    "home": f'''<defs>{grad("hb", "#6cc3ff", "#2d7fe6")}{grad("hr", "#ff8a65", "#e2563a")}</defs>
<path d="M12 30L32 13l20 17v22a4 4 0 0 1-4 4H16a4 4 0 0 1-4-4z" fill="url(#hb)"/>
<path d="M7 31L32 9l25 22" fill="none" stroke="url(#hr)" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"/>
<rect x="26" y="38" width="12" height="18" rx="2" fill="#ffffff" opacity=".9"/>''',
    "user": f'''<defs>{grad("ub", "#c7ccd6", "#8f97a6")}</defs>
<circle cx="32" cy="32" r="28" fill="url(#ub)"/><circle cx="32" cy="25" r="10" fill="#ffffff"/>
<path d="M14 50a18 14 0 0 1 36 0" fill="#ffffff"/>''',
    "packages": f'''<defs>{grad("kb", "#e7b977", "#c98a3a")}</defs>
<path d="M32 6l24 12v28L32 58 8 46V18z" fill="url(#kb)"/><path d="M8 18l24 12 24-12" fill="none" stroke="#9a6524" stroke-width="2"/>
<path d="M32 30v28" stroke="#9a6524" stroke-width="2"/><path d="M20 12l24 12v8" fill="none" stroke="#fff3df" stroke-width="3"/>''',
    "update": f'''<defs>{grad("ab", "#4fc3ff", "#1665d8", 0, 0, 1, 1)}</defs>
<circle cx="32" cy="32" r="27" fill="url(#ab)"/>
<path d="M44 26a13 13 0 0 0-23-4M20 38a13 13 0 0 0 23 4" fill="none" stroke="#fff" stroke-width="4" stroke-linecap="round"/>
<path d="M18 15v8h8M46 49v-8h-8" fill="none" stroke="#fff" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>''',
    "network": f'''<defs>{grad("wb", "#5ee0c4", "#1b8bd6", 0, 0, 1, 1)}</defs>
<circle cx="32" cy="32" r="27" fill="url(#wb)"/>
<circle cx="32" cy="32" r="16" fill="none" stroke="#fff" stroke-width="3"/><path d="M16 32h32M32 16c6 5 6 27 0 32M32 16c-6 5-6 27 0 32" fill="none" stroke="#fff" stroke-width="3"/>''',
    "accounts": f'''<defs>{grad("cb", "#ffb36b", "#ef6c3b", 0, 0, 1, 1)}</defs>
<circle cx="32" cy="32" r="27" fill="url(#cb)"/><circle cx="32" cy="26" r="8" fill="#fff"/><path d="M18 46a14 11 0 0 1 28 0" fill="#fff"/>''',
    "time": f'''<defs>{grad("ib", "#7bd389", "#2f9e57", 0, 0, 1, 1)}</defs>
<circle cx="32" cy="32" r="27" fill="url(#ib)"/><circle cx="32" cy="32" r="17" fill="#fff"/>
<path d="M32 21v11l8 5" fill="none" stroke="#2f9e57" stroke-width="3.5" stroke-linecap="round"/>''',
    "personalize": f'''<defs>{grad("zb", "#ff7ab6", "#b84dff", 0, 0, 1, 1)}</defs>
<circle cx="32" cy="32" r="27" fill="url(#zb)"/><path d="M32 14a18 18 0 1 0 0 36c2 0 3-1.5 3-3 0-2.5-2-3-2-5 0-2 1.5-3 3.5-3H42a8 8 0 0 0 8-8C50 22 42 14 32 14z" fill="#fff"/>
<circle cx="24" cy="30" r="2.5" fill="#ff7ab6"/><circle cx="28" cy="22" r="2.5" fill="#ffb84d"/><circle cx="37" cy="22" r="2.5" fill="#4fc3ff"/>''',
    "system": f'''<defs>{grad("yb", "#6fb7ff", "#2a66d9", 0, 0, 1, 1)}</defs>
<rect x="6" y="12" width="52" height="32" rx="4" fill="url(#yb)"/><rect x="10" y="16" width="44" height="24" rx="2" fill="#dff0ff"/>
<rect x="24" y="44" width="16" height="6" fill="#8aa0b8"/><rect x="18" y="50" width="28" height="4" rx="2" fill="#a9bacb"/>''',
    "run": f'''<defs>{grad("xb", "#ffd24d", "#f59e0b", 0, 0, 1, 1)}</defs>
<rect x="5" y="5" width="54" height="54" rx="12" fill="url(#xb)"/><path d="M24 18l20 14-20 14z" fill="#fff"/>''',
    # Web apps: a browser window with a globe on it.
    "web": f'''<defs>{grad("gw", "#58c4ff", "#2563eb", 0, 0, 1, 1)}{grad("gt", "#eef4ff", "#d3e0f7")}</defs>
<rect x="5" y="9" width="54" height="46" rx="7" fill="url(#gw)"/><rect x="5" y="9" width="54" height="11" rx="7" fill="#1d4fc4"/>
<circle cx="12" cy="14.5" r="2" fill="#ff8a7a"/><circle cx="18" cy="14.5" r="2" fill="#ffd26b"/><circle cx="24" cy="14.5" r="2" fill="#7be08f"/>
<circle cx="32" cy="37" r="13" fill="url(#gt)"/><path d="M19 37h26M32 24c5 4 5 22 0 26M32 24c-5 4-5 22 0 26" fill="none" stroke="#2563eb" stroke-width="2.4"/>''',
    # Admin panel: a dashboard with a gauge.
    "panel": f'''<defs>{grad("pw", "#a78bfa", "#6d28d9", 0, 0, 1, 1)}</defs>
<rect x="5" y="8" width="54" height="48" rx="7" fill="url(#pw)"/>
<path d="M17 42a15 15 0 0 1 30 0" fill="none" stroke="#ede9fe" stroke-width="5" stroke-linecap="round"/>
<path d="M32 42l8-10" stroke="#fff" stroke-width="3.5" stroke-linecap="round"/><circle cx="32" cy="42" r="3.5" fill="#fff"/>
<rect x="13" y="48" width="38" height="3" rx="1.5" fill="#c4b5fd"/>''',
    # Event Viewer: a log page with a warning badge.
    "events": f'''<defs>{grad("ev", "#f8fafc", "#dbe3ee")}{grad("eb", "#ffcf4d", "#f08a1c")}</defs>
<rect x="9" y="6" width="38" height="50" rx="5" fill="url(#ev)" stroke="#9aa8bb" stroke-width="1.5"/>
<rect x="15" y="15" width="6" height="3.2" rx="1.6" fill="#ef4444"/><rect x="24" y="15" width="17" height="3.2" rx="1.6" fill="#8f9bb0"/>
<rect x="15" y="23" width="6" height="3.2" rx="1.6" fill="#f59e0b"/><rect x="24" y="23" width="17" height="3.2" rx="1.6" fill="#8f9bb0"/>
<rect x="15" y="31" width="6" height="3.2" rx="1.6" fill="#3b82f6"/><rect x="24" y="31" width="13" height="3.2" rx="1.6" fill="#8f9bb0"/>
<path d="M44 33l13 23H31z" fill="url(#eb)" stroke="#c46a0c" stroke-width="1.2" stroke-linejoin="round"/>
<rect x="42.7" y="40" width="2.6" height="8" rx="1.3" fill="#fff"/><circle cx="44" cy="51.5" r="1.6" fill="#fff"/>''',
    # Task Scheduler: a calendar page with a clock.
    "scheduler": f'''<defs>{grad("sc", "#5aa9ff", "#2563eb", 0, 0, 1, 1)}{grad("sk", "#ffffff", "#e3ecf9")}</defs>
<rect x="6" y="10" width="44" height="42" rx="6" fill="#ffffff" stroke="#9aa8bb" stroke-width="1.5"/>
<rect x="6" y="10" width="44" height="12" rx="6" fill="url(#sc)"/><rect x="6" y="16" width="44" height="6" fill="url(#sc)"/>
<rect x="15" y="6" width="4" height="9" rx="2" fill="#4b5d76"/><rect x="37" y="6" width="4" height="9" rx="2" fill="#4b5d76"/>''' + "".join(f'<rect x="{12 + c * 9}" y="{27 + r * 8}" width="5" height="4" rx="1" fill="#b8c6da"/>' for r in range(3) for c in range(4)) + '''
<circle cx="46" cy="46" r="13" fill="url(#sk)" stroke="#2563eb" stroke-width="2.5"/>
<path d="M46 39v8l5 3" fill="none" stroke="#2563eb" stroke-width="2.6" stroke-linecap="round"/>''',
    # Containers: a stack of shipping containers.
    "containers": f'''<defs>{grad("ca", "#38bdf8", "#0369a1")}{grad("cb2", "#34d399", "#047857")}{grad("cc", "#fbbf24", "#b45309")}</defs>
<rect x="8" y="38" width="48" height="16" rx="2.5" fill="url(#ca)"/>
<rect x="14" y="21" width="36" height="16" rx="2.5" fill="url(#cb2)"/>
<rect x="20" y="6" width="24" height="14" rx="2.5" fill="url(#cc)"/>''' + "".join(f'<rect x="{12 + i * 7}" y="41" width="2.2" height="10" rx="1.1" fill="#e0f2fe" opacity=".85"/>' for i in range(6)) + "".join(f'<rect x="{18 + i * 7}" y="24" width="2.2" height="10" rx="1.1" fill="#d1fae5" opacity=".85"/>' for i in range(4)) + "".join(f'<rect x="{24 + i * 6}" y="9" width="2.2" height="8" rx="1.1" fill="#fef3c7" opacity=".9"/>' for i in range(3)),
    # Disk Cleanup: a drive with a broom sweeping sparkles.
    "cleanup": f'''<defs>{grad("dk", "#e2e8f0", "#94a3b8")}{grad("br", "#fcd34d", "#d97706")}</defs>
<rect x="6" y="30" width="44" height="20" rx="4" fill="url(#dk)" stroke="#64748b" stroke-width="1.5"/>
<circle cx="42" cy="40" r="2.6" fill="#22c55e"/><rect x="12" y="38" width="20" height="4" rx="2" fill="#64748b"/>
<path d="M54 6L38 30" stroke="#92400e" stroke-width="3.5" stroke-linecap="round"/>
<path d="M34 26l10 6-4 9-12-6z" fill="url(#br)" stroke="#b45309" stroke-width="1.2" stroke-linejoin="round"/>
<path d="M14 14l1.6 4 4 1.6-4 1.6-1.6 4-1.6-4-4-1.6 4-1.6z" fill="#38bdf8"/><path d="M26 6l1 2.6 2.6 1-2.6 1-1 2.6-1-2.6-2.6-1 2.6-1z" fill="#a78bfa"/>''',
    # File list icons.
    # Recycle bin: a ribbed bin, with papers in it when full.
    "recycle-empty": f'''<defs>{grad("re", "#dfe7f2", "#a9b8cc")}{grad("rl", "#f2f6fb", "#c6d2e2")}</defs>
<path d="M14 20h36l-3.5 34a4 4 0 0 1-4 3.6H21.5a4 4 0 0 1-4-3.6z" fill="url(#re)" stroke="#8798b0" stroke-width="1.5"/>
<rect x="11" y="14" width="42" height="8" rx="3" fill="url(#rl)" stroke="#8798b0" stroke-width="1.5"/>
<path d="M25 27l1 24M32 27v24M39 27l-1 24" stroke="#8798b0" stroke-width="2" stroke-linecap="round" opacity=".7"/>''',
    "recycle-full": f'''<defs>{grad("rf", "#dfe7f2", "#a9b8cc")}{grad("rg", "#f2f6fb", "#c6d2e2")}</defs>
<path d="M18 18l12-10 6 9z" fill="#ffffff" stroke="#b9c2cf" stroke-width="1.2"/>
<path d="M30 16l14-6 2 10z" fill="#fff4c2" stroke="#e3c46f" stroke-width="1.2"/>
<path d="M22 19l4-9 10 3-2 7z" fill="#cfe6ff" stroke="#7aaee8" stroke-width="1.2"/>
<path d="M14 20h36l-3.5 34a4 4 0 0 1-4 3.6H21.5a4 4 0 0 1-4-3.6z" fill="url(#rf)" stroke="#8798b0" stroke-width="1.5"/>
<rect x="11" y="18" width="42" height="7" rx="3" fill="url(#rg)" stroke="#8798b0" stroke-width="1.5"/>
<path d="M25 30l1 21M32 30v21M39 30l-1 21" stroke="#8798b0" stroke-width="2" stroke-linecap="round" opacity=".7"/>''',
    # A folder with a zipper: a zip or other archive, browsable like a folder.
    "file-zip": f'''<defs>{FOLDER}</defs>{FOLDER_BODY}
<rect x="29" y="20" width="6" height="36" fill="#c98a3a"/>''' + "".join(f'<rect x="{29 if i % 2 else 32}" y="{22 + i * 4.4:.1f}" width="3" height="2.6" fill="#fff2c4"/>' for i in range(6)) + '<rect x="27" y="47" width="10" height="9" rx="2" fill="#9a6524"/><rect x="30" y="50" width="4" height="3" rx="1" fill="#f3d19c"/>',
    # Store: a shopping bag with a box on it.
    "store": f'''<defs>{grad("sg", "#5aa9ff", "#2f62e8", 0, 0, 1, 1)}</defs>
<path d="M22 18a10 10 0 0 1 20 0" fill="none" stroke="#2f62e8" stroke-width="4" stroke-linecap="round"/>
<path d="M10 18h44l-3 36a5 5 0 0 1-5 4.6H18a5 5 0 0 1-5-4.6z" fill="url(#sg)"/>
<path d="M32 27l11 5v12l-11 5-11-5V32z" fill="#ffffff" opacity=".95"/>
<path d="M21 32l11 5 11-5M32 37v12" fill="none" stroke="#2f62e8" stroke-width="1.6" stroke-linejoin="round"/>''',
    # Claude app: a warm chat bubble with a four-point spark.
    "claude": f'''<defs>{grad("cg", "#f0a37f", "#d4683f", 0, 0, 1, 1)}</defs>
<path d="M8 14a8 8 0 0 1 8-8h32a8 8 0 0 1 8 8v24a8 8 0 0 1-8 8H28l-11 10v-10h-1a8 8 0 0 1-8-8z" fill="url(#cg)"/>
<path d="M32 13c1.3 6.6 3.4 8.7 10 10-6.6 1.3-8.7 3.4-10 10-1.3-6.6-3.4-8.7-10-10 6.6-1.3 8.7-3.4 10-10z" fill="#fff8f2"/>''',
    # Assistant: glowing rings around a bright core, a heads-up display feel.
    "assistant": f'''<defs><radialGradient id="ag" cx=".5" cy=".5" r=".5"><stop offset="0" stop-color="#e9fdff"/><stop offset=".35" stop-color="#5ff1ff"/><stop offset="1" stop-color="#0a6d8c"/></radialGradient>{grad("ab2", "#122334", "#05090f", 0, 0, 1, 1)}</defs>
<circle cx="32" cy="32" r="28" fill="url(#ab2)"/>
<circle cx="32" cy="32" r="22" fill="none" stroke="#38d9f5" stroke-width="2" stroke-dasharray="10 4" opacity=".9"/>
<circle cx="32" cy="32" r="16" fill="none" stroke="#7ff3ff" stroke-width="3" stroke-dasharray="20 5"/>
<circle cx="32" cy="32" r="9" fill="url(#ag)"/>''',
    "file": page(""),
    "file-text": page('<rect x="18" y="26" width="26" height="3" rx="1.5" fill="#8f9bb0"/><rect x="18" y="33" width="26" height="3" rx="1.5" fill="#8f9bb0"/><rect x="18" y="40" width="26" height="3" rx="1.5" fill="#8f9bb0"/><rect x="18" y="47" width="16" height="3" rx="1.5" fill="#8f9bb0"/>'),
    "file-code": page('<path d="M25 30l-7 7 7 7M37 30l7 7-7 7" fill="none" stroke="#7c4dff" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round"/><path d="M33 27l-4 20" stroke="#b39dff" stroke-width="3" stroke-linecap="round"/>'),
    "file-image": page('<rect x="17" y="27" width="28" height="22" rx="3" fill="#ffb26b"/><circle cx="38" cy="33" r="3" fill="#fff4c2"/><path d="M17 45l8-8 6 6 4-4 10 9v1a3 3 0 0 1-3 3H20a3 3 0 0 1-3-3z" fill="#fff"/>'),
    "file-archive": page('<rect x="27" y="4" width="8" height="40" fill="#c98a3a"/>' + "".join(f'<rect x="{27 if i % 2 else 31}" y="{8 + i * 5}" width="4" height="3" fill="#f3d19c"/>' for i in range(7)) + '<rect x="25" y="42" width="12" height="10" rx="2" fill="#9a6524"/>'),
    "file-config": page('<circle cx="31" cy="38" r="9" fill="none" stroke="#64748b" stroke-width="4"/><circle cx="31" cy="38" r="3" fill="#64748b"/>' + "".join(f'<rect x="29" y="24" width="4" height="6" rx="1" fill="#64748b" transform="rotate({a} 31 38)"/>' for a in range(0, 360, 45))),
    "file-script": page('<rect x="16" y="26" width="30" height="24" rx="3" fill="#1f2430"/><path d="M21 33l5 4-5 4" fill="none" stroke="#7ee3a5" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"/><rect x="29" y="40" width="10" height="2.5" rx="1.2" fill="#e8eaf0"/>'),
    "file-log": page('<rect x="18" y="26" width="6" height="3" rx="1.5" fill="#f59e0b"/><rect x="27" y="26" width="17" height="3" rx="1.5" fill="#8f9bb0"/><rect x="18" y="33" width="6" height="3" rx="1.5" fill="#ef4444"/><rect x="27" y="33" width="17" height="3" rx="1.5" fill="#8f9bb0"/><rect x="18" y="40" width="6" height="3" rx="1.5" fill="#22c55e"/><rect x="27" y="40" width="17" height="3" rx="1.5" fill="#8f9bb0"/>'),
    "file-link": page('<path d="M26 40a6 6 0 0 0 8.5 0l4-4a6 6 0 0 0-8.5-8.5l-1.5 1.5M36 30a6 6 0 0 0-8.5 0l-4 4a6 6 0 0 0 8.5 8.5l1.5-1.5" fill="none" stroke="#2d7fe6" stroke-width="3" stroke-linecap="round"/>'),
}


def render_icons():
    for name, body in ICON_SVG.items():
        svg = f'<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">{body}</svg>'
        cairosvg.svg2png(bytestring=svg.encode(), write_to=os.path.join(ICONS, f"{name}.png"), output_width=96, output_height=96)
        with open(os.path.join(ICONS, f"{name}.svg"), "w") as f:
            f.write(svg)


def ribbons(w, h, base_top, base_bottom, colors, seed, glow=1.0):
    """Soft glowing ribbons over a vertical gradient."""
    rng = np.random.default_rng(seed)
    y = np.linspace(0, 1, h)[:, None]
    x = np.linspace(0, 1, w)[None, :]
    top = np.array(base_top, dtype=np.float32)
    bot = np.array(base_bottom, dtype=np.float32)
    img = top[None, None, :] * (1 - y[..., None]) + bot[None, None, :] * y[..., None]
    img = np.broadcast_to(img, (h, w, 3)).copy()
    for i, col in enumerate(colors):
        amp = rng.uniform(0.08, 0.16)
        freq = rng.uniform(0.7, 1.4)
        phase = rng.uniform(0, 6.28)
        center = 0.35 + 0.12 * i + rng.uniform(-0.04, 0.04)
        width = rng.uniform(0.05, 0.11)
        curve = center + amp * np.sin(2 * np.pi * freq * x + phase) + 0.08 * np.sin(5 * x + phase * 2)
        d = (y - curve) / width
        band = np.exp(-d * d) * glow
        edge = np.exp(-((y - curve - width * 0.6) / (width * 0.12)) ** 2) * 0.35 * glow
        a = np.clip(band * 0.75 + edge, 0, 1)[..., None]
        img = img * (1 - a) + np.array(col, dtype=np.float32)[None, None, :] * a
    # A soft light from the upper right.
    yy, xx = np.mgrid[0:h, 0:w]
    light = np.exp(-(((xx - w * 0.78) / (w * 0.35)) ** 2 + ((yy - h * 0.2) / (h * 0.45)) ** 2))
    img = img + light[..., None] * 28 * glow
    noise = rng.normal(0, 1.4, (h, w, 1))
    img = np.clip(img + noise, 0, 255).astype(np.uint8)
    im = Image.fromarray(img, "RGB").filter(ImageFilter.GaussianBlur(1.2))
    return im


def render_wallpapers():
    w, h = 2560, 1440
    walls = {
        "ribbons-dark": ribbons(w, h, (12, 18, 46), (30, 14, 58), [(48, 112, 255), (120, 80, 255), (40, 190, 255)], 7, 1.0),
        "ribbons-light": ribbons(w, h, (196, 222, 255), (232, 214, 255), [(120, 170, 255), (180, 150, 255), (110, 210, 255)], 11, 0.9),
        "dusk": ribbons(w, h, (40, 20, 60), (255, 140, 90), [(255, 120, 120), (255, 190, 120), (200, 90, 200)], 3, 0.9),
    }
    for name, im in walls.items():
        im.save(os.path.join(WALLS, f"{name}.jpg"), quality=86, optimize=True, progressive=True)
        im.resize((320, 180), Image.LANCZOS).save(os.path.join(WALLS, f"{name}-thumb.jpg"), quality=85)
    render_blurs()


def render_blurs():
    """Small, heavily blurred copies of each wallpaper. Start, the taskbar and
    the flyouts draw the part under them, for a frosted-glass look."""
    for name in ("ribbons-dark", "ribbons-light", "dusk"):
        im = Image.open(os.path.join(WALLS, f"{name}.jpg")).convert("RGB")
        small = im.resize((480, 270), Image.LANCZOS).filter(ImageFilter.GaussianBlur(18))
        small.save(os.path.join(WALLS, f"{name}-blur.jpg"), quality=88)


if __name__ == "__main__":
    render_icons()
    if "--blurs-only" in sys.argv:
        render_blurs()
    elif "--icons-only" not in sys.argv:
        render_wallpapers()
    print("done")
