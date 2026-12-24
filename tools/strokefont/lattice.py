"""中心線を、書き出しの格子（大文字の高さ = 84 目盛）に載せる。

1 目盛は 1 文字の高さの 1/84 と粗いので、点を 1 つずつ丸めるだけでは、横線が 1 目盛ずれて傾いたり、
丸がでこぼこになったりする。そこで、丸める前に全体を少しだけ動かして、大事な所を格子に合わせる。

1. 横線・縦線と、曲線のいちばん出っ張った所を見つけて、その座標を整数にする
2. 端・角・突き当たりの点を格子点に決める。突き当たりは、相手の線の上に来る格子点を選ぶ
3. 決めた点の間は、道のりに応じてなめらかにずらす。まっすぐな線は、まっすぐなまま動く
4. 曲線は、曲線のすぐ近くを通る格子点だけを候補にして、点の数と曲線からのずれの釣り合いが
   いちばん良い折れ線を動的計画法で選ぶ
"""

from __future__ import annotations

import math
from dataclasses import dataclass

import numpy as np

from centerline import Path, _cross

CAP_HEIGHT = 84
# 元フォントの 1 単位は何目盛か（733 は元フォントの大文字の高さ）。
SCALE = CAP_HEIGHT / 733.0

# 欧文の高さのそろえ方。元フォントの中心線の高さ → 目盛。
# 「E」の横線の中心は、線の太さの半分だけ「H」の縦線の端より内側にあり、「O」の丸は逆に少しはみ出す。
# 太い線ならそろって見えるが、細い線では「E」が低く見えるので、どれも同じ高さにそろえる。
# 下端と上端より先は、元の縮尺のまま。
LATIN_Y = (
    (-1243.0, -28.0 - 1000.0 * SCALE),
    (-243.0, -28.0),
    (16.5, 0.0),
    (510.5, 61.0),
    (709.5, 84.0),
    (794.0, 91.0),
    (1794.0, 91.0 + 1000.0 * SCALE),
)
# そろえた後にこの範囲にあるものは、ベースライン・小文字の高さ・大文字の高さにぴったり合わせる。
LATIN_ZONES = ((-2.4, 0.6, 0), (60.4, 63.6, 61), (82.0, 86.6, 84))

# 横線・縦線とみなす傾き。
FLAT_SLOPE = math.tan(math.radians(2.2))
# 曲線を折れ線にするときの、点 1 つの重さ。小さいほど細かくなる。
POINT_COST = 0.02
# 格子に載せたせいで、線分の向きが曲線からずれることの重さ（ずれの角のサインの 2 乗に掛ける）。
# これが無いと、細かくしたときに、短い線分の向きがばらついて波打つ。
TILT_COST = 20.0
# これ以内なら、まっすぐな線とみなす。
STRAIGHT = 0.30

Stroke = list[tuple[int, int]]


def to_grid(p: np.ndarray, latin: bool) -> np.ndarray:
    """元フォントの座標を目盛にする。"""
    q = p * SCALE
    if latin:
        ys, at = zip(*LATIN_Y)
        q[..., 1] = np.interp(p[..., 1], ys, at)
    return q


def zone(y: float) -> int | None:
    for lo, hi, at in LATIN_ZONES:
        if lo <= y <= hi:
            return at
    return None


def nearest(v: float) -> int:
    """四捨五入。ちょうど半分のとき、計算の誤差でどちらになるかが揺れないように、わずかに上へずらす。"""
    return math.floor(v + 0.5 + 1e-6)


@dataclass
class Flat:
    """横線・縦線（または曲線の出っ張り）。`axis` は一定になる座標（0 = x、1 = y）。"""

    line: int
    axis: int
    lo: int
    hi: int
    value: float
    length: float
    at: int = 0


class Line:
    """格子に載せる途中の線 1 本（目盛の単位）。"""

    def __init__(self, path: Path, latin: bool):
        p, c = to_grid(path.p, latin), path.corner.copy()
        keep = np.concatenate([[True], np.hypot(*(p[1:] - p[:-1]).T) > 1e-6])
        keep[-1] = True
        self.p, self.corner, self.closed = p[keep], c[keep], path.closed
        self.s = np.concatenate([[0.0], np.cumsum(np.hypot(*(self.p[1:] - self.p[:-1]).T))])
        self.hard = [int(k) for k in np.nonzero(self.corner)[0]]
        # 角から角までまっすぐな区間。高さをそろえる前の形で見る（そろえると、斜めの線はわずかに折れる）。
        raw = path.p[keep] * SCALE
        self.straight = [(a, b) for a, b in zip(self.hard, self.hard[1:]) if _bulge(raw[a : b + 1]) < STRAIGHT]
        # 添字 → 格子点（端・角・突き当たられた所）
        self.pin: dict[int, tuple[int, int]] = {}
        self.flats: list[Flat] = []

    @property
    def length(self) -> float:
        return float(self.s[-1])

    def moved(self) -> np.ndarray:
        """決まっている所に合わせて、全体をなめらかにずらした点。"""
        out = self.p.copy()
        for axis in (0, 1):
            at = {k: q[axis] - self.p[k, axis] for k, q in self.pin.items()}
            for f in self.flats:
                if f.axis == axis:
                    for k in (f.lo, f.hi):
                        at.setdefault(k, f.at - f.value)
            if not at:
                continue
            ks = sorted(at)
            x, y = self.s[ks], np.array([at[k] for k in ks])
            if self.closed:
                x = np.concatenate([[x[-1] - self.length], x, [x[0] + self.length]])
                y = np.concatenate([[y[-1]], y, [y[0]]])
            out[:, axis] += np.interp(self.s, x, y)
        for f in self.flats:
            if np.abs(self.p[f.lo : f.hi + 1, f.axis] - f.value).max() < 0.5:
                out[f.lo : f.hi + 1, f.axis] = f.at
        for k, q in self.pin.items():
            out[k] = q
        for lo, hi in self.straight:
            ks = [k for k in sorted(self.pin) if lo <= k <= hi]
            for a, b in zip(ks, ks[1:]):
                t = (self.s[a : b + 1] - self.s[a]) / (self.s[b] - self.s[a])
                out[a : b + 1] = out[a] + (out[b] - out[a]) * t[:, None]
        return out


# ---------------------------------------------------------------------------
# 1. 横線・縦線
# ---------------------------------------------------------------------------


def _find_flats(n: int, line: Line) -> None:
    p, s = line.p, line.s
    m = len(p) - 1
    if m < 1:
        return
    # 点の間隔は細かく、隣どうしの向きはがたつく。前後 1.5 目盛ほどで均した向きを使う。
    a = np.searchsorted(s, (s[:-1] + s[1:]) / 2 - 0.9, side="right") - 1
    b = np.searchsorted(s, (s[:-1] + s[1:]) / 2 + 0.9, side="left")
    a, b = np.clip(a, 0, m), np.clip(b, 0, m)
    cuts = [0, *[k for k in line.hard if 0 < k < m], m]
    for lo, hi in zip(cuts, cuts[1:]):
        chord = p[hi] - p[lo]
        length = float(np.hypot(*chord))
        for axis in (1, 0):
            along, across = np.abs(chord[1 - axis]), np.abs(chord[axis])
            # 角から角までが丸ごと横線・縦線。短い線では傾きが 1 目盛に満たないので、角度は緩く見る。
            loose = FLAT_SLOPE if length > 12.0 else math.tan(math.radians(6.0))
            if across < min(1.0, loose * along + 0.05):
                off = np.abs(p[lo : hi + 1, axis] - (p[lo, axis] + p[hi, axis]) / 2)
                if off.max() < 0.8:
                    w = np.diff(s[lo : hi + 1])
                    mid = (p[lo:hi, axis] + p[lo + 1 : hi + 1, axis]) / 2
                    value = float(_weighted_median(mid, w))
                    line.flats.append(Flat(n, axis, lo, hi, value, length))
                    break
        else:
            for axis in (1, 0):
                line.flats += _flat_runs(n, line, axis, lo, hi, a, b)
    line.flats.sort(key=lambda f: (f.lo, f.axis))


def _flat_runs(n: int, line: Line, axis: int, lo: int, hi: int, a: np.ndarray, b: np.ndarray) -> list[Flat]:
    p, s = line.p, line.s
    aa, bb = np.maximum(a[lo:hi], lo), np.minimum(b[lo:hi], hi)
    d = p[bb] - p[aa]
    near = np.abs(d[:, axis]) <= FLAT_SLOPE * np.abs(d[:, 1 - axis])
    out = []
    k = 0
    while k < len(near):
        if not near[k]:
            k += 1
            continue
        m = k
        while m < len(near) and near[m]:
            m += 1
        i, j = lo + k, lo + m
        length = float(s[j] - s[i])
        if length >= 0.8:
            # 端や角のすぐ手前まで来ていれば、そこまで含める。
            if s[i] - s[lo] < 1.0 and abs(p[lo, axis] - p[i, axis]) < 0.25:
                i = lo
            if s[hi] - s[j] < 1.0 and abs(p[hi, axis] - p[j, axis]) < 0.25:
                j = hi
            w = np.diff(s[i : j + 1])
            mid = (p[i:j, axis] + p[i + 1 : j + 1, axis]) / 2
            out.append(Flat(n, axis, i, j, float(_weighted_median(mid, w)), length))
        k = m
    return out


def _weighted_median(v: np.ndarray, w: np.ndarray) -> float:
    order = np.argsort(v, kind="stable")
    total = np.cumsum(w[order])
    return v[order][np.searchsorted(total, total[-1] / 2.0)]


def _snap_flats(lines: list[Line], latin: bool) -> None:
    """同じ高さ（横位置）の線は、同じ目盛にそろえる。"""
    for axis in (0, 1):
        flats = [f for l in lines for f in l.flats if f.axis == axis]
        if latin and axis == 1:
            free = []
            for f in flats:
                at = zone(f.value)
                if at is None:
                    free.append(f)
                else:
                    f.at = at
            flats = free
        flats.sort(key=lambda f: f.value)
        k = 0
        while k < len(flats):
            m = k + 1
            while m < len(flats) and flats[m].value - flats[k].value < 0.3:
                m += 1
            group = flats[k:m]
            total = sum(f.length for f in group)
            at = nearest(sum(f.value * f.length for f in group) / total)
            for f in group:
                f.at = at
            k = m


# ---------------------------------------------------------------------------
# 2. 端・角・突き当たり
# ---------------------------------------------------------------------------


@dataclass
class Node:
    """1 点に集まっている端と角。"""

    pos: np.ndarray
    members: list[tuple[int, int]]  # (線, 添字)
    fixed: list[int | None]
    # この点が途中に載っている線（線, 添字）。横線・縦線の上なら `fixed` に入るので、ここには入れない。
    hosts: list[tuple[int, int]]
    q: tuple[int, int] | None = None


def _find_nodes(lines: list[Line], latin: bool) -> list[Node]:
    nodes: list[Node] = []
    for n, line in enumerate(lines):
        for k in line.hard:
            if line.closed and k == len(line.p) - 1:
                continue  # 始点と同じ点
            pos = line.p[k]
            for node in nodes:
                if np.hypot(*(node.pos - pos)) < 0.12:
                    node.members.append((n, k))
                    break
            else:
                nodes.append(Node(pos, [(n, k)], [None, None], []))
    for node in nodes:
        for n, k in node.members:
            _fix_by_flats(node, lines[n], k)
        own = {n for n, _ in node.members}
        for n, line in enumerate(lines):
            d = np.hypot(*(line.p - node.pos).T)
            if n in own:
                # 自分自身の途中に突き当たることもある（「6」の輪の始まりなど）。
                for m, k in node.members:
                    if m == n:
                        d = np.where(np.abs(line.s - line.s[k]) < 4.0, np.inf, d)
                        if line.closed:
                            d = np.where(line.length - np.abs(line.s - line.s[k]) < 4.0, np.inf, d)
            k = int(np.argmin(d))
            # 点と点の間は 0.5 目盛ほど空いているので、線分までの距離で見る。
            if d[k] > 0.8 or _distance(line.p[max(k - 1, 0) : k + 2], node.pos) > 0.3:
                continue
            if not _fix_by_flats(node, line, k):
                node.hosts.append((n, k))
        # 大文字より上にある線（「ằ」のアクセントなど）は、文字の高さとは関係ない。
        if latin and node.fixed[1] is None and min(lines[n].p[:, 1].min() for n, _ in node.members) < 82.0:
            node.fixed[1] = zone(float(node.pos[1]))
    return nodes


def _fix_by_flats(node: Node, line: Line, k: int) -> bool:
    hit = False
    last = len(line.p) - 1
    for f in line.flats:
        ks = (k, last) if line.closed and k == 0 else (k,)
        if any(f.lo <= i <= f.hi for i in ks):
            if node.fixed[f.axis] is None:
                node.fixed[f.axis] = f.at
            hit = True
    return hit


def _distance(poly: np.ndarray, q: np.ndarray) -> float:
    """折れ線までの距離。"""
    if len(poly) == 1:
        return float(np.hypot(*(poly[0] - q)))
    a, d = poly[:-1], poly[1:] - poly[:-1]
    t = ((q - a) * d).sum(axis=1) / np.maximum((d * d).sum(axis=1), 1e-12)
    c = a + d * np.clip(t, 0.0, 1.0)[:, None]
    return float(np.hypot(*(c - q).T).min())


def _place_nodes(lines: list[Line], nodes: list[Node]) -> None:
    def settle(node: Node, q: tuple[int, int]) -> None:
        node.q = q
        for n, k in node.members:
            lines[n].pin[k] = q
            if lines[n].closed and k == 0:
                lines[n].pin[len(lines[n].p) - 1] = q

    at: dict[tuple[int, int], Node] = {m: node for node in nodes for m in node.members}
    # 両端とも何にもつながっていない線は、端ごとに丸めると向きが変わる。長さと向きを先に丸める
    # （濁点の 2 本のように同じ形の線が、同じ形のまま残る）。
    for n, line in enumerate(lines):
        if line.closed or len(line.hard) != 2:
            continue
        a, b = at[(n, line.hard[0])], at[(n, line.hard[1])]
        if any(len(x.members) > 1 or x.hosts or x.fixed != [None, None] or x.q for x in (a, b)):
            continue
        v = b.pos - a.pos
        v = np.array([nearest(v[0]), nearest(v[1])])
        q = [(a.pos[i] + b.pos[i] - v[i]) / 2 for i in (0, 1)]
        q = (nearest(q[0]), nearest(q[1]))
        settle(a, q)
        settle(b, (q[0] + int(v[0]), q[1] + int(v[1])))

    left = [node for node in nodes if node.q is None]
    while left:
        waiting = {m for node in left for m in node.members}
        ready = [
            node
            for node in left
            if not any((h, k) in waiting and at[(h, k)] is not node for h, _ in node.hosts for k in lines[h].hard)
        ] or left[:1]
        for node in ready:
            settle(node, _choose(node, lines))
        left = [node for node in left if node.q is None]


def _choose(node: Node, lines: list[Line]) -> tuple[int, int]:
    x, y = (node.fixed[i] if node.fixed[i] is not None else nearest(node.pos[i]) for i in (0, 1))
    if not node.hosts:
        return x, y
    # 相手の線（斜めや曲線）の上に、できるだけぴったり載る格子点を近くから探す。
    tracks = [(lines[h].moved(), k) for h, k in node.hosts]
    center = np.mean([t[k] for t, k in tracks], axis=0)
    best = None
    for qx in range(math.floor(center[0]) - 1, math.floor(center[0]) + 3):
        for qy in range(math.floor(center[1]) - 1, math.floor(center[1]) + 3):
            if node.fixed[0] not in (None, qx) or node.fixed[1] not in (None, qy):
                continue
            q = np.array([qx, qy], dtype=float)
            off = max(_distance(t[max(k - 8, 0) : k + 9], q) for t, k in tracks)
            cost = 6.0 * off * off + 0.25 * float(((q - center) ** 2).sum())
            if best is None or cost < best[0] - 1e-9:
                best = (cost, qx, qy, off)
    if best is None:
        return x, y
    q = (best[1], best[2])
    for h, k in node.hosts:
        # 相手の線にも、この点を通ってもらう。
        lines[h].pin.setdefault(k, q)
    return q


# ---------------------------------------------------------------------------
# 3. 折れ線にする
# ---------------------------------------------------------------------------


def _to_stroke(line: Line) -> Stroke:
    p = line.moved()
    pins = sorted(line.pin)
    if line.closed and not pins:
        return _fit_loop(line, p)
    if line.closed and pins[0] != 0:
        # 途中から始まる輪は、決まっている点から始まるように回す。
        k = pins[0]
        p = np.concatenate([p[k:-1], p[: k + 1]])
        flats = _roll_flats(line, k)
        pins = [i - k for i in pins] + [len(p) - 1]
    else:
        flats = line.flats
    out: Stroke = [_grid(p[pins[0]])]
    for a, b in zip(pins, pins[1:]):
        section = p[a : b + 1]
        whole = any(f.lo <= a and b <= f.hi for f in flats)
        if whole or _bulge(section) < STRAIGHT:
            out.append(_grid(p[b]))
        else:
            out += _fit(section)[1:]
    return out


def _roll_flats(line: Line, k: int) -> list[Flat]:
    n = len(line.p) - 1
    out = []
    for f in line.flats:
        for shift in (-k, n - k):
            lo, hi = f.lo + shift, f.hi + shift
            if hi > 0 and lo < n:
                out.append(Flat(f.line, f.axis, lo, hi, f.value, f.length, f.at))
    return out


def _grid(v: np.ndarray) -> tuple[int, int]:
    return nearest(float(v[0])), nearest(float(v[1]))


def _bulge(p: np.ndarray) -> float:
    """両端を結ぶ線からの、いちばん大きなずれ。"""
    d = p[-1] - p[0]
    n = float(np.hypot(*d))
    if n < 1e-9:
        return float(np.hypot(*(p - p[0]).T).max())
    return float(np.abs(_cross(d[None] / n, p - p[0])).max())


def _fit_loop(line: Line, p: np.ndarray) -> Stroke:
    """角の無い輪。出っ張りの上の格子点か、いちばん線に近い格子点から始める。"""
    best = None
    for f in line.flats:
        other = 1 - f.axis
        mid = (p[f.lo, other] + p[f.hi, other]) / 2
        q = np.zeros(2)
        q[f.axis], q[other] = f.at, nearest(float(mid))
        k = f.lo + int(np.argmin(np.hypot(*(p[f.lo : f.hi + 1] - q).T)))
        off = _distance(p[max(k - 2, 0) : k + 3], q)
        key = (nearest(off * 20.0), -nearest(f.length))
        if best is None or key < best[0]:
            best = (key, k, q)
    if best is None:
        off = np.hypot(*(p - np.floor(p + 0.5)).T)
        k = int(np.argmin(off))
        best = (None, k, np.floor(p[k] + 0.5))
    _, k, q = best
    k %= len(p) - 1
    p = np.concatenate([p[k:-1], p[: k + 1]])
    p[0] = p[-1] = q
    return _fit(p)


def _fit(p: np.ndarray) -> Stroke:
    """両端が格子点の曲線を、格子点だけを通る折れ線にする。"""
    s = np.concatenate([[0.0], np.cumsum(np.hypot(*(p[1:] - p[:-1]).T))])
    total = float(s[-1])
    n = max(2, math.ceil(total / 0.35))
    ds = total / n
    at = np.arange(n + 1) * ds
    x, y = np.interp(at, s, p[:, 0]), np.interp(at, s, p[:, 1])
    first, last = _grid(p[0]), _grid(p[-1])

    cand = _candidates(x, y, at)
    qx = np.concatenate([[first[0]], cand[:, 0], [last[0]]])
    qy = np.concatenate([[first[1]], cand[:, 1], [last[1]]])
    qs = np.concatenate([[0.0], cand[:, 2], [total]])
    k = np.concatenate([[0], np.clip(np.round(cand[:, 2] / ds).astype(int), 0, n), [n]])

    # 区間ごとの「曲線から線分までのずれの 2 乗」の合計を、累積和からまとめて求める。
    def cum(v: np.ndarray) -> np.ndarray:
        return np.concatenate([[0.0], np.cumsum((v[1:] + v[:-1]) / 2 * ds)])[k]

    one, sx, sy = cum(np.ones(n + 1)), cum(x), cum(y)
    sxx, sxy, syy = cum(x * x), cum(x * y), cum(y * y)
    cx, cy = x[k], y[k]
    m = len(qx)
    cost, prev = np.full(m, np.inf), np.zeros(m, dtype=int)
    cost[0] = 0.0
    for j in range(1, m):
        i = np.arange(j)
        gap = 0.9 if 0 < j < m - 1 else 0.3
        dx, dy = qx[j] - qx[i], qy[j] - qy[i]
        ok = (qs[j] - qs[i] >= gap) & (dx * (cx[j] - cx[i]) + dy * (cy[j] - cy[i]) > 0)
        if j == m - 1 and first == last:
            ok &= i > 0
        i = i[ok]
        if not len(i):
            continue
        dx, dy = dx[ok], dy[ok]
        size = np.hypot(dx, dy)
        ex, ey = cx[j] - cx[i], cy[j] - cy[i]
        tilt = (dx * ey - dy * ex) / (size * np.hypot(ex, ey))
        nx, ny = -dy / size, dx / size
        c = nx * qx[i] + ny * qy[i]
        a0, ax, ay = one[j] - one[i], sx[j] - sx[i], sy[j] - sy[i]
        axx, axy, ayy = sxx[j] - sxx[i], sxy[j] - sxy[i], syy[j] - syy[i]
        off = nx * nx * axx + 2 * nx * ny * axy + ny * ny * ayy - 2 * c * (nx * ax + ny * ay) + c * c * a0
        # 同じ良さの候補が並んだとき、計算の誤差で選び方が変わらないように丸めておく。
        t = np.round(cost[i] + np.maximum(off, 0.0) + TILT_COST * tilt * tilt + POINT_COST, 9)
        b = int(np.argmin(t))
        cost[j], prev[j] = t[b], i[b]
    if not np.isfinite(cost[-1]):
        return [first, last]
    out, j = [], m - 1
    while j:
        out.append((int(qx[j]), int(qy[j])))
        j = int(prev[j])
    out.append(first)
    return out[::-1]


def _candidates(x: np.ndarray, y: np.ndarray, at: np.ndarray) -> np.ndarray:
    """曲線のすぐ近くの格子点。(x, y, 曲線上の位置) を位置の順に返す。"""
    fx, fy = np.floor(x), np.floor(y)
    k = np.arange(len(x))
    rows = []
    for ox in (0.0, 1.0):
        for oy in (0.0, 1.0):
            d = np.hypot(fx + ox - x, fy + oy - y)
            near = d < 0.62
            rows.append(np.stack([fx[near] + ox, fy[near] + oy, k[near], d[near]], axis=1))
    r = np.concatenate(rows)
    r = r[np.lexsort((r[:, 2], r[:, 1], r[:, 0]))]
    if not len(r):
        return np.empty((0, 3))
    # 同じ格子点でも、曲線が離れた所でもう一度通るなら（交差）、別の候補にする。
    new = np.concatenate(
        [[True], (r[1:, 0] != r[:-1, 0]) | (r[1:, 1] != r[:-1, 1]) | (r[1:, 2] - r[:-1, 2] > 8)]
    )
    group = np.cumsum(new) - 1
    order = np.lexsort((r[:, 2], r[:, 3], group))
    first = np.concatenate([[True], group[order][1:] != group[order][:-1]])
    best = r[order][first]
    q = best[:, :2]
    i = best[:, 2].astype(int)
    # 前後の線分へ垂線を下ろして、位置を細かく決める。
    pos, off = at[i].copy(), best[:, 3].copy()
    for a, b in ((np.maximum(i - 1, 0), i), (i, np.minimum(i + 1, len(x) - 1))):
        px, py = x[a], y[a]
        vx, vy = x[b] - px, y[b] - py
        size = np.maximum(vx * vx + vy * vy, 1e-12)
        t = np.clip(((q[:, 0] - px) * vx + (q[:, 1] - py) * vy) / size, 0.0, 1.0)
        d = np.hypot(px + vx * t - q[:, 0], py + vy * t - q[:, 1])
        better = d < off
        off[better] = d[better]
        pos[better] = (at[a] + (at[b] - at[a]) * t)[better]
    ok = (off < 0.5) & (pos > 0.6) & (pos < at[-1] - 0.6)
    out = np.concatenate([q[ok], pos[ok][:, None]], axis=1)
    return out[np.lexsort((out[:, 1], out[:, 0], out[:, 2]))]


# ---------------------------------------------------------------------------
# 4. まとめ
# ---------------------------------------------------------------------------


def _tidy(stroke: Stroke) -> Stroke:
    """重なった点と、直線の途中の点を取り除く。"""
    out: Stroke = []
    for q in stroke:
        if out and out[-1] == q:
            continue
        while len(out) >= 2:
            (ax, ay), (bx, by) = out[-2], out[-1]
            ux, uy, vx, vy = bx - ax, by - ay, q[0] - bx, q[1] - by
            if ux * vy == uy * vx and ux * vx + uy * vy > 0:
                out.pop()
            else:
                break
        out.append(q)
    return out


def chain(strokes: list[Stroke]) -> list[Stroke]:
    """同じ点で終わる線どうしを 1 本につなぐ。向きがいちばんまっすぐになる組から選ぶ。"""
    strokes = [s for s in strokes if len(s) > 1]
    while True:
        ends: dict[tuple[int, int], list[tuple[int, int]]] = {}
        for i, s in enumerate(strokes):
            if s[0] != s[-1]:
                ends.setdefault(s[0], []).append((i, 0))
                ends.setdefault(s[-1], []).append((i, 1))
        best = None
        for at in sorted(ends):
            here = ends[at]
            for a in range(len(here)):
                for b in range(a + 1, len(here)):
                    (i, si), (j, sj) = here[a], here[b]
                    if i == j or len(strokes[i]) + len(strokes[j]) > 250:
                        continue
                    u = _leaving(strokes[i], si)
                    v = _leaving(strokes[j], sj)
                    straight = -(u[0] * v[0] + u[1] * v[1])
                    if best is None or straight > best[0] + 1e-9:
                        best = (straight, i, si, j, sj)
        if best is None:
            return [_tidy(s) for s in strokes]
        _, i, si, j, sj = best
        a = strokes[i] if si == 1 else strokes[i][::-1]
        b = strokes[j] if sj == 0 else strokes[j][::-1]
        strokes[i] = a + b[1:]
        del strokes[j]


def _leaving(s: Stroke, side: int) -> tuple[float, float]:
    a, b = (s[0], s[1]) if side == 0 else (s[-1], s[-2])
    d = math.hypot(b[0] - a[0], b[1] - a[1])
    return (b[0] - a[0]) / d, (b[1] - a[1]) / d


def quantize(paths: list[Path], latin: bool) -> tuple[list[Stroke], list[Flat]]:
    """中心線の組（1 文字ぶん、元フォントの単位）を、`paths` と同じ順の格子点の折れ線にする。

    決めた横線・縦線も返す（点をそろえるのに使う）。`latin` なら、欧文の高さのそろえ方をする。
    """
    lines = [Line(p, latin) for p in paths]
    for n, line in enumerate(lines):
        _find_flats(n, line)
    _snap_flats(lines, latin)
    _place_nodes(lines, _find_nodes(lines, latin))
    return [_tidy(_to_stroke(line)) for line in lines], [f for line in lines for f in line.flats]
