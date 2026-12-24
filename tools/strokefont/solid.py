"""点と塗りつぶしを、塗って見える線にする。

線フォントは「塗る」ことができない。

- 小さな点（ピリオド、「i」の点など）は、同心の輪にする
- 大きな塗り（■ ● ▲ など）は、輪郭の線と、内側の横線にする

どちらも 1 目盛ほどの間隔で並べる。1.2 px の線なら、大文字の高さが 100 px くらいまで、すき間が見えない
（2 目盛おきだと、50 px を超えたあたりで縞に見える）。
"""

from __future__ import annotations

import math

import numpy as np

from centerline import NOMINAL_WIDTH, Contour, Group, Path, _cross
from lattice import SCALE, Flat, Stroke, nearest, to_grid, zone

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
    """半径がだいたい `r` の点。外側の輪から順に、中へ重ねる。"""
    size = min(RINGS, key=lambda k: abs(k - r))
    return [_ring(x, y, RINGS[k]) for k in sorted(RINGS, reverse=True) if k <= size]


def _ring(x: int, y: int, quarter: tuple[tuple[int, int], ...]) -> Stroke:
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
    # 角のそばでは、動かした点が行き過ぎて裏返る。外へ出た点と、縁から `d` 離れていない点は捨てる。
    ok = group.contains(p)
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
    """格子に載せた輪郭の内側を埋める横線。下の線の端がすぐ近くなら、続けてひと筆にする。"""
    ys = [y for s in loops for _, y in s]
    done: list[Stroke] = []
    below: list[tuple[int, int, Stroke]] = []  # 1 つ下の横線の左右の端と、それを含む線
    for y in range(min(ys) + 1, max(ys)):
        row = []
        for a, b in _spans(loops, y):
            stroke, left = [], True
            for p, _, s in below:
                on_left = s[-1][0] == p
                # 遠い端とつなぐと、段のところで面の外を斜めに横切る。
                if s[-1][1] == y - 1 and len(s) < 250 and abs(s[-1][0] - (a if on_left else b)) <= 2:
                    stroke, left = s, on_left
                    break
            if not stroke:
                done.append(stroke)
            stroke += [(a, y), (b, y)] if left else [(b, y), (a, y)]
            row.append((a, b, stroke))
        below = row
    return done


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
