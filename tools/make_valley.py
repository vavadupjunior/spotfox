"""Draws the landscape of the Evergreen theme: a river valley at dusk.

The picture is flat, layered paper: an afterglow behind two mountain ranges,
wooded hills, then tongues of land reaching into the water from either side,
so that the gaps between them read as a river winding toward the viewer. Firs
frame the foreground. Everything is generated from a seed; nothing is traced.

It is written three times, toned for the plane it sits on:

  valley_canvas.svg   full strength, behind the sidebar and the player
  valley_sheet.svg    pulled toward the sheet color, under the content
  valley_lyrics.svg   in between, behind the lyrics

and with it valley_data.slint: where the open sky is (stars) and where the
water shows (glints), so the app can animate both without knowing the drawing.

Usage: python make_valley.py <ui dir>
"""
import math
import random
import sys
from pathlib import Path

W, H = 3360, 1400      # design space; the app scales it by height
SHORE = 860            # the far shore: land above, water below
GLOW_X = 1930          # where the sun went down
CANVAS = "#0a1317"     # AppTheme.sidebar of the theme: the top of the sky
SHEET = "#0e1a1e"      # AppTheme.bg of the theme

# How each plane tones the picture, so that text stays readable wherever it
# lands: `keep` is how much of the picture remains over the sheet color; above
# the luminance `knee`, highlights are compressed by `slope`; and the glows,
# mists and reflections laid over the drawing are thinned by `veil`.
PLANES = {
    "canvas": dict(keep=1.00, knee=0.065, slope=0.20, veil=0.62),
    "lyrics": dict(keep=0.92, knee=0.085, slope=0.30, veil=0.66),
    "sheet": dict(keep=0.74, knee=0.050, slope=0.20, veil=0.46),
}


# ───────────────────────────── Color ─────────────────────────────

def rgb(h):
    h = h.lstrip("#")
    return tuple(int(h[i:i + 2], 16) for i in (0, 2, 4))


def hexc(c):
    return "#%02x%02x%02x" % tuple(max(0, min(255, round(v))) for v in c)


def mix(a, b, t):
    A, B = rgb(a), rgb(b)
    return hexc(tuple(A[i] + (B[i] - A[i]) * t for i in range(3)))


def ramp(stops, y):
    """Color at y along a list of (y, color)."""
    if y <= stops[0][0]:
        return stops[0][1]
    for (y0, c0), (y1, c1) in zip(stops, stops[1:]):
        if y <= y1:
            return mix(c0, c1, (y - y0) / (y1 - y0))
    return stops[-1][1]


def luminance(c):
    """Relative luminance (linear light), 0..1."""
    lin = [(v / 255 / 12.92) if v <= 10 else ((v / 255 + 0.055) / 1.055) ** 2.4 for v in rgb(c)]
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]


# ───────────────────────────── Noise ─────────────────────────────

class Noise:
    def __init__(self, seed):
        rnd = random.Random(seed)
        self.v = [rnd.random() for _ in range(2048)]

    def at(self, x):
        i = math.floor(x)
        t = x - i
        t = t * t * (3 - 2 * t)
        return self.v[i % 2048] * (1 - t) + self.v[(i + 1) % 2048] * t

    def fbm(self, x, octaves=4):
        total, amp, norm = 0.0, 1.0, 0.0
        for o in range(octaves):
            total += amp * self.at(x * 2 ** o + o * 19.7)
            norm += amp
            amp *= 0.5
        return total / norm


# ───────────────────────────── Shapes ─────────────────────────────

def d(points, digits=1):
    """Closed SVG subpath through the points."""
    f = (lambda v: str(round(v))) if digits == 0 else (lambda v: ("%.1f" % v).rstrip("0").rstrip("."))
    return "M" + "L".join(f(x) + "," + f(y) for x, y in points) + "Z"


def fir(rnd, x, y, h):
    """A fir standing at (x, y): tiers of drooping branches, narrowing to the tip."""
    half = h * rnd.uniform(0.105, 0.14)
    trunk = max(0.8, h * 0.014)
    skirt = y - h * rnd.uniform(0.05, 0.13)
    apex = y - h
    tiers = max(3, min(34, int(h / 11) + 2))
    step = (skirt - apex) / tiers
    lean = rnd.uniform(-0.02, 0.02) * h
    rich = h > 120          # seen up close: ragged tiers, blunt branch ends

    def side(sign):
        pts = []
        for k in range(tiers):
            t = k / tiers
            reach = rnd.uniform(0.60, 1.16) if rich else rnd.uniform(0.78, 1.15)
            w = half * (1 - t) ** 0.9 * reach + trunk
            yk = skirt - step * k + (step * rnd.uniform(-0.16, 0.16) if rich else 0)
            cx = x + lean * t
            droop = step * rnd.uniform(0.10, 0.34)
            pts.append((cx + sign * w, yk + droop))
            if rich:
                pts.append((cx + sign * w * 0.9, yk + droop - step * rnd.uniform(0.16, 0.26)))
            pts.append((cx + sign * w * rnd.uniform(0.34, 0.50), yk - step * rnd.uniform(0.48, 0.66)))
        return pts

    left, right = side(-1), side(1)
    return ([(x - trunk, y + 3), (x - trunk, skirt)] + left + [(x + lean, apex)]
            + right[::-1] + [(x + trunk, skirt), (x + trunk, y + 3)])


def disc(cx, cy, r):
    # Clockwise, like every other shape here: overlapping shapes in one path
    # must turn the same way, or they punch holes in each other.
    return "M%.1f,%.1fa%.1f,%.1f 0 1 1 %.1f,0a%.1f,%.1f 0 1 1 %.1f,0Z" % (cx - r, cy, r, r, 2 * r, r, r, -2 * r)


def leafy(rnd, x, y, h):
    """A broadleaf: a crown of overlapping rounds on a short trunk. Returns path data."""
    r = h * rnd.uniform(0.30, 0.38)
    cy = y - h + r * 1.05
    out = [disc(x, cy, r)]
    for i in range(6):
        a = math.pi * (0.08 + 0.84 * i / 5) + rnd.uniform(-0.2, 0.2)      # lobes around the top
        lr = r * rnd.uniform(0.46, 0.66)
        out.append(disc(x - math.cos(a) * r * 0.72, cy - math.sin(a) * r * 0.55 + r * 0.12, lr))
    out.append(disc(x - r * 0.62, cy + r * 0.34, r * 0.5))
    out.append(disc(x + r * 0.62, cy + r * 0.34, r * 0.5))
    t = max(0.8, h * 0.028)
    out.append(d([(x - t, y + 3), (x - t * 0.7, cy), (x + t * 0.7, cy), (x + t, y + 3)]))
    return "".join(out)


def treeline(rnd, top, x0, x1, sizes, broadleaf=0.0, scale=None):
    """Trees standing along top(x) from x0 to x1. Returns (path data, [(x, y, h)])."""
    out, trees = [], []
    lo, hi = sizes
    x = x0
    while x < x1:
        h = rnd.uniform(lo, hi) * (rnd.uniform(0.55, 1.0) if rnd.random() < 0.35 else 1.0)
        if scale:
            h *= scale(x)
        if h > 2.5:
            y = top(x) + 1.5
            if rnd.random() < broadleaf:
                out.append(leafy(rnd, x, y, h * 0.78))
            else:
                out.append(d(fir(rnd, x, y, h)))
            trees.append((x, y, h))
        x += max(2.0, h * rnd.uniform(0.16, 0.42))
        if rnd.random() < 0.06:          # a clearing now and then
            x += hi * rnd.uniform(0.6, 2.2)
    return "".join(out), trees


def inside(poly, x, y):
    hit = False
    j = len(poly) - 1
    for i in range(len(poly)):
        xi, yi = poly[i]
        xj, yj = poly[j]
        if (yi > y) != (yj > y) and x < (xj - xi) * (y - yi) / (yj - yi) + xi:
            hit = not hit
        j = i
    return hit


# ───────────────────────────── Document ─────────────────────────────

class Doc:
    """An SVG being written, toned for one plane."""

    def __init__(self, plane):
        self.p = PLANES[plane]
        self.defs, self.body, self.n = [], [], 0

    def tone(self, c):
        """An opaque color as this plane shows it."""
        p = self.p
        if p["keep"] < 1:
            c = mix(SHEET, c, p["keep"])
        lum = luminance(c)
        if lum > p["knee"]:
            f = ((p["knee"] + (lum - p["knee"]) * p["slope"]) / lum) ** (1 / 2.2)
            c = hexc(tuple(v * f for v in rgb(c)))
        return c

    def veil(self, c, a):
        """A translucent color: it keeps its hue and thins out instead."""
        return c, a * self.p["veil"]

    def _id(self):
        self.n += 1
        return "g%d" % self.n

    def _stops(self, stops):
        out = []
        for stop in stops:
            if len(stop) == 2:
                off, c = stop
                out.append('<stop offset="%.3f" stop-color="%s"/>' % (off, self.tone(c)))
            else:
                off, c, a = stop
                c, a = self.veil(c, a)
                out.append('<stop offset="%.3f" stop-color="%s" stop-opacity="%.3f"/>' % (off, c, a))
        return "".join(out)

    def vertical(self, y0, y1, stops):
        """Vertical gradient between two heights; stops are (offset, color[, alpha])."""
        i = self._id()
        self.defs.append('<linearGradient id="%s" gradientUnits="userSpaceOnUse" x1="0" y1="%.1f" x2="0" y2="%.1f">%s</linearGradient>'
                         % (i, y0, y1, self._stops(stops)))
        return "url(#%s)" % i

    def by_height(self, stops):
        """Vertical gradient from a list of (y, color)."""
        y0, y1 = stops[0][0], stops[-1][0]
        return self.vertical(y0, y1, [((y - y0) / (y1 - y0), c) for y, c in stops])

    def glow(self, cx, cy, rx, ry, stops):
        """Soft ellipse."""
        i = self._id()
        self.defs.append('<radialGradient id="%s" gradientUnits="userSpaceOnUse" cx="%.1f" cy="%.1f" r="%.1f" '
                         'gradientTransform="translate(%.1f %.1f) scale(1 %.4f) translate(%.1f %.1f)">%s</radialGradient>'
                         % (i, cx, cy, rx, cx, cy, ry / rx, -cx, -cy, self._stops(stops)))
        self.add('<rect x="%.1f" y="%.1f" width="%.1f" height="%.1f" fill="url(#%s)"/>'
                 % (cx - rx, cy - ry, 2 * rx, 2 * ry, i))

    def add(self, s):
        self.body.append(s)

    def text(self):
        return ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d" width="%d" height="%d">'
                '<defs>%s</defs>%s</svg>\n' % (W, H, W, H, "".join(self.defs), "".join(self.body)))


# ───────────────────────────── The valley ─────────────────────────────

SKY = [(0, CANVAS), (200, "#0b1a20"), (340, "#0e2831"), (440, "#153c44"), (520, "#225556"),
       (600, "#3d7570"), (680, "#6b9785"), (760, "#9db193"), (SHORE, "#c9c09c")]

WATER = [(SHORE, "#f0c79b"), (880, "#d2b990"), (915, "#93a88d"), (980, "#4f7f76"),
         (1070, "#2a5a5a"), (1180, "#173a3e"), (1300, "#0e262b"), (H, "#0a1b1f")]

# Ranges and hills behind the water, far to near:
# seed, foot, rise, wavelength, craggy, color at the crest, haze at the foot, trees
RANGES = [
    (11, 822, 300, 780, True, "#527f7d", "#c7b995", None),
    (23, 838, 205, 540, True, "#3c6b6a", "#8fa58c", None),
    (37, 850, 128, 430, False, "#2a5354", "#5f897d", (8, 16)),
    (41, 862, 82, 350, False, "#1d4144", "#3f6c68", (15, 29)),
]

# Tongues of land in the water, far to near:
# side, shoreline, tip, height of the hill, trees, color
SPURS = [
    ("R", 930, 1540, 70, (26, 50), "#163238"),
    ("L", 1015, 1730, 100, (46, 88), "#10272c"),
    ("R", 1120, 1190, 130, (80, 150), "#0b1d22"),
    ("L", 1238, 2260, 110, (130, 300), "#071417"),
]

GROUND = "#040b0d"


def crest(seed, foot, rise, wavelength, craggy):
    """Skyline of a range: y for x. The ranges open into a pass under the glow."""
    n = Noise(seed)

    def y(x):
        v = n.fbm(x / wavelength + 3.1)
        shape = (1 - abs(2 * v - 1)) ** 1.25 if craggy else v
        shape += (n.fbm(x / 55 + 40, 2) - 0.5) * (0.10 if craggy else 0.05)
        pass_ = 1 - (0.62 if craggy else 0.30) * math.exp(-((x - GLOW_X) / 360) ** 2)
        return foot - rise * max(0.02, shape) * pass_

    return y


def spur_top(index, side, shore, tip, hill):
    n = Noise(100 + index)
    edge = W + 30 if side == "R" else -30
    span = abs(edge - tip)

    def y(x):
        u = min(1.0, abs(x - tip) / span)
        return shore - hill * (1 - math.exp(-u * 3.6)) * (0.62 + 0.76 * n.fbm(x / 300 + 7, 3))

    return y, edge


def build(plane, seed=7):
    doc = Doc(plane)
    rnd = random.Random(seed)
    solids = []       # polygons that hide the water (and the sky): for the data file
    skyline = []      # crest functions of the two far ranges: stars stay above

    # Sky, afterglow, clouds, moon.
    doc.add('<rect width="%d" height="%d" fill="%s"/>' % (W, SHORE + 6, doc.by_height(SKY)))
    doc.glow(GLOW_X, 700, 1350, 430, [(0, "#ffd2a0", 0.66), (0.36, "#f0a877", 0.30), (1, "#f0a877", 0)])
    doc.glow(GLOW_X, 765, 620, 210, [(0, "#fff0cf", 0.72), (0.5, "#ffdcae", 0.25), (1, "#ffdcae", 0)])

    crnd = random.Random(seed + 1)
    for _ in range(17):
        cx = crnd.uniform(120, W - 120)
        cy = crnd.uniform(470, 800)
        rx = crnd.uniform(170, 520) * (0.7 + 0.5 * (cy - 470) / 330)
        near = math.exp(-((cx - GLOW_X) / 900) ** 2) * ((cy - 470) / 330) ** 1.3
        color = mix("#4f7078", "#f7b083", min(1, near * 1.25))
        alpha = 0.16 + 0.34 * near
        for _ in range(3):                      # a bank is a few overlapping lenses
            ox, oy = crnd.uniform(-0.35, 0.35) * rx, crnd.uniform(-9, 9)
            r = rx * crnd.uniform(0.55, 1.0)
            doc.glow(cx + ox, cy + oy, r, r * crnd.uniform(0.030, 0.055),
                     [(0, color, alpha), (0.55, color, alpha * 0.5), (1, color, 0)])

    far = [crest(*r[:5]) for r in RANGES]
    moon_x = 1385
    moon_y = min(far[0](moon_x + o) for o in range(-120, 121, 20)) - 118
    doc.glow(moon_x, moon_y, 150, 150, [(0, "#ffe9c4", 0.20), (0.4, "#ffe9c4", 0.06), (1, "#ffe9c4", 0)])
    c, a = doc.veil("#fff0d4", 0.95)
    doc.add('<path d="M%.1f,%.1f a26,26 0 1 0 0,52 a20.5,26 0 1 1 0,-52Z" fill="%s" fill-opacity="%.3f" transform="rotate(-24 %.1f %.1f)"/>'
            % (moon_x, moon_y - 26, c, a, moon_x, moon_y))

    # Ranges and wooded hills, each sinking into the haze at its foot.
    mirror = []
    for i, (s, foot, rise, wl, craggy, top, haze, trees) in enumerate(RANGES):
        y = far[i]
        pts = [(x, y(x)) for x in range(-12, W + 13, 8)]
        ymin = min(p[1] for p in pts)
        fill = doc.vertical(ymin - 30, SHORE, [(0, top), (0.55, mix(top, haze, 0.38)), (1, haze)])
        land = d(pts + [(W + 12, SHORE + 6), (-12, SHORE + 6)], 0)
        wood = ""
        if trees:
            wood, _ = treeline(random.Random(seed + 10 + i), y, -10, W + 10, trees, broadleaf=0.16)
        doc.add('<path d="%s%s" fill="%s"/>' % (land, wood, fill))
        if i == 1:                      # light scattering in the pass, over the far ranges
            doc.glow(GLOW_X, 810, 980, 250, [(0, "#ffd9a6", 0.34), (0.5, "#f6bd8c", 0.12), (1, "#f6bd8c", 0)])
        if i < 2:
            skyline.append(y)
        else:
            mirror.append(land + wood)

    # The far shore: a dark line of trees at the water's edge.
    shore_rnd = random.Random(seed + 20)
    wood, _ = treeline(shore_rnd, lambda x: SHORE, -10, W + 10, (16, 40), broadleaf=0.2)
    strip = d([(-12, SHORE - 3), (W + 12, SHORE - 3), (W + 12, SHORE + 3), (-12, SHORE + 3)], 0)
    doc.add('<path d="%s%s" fill="%s"/>' % (strip, wood, doc.tone("#16353a")))
    mirror.append(strip + wood)

    # Water: the sky upside down, brightest where it meets the shore.
    doc.add('<rect y="%d" width="%d" height="%d" fill="%s"/>' % (SHORE, W, H - SHORE, doc.by_height(WATER)))
    doc.add('<clipPath id="water"><rect y="%d" width="%d" height="%d"/></clipPath>' % (SHORE, W, H - SHORE))
    doc.add('<g clip-path="url(#water)">')
    doc.glow(GLOW_X, SHORE, 330, 470, [(0, "#ffe6bd", 0.50), (0.4, "#f6c08e", 0.20), (1, "#f6c08e", 0)])
    doc.glow(GLOW_X, SHORE, 1500, 150, [(0, "#ffd9a6", 0.30), (1, "#ffd9a6", 0)])
    doc.add('</g>')

    # Reflections. Each is the land above it, flipped and squashed, fading with depth.
    def reflect(data, shore, depth, color, alpha, squash):
        fill = doc.vertical(shore, shore - depth, [(0, color, alpha), (1, color, 0)])
        doc.add('<path d="%s" fill="%s" transform="translate(0 %d) scale(1 %.2f) translate(0 %d)"/>'
                % (data, fill, shore, -squash, -shore))

    reflect("".join(mirror), SHORE, 150, "#1c4648", 0.46, 0.55)
    doc.glow(W / 2, SHORE + 3, W * 0.72, 24, [(0, "#e9efdc", 0.26), (0.5, "#e9efdc", 0.10), (1, "#e9efdc", 0)])

    spurs = []
    for i, (side, shore, tip, hill, sizes, color) in enumerate(SPURS):
        top, edge = spur_top(i, side, shore, tip, hill)
        x0, x1 = (tip, edge) if side == "R" else (edge, tip)
        xs = list(range(int(x0), int(x1) + 1, 8))
        shoreline = [(x, shore + 2.2 * math.sin(x / 85 + i)) for x in xs]
        upper = [(x, top(x)) for x in xs] + shoreline[::-1]
        land = upper
        span = abs(edge - tip)
        wood, trees = treeline(random.Random(seed + 30 + i), top, x0 + 6, x1 - 6, sizes, broadleaf=0.07,
                               scale=lambda x: min(1.0, 0.25 + abs(x - tip) / span * 4.5))
        spurs.append((i, side, shore, tip, hill, sizes, color, land, wood, x0, x1, upper))
        solids.append(land)
        solids += [[(x - h * 0.16, y), (x + h * 0.16, y), (x, y - h)] for x, y, h in trees]

    for i, side, shore, tip, hill, sizes, color, land, wood, x0, x1, upper in spurs:
        reflect(d(upper, 0) + wood, shore, (hill + sizes[1]) * 1.05, mix(color, "#000000", 0.15), 0.62, 0.72)

    # Ripples: short strokes of light lying on the water, finer toward the far shore.
    wrnd = random.Random(seed + 2)
    strokes = {}
    for _ in range(460):
        u = wrnd.random() ** 1.9
        y = SHORE + 5 + (1235 - SHORE) * u
        x = wrnd.uniform(-40, W + 40)
        if wrnd.random() < 0.35:
            x = wrnd.gauss(GLOW_X, 230)
        length = (8 + 34 * u) * wrnd.uniform(0.5, 1.3)
        thick = 0.9 + 1.5 * u
        warm = math.exp(-((x - GLOW_X) / 520) ** 2) * (1 - u) ** 2
        c, a = doc.veil(mix(mix(ramp(WATER, y), "#d7ece0", 0.40), "#ffe9c2", warm), (0.10 + 0.20 * wrnd.random()) * (1 - 0.65 * u) + 0.25 * warm)
        strokes.setdefault((c, round(a, 2)), []).append(
            "M%.0f,%.1fh%.0fv%.1fh%.0fZ" % (x - length / 2, y, length, thick, -length))
    for (c, a), parts in strokes.items():
        doc.add('<path d="%s" fill="%s" fill-opacity="%.2f"/>' % ("".join(parts), c, a))

    # The spurs themselves, with a breath of mist where each meets the water.
    for i, side, shore, tip, hill, sizes, color, land, wood, x0, x1, upper in spurs:
        ymin = min(p[1] for p in land) - sizes[1]
        fill = doc.vertical(ymin, shore + 4, [(0, color), (0.7, color), (1, mix(color, "#3f6f6a", 0.30))])
        doc.add('<path d="%s%s" fill="%s"/>' % (d(land, 0), wood, fill))
        mid = (max(x0, 0) + min(x1, W)) / 2
        reach = (min(x1, W) - max(x0, 0)) * 0.62
        doc.glow(mid, shore + 5, reach, 20 + 9 * i, [(0, "#cfe3d6", 0.20), (0.5, "#cfe3d6", 0.08), (1, "#cfe3d6", 0)])
        doc.glow(tip + (120 if side == "L" else -120), shore + 6, 420, 16 + 6 * i,
                 [(0, "#e6f0e4", 0.16), (1, "#e6f0e4", 0)])

    # Foreground: the bank we stand on, grass, and the firs that frame the view.
    g = Noise(seed + 50)
    ground_y = lambda x: 1312 - 34 * g.fbm(x / 420 + 2, 3)
    ground = [(x, ground_y(x)) for x in range(-12, W + 13, 10)] + [(W + 12, H + 10), (-12, H + 10)]
    solids.append(ground)
    frnd = random.Random(seed + 60)
    blades = []
    x = -10.0
    while x < W + 10:
        h = frnd.uniform(6, 30) * (1.9 if frnd.random() < 0.07 else 1.0)
        lean = frnd.uniform(-0.45, 0.45) * h
        y = ground_y(x) + 2
        w = frnd.uniform(1.6, 3.2)
        blades.append("M%.1f,%.1fL%.1f,%.1fL%.1f,%.1fZ" % (x - w, y, x + lean, y - h, x + w, y))
        x += frnd.uniform(2.5, 8.5)
    heroes = [(-70, 1404, 900), (26, 1404, 1180), (148, 1398, 560), (3238, 1400, 700), (3338, 1404, 1120), (3110, 1396, 430)]
    firs = "".join(d(fir(frnd, x, y, h)) for x, y, h in heroes)
    solids += [[(x - h * 0.15, y), (x + h * 0.15, y), (x, y - h)] for x, y, h in heroes]
    doc.add('<path d="%s%s%s" fill="%s"/>' % (d(ground, 0), "".join(blades), firs, doc.tone(GROUND)))

    return doc, solids, skyline, (moon_x, moon_y)


def data(solids, skyline, moon, seed=7):
    """Where the app may put stars and glints, in units of the picture's height."""
    rnd = random.Random(seed + 70)
    boxes = [(min(p[0] for p in s), min(p[1] for p in s), max(p[0] for p in s), max(p[1] for p in s)) for s in solids]

    def hidden(x, y):
        return any(b[0] <= x <= b[2] and b[1] <= y <= b[3] and inside(s, x, y) for s, b in zip(solids, boxes))

    stars = []
    while len(stars) < 150:
        x, y = rnd.uniform(0, W), rnd.uniform(14, 660)
        if rnd.random() > (1 - y / 720) ** 1.2:
            continue                                   # fewer toward the afterglow
        if y > min(f(x) for f in skyline) - 16 or hidden(x, y):
            continue
        if math.hypot(x - moon[0], y - moon[1]) < 90:
            continue
        if any(math.hypot(x - sx * H, y - sy * H) < 34 for sx, sy, _ in stars):
            continue                                   # no pairs: two close stars read as a colon
        stars.append((x / H, y / H, rnd.random() ** 2.2))

    glints = []
    while len(glints) < 170:
        u = rnd.random() ** 1.5
        y = SHORE + 6 + (1215 - SHORE) * u
        x = rnd.gauss(GLOW_X, 260) if rnd.random() < 0.45 else rnd.uniform(0, W)
        if not 0 <= x <= W or hidden(x, y) or hidden(x - 14, y) or hidden(x + 14, y):
            continue
        warm = math.exp(-((x - GLOW_X) / 560) ** 2) * (1 - u)
        glints.append((x / H, y / H, (4.5 + 8 * u) * rnd.uniform(0.6, 1.3) / H, warm))

    row = lambda vals: "{ " + ", ".join("%s: %.4f" % kv for kv in vals) + " }"
    out = ["// Written by tools/make_valley.py with the landscape of the Evergreen theme: do not edit.",
           "// Positions are in units of the picture's height, from its top-left corner.",
           "",
           "export global ValleyData {",
           "    // Width of the picture, for one unit of height.",
           "    out property <float> aspect: %.4f;" % (W / H),
           "    // Where the sun went down, and the far shore under it.",
           "    out property <float> glow-x: %.4f;" % (GLOW_X / H),
           "    out property <float> shore-y: %.4f;" % (SHORE / H),
           "    // Open sky: x, y and a size 0..1.",
           "    out property <[{x: float, y: float, s: float}]> stars: ["]
    out += ["        %s," % row(zip("xys", s)) for s in stars]
    out += ["    ];",
            "    // Open water: x, y, width and how much afterglow it catches (0..1).",
            "    out property <[{x: float, y: float, w: float, warm: float}]> glints: ["]
    out += ["        %s," % row(zip(("x", "y", "w", "warm"), gl)) for gl in glints]
    out += ["    ];", "}", ""]
    return "\n".join(out)


if __name__ == "__main__":
    out = Path(sys.argv[1]) / "scenes"
    out.mkdir(parents=True, exist_ok=True)
    for plane in PLANES:
        doc, solids, skyline, moon = build(plane)
        (out / ("valley_%s.svg" % plane)).write_text(doc.text(), encoding="utf-8", newline="\n")
    (out / "valley_data.slint").write_text(data(solids, skyline, moon), encoding="utf-8", newline="\n")
    for f in sorted(out.iterdir()):
        print("%-22s %7.1f kB" % (f.name, f.stat().st_size / 1024))
