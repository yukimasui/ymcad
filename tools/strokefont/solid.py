"""点と塗りつぶしを、塗って見える線にする。

線フォントは「塗る」ことができない。

- 小さな点（ピリオド、「i」の点など）は、2 目盛おきの同心の輪にする
- 大きな塗り（■ ● ▲ など）は、輪郭の線と、内側の 2 目盛おきの横線にする
"""

from __future__ import annotations

import math

import numpy as np

from centerline import NOMINAL_WIDTH, Contour, Group, Path, _cross
from lattice import SCALE, Flat, Stroke, nearest, to_grid, zone

# 横線・輪の間隔。
PITCH = 2

# 半径ごとの、丸く見える輪。第 1 象限の点だけを書く（残りは回して作る）。
RINGS = {
    1.0: ((1, 0),),
    2.2: ((2, 1), (1, 2)),
    2.9: ((3, 0), (2, 2)),
    4.1: ((4, 1), (3, 3), (1, 4)),
    5.0: ((5, 1), (4, 3), (3, 4), (1, 5)),
    6.0: ((6, 1), (5, 3), (3, 5), (1, 6)),
}


def rings(x: int, y: int, r: float) -> list[Stroke]:
    """半径 `r` の点。外から 2 目盛おきの輪を重ねる。"""
    out = []
    while True:
        out.append(_ring(x, y, r))
        if r <= 1.0:
            return out
        r = max(r - PITCH, 1.0)


def _ring(x: int, y: int, r: float) -> Stroke:
    quarter = RINGS[min(RINGS, key=lambda k: abs(k - r))]
    out: Stroke = []
    for _ in range(4):
        out += [(x + a, y + b) for a, b in quarter]
        quarter = tuple((-b, a) for a, b in quarter)
    return [*out, out[0]]


def dot(center: np.ndarray, radius: float, flats: list[Flat], latin: bool) -> list[Stroke]:
    """小さな点。中心は、同じ文字の縦線・横線の真上に来るようにそろえる。"""
    c = to_grid(center[None], latin)[0]
    r = (radius - NOMINAL_WIDTH / 2.0) * SCALE
    at = []
    for axis in (0, 1):
        near = [f for f in flats if f.axis == axis and abs(f.value - c[axis]) < 0.6]
        at.append(min(near, key=lambda f: abs(f.value - c[axis])).at if near else nearest(float(c[axis])))
    size = min(RINGS, key=lambda k: abs(k - r))
    bottom = to_grid(center[None] - np.array([[0.0, radius]]), latin)[0, 1]
    if latin and zone(float(bottom) + NOMINAL_WIDTH / 2.0 * SCALE) == 0:
        at[1] = math.ceil(size)  # ピリオドは、文字の足もとにそろえる
    return rings(at[0], at[1], size)


def outline(group: Group, inset: np.ndarray) -> list[Path]:
    """面の輪郭を、点ごとに `inset` だけ内側へ引っ込めた、閉じた線。"""
    out = []
    k = 0
    for c in group.contours:
        path = _inset(c, group, inset[k : k + len(c.p)])
        k += len(c.p)
        if path is not None:
            out.append(path)
    return out


def _inset(c: Contour, group: Group, d: np.ndarray) -> Path | None:
    normal = np.stack([-c.t[:, 1], c.t[:, 0]], axis=1)
    p = c.p + normal * (d / np.maximum(np.cos(c.turn / 2.0), 0.2))[:, None]
    # 角のそばでは、動かした点が行き過ぎて裏返る。縁から `d` 離れていない点は捨てる。
    ok = np.ones(len(p), dtype=bool)
    for poly in group.polygons:
        a, v = poly, np.roll(poly, -1, axis=0) - poly
        size = np.maximum((v * v).sum(axis=1), 1e-12)
        for i in range(0, len(p), 256):
            q = p[i : i + 256, None] - a[None]
            t = np.clip((q * v).sum(axis=2) / size, 0.0, 1.0)
            ok[i : i + 256] &= np.hypot(*(q - v * t[..., None]).transpose(2, 0, 1)).min(axis=1) > d[i : i + 256] - 0.4
    corner = c.turn != 0.0
    p, corner = p[ok], corner[ok]
    if len(p) < 3 or abs(float(_cross(p, np.roll(p, -1, axis=0)).sum())) < 2.0 * (4.0 / SCALE) ** 2 / 8.0:
        return None
    if corner.any():  # 角から始まるように回す
        k = int(np.argmax(corner))
        p, corner = np.roll(p, -k, axis=0), np.roll(corner, -k)
    return Path(np.concatenate([p, p[:1]]), np.append(corner, corner[0]), closed=True, free=[False, False])


def hatch(loops: list[Stroke]) -> list[Stroke]:
    """格子に載せた輪郭の内側を埋める横線。上下の線がひと筆でつながるところは、つなぐ。"""
    ys = [y for s in loops for _, y in s]
    done: list[Stroke] = []
    open_: list[tuple[tuple[int, int], Stroke]] = []  # (いちばん新しい横線の範囲, 線)
    for y in range(min(ys) + PITCH, max(ys), PITCH):
        spans = _spans(loops, y)
        nxt = []
        for a, b in spans:
            above = [o for o in open_ if o[0][0] <= b and a <= o[0][1]]
            if len(above) == 1 and sum(above[0][0][0] <= q and p <= above[0][0][1] for p, q in spans) == 1:
                stroke = above[0][1]
                left = stroke[-1][0] - above[0][0][0] < above[0][0][1] - stroke[-1][0]
            else:
                stroke, left = [], True
                done.append(stroke)
            if len(stroke) > 250:
                stroke = []
                done.append(stroke)
            stroke += [(a, y), (b, y)] if left else [(b, y), (a, y)]
            nxt.append(((a, b), stroke))
        open_ = nxt
    return [s for s in done if s]


def _spans(loops: list[Stroke], y: int) -> list[tuple[int, int]]:
    """高さ `y` の横線のうち、輪郭の中に入る範囲（内側へ丸めた整数）。"""
    hits: list[tuple[float, int]] = []
    for s in loops:
        for (x0, y0), (x1, y1) in zip(s, s[1:]):
            if (y0 <= y) != (y1 <= y):
                hits.append((x0 + (x1 - x0) * (y - y0) / (y1 - y0), 1 if y1 > y0 else -1))
    hits.sort()
    out = []
    turns, start = 0, 0.0
    for x, way in hits:
        if turns == 0:
            start = x
        turns += way
        if turns == 0:
            a, b = math.ceil(start - 0.25), math.floor(x + 0.25)
            if b > a:
                out.append((a, b))
    return out
