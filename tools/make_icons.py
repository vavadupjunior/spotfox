"""Writes Spotfox's icon set: one coherent family on a 24 px grid.

Line icons use a 1.75 px stroke with round caps and joins; transport and state
glyphs are solid with softened corners. Everything is white: Slint recolors
the icons with `colorize`.

Usage: python make_icons.py <icons dir>
"""
import sys
from pathlib import Path

out = Path(sys.argv[1])

LINE = 'fill="none" stroke="#fff" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"'
SOLID = 'fill="#fff" stroke="#fff" stroke-width="1.6" stroke-linejoin="round" stroke-linecap="round"'
FILL = 'fill="#fff"'


def svg(body, box=24):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {box} {box}" '
        f'width="{box}" height="{box}">{body}</svg>\n'
    )


def line(*paths):
    return svg(f'<g {LINE}>' + "".join(paths) + "</g>")


def p(d, extra=""):
    return f'<path d="{d}"{(" " + extra) if extra else ""}/>'


HEART = (
    "M12 20.2s-7.6-4.5-7.6-10.2A4.2 4.2 0 0 1 8.6 5.8c1.4 0 2.6.7 3.4 1.9"
    ".8-1.2 2-1.9 3.4-1.9a4.2 4.2 0 0 1 4.2 4.2c0 5.7-7.6 10.2-7.6 10.2z"
)
SPEAKER = p("M3.8 9.6h2.9l4.5-3.7v12.2l-4.5-3.7H3.8z")
REPEAT = (
    p("m17 3.6 3 3-3 3") + p("M20 6.6H8.2a4.2 4.2 0 0 0-4.2 4.2v1")
    + p("m7 20.4-3-3 3-3") + p("M4 17.4h11.8a4.2 4.2 0 0 0 4.2-4.2v-1")
)
RING = '<circle cx="12" cy="12" r="8.6"/>'
LIST = p("M4 6.5h16") + p("M4 12h9.5") + p("M4 17.5h9.5")

icons = {
    # Navigation
    "home": line(p(
        "M4.2 10.4 12 4l7.8 6.4v8.1a1.6 1.6 0 0 1-1.6 1.6h-3.4v-5a1.5 1.5 0 0 0-1.5-1.5"
        "h-2.6a1.5 1.5 0 0 0-1.5 1.5v5H5.8a1.6 1.6 0 0 1-1.6-1.6z")),
    "search": line('<circle cx="11" cy="11" r="6.4"/>', p("m20 20-4.4-4.4")),
    "library": line('<rect x="4" y="9" width="16" height="11" rx="2.6"/>',
                    p("M6.6 5.9h10.8"), p("M8.8 2.9h6.4")),
    "settings": line(p("M4 7.5h8.6"), p("M17 7.5h3"), p("M4 16.5h3"), p("M11.4 16.5H20"),
                     '<circle cx="14.8" cy="7.5" r="2.2"/>', '<circle cx="9.2" cy="16.5" r="2.2"/>'),
    "chevron_left": line(p("m14.5 5.5-6.5 6.5 6.5 6.5")),
    "chevron_right": line(p("m9.5 5.5 6.5 6.5-6.5 6.5")),
    "chevron_down": line(p("m5.5 9.5 6.5 6.5 6.5-6.5")),
    "back": line(p("M19.5 12h-15"), p("m10.5 6-6 6 6 6")),
    "arrow_up": line(p("M12 19.5v-15"), p("m6 10.5 6-6 6 6")),
    "arrow_down": line(p("M12 4.5v15"), p("m6 13.5 6 6 6-6")),

    # Transport
    "play": svg(p("M8.6 6.2v11.6l9.6-5.8z", SOLID.replace("1.6", "2.4"))),
    "pause": svg(f'<rect x="6.2" y="5" width="4.2" height="14" rx="1.4" {FILL}/>'
                 f'<rect x="13.6" y="5" width="4.2" height="14" rx="1.4" {FILL}/>'),
    "next": svg(p("M4.3 7.4v9.2l6.9-4.6z", SOLID) + p("M12.9 7.4v9.2l6.9-4.6z", SOLID)),
    "prev": svg(p("M19.7 7.4v9.2L12.8 12z", SOLID) + p("M11.1 7.4v9.2L4.2 12z", SOLID)),
    "shuffle": line(p("M3.5 7.5h3.1c1.2 0 2.3.5 3 1.4l4.8 6.2c.7.9 1.8 1.4 3 1.4h3.1"),
                    p("M3.5 16.5h3.1c1.2 0 2.3-.5 3-1.4l.5-.7"),
                    p("m13.9 9.6.5-.7c.7-.9 1.8-1.4 3-1.4h3.1"),
                    p("m18 5 2.5 2.5L18 10"), p("m18 14 2.5 2.5L18 19")),
    "repeat": line(REPEAT),
    "repeat_one": line(REPEAT, p("m11 10.6 1.5-1v5")),
    "volume": line(SPEAKER, p("M14.8 9.3a4 4 0 0 1 0 5.4"), p("M17.6 6.6a8 8 0 0 1 0 10.8")),
    "volume_off": line(SPEAKER, p("m15.5 9.5 5 5"), p("m20.5 9.5-5 5")),
    "queue": svg(f'<g {LINE}>{LIST}</g>' + p("M16.4 13.4v6l4.6-3z", SOLID.replace("1.6", "1.4"))),
    "queue_add": line(p("M4 6.5h16"), p("M4 12h9.5"), p("M4 17.5h7"), p("M18 13v7"), p("M14.5 16.5h7")),

    # State and actions
    "heart": svg(p(HEART, SOLID)),
    "heart_outline": line(p(HEART)),
    "plus": line(p("M12 5v14"), p("M5 12h14")),
    "close": line(p("m6 6 12 12"), p("M18 6 6 18")),
    "check": line(p("m5 12.6 4.6 4.6L19 7.6")),
    "check_circle": line(RING, p("m8.2 12.3 2.6 2.6 5-5.3")),
    "add_circle": line(RING, p("M12 8.2v7.6"), p("M8.2 12h7.6")),
    "remove_circle": line(RING, p("M8.2 12h7.6")),
    "more": svg("".join(f'<circle cx="{x}" cy="12" r="1.7" {FILL}/>' for x in (5.4, 12, 18.6))),
    "clock": line(RING, p("M12 7.4V12l3 1.9")),
    "delete": line(p("M4.5 7h15"), p("M9.6 7V5.4a1.2 1.2 0 0 1 1.2-1.2h2.4a1.2 1.2 0 0 1 1.2 1.2V7"),
                   p("m6.6 7 .8 11a2 2 0 0 0 2 1.9h5.2a2 2 0 0 0 2-1.9l.8-11"),
                   p("M10.2 11v5"), p("M13.8 11v5")),
    "edit": line(p("m4.4 19.6.9-4.3L15.9 4.7a1.9 1.9 0 0 1 2.7 0l.7.7a1.9 1.9 0 0 1 0 2.7L8.7 18.7z"),
                 p("m14.2 6.4 3.4 3.4")),
    "folder": line(p("M3.6 7.4a2 2 0 0 1 2-2h3.3a2 2 0 0 1 1.5.7l.9 1a1.2 1.2 0 0 0 .9.4h6.2a2 2 0 0 1 2 2"
                     "v7.9a2 2 0 0 1-2 2H5.6a2 2 0 0 1-2-2z")),
    "logout": line(p("M13.5 4.5H7a2 2 0 0 0-2 2v11a2 2 0 0 0 2 2h6.5"), p("M10.5 12H20"),
                   p("m16.6 8.6 3.4 3.4-3.4 3.4")),
    "playlist_add": line('<rect x="4" y="4" width="16" height="16" rx="4.2"/>',
                         p("M12 8.4v7.2"), p("M8.4 12h7.2")),

    # Objects
    "person": line('<circle cx="12" cy="8.3" r="3.7"/>', p("M4.9 19.6a7.1 7.1 0 0 1 14.2 0")),
    "album": line(RING, '<circle cx="12" cy="12" r="2.6"/>'),
    "note": svg(f'<g {LINE}>' + p("M9.6 17.4V6.2l9-2v11.2") + "</g>"
                f'<ellipse cx="7.1" cy="17.4" rx="2.5" ry="2.1" {FILL}/>'
                f'<ellipse cx="16.1" cy="15.4" rx="2.5" ry="2.1" {FILL}/>'),
    "device": line('<rect x="4.2" y="5" width="15.6" height="10.8" rx="2"/>', p("M2.6 19.4h18.8")),
    "sparkle": line(p("m12 3.6 1.8 5a2.4 2.4 0 0 0 1.5 1.5l5 1.9-5 1.9a2.4 2.4 0 0 0-1.5 1.5l-1.8 5"
                      "-1.8-5a2.4 2.4 0 0 0-1.5-1.5l-5-1.9 5-1.9a2.4 2.4 0 0 0 1.5-1.5z")),
    "sun": line('<circle cx="12" cy="12" r="3.9"/>', p("M12 3v1.8"), p("M12 19.2V21"), p("M3 12h1.8"),
                p("M19.2 12H21"), p("m5.6 5.6 1.3 1.3"), p("m17.1 17.1 1.3 1.3"),
                p("m18.4 5.6-1.3 1.3"), p("m6.9 17.1-1.3 1.3")),
    "moon": line(p("M19.6 14.4A8 8 0 0 1 9.6 4.4a8 8 0 1 0 10 10z")),
}

# Window controls: a 16 px grid drawn at its native size, with a firmer
# stroke than the first set so the glyphs hold up at rest.
WIN = 'fill="none" stroke="#fff" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"'
icons["win_min"] = svg(f'<path d="M4 8h8" {WIN}/>', 16)
icons["win_max"] = svg(f'<rect x="4" y="4" width="8" height="8" rx="2.2" {WIN}/>', 16)
icons["win_restore"] = svg(
    f'<g {WIN}><rect x="3.6" y="5.6" width="6.8" height="6.8" rx="1.8"/>'
    '<path d="M6 3.6h4.6a1.8 1.8 0 0 1 1.8 1.8V10"/></g>', 16)
icons["win_close"] = svg(f'<path d="m4.4 4.4 7.2 7.2M11.6 4.4l-7.2 7.2" {WIN}/>', 16)

# App mark: a deep-water squircle with two wave crests.
icons["app"] = (
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">'
    '<defs>'
    '<linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">'
    '<stop offset="0" stop-color="#5fa2ff"/><stop offset="1" stop-color="#1f56d8"/></linearGradient>'
    '<linearGradient id="hi" x1="0" y1="0" x2="0" y2="1">'
    '<stop offset="0" stop-color="#ffffff" stop-opacity="0.38"/>'
    '<stop offset="0.45" stop-color="#ffffff" stop-opacity="0"/></linearGradient>'
    '</defs>'
    '<rect x="3" y="3" width="58" height="58" rx="15" fill="url(#bg)"/>'
    '<rect x="3.6" y="3.6" width="56.8" height="56.8" rx="14.4" fill="none" stroke="url(#hi)" stroke-width="1.2"/>'
    '<g fill="none" stroke="#ffffff" stroke-linecap="round">'
    '<path d="M15 28.5c4.3-6.2 8.5-6.2 12.8 0s8.5 6.2 12.8 0 6.4-4.6 8.4-2.4" stroke-width="4.6"/>'
    '<path d="M15 40c4.3-6.2 8.5-6.2 12.8 0s8.5 6.2 12.8 0 6.4-4.6 8.4-2.4" stroke-width="4.6" stroke-opacity="0.5"/>'
    '</g></svg>\n'
)

for name, body in icons.items():
    (out / f"{name}.svg").write_text(body, encoding="utf-8")
print(f"{len(icons)} icons written to {out}")
