"""Draws the animated diagrams in Fenestra's README. Run from the repo root:

    python3 tools/make_readme_art.py
"""
import base64
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "docs/media")
ICONS = os.path.join(ROOT, "crates/fenestra-app/assets/icons")
os.makedirs(OUT, exist_ok=True)

BG = "#16171d"
PANEL = "#202020"
CARD = "#2b2b2b"
STROKE = "#3a3a3a"
TEXT = "#ffffff"
MUTED = "#c5c5c5"
FAINT = "#8a8a8a"
ACCENT = "#60cdff"
GREEN = "#6ccb5f"
AMBER = "#ffb36b"
PURPLE = "#c8a6ff"
SANS = "'Segoe UI', ui-sans-serif, -apple-system, Helvetica, Arial, sans-serif"
MONO = "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace"


def icon(name, x, y, size, extra=""):
    with open(os.path.join(ICONS, f"{name}.png"), "rb") as f:
        data = base64.b64encode(f.read()).decode()
    return f'<image x="{x}" y="{y}" width="{size}" height="{size}" href="data:image/png;base64,{data}" {extra}/>'


def write(name, w, h, body):
    svg = f'''<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" font-family="{SANS}">
<rect width="{w}" height="{h}" rx="14" fill="{BG}"/>
{body}
</svg>'''
    with open(os.path.join(OUT, name), "w") as f:
        f.write(svg)


def fade(begin, dur="6s", hold=(0.1, 0.85)):
    return f'<animate attributeName="opacity" values="0;1;1;0" keyTimes="0;{hold[0]};{hold[1]};1" dur="{dur}" begin="{begin}" repeatCount="indefinite"/>'


def banner():
    w, h = 1280, 360
    apps = ["explorer", "terminal", "taskmgr", "settings", "notepad", "photos"]
    tb = "".join(
        f'<g opacity="0">{icon(a, 780 + i * 40, 300, 26)}<animate attributeName="opacity" values="0;1" dur="0.4s" begin="{0.2 + i * 0.15}s" fill="freeze"/></g>'
        for i, a in enumerate(apps)
    )
    body = f'''
<defs>
  <linearGradient id="wall" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#0d1430"/><stop offset="1" stop-color="#22103a"/></linearGradient>
  <linearGradient id="rib" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#3070ff"/><stop offset=".5" stop-color="#7a50ff"/><stop offset="1" stop-color="#28beff"/></linearGradient>
  <clipPath id="scr"><rect x="660" y="40" width="580" height="300" rx="10"/></clipPath>
</defs>
{icon("logo", 60, 70, 84)}
<text x="160" y="128" font-size="58" font-weight="700" fill="{TEXT}">Fenestra</text>
<text x="62" y="190" font-size="22" fill="{MUTED}">Your Ubuntu server, as a Windows 11-style desktop.</text>
<text x="62" y="222" font-size="17" fill="{FAINT}">Drawn on your computer with GPUI.</text>
<text x="62" y="244" font-size="17" fill="{FAINT}">The server only runs commands over SSH.</text>
<g font-size="14" fill="{TEXT}">
  <rect x="62" y="272" width="118" height="30" rx="15" fill="{CARD}" stroke="{STROKE}"/><text x="82" y="292">Rust + GPUI</text>
  <rect x="190" y="272" width="128" height="30" rx="15" fill="{CARD}" stroke="{STROKE}"/><text x="210" y="292">SSH + SFTP</text>
  <rect x="328" y="272" width="168" height="30" rx="15" fill="{CARD}" stroke="{STROKE}"/><text x="348" y="292">Nothing to install</text>
  <rect x="506" y="272" width="122" height="30" rx="15" fill="{CARD}" stroke="{STROKE}"/><text x="526" y="292">Mac · Win · Linux</text>
</g>
<g clip-path="url(#scr)">
  <rect x="660" y="40" width="580" height="300" fill="url(#wall)"/>
  <path d="M660 210 C 760 140, 860 280, 980 200 S 1160 150, 1240 220" stroke="url(#rib)" stroke-width="26" fill="none" opacity=".55">
    <animate attributeName="d" dur="8s" repeatCount="indefinite" values="M660 210 C 760 140, 860 280, 980 200 S 1160 150, 1240 220;M660 190 C 760 260, 880 150, 990 220 S 1150 260, 1240 180;M660 210 C 760 140, 860 280, 980 200 S 1160 150, 1240 220"/>
  </path>
  <path d="M660 250 C 780 300, 900 160, 1010 240 S 1180 290, 1240 250" stroke="#28beff" stroke-width="10" fill="none" opacity=".45"/>
  <g>
    <rect x="720" y="80" width="300" height="180" rx="8" fill="{PANEL}" stroke="{STROKE}"/>
    <rect x="720" y="80" width="300" height="26" rx="8" fill="#1c1c1c"/>
    {icon("explorer", 730, 86, 14)}<text x="750" y="98" font-size="11" fill="{MUTED}">projects</text>
    <text x="992" y="98" font-size="12" fill="{MUTED}">×</text>
    {"".join(f'{icon(n, 736, 118 + i * 24, 16)}<text x="760" y="131 " font-size="11" fill="{TEXT}" transform="translate(0 {i * 24})">{t}</text>' for i, (n, t) in enumerate([("folder", "api"), ("folder", "site"), ("file-config", "nginx.conf"), ("file-script", "deploy.sh"), ("file-log", "app.log")]))}
    <animateTransform attributeName="transform" type="translate" values="0 30;0 0" dur="0.6s" fill="freeze"/>
    <animate attributeName="opacity" values="0;1" dur="0.6s" fill="freeze"/>
  </g>
  <g opacity="0">
    <rect x="900" y="150" width="300" height="140" rx="8" fill="#16171d" stroke="{STROKE}"/>
    <rect x="900" y="150" width="300" height="26" rx="8" fill="#1c1c1c"/>
    {icon("terminal", 910, 156, 14)}<text x="930" y="168" font-size="11" fill="{MUTED}">dev@web-1</text>
    <text x="912" y="196" font-size="11" font-family="{MONO}" fill="{GREEN}">dev@web-1<tspan fill="{TEXT}">:~$ systemctl status nginx</tspan></text>
    <text x="912" y="214" font-size="11" font-family="{MONO}" fill="{GREEN}">● active (running)</text>
    <text x="912" y="232" font-size="11" font-family="{MONO}" fill="{GREEN}">dev@web-1<tspan fill="{TEXT}">:~$ </tspan><tspan fill="{TEXT}">▌<animate attributeName="opacity" values="1;0;1" dur="1s" repeatCount="indefinite"/></tspan></text>
    <animate attributeName="opacity" values="0;1" dur="0.5s" begin="1.2s" fill="freeze"/>
  </g>
  <rect x="660" y="294" width="580" height="46" fill="#1c1c1c" opacity=".9"/>
  {tb}
  <text x="1190" y="314" font-size="10" fill="{TEXT}" text-anchor="end">10:42 AM</text>
  <text x="1190" y="328" font-size="10" fill="{TEXT}" text-anchor="end">12/24/2026</text>
</g>
<rect x="660" y="40" width="580" height="300" rx="10" fill="none" stroke="{STROKE}"/>
'''
    write("banner.svg", w, h, body)


def how_it_works():
    w, h = 1280, 380
    box = lambda x, title, sub, ic: f'''
<rect x="{x}" y="90" width="330" height="200" rx="12" fill="{PANEL}" stroke="{STROKE}"/>
{icon(ic, x + 24, 114, 48)}
<text x="{x + 88}" y="136" font-size="20" font-weight="600" fill="{TEXT}">{title}</text>
<text x="{x + 88}" y="160" font-size="14" fill="{MUTED}">{sub}</text>'''
    msgs = [
        ("list /var/log", "12 files", 0.0),
        ("ps -eo …", "214 processes", 2.0),
        ("keys: ls⏎", "terminal output", 4.0),
    ]
    flow = ""
    for out, back, b in msgs:
        flow += f'''
<g opacity="0">
  <rect x="-60" y="-14" width="120" height="28" rx="14" fill="{ACCENT}"/><text x="0" y="5" font-size="12" font-weight="600" fill="#000" text-anchor="middle">{out}</text>
  <animateMotion path="M430 175 L850 175" dur="1s" begin="{b}s;{b + 6}s" fill="freeze"/>
  <animate attributeName="opacity" values="0;1;1;0" keyTimes="0;.1;.85;1" dur="1s" begin="{b}s;{b + 6}s"/>
</g>
<g opacity="0">
  <rect x="-66" y="-14" width="132" height="28" rx="14" fill="{GREEN}"/><text x="0" y="5" font-size="12" font-weight="600" fill="#000" text-anchor="middle">{back}</text>
  <animateMotion path="M850 225 L430 225" dur="1s" begin="{b + 1}s;{b + 7}s" fill="freeze"/>
  <animate attributeName="opacity" values="0;1;1;0" keyTimes="0;.1;.85;1" dur="1s" begin="{b + 1}s;{b + 7}s"/>
</g>'''
    body = f'''
<text x="40" y="52" font-size="24" font-weight="600" fill="{TEXT}">How it works</text>
<text x="40" y="78" font-size="15" fill="{MUTED}">Your computer draws every window. The server only answers small questions over one SSH connection.</text>
{box(40, "Fenestra", "on your Mac, PC or Linux", "logo")}
<g font-size="13" fill="{MUTED}">
  <text x="64" y="206">• Windows, taskbar, Start, menus</text>
  <text x="64" y="230">• Terminal screen and graphs</text>
  <text x="64" y="254">• All drawing: GPU, 60+ fps</text>
</g>
{box(910, "Your Ubuntu server", "nothing installed on it", "server")}
<g font-size="13" fill="{MUTED}">
  <text x="934" y="206">• Runs the commands it's asked</text>
  <text x="934" y="230">• Sends files over SFTP</text>
  <text x="934" y="254">• Hosts the shell for Terminal</text>
</g>
<line x1="380" y1="175" x2="900" y2="175" stroke="{STROKE}" stroke-width="2" stroke-dasharray="6 6"><animate attributeName="stroke-dashoffset" values="12;0" dur="0.6s" repeatCount="indefinite"/></line>
<line x1="380" y1="225" x2="900" y2="225" stroke="{STROKE}" stroke-width="2" stroke-dasharray="6 6"><animate attributeName="stroke-dashoffset" values="0;12" dur="0.6s" repeatCount="indefinite"/></line>
<rect x="540" y="300" width="200" height="34" rx="17" fill="{CARD}" stroke="{STROKE}"/>
<text x="640" y="322" font-size="13" fill="{TEXT}" text-anchor="middle">SSH, encrypted end to end</text>
{flow}
'''
    write("how-it-works.svg", w, h, body)


def sign_in():
    w, h = 1280, 300
    steps = [
        ("server", "Pick a server", "Saved servers sit bottom-left,\nlike accounts"),
        ("logo", "Check its key", "First time: you confirm the\nSHA256 fingerprint"),
        ("user", "Sign in", "SSH key (or password),\nkept in memory only"),
        ("explorer", "Your desktop", "Taskbar, Start, apps.\nThe server is yours"),
    ]
    parts = ""
    for i, (ic, title, sub) in enumerate(steps):
        x = 40 + i * 310
        lines = sub.split("\n")
        parts += f'''
<g>
  <rect x="{x}" y="90" width="280" height="170" rx="12" fill="{PANEL}" stroke="{STROKE}">
    <animate attributeName="stroke" values="{STROKE};{ACCENT};{ACCENT};{STROKE};{STROKE}" keyTimes="0;.05;.22;.27;1" dur="8s" begin="{i * 2}s" repeatCount="indefinite"/>
  </rect>
  <circle cx="{x + 30}" cy="120" r="14" fill="{CARD}" stroke="{STROKE}"/>
  <text x="{x + 30}" y="125" font-size="13" font-weight="700" fill="{ACCENT}" text-anchor="middle">{i + 1}</text>
  {icon(ic, x + 216, 104, 44)}
  <text x="{x + 22}" y="182" font-size="19" font-weight="600" fill="{TEXT}">{title}</text>
  <text x="{x + 22}" y="210" font-size="13" fill="{MUTED}">{lines[0]}</text>
  <text x="{x + 22}" y="230" font-size="13" fill="{MUTED}">{lines[1]}</text>
</g>'''
        if i < 3:
            parts += f'<path d="M{x + 284} 175 l14 0 m-5 -5 l5 5 l-5 5" stroke="{FAINT}" stroke-width="2" fill="none"/>'
    body = f'''
<text x="40" y="52" font-size="24" font-weight="600" fill="{TEXT}">Signing in</text>
<text x="40" y="76" font-size="15" fill="{MUTED}">Passwords and passphrases are never written to disk. A changed host key stops the connection.</text>
{parts}'''
    write("sign-in.svg", w, h, body)


def apps():
    w, h = 1280, 580
    items = [
        ("explorer", "File Explorer", "SFTP", "Browse, open, rename, copy, move, delete,\nupload by drag and drop, download"),
        ("terminal", "Terminal", "PTY shell", "A real login shell, 256 colours, copy on\nselect, scroll back, resize with the window"),
        ("taskmgr", "Task Manager", "ps · /proc · systemctl", "Processes with heat map, live CPU, memory,\ndisk and network graphs, services, users"),
        ("settings", "Settings", "df · ip · dpkg · apt", "About, storage, network, installed apps,\naccounts, time, Ubuntu updates, themes"),
        ("notepad", "Notepad", "SFTP read/write", "Edit config files in place, Ctrl+S saves\nstraight to the server"),
        ("photos", "Photos", "SFTP read", "Open pictures that live on the server"),
        ("store", "Store", "apt-cache · apt-get", "Find and install server software, with\nthe admin prompt when apt needs sudo"),
        ("claude", "Claude", "Anthropic API + SSH", "Chat about your server; Claude reads,\nruns and edits only after you Allow"),
        ("assistant", "Assistant", "claude -p over SSH", "Claude Code working on the server itself,\nasking you before each step"),
    ]
    parts = ""
    for i, (ic, name, how, what) in enumerate(items):
        col, row = i % 3, i // 3
        x, y = 40 + col * 405, 90 + row * 160
        lines = what.split("\n")
        parts += f'''
<g opacity="0">
  <rect x="{x}" y="{y}" width="385" height="140" rx="12" fill="{PANEL}" stroke="{STROKE}"/>
  {icon(ic, x + 20, y + 20, 44)}
  <text x="{x + 80}" y="{y + 42}" font-size="19" font-weight="600" fill="{TEXT}">{name}</text>
  <rect x="{x + 80}" y="{y + 52}" width="{len(how) * 7.4 + 20}" height="22" rx="11" fill="{CARD}"/>
  <text x="{x + 90}" y="{y + 67}" font-size="12" font-family="{MONO}" fill="{ACCENT}">{how}</text>
  <text x="{x + 20}" y="{y + 100}" font-size="13" fill="{MUTED}">{lines[0]}</text>
  <text x="{x + 20}" y="{y + 120}" font-size="13" fill="{MUTED}">{lines[1] if len(lines) > 1 else ""}</text>
  <animate attributeName="opacity" values="0;1" dur="0.5s" begin="{0.15 * i}s" fill="freeze"/>
</g>'''
    body = f'''
<text x="40" y="52" font-size="24" font-weight="600" fill="{TEXT}">The apps, and what each asks the server</text>
<text x="40" y="76" font-size="15" fill="{MUTED}">Everything you see is drawn locally; the label shows the only thing that travels.</text>
{parts}'''
    write("apps.svg", w, h, body)


def architecture():
    w, h = 1280, 360
    body = f'''
<text x="40" y="52" font-size="24" font-weight="600" fill="{TEXT}">Built to go to phones next</text>
<text x="40" y="76" font-size="15" fill="{MUTED}">The engine has no UI code, so a phone app can reuse it as is.</text>
<rect x="470" y="210" width="340" height="110" rx="12" fill="{PANEL}" stroke="{ACCENT}"/>
<text x="490" y="244" font-size="19" font-weight="600" fill="{TEXT}">fenestra-core</text>
<text x="490" y="270" font-size="13" fill="{MUTED}">SSH · SFTP · shells · host keys · parsers</text>
<text x="490" y="292" font-size="13" fill="{MUTED}">terminal state · saved servers (no secrets)</text>
<rect x="120" y="100" width="300" height="80" rx="12" fill="{PANEL}" stroke="{STROKE}"/>
{icon("logo", 136, 116, 44)}
<text x="194" y="136" font-size="18" font-weight="600" fill="{TEXT}">fenestra-app</text>
<text x="194" y="158" font-size="13" fill="{MUTED}">GPUI desktop: Mac, Windows, Linux</text>
<rect x="860" y="100" width="300" height="80" rx="12" fill="{PANEL}" stroke="{STROKE}" stroke-dasharray="6 5"/>
<text x="880" y="136" font-size="18" font-weight="600" fill="{FAINT}">Phone app (later)</text>
<text x="880" y="158" font-size="13" fill="{FAINT}">same core through UniFFI</text>
<path d="M270 180 C 270 230, 470 230, 470 255" stroke="{ACCENT}" stroke-width="2" fill="none" stroke-dasharray="6 6"><animate attributeName="stroke-dashoffset" values="12;0" dur="0.8s" repeatCount="indefinite"/></path>
<path d="M1010 180 C 1010 230, 810 230, 810 255" stroke="{FAINT}" stroke-width="2" fill="none" stroke-dasharray="6 6"><animate attributeName="stroke-dashoffset" values="12;0" dur="0.8s" repeatCount="indefinite"/></path>
'''
    write("architecture.svg", w, h, body)


def ai():
    w, h = 1280, 580
    def node(x, y, wd, title, sub, ic):
        return f'''
<rect x="{x}" y="{y}" width="{wd}" height="92" rx="12" fill="{PANEL}" stroke="{STROKE}"/>
{icon(ic, x + 18, y + 22, 48)}
<text x="{x + 80}" y="{y + 42}" font-size="18" font-weight="600" fill="{TEXT}">{title}</text>
<text x="{x + 80}" y="{y + 64}" font-size="13" fill="{MUTED}">{sub}</text>'''

    def pill(text, color, path, begin, period, dur=1.0, width=None):
        wd = width or len(text) * 7.2 + 26
        return f'''
<g opacity="0">
  <rect x="{-wd / 2}" y="-14" width="{wd}" height="28" rx="14" fill="{color}"/><text x="0" y="5" font-size="12" font-weight="600" fill="#000" text-anchor="middle">{text}</text>
  <animateMotion path="{path}" dur="{dur}s" begin="{begin}s;{begin + period}s;{begin + 2 * period}s;{begin + 3 * period}s" fill="freeze"/>
  <animate attributeName="opacity" values="0;1;1;0" keyTimes="0;.1;.85;1" dur="{dur}s" begin="{begin}s;{begin + period}s;{begin + 2 * period}s;{begin + 3 * period}s"/>
</g>'''

    def allow(x, y, begin, period):
        times = ";".join(f"{begin + k * period}s" for k in range(4))
        return f'''
<g opacity="0" transform="translate({x} {y})">
  <rect x="-92" y="-22" width="184" height="44" rx="8" fill="{CARD}" stroke="{ACCENT}"/>
  <text x="-78" y="5" font-size="13" fill="{TEXT}">Allow this?</text>
  <rect x="10" y="-13" width="72" height="26" rx="5" fill="{ACCENT}"/><text x="46" y="5" font-size="12" font-weight="600" fill="#000" text-anchor="middle">Allow</text>
  <animate attributeName="opacity" values="0;1;1;0" keyTimes="0;.1;.85;1" dur="1.6s" begin="{times}"/>
</g>'''

    period = 8
    line = lambda x1, y1, x2, y2: f'<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="{STROKE}" stroke-width="2" stroke-dasharray="6 6"><animate attributeName="stroke-dashoffset" values="12;0" dur="0.6s" repeatCount="indefinite"/></line>'
    body = f'''
<text x="40" y="52" font-size="24" font-weight="600" fill="{TEXT}">Two ways to hand work to Claude</text>
<text x="40" y="78" font-size="15" fill="{MUTED}">Both ask you before anything changes. Fenestra never writes your API key to the server.</text>

<text x="40" y="128" font-size="15" font-weight="600" fill="{ACCENT}">The Claude app</text>
<text x="190" y="128" font-size="13" fill="{FAINT}">Claude thinks in the Anthropic API; Fenestra runs its tools over SSH</text>
{node(40, 148, 300, "Anthropic API", "Claude Opus 5.6", "claude")}
{node(490, 148, 300, "Fenestra", "on your computer, holds your key", "logo")}
{node(940, 148, 300, "Your server", "runs only what you allow", "server")}
{line(340, 194, 490, 194)}
{line(790, 194, 940, 194)}
{pill("run df -h /", AMBER, "M360 180 L470 180", 0.0, period)}
{allow(640, 280, 1.0, period)}
{pill("df -h /", ACCENT, "M810 180 L920 180", 2.6, period)}
{pill("78% used", GREEN, "M920 210 L810 210", 3.6, period)}
{pill("78% used", GREEN, "M470 210 L360 210", 4.6, period)}
{pill("Your disk is 78% full…", PURPLE, "M640 300 L640 300", 5.6, period, dur=2.0, width=190)}

<text x="40" y="378" font-size="15" font-weight="600" fill="{ACCENT}">The assistant</text>
<text x="170" y="378" font-size="13" fill="{FAINT}">Claude Code runs on the server; Fenestra is its window and its Allow button</text>
{node(40, 398, 300, "Fenestra", "the assistant panel", "assistant")}
{node(490, 398, 300, "Claude Code", "on your server, as your user", "terminal")}
{node(940, 398, 300, "Anthropic", "your Claude account or key", "claude")}
{line(340, 444, 490, 444)}
{line(790, 444, 940, 444)}
{pill("clean up old logs", ACCENT, "M360 430 L470 430", 0.4, period)}
{pill("thinking", PURPLE, "M810 430 L920 430", 1.4, period)}
{pill("can I run journalctl --vacuum?", AMBER, "M470 460 L360 460", 2.6, period, width=230)}
{allow(190, 530, 3.6, period)}
{pill("freed 1.2 GB", GREEN, "M360 430 L470 430", 5.4, period)}
'''
    write("ai.svg", w, h, body)


if __name__ == "__main__":
    ai()
    banner()
    how_it_works()
    sign_in()
    apps()
    architecture()
    print("done")
