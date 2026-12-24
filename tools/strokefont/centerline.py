"""輪郭から中心線を取り出す。

元フォントの可変フォント版は、画ごとの輪郭が重なったまま残っている（「木」なら 4 本）。
重なりをつぶさずに **輪郭の組ごとに** 中心線を求めるので、T 字や十字で線が引っ張られて曲がることが無い。
1 つの輪郭に複数の線が入っているもの（E・R・m など）だけ、分かれ目を作り直す。

流れ（`analyze` が全体）:

1. `outlines`      … 輪郭を等間隔の点にする
2. `make_groups`   … 塗りの輪郭と、その中の穴を組にする
3. `Skeleton`      … 点のボロノイ図から中軸を取る
4. `classify`      … 線・点・塗りつぶしを見分ける。塗りつぶしは中心線にしない
5. `GroupTracer`   … 角へ伸びる枝（ひげ）を捨て、分かれ目と角のまわりを引き直し、端を輪郭まで伸ばす
6. `Joiner`        … 別の画に食い込んでいる端を、相手の中心線にぴったり載せる

長さの単位は元フォントのもの（1000 = 全角 1 文字）。
"""

from __future__ import annotations

import heapq
import math
from dataclasses import dataclass, field

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components
from scipy.spatial import Voronoi

# 輪郭を点にする間隔。中軸の位置の誤差は STEP² / (8 × 線の太さ) ≒ 0.07 で、書き出しの 1 目盛（8.7）より十分小さい。
STEP = 4.0
# 元フォントの線の太さの目安。塗りの見分けや、組ごとの太さが測れないときに使う。
NOMINAL_WIDTH = 30.0
# これより急に折れている点を角とみなす。
CORNER_TURN = math.radians(12.0)
# 両側の縁の向きの差がこれより小さければ、平行（= 線の途中）とみなす。
PARALLEL = math.radians(9.0)


# ---------------------------------------------------------------------------
# 小さな道具
# ---------------------------------------------------------------------------


def _unit(v: np.ndarray) -> np.ndarray:
    n = np.hypot(v[..., 0], v[..., 1])
    return v / np.where(n > 0.0, n, 1.0)[..., None]


def _cross(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    return a[..., 0] * b[..., 1] - a[..., 1] * b[..., 0]


def _angle_between(a: np.ndarray, b: np.ndarray) -> float:
    """2 つの単位ベクトルのなす角（0〜π）。"""
    return abs(math.atan2(float(_cross(a, b)), float(a @ b)))


def winding(q: np.ndarray, polygons: list[np.ndarray]) -> np.ndarray:
    """点 `q` のまわりを多角形の組が何回まわるか（非ゼロなら塗られる）。"""
    total = np.zeros(len(q), dtype=np.int64)
    qx, qy = q[:, 0:1], q[:, 1:2]
    for poly in polygons:
        a, b = poly, np.roll(poly, -1, axis=0)
        ax, ay, bx, by = a[:, 0], a[:, 1], b[:, 0], b[:, 1]
        up = (ay <= qy) & (by > qy)
        down = (ay > qy) & (by <= qy)
        side = (bx - ax) * (qy - ay) - (qx - ax) * (by - ay)
        total += (up & (side > 0)).sum(axis=1) - (down & (side < 0)).sum(axis=1)
    return total


# ---------------------------------------------------------------------------
# 1. 輪郭
# ---------------------------------------------------------------------------


@dataclass
class Contour:
    """等間隔の点にした輪郭 1 本。塗りは左まわり、穴は右まわりにそろえる。"""

    p: np.ndarray  # (n, 2) 点
    t: np.ndarray  # (n, 2) 進む向き
    turn: np.ndarray  # (n,) その点で折れる角。滑らかな点は 0、左へ折れると正
    area: float  # 符号つきの面積（左まわりが正）

    def reversed(self) -> "Contour":
        # 並びを逆にすると、向きも折れる向きも逆になる。
        return Contour(self.p[::-1], -self.t[::-1], -self.turn[::-1], -self.area)


def _cubic(c: np.ndarray, t: np.ndarray) -> np.ndarray:
    u = 1.0 - t
    b = np.stack([u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t], axis=1)
    return b @ c


def _cubic_dir(c: np.ndarray, t: np.ndarray) -> np.ndarray:
    u = 1.0 - t
    b = np.stack([3 * u * u, 6 * u * t, 3 * t * t], axis=1)
    d = b @ (c[1:] - c[:-1])
    # 制御点が端点と重なっていると、そこで微分が 0 になる。少し内側の向きで代える。
    n = np.hypot(d[:, 0], d[:, 1])
    if (n < 0.5).any():
        chord = _cubic(c, np.minimum(t + 0.01, 1.0)) - _cubic(c, np.maximum(t - 0.01, 0.0))
        d = np.where((n < 0.5)[:, None], chord, d)
    return _unit(d)


def outlines(commands: list[tuple[str, tuple]]) -> list[Contour]:
    """ペンの命令列（moveTo / lineTo / curveTo / closePath）を等間隔の点の輪郭にする。"""
    contours: list[Contour] = []
    seen: set[frozenset] = set()
    segments: list[np.ndarray] = []
    start = here = None
    for op, args in commands:
        if op == "moveTo":
            segments, start, here = [], args[0], args[0]
        elif op == "lineTo":
            segments.append(np.array([here, args[0]], dtype=float))
            here = args[0]
        elif op == "curveTo":
            segments.append(np.array([here, *args], dtype=float))
            here = args[-1]
        elif op in ("closePath", "endPath"):
            if here != start:
                segments.append(np.array([here, start], dtype=float))
            # 同じ輪郭が 2 回入っている字がある（☀ ㈩ ㍅ 奤）。
            shape = frozenset(tuple(p) for s in segments for p in s)
            contour = _sample(segments) if shape not in seen else None
            seen.add(shape)
            if contour is not None:
                contours.append(contour)
        else:
            raise ValueError(f"知らないペンの命令です: {op}")
    if not contours:
        return []
    # TrueType 系は塗りが右まわり。いちばん大きい輪郭は必ず塗りなので、それが左まわりになる側へそろえる。
    if max(contours, key=lambda c: abs(c.area)).area < 0:
        contours = [c.reversed() for c in contours]
    return contours


def _sample(segments: list[np.ndarray]) -> Contour | None:
    pts, tans, turns = [], [], []
    segments = [s for s in segments if np.ptp(s, axis=0).max() > 0.01]
    if not segments:
        return None
    ends = []
    for s in segments:
        if len(s) == 2:
            length = math.hypot(*(s[1] - s[0]))
            n = max(1, math.ceil(length / STEP))
            t = np.arange(n) / n
            pts.append(s[0] + (s[1] - s[0]) * t[:, None])
            d = np.repeat(_unit(s[1] - s[0])[None], n, axis=0)
            ends.append(d[-1])
        else:
            fine = np.linspace(0.0, 1.0, 33)
            q = _cubic(s, fine)
            along = np.concatenate([[0.0], np.cumsum(np.hypot(*(q[1:] - q[:-1]).T))])
            n = max(1, math.ceil(along[-1] / STEP))
            t = np.interp(np.arange(n) / n * along[-1], along, fine)
            pts.append(_cubic(s, t))
            d = _cubic_dir(s, t)
            ends.append(_cubic_dir(s, np.array([1.0]))[0])
        tans.append(d)
        turns.append(np.zeros(n))
    for k, d in enumerate(tans):
        before, after = ends[k - 1], d[0].copy()
        turn = math.atan2(float(_cross(before, after)), float(before @ after))
        if abs(turn) > CORNER_TURN:
            turns[k][0] = turn
        d[0] = _unit(before + after) if abs(turn) < 3.0 else after
    p = np.concatenate(pts)
    if len(p) < 3:
        return None
    area = float(_cross(p, np.roll(p, -1, axis=0)).sum() / 2.0)
    return Contour(p, np.concatenate(tans), np.concatenate(turns), area)


# ---------------------------------------------------------------------------
# 2. 塗りと穴の組
# ---------------------------------------------------------------------------


@dataclass
class Group:
    """塗りの輪郭 1 本と、その中の穴。"""

    contours: list[Contour]

    def __post_init__(self) -> None:
        self.polygons = [c.p for c in self.contours]
        p = self.contours[0].p
        self.lo, self.hi = p.min(axis=0), p.max(axis=0)

    @property
    def area(self) -> float:
        return sum(c.area for c in self.contours)

    def contains(self, q: np.ndarray) -> np.ndarray:
        q = np.atleast_2d(q)
        near = ((q >= self.lo - 1.0) & (q <= self.hi + 1.0)).all(axis=1)
        out = np.zeros(len(q), dtype=bool)
        if near.any():
            out[near] = winding(q[near], self.polygons) != 0
        return out

    def exit_distance(self, p: np.ndarray, u: np.ndarray, limit: float) -> float:
        """中の点 `p` から向き `u` へ進んで、輪郭を出るまでの距離（`limit` で打ち切り）。"""
        hits = []
        for poly in self.polygons:
            a = poly - p
            b = np.roll(a, -1, axis=0)
            ca, cb = _cross(u, a), _cross(u, b)
            k = np.nonzero((ca <= 0) != (cb <= 0))[0]
            w = ca[k] / (ca[k] - cb[k])
            hits.append((a[k] + (b[k] - a[k]) * w[:, None]) @ u)
        for d in np.sort(np.concatenate(hits)):
            if d > 0.0 and not self.contains(p + u * (d + 0.5))[0]:
                return min(float(d), limit)
        return limit


def make_groups(contours: list[Contour]) -> list[Group]:
    fill = [c.area > 0 for c in contours]
    inked = [c.p for c, f in zip(contours, fill) if f]
    if not all(f or _painted_inside(c, inked) for c, f in zip(contours, fill)):
        # 塗りの外に穴がある。部品ごと向きが逆の字（㈩ ㋀ 臦 など 8 字）なので、内側が塗られるかどうかで決める。
        fill = [_painted_inside(c, [c.p for c in contours]) for c in contours]
    solids = [c if c.area > 0 else c.reversed() for c, f in zip(contours, fill) if f]
    holes: list[list[Contour]] = [[] for _ in solids]
    for hole in (c if c.area < 0 else c.reversed() for c, f in zip(contours, fill) if not f):
        inside = [
            k
            for k, s in enumerate(solids)
            if s.area > -hole.area and (winding(hole.p[:1], [s.p]) != 0)[0]
        ]
        if inside:
            holes[min(inside, key=lambda k: solids[k].area)].append(hole)
    return [Group([s, *h]) for s, h in zip(solids, holes)]


def _painted_inside(c: Contour, polygons: list[np.ndarray]) -> bool:
    """輪郭 `c` のすぐ内側が、`polygons` を塗ったときに（大部分で）塗られるか。"""
    k = slice(None, None, max(1, len(c.p) // 32))
    left = np.stack([-c.t[k, 1], c.t[k, 0]], axis=1)
    return bool((winding(c.p[k] + math.copysign(1.0, c.area) * left, polygons) != 0).mean() > 0.5)


# ---------------------------------------------------------------------------
# 3. 中軸
# ---------------------------------------------------------------------------


class Skeleton:
    """組の中軸。辺ごとに、両側で触れている輪郭の点（生成点）を覚えておく。"""

    def __init__(self, group: Group):
        p = np.concatenate([c.p for c in group.contours])
        t = np.concatenate([c.t for c in group.contours])
        turn = np.concatenate([c.turn for c in group.contours])
        # 自分自身と重なる輪郭（「め」や「&」）では、重なりの中に入った輪郭は縁ではない。
        outside = p + np.stack([t[:, 1], -t[:, 0]], axis=1) * 0.5
        rim = ~group.contains(outside[::3])
        # 重なりは線の太さより長く続くので、飛び飛びに見て無ければ、どこにも無い。
        rim = np.ones(len(p), dtype=bool) if rim.all() else ~group.contains(outside)
        reflex = turn < -CORNER_TURN
        # 縁が途切れた所は、2 本の輪郭が交わってできた内側の角にあたる。
        k = 0
        for c in group.contours:
            m = slice(k, k + len(c.p))
            r = rim[m]
            reflex[m] |= r & ~(np.roll(r, 1) & np.roll(r, -1))
            k += len(c.p)
        p, t, turn, reflex = p[rim], t[rim], turn[rim], reflex[rim]
        self.rim = rim
        self.p, self.t = p, t
        self.reflex = reflex
        self.corner = reflex | (np.abs(turn) > CORNER_TURN)

        vor = Voronoi(p)
        v = vor.vertices
        rv = np.asarray(vor.ridge_vertices, dtype=np.int64)
        rp = np.asarray(vor.ridge_points, dtype=np.int64)
        inside = np.append(self._vertices_inside(group, v, rv, rp), False)  # 添字 -1（無限遠）は外
        keep = inside[rv].all(axis=1)
        rv, rp = rv[keep], rp[keep]
        self.v = v
        self.rv, self.rp = rv, rp
        d = p[rp[:, 0]] - p[rp[:, 1]]
        self.chord = np.hypot(d[:, 0], d[:, 1])
        q = v[rv]
        self.length = np.hypot(*(q[:, 0] - q[:, 1]).T)
        a = p[rp[:, 0]]
        self.radius = (np.hypot(*(q[:, 0] - a).T) + np.hypot(*(q[:, 1] - a).T)) / 2.0
        # 両側の点を結ぶ長さ / 直径。平行な縁にはさまれた所で 1、角へ伸びる枝では cos(角 / 2)。
        self.ratio = self.chord / np.maximum(2.0 * self.radius, 1e-6)
        self.max_radius = float(self.radius.max()) if len(rv) else 0.0
        # 両側の縁の向きの差。平行なら 0
        ta, tb = t[rp[:, 0]], -t[rp[:, 1]]
        self.taper = np.abs(np.arctan2(_cross(ta, tb), (ta * tb).sum(axis=1)))
        self.parallel = (self.ratio > 0.985) & (self.chord > 8.0)
        self.width = self._median_width()

    def _vertices_inside(self, group: Group, v: np.ndarray, rv: np.ndarray, rp: np.ndarray) -> np.ndarray:
        """ボロノイの頂点が塗りの中にあるか。

        ほとんどの頂点は、いちばん近い輪郭の点の左右どちらにあるかで決まる（塗りは進む向きの左）。
        角のそばなど、はっきりしないものだけ、まわる回数を数える（全部数えると、ここがいちばん遅い）。
        """
        near = np.zeros(len(v) + 1, dtype=np.int64)
        near[rv[:, 0]] = rp[:, 0]
        near[rv[:, 1]] = rp[:, 0]
        near = near[:-1]
        side = _cross(self.t[near], _unit(v - self.p[near]))
        # まっすぐに並んだ点からは、はるか遠くの頂点もできる。その左右は当てにならない。
        inside = (side > 0.0) & ((v > group.lo) & (v < group.hi)).all(axis=1)
        unsure = self.corner[near] | (np.abs(side) < 0.9)
        inside[unsure] = group.contains(v[unsure])
        return inside

    def inset(self) -> np.ndarray:
        """塗りつぶしの輪郭を、縁からどれだけ内側に引くか。`group` の輪郭の点の順。

        線の太さの半分だけ引っ込めると、□ と ■、○ と ● の外側の線が同じ所に来る。
        それより細い所（◐ の輪など）では、両側の線が入れ違わないように、真ん中の少し手前で止める。
        """
        ok = self.ratio > 0.97
        near = np.full(len(self.p), np.inf)
        for side in (0, 1):
            np.minimum.at(near, self.rp[ok, side], self.radius[ok])
        out = np.full(len(self.rim), NOMINAL_WIDTH / 2.0)
        out[self.rim] = np.minimum(out[self.rim], 0.94 * near)
        return out

    def _median_width(self) -> float:
        ok = self.parallel
        if self.length[ok].sum() < 1.0:
            return NOMINAL_WIDTH
        order = np.argsort(self.chord[ok], kind="stable")
        total = np.cumsum(self.length[ok][order])
        return float(self.chord[ok][order][np.searchsorted(total, total[-1] / 2.0)])


@dataclass
class Chain:
    """分かれ目と分かれ目（または端）の間の、枝分かれの無い中軸。"""

    nodes: list[int]
    edges: list[int]

    def reversed(self) -> "Chain":
        return Chain(self.nodes[::-1], self.edges[::-1])


def _chains(edges: set[int], rv: np.ndarray) -> tuple[list[Chain], dict[int, list[int]]]:
    """辺の集まりを、次数 2 の点でつないだ鎖に分ける。"""
    at: dict[int, list[int]] = {}
    for e in sorted(edges):
        for n in (int(rv[e, 0]), int(rv[e, 1])):
            at.setdefault(n, []).append(e)

    def other(e: int, n: int) -> int:
        a, b = int(rv[e, 0]), int(rv[e, 1])
        return b if a == n else a

    chains: list[Chain] = []
    used: set[int] = set()

    def walk(n: int, e: int) -> Chain:
        nodes, path = [n], []
        while True:
            used.add(e)
            path.append(e)
            n = other(e, n)
            nodes.append(n)
            if len(at[n]) != 2:
                break
            nxt = at[n][0] if at[n][1] == e else at[n][1]
            if nxt in used:
                break
            e = nxt
        return Chain(nodes, path)

    for n in sorted(at):
        if len(at[n]) != 2:
            for e in at[n]:
                if e not in used:
                    chains.append(walk(n, e))
    for e in sorted(edges):  # 残りは輪
        if e not in used:
            chains.append(walk(int(rv[e, 0]), e))
    return chains, at


def _prune(edges: set[int], sk: Skeleton) -> tuple[list[Chain], dict[int, list[int]]]:
    """角へ向かって伸びるだけの枝（ひげ）を、短いものから順に捨てる。

    見分け方は 2 つ。どちらも「枝の先の円が、分かれ目の円からどれだけはみ出すか」を長さとする。

    - 線の太さの半分も出ていない枝は、線ではなく角の丸め残し
    - もう少し長くても、先へ行くほど一定の割合で細くなる枝は、鋭い角へ向かう枝。
      本物の線なら、分かれ目を離れたところで太さが一定になる

    どちらでも、先まで太さがほぼ変わらず、両側の縁がほぼ平行なら本物の線なので残す（「a」の右下の足など）。
    点や濁点のような短い線は別の輪郭なので、分かれ目が無く、ここでは捨てられない。
    """
    radius = {}
    for e in edges:
        for n in (int(sk.rv[e, 0]), int(sk.rv[e, 1])):
            radius[n] = float(np.hypot(*(sk.v[n] - sk.p[sk.rp[e, 0]])))
    while True:
        chains, at = _chains(edges, sk.rv)
        short: dict[int, tuple[float, Chain]] = {}  # 分かれ目ごとに、いちばん短いひげ
        for c in chains:
            if len(at[c.nodes[0]]) == 1:
                c = c.reversed()
            tip, root = c.nodes[-1], c.nodes[0]
            if len(at[tip]) != 1 or len(at[root]) < 3:
                continue
            out = float(np.hypot(*(sk.v[tip] - sk.v[root]))) + radius[tip] - radius[root]
            along = np.concatenate([[0.0], np.cumsum(sk.length[c.edges])])
            k = int(np.searchsorted(along, along[-1] * 0.4))
            slope = (radius[tip] - radius[c.nodes[k]]) / max(along[-1] - along[k], 1e-6)
            limit = 2.5 if slope < -0.12 else 0.45
            end = c.edges[-3:]
            if out > 0.45 * sk.width and sk.ratio[end].min() > 0.97 and sk.chord[end].min() > 0.75 * sk.width:
                continue
            if out < limit * sk.width and (root not in short or out < short[root][0]):
                short[root] = (out, c)
        if not short:
            return chains, at
        # 1 本捨てると、残った枝がつながって長くなることがあるので、分かれ目ごとに 1 本ずつ。
        for _, c in short.values():
            edges = edges - set(c.edges)


def _connected(edges: set[int], sk: Skeleton) -> list[set[int]]:
    """辺の集まりを、つながっているものどうしに分ける。"""
    e = np.array(sorted(edges))
    a, b = sk.rv[e].T
    n = len(sk.v)
    _, label = connected_components(coo_matrix((np.ones(len(e)), (a, b)), shape=(n, n)), directed=False)
    parts: dict[int, set[int]] = {}
    for k, part in zip(e.tolist(), label[a].tolist()):
        parts.setdefault(part, set()).add(k)
    return list(parts.values())


# ---------------------------------------------------------------------------
# 4. 分かれ目と角を作り直す
# ---------------------------------------------------------------------------


@dataclass
class Run:
    """分かれ目や角の影響を受けていない、素直な中心線の区間。"""

    p: np.ndarray  # (n, 2) 点
    t: np.ndarray  # (n - 1, 2) 点と点の間で進む向き

    @property
    def length(self) -> float:
        return float(np.hypot(*(self.p[1:] - self.p[:-1]).T).sum())


@dataclass
class Arm:
    """区間の端。`u` は区間の外へ向かう向き、`k` はそちらへ進むときの曲がり（左が正）。"""

    run: int
    side: int  # 0 = 始め、1 = 終わり
    p: np.ndarray
    u: np.ndarray
    k: float

    def ahead(self, dist: np.ndarray) -> np.ndarray:
        """同じ曲がりのまま `dist` だけ先へ伸ばした点。"""
        n = np.array([-self.u[1], self.u[0]])
        d = np.atleast_1d(dist)[:, None]
        return self.p + self.u * d + n * (0.5 * self.k * d * d)


@dataclass
class Path:
    """できあがった中心線 1 本。`corner` は折れたままにする点（両端を含む）。"""

    p: np.ndarray
    corner: np.ndarray
    closed: bool = False
    group: int = -1
    width: float = NOMINAL_WIDTH
    # 端がまだどこにもつながっていないか（始め・終わり）
    free: list[bool] = field(default_factory=lambda: [True, True])

    def end(self, side: int) -> tuple[np.ndarray, np.ndarray]:
        """端の点と、外へ向かう向き。"""
        q = self.p if side == 1 else self.p[::-1]
        # 端のごく近くは輪郭の丸めの影響があるので、少し手前から測る。
        back = np.hypot(*(q - q[-1]).T)
        far = np.nonzero(back > 6.0)[0]
        k = far[-1] if len(far) else 0
        return q[-1], _unit(q[-1] - q[k])

    def length(self) -> float:
        return float(np.hypot(*(self.p[1:] - self.p[:-1]).T).sum())


def _hermite(p0: np.ndarray, u0: np.ndarray, p1: np.ndarray, u1: np.ndarray) -> np.ndarray:
    """2 点をなめらかにつなぐ曲線の、途中の点。"""
    d = float(np.hypot(*(p1 - p0)))
    n = int(d / STEP)
    if n < 1:
        return np.empty((0, 2))
    t = (np.arange(1, n + 1) / (n + 1))[:, None]
    h00 = 2 * t**3 - 3 * t**2 + 1
    h10 = t**3 - 2 * t**2 + t
    h01 = -2 * t**3 + 3 * t**2
    h11 = t**3 - t**2
    return h00 * p0 + h10 * d * u0 + h01 * p1 + h11 * d * u1


def _polyline_crossings(a: np.ndarray, b: np.ndarray) -> list[tuple[float, float, np.ndarray]]:
    """折れ線どうしの交点。(a 上の位置, b 上の位置, 点) を a の順に返す。位置は「添字 + 小数」。"""
    if len(a) < 2 or len(b) < 2:
        return []
    p, r = a[:-1, None], (a[1:] - a[:-1])[:, None]
    q, s = b[None, :-1], (b[1:] - b[:-1])[None]
    den = _cross(r, s)
    ok = np.abs(den) > 1e-12
    den = np.where(ok, den, 1.0)
    t = _cross(q - p, s) / den
    w = _cross(q - p, r) / den
    hit = ok & (t >= 0) & (t <= 1) & (w >= 0) & (w <= 1)
    out = []
    for i, j in zip(*np.nonzero(hit)):
        out.append((i + t[i, j], j + w[i, j], a[i] + (a[i + 1] - a[i]) * t[i, j]))
    out.sort(key=lambda h: h[0])
    return out


class GroupTracer:
    """組 1 つの中心線を、つながった `Path` の並びにする。"""

    def __init__(self, group: Group, sk: Skeleton):
        self.group, self.sk = group, sk
        self.w = sk.width
        self.runs: list[Run] = []
        # (区間, 側) → (相手の区間, 側, 間の点, その点が角か)
        self.link: dict[tuple[int, int], tuple[int, int, np.ndarray, np.ndarray]] = {}
        # (区間, 側) → 突き当たるまでの点
        self.stop: dict[tuple[int, int], np.ndarray] = {}

    # -- 中軸 → 素直な区間 --------------------------------------------------

    def trace(self) -> list[Path]:
        sk, w = self.sk, self.w
        strong = (
            (sk.chord >= 0.8 * w)
            | ((sk.chord >= 0.6 * w) & (sk.ratio >= 0.85))
            | ((sk.chord >= 8.0) & (sk.ratio >= 0.97))
        )
        edges = {int(e) for e in np.nonzero(strong)[0]}
        if not edges:
            return []
        edges = self._bridge(edges)
        chains, at = _prune(edges, sk)
        clusters = {n: n for n in at if len(at[n]) >= 3}

        def find(n: int) -> int:
            while clusters[n] != n:
                n = clusters[n]
            return n

        arms: dict[int, list[Arm]] = {}
        for c in chains:
            closed = c.nodes[0] == c.nodes[-1] and c.nodes[0] not in clusters
            head, tail = c.nodes[0], c.nodes[-1]
            spans = self._clean_spans(c, closed, head in clusters, tail in clusters)
            if not spans:
                if head in clusters and tail in clusters:
                    a, b = find(head), find(tail)
                    clusters[max(a, b)] = min(a, b)
                    arms.setdefault(min(a, b), [])
                continue
            ids = []
            for nodes, chain_edges in spans:
                self.runs.append(self._make_run(nodes, chain_edges))
                ids.append(len(self.runs) - 1)
            for a, b in zip(ids, ids[1:]):
                self._join_two(self._arm(a, 1), self._arm(b, 0))
            if closed:
                if len(spans) == 1 and spans[0][0][0] == spans[0][0][-1]:
                    r = self.runs[ids[0]]  # 角の無い輪。始点と終点の重なりは、組み立てるときに閉じる
                    r.p = r.p[:-1]
                    self.link[(ids[0], 1)] = (ids[0], 0, np.empty((0, 2)), np.empty(0, dtype=bool))
                    self.link[(ids[0], 0)] = (ids[0], 1, np.empty((0, 2)), np.empty(0, dtype=bool))
                else:
                    self._join_two(self._arm(ids[-1], 1), self._arm(ids[0], 0))
                continue
            if head in clusters:
                arms.setdefault(head, []).append(self._arm(ids[0], 0))
            if tail in clusters:
                arms.setdefault(tail, []).append(self._arm(ids[-1], 1))
        merged: dict[int, list[Arm]] = {}
        for n in sorted(arms):
            merged.setdefault(find(n), []).extend(arms[n])
        for n in sorted(merged):
            center = np.mean([sk.v[m] for m in sorted(clusters) if find(m) == n], axis=0)
            self._resolve(merged[n], center)
        return self._assemble()

    def _bridge(self, edges: set[int]) -> set[int]:
        """中軸が細い所で切れていたら、中を通っていちばん太い道でつなぎ直す。

        太さの 0.4 倍より細い首はつながない。「ね」の折れのように、別の画の下に隠れた所だけにあり、
        見えている形としては切れている（あとで `Joiner` がその画に載せる）。
        """
        sk = self.sk
        parts = _connected(edges, sk)
        size = [float(sk.length[sorted(p)].sum()) for p in parts]
        big = max(size)
        parts = [p for p, s in zip(parts, size) if s >= 0.35 * self.w or s == big]
        done: list[set[int]] = []
        while len(parts) > 1:
            path = self._thickest_path(parts[0], parts[1:])
            if path is None:
                done.append(parts.pop(0))
                continue
            merged = parts[0] | path
            nodes = {int(n) for e in merged for n in sk.rv[e]}
            rest = []
            for p in parts[1:]:
                if any(int(n) in nodes for e in p for n in sk.rv[e]):
                    merged |= p
                else:
                    rest.append(p)
            parts = [merged, *rest]
        return set().union(*done, *parts)

    def _thickest_path(self, src: set[int], others: list[set[int]]) -> set[int] | None:
        sk = self.sk
        cost = sk.length * (1.0 + 4.0 * (1.0 - np.minimum(sk.ratio, 1.0))) * self.w / np.maximum(sk.chord, 1.0)
        at: dict[int, list[int]] = {}
        for e in range(len(sk.rv)):
            if sk.chord[e] >= 0.4 * self.w and sk.ratio[e] > 0.6:
                at.setdefault(int(sk.rv[e, 0]), []).append(e)
                at.setdefault(int(sk.rv[e, 1]), []).append(e)
        goal = {int(n) for p in others for e in p for n in sk.rv[e]}
        heap = [(0.0, n, -1) for n in sorted({int(n) for e in src for n in sk.rv[e]})]
        heapq.heapify(heap)
        via: dict[int, int] = {}
        while heap:
            d, n, e = heapq.heappop(heap)
            if n in via:
                continue
            via[n] = e
            if n in goal:
                path = set()
                while via[n] >= 0:
                    e = via[n]
                    path.add(e)
                    n = int(sk.rv[e, 0]) if int(sk.rv[e, 1]) == n else int(sk.rv[e, 1])
                return path
            for f in at.get(n, []):
                m = int(sk.rv[f, 0]) if int(sk.rv[f, 1]) == n else int(sk.rv[f, 1])
                if m not in via:
                    heapq.heappush(heap, (d + float(cost[f]), m, f))
        return None

    def _clean_spans(
        self, c: Chain, closed: bool, forks: bool, joins: bool
    ) -> list[tuple[list[int], list[int]]]:
        """鎖から、内側の角や輪郭の端に触れていない区間だけを取り出す。

        `forks` / `joins` は、鎖の始め / 終わりが分かれ目かどうか。
        """
        sk = self.sk
        e = np.array(c.edges)
        g = sk.rp[e]
        clean = ~(sk.reflex[g].any(axis=1) | (sk.ratio[e] < 0.97))
        # 分かれ目の近くで両側の縁が平行でない所は、2 本の線が分かれきっていない。
        taper = sk.taper[e] > PARALLEL
        along = np.cumsum(sk.length[e])
        if forks:
            clean &= ~(taper & (along < 4.0 * self.w))
            clean[: self._settling(sk.chord[e], sk.length[e], clean)] = False
        if joins:
            clean &= ~(taper & (along[-1] - along < 4.0 * self.w))
            clean[len(e) - self._settling(sk.chord[e][::-1], sk.length[e][::-1], clean[::-1]) :] = False
        if forks != joins and not clean.any():
            # 「ª」や「ⓓ」の足のように、合流しきらないうちに終わる短い線。先のほうだけを使う。
            tip = along > 0.5 * along[-1] if forks else along < 0.5 * along[-1]
            clean = tip & (sk.ratio[e] >= 0.97)
        nodes, edges = list(c.nodes), list(c.edges)
        if closed and not clean.all():
            # 輪は、角のところから始まるように回しておく。
            k = int(np.nonzero(~clean)[0][0])
            edges = edges[k:] + edges[:k]
            nodes = nodes[k:-1] + nodes[: k + 1]
            clean = np.roll(clean, -k)
        spans = []
        k = 0
        while k < len(edges):
            if not clean[k]:
                k += 1
                continue
            m = k
            while m < len(edges) and clean[m]:
                m += 1
            if sk.length[edges[k:m]].sum() >= 0.12 * self.w:
                spans.append((nodes[k : m + 1], edges[k:m]))
            k = m
        return spans

    def _settling(self, chord: np.ndarray, length: np.ndarray, clean: np.ndarray) -> int:
        """分かれ目から何本めの辺で、線が元の太さに戻るか。

        浅い角度で合流する所（「n」の弧の付け根など）は、2 本ぶんの太さから少しずつ細くなる。
        元の太さに戻るまでは、中軸はどちらの線の中心でもない。
        """
        if not clean.any():
            return 0
        lo = int(np.argmax(clean))
        hi = lo + int(np.argmin(np.append(clean[lo:], False)))
        along = np.cumsum(length)
        # もともと少し太い線（「E」の縦線）や、途中で太さの変わる線（「8」）もある。
        # その線の細いほうの太さから試し、遠くまで行かないと戻らないなら、もっと太いほうを基準にする。
        for q in (0.2, 0.5, 0.8):
            own = min(1.25 * self.w, max(0.95 * self.w, float(np.quantile(chord[lo:hi], q))))
            wide = chord[lo:hi] > 1.1 * own
            k = lo + int(np.argmin(wide))
            if not wide.all() and along[k] < 4.0 * self.w:
                return k
        return 0

    def _make_run(self, nodes: list[int], edges: list[int]) -> Run:
        sk = self.sk
        p = sk.v[nodes]
        g = sk.rp[edges]
        # 中心線の向きは、両側の輪郭の向き（互いに逆）の平均。点のがたつきの影響を受けない。
        t = sk.t[g[:, 0]] - sk.t[g[:, 1]]
        t[sk.corner[g[:, 0]]] = -sk.t[g[:, 1]][sk.corner[g[:, 0]]]
        both = sk.corner[g].all(axis=1)
        t[sk.corner[g[:, 1]]] = sk.t[g[:, 0]][sk.corner[g[:, 1]]]
        # 前後の点どうしの向きに合わせて、進む側へそろえる（隣の点だけでは、がたつきで逆を向くことがある）。
        n = len(p)
        ahead = p[np.minimum(np.arange(1, n) + 3, n - 1)] - p[np.maximum(np.arange(n - 1) - 3, 0)]
        t[both] = ahead[both]
        t = _unit(t) * np.where((t * ahead).sum(axis=1) < 0, -1.0, 1.0)[:, None]
        return Run(p, t)

    def _arm(self, run: int, side: int) -> Arm:
        r = self.runs[run]
        p, t = (r.p, r.t) if side == 1 else (r.p[::-1], -r.t[::-1])
        step = np.hypot(*(p[1:] - p[:-1]).T)
        s = np.cumsum(step[::-1])[::-1] - step / 2.0  # 端からの道のり
        near = s <= 1.6 * self.w
        if not near.any():
            near[-1] = True
        s, t, step = -s[near], t[near], step[near] + 1e-6
        # 向きの変わり方を直線で当てはめる。外れた点（角の近くの輪郭を拾ったもの）は除いて当て直す。
        base = _unit((t * step[:, None]).sum(axis=0))
        ang = np.arctan2(_cross(base[None], t), t @ base)
        use = np.ones(len(s), dtype=bool)
        a0 = k = 0.0
        for _ in range(3):
            w, x, y = step[use], s[use], ang[use]
            mx, my = float(w @ x / w.sum()), float(w @ y / w.sum())
            var = float(w @ (x - mx) ** 2)
            k = float(w @ ((x - mx) * (y - my))) / var if var > (0.15 * self.w) ** 2 * w.sum() else 0.0
            a0 = my - k * mx
            off = np.abs(ang - (a0 + k * s))
            keep = off <= max(0.06, 2.5 * float(np.median(off[use])))
            if keep.sum() < 2 or (keep == use).all():
                break
            use = keep
        k = max(-1.2 / self.w, min(1.2 / self.w, k))
        if abs(k) * 40.0 * self.w < 1.0:
            k = 0.0
        u = base * math.cos(a0) + np.array([-base[1], base[0]]) * math.sin(a0)
        return Arm(run, side, p[-1], u, k)

    # -- つなぐ --------------------------------------------------------------

    def _connect(self, a: Arm, b: Arm, pts: np.ndarray, corner: np.ndarray) -> None:
        self.link[(a.run, a.side)] = (b.run, b.side, pts, corner)
        self.link[(b.run, b.side)] = (a.run, a.side, pts[::-1], corner[::-1])

    def _join_two(self, a: Arm, b: Arm) -> None:
        """2 本の端をつなぐ。向きがそろっていればなめらかに、そうでなければ角で。"""
        turn = _angle_between(a.u, -b.u)
        if turn > math.radians(22.0):
            x = self._meeting_point(a, b)
            if x is None and turn > math.radians(120.0):  # 鋭すぎて、交わるのがはるか先
                x = (a.p + b.p) / 2.0 + _unit(a.u + b.u) * 4.0 * self.w
            if x is not None:
                if not self.group.contains(x)[0]:
                    x = self._cut_corner(a, b, x)
                    self._aim(a, x)
                    self._aim(b, x)
                self._connect(a, b, x[None], np.array([True]))
                return
        pts = _hermite(a.p, a.u, b.p, -b.u)
        self._connect(a, b, pts, np.zeros(len(pts), dtype=bool))

    def _meeting_point(self, a: Arm, b: Arm) -> np.ndarray | None:
        reach = np.linspace(0.0, 4.0 * self.w, 81)
        hits = _polyline_crossings(a.ahead(reach), b.ahead(reach))
        if hits:
            return min(hits, key=lambda h: h[0] + h[1])[2]
        den = float(_cross(a.u, b.u))
        if abs(den) < 0.05:
            return None
        t = float(_cross(b.p - a.p, b.u)) / den
        s = float(_cross(b.p - a.p, a.u)) / den
        if -0.6 * self.w < t < 4.0 * self.w and -0.6 * self.w < s < 4.0 * self.w:
            return a.p + a.u * t
        return None

    def _cut_corner(self, a: Arm, b: Arm, x: np.ndarray) -> np.ndarray:
        """「M」の肩のように先を平らに切ってある角では、中心線の交点 `x` が輪郭の外へ出る。縁まで戻す。"""
        straight = [c for c in (a, b) if np.abs(c.u).min() < math.sin(math.radians(1.5))]
        if len(straight) == 1:  # 縦線・横線は傾けたくないので、その線の上に置く
            c = straight[0]
            return c.p + c.u * self.group.exit_distance(c.p, c.u, 4.0 * self.w)
        q = x + ((a.p + b.p) / 2.0 - x) * np.linspace(0.0, 1.0, 41)[:, None]
        inside = np.nonzero(self.group.contains(q))[0]
        return q[inside[0]] if len(inside) else x

    def _aim(self, a: Arm, x: np.ndarray) -> None:
        """区間を、反対の端を軸に少し振って、延長が `x` を通るようにする（まっすぐな線は、まっすぐなまま）。"""
        r = self.runs[a.run]
        ahead = float((x - a.p) @ a.u)
        off = x - a.p - a.u * ahead
        along = np.concatenate([[0.0], np.cumsum(np.hypot(*(r.p[1:] - r.p[:-1]).T))])
        if a.side == 0:
            along = along[-1] - along
        r.p = r.p + off * (along / max(r.length + ahead, 1.0))[:, None]

    def _resolve(self, arms: list[Arm], center: np.ndarray) -> None:
        """分かれ目 1 つを解く。まっすぐ通り抜ける組を先に決め、残りはそこへ突き当てる。"""
        w = self.w
        left = list(range(len(arms)))
        if len(left) == 2:
            self._join_two(arms[0], arms[1])
            return
        pairs = []
        # 5 本以上が集まる「*」のような形では、ほぼまっすぐな組だけを通す。残りは 1 点に集める。
        limit = 0.6 if len(left) >= 5 else math.inf
        for i in left:
            for j in left[i + 1 :]:
                a, b = arms[i], arms[j]
                if a.run == b.run and self.runs[a.run].length < 2.0 * w:
                    continue
                cost = self._bend_cost(a, b)
                if cost is not None and cost < limit:
                    pairs.append((cost, i, j))
        pairs.sort()
        through = []
        for _, i, j in pairs:
            if i in left and j in left:
                a, b = arms[i], arms[j]
                pts = _hermite(a.p, a.u, b.p, -b.u)
                self._connect(a, b, pts, np.zeros(len(pts), dtype=bool))
                through.append(np.concatenate([self._near(a), pts, self._near(b)[::-1]]))
                left.remove(i)
                left.remove(j)
        if not left:
            return
        if not through:
            # 通り抜ける組が無い（Y 字など）: 全部を 1 点に集め、向きがいちばん近い 2 本を 1 本の折れ線にする
            # （どの 2 本をつないでも、引かれる線は同じ）。
            x = self._common_point([arms[i] for i in left], center)
            i, j = max(
                ((i, j) for i in left for j in left if i < j),
                key=lambda ij: _angle_between(arms[ij[0]].u, arms[ij[1]].u) * -1.0,
                default=(None, None),
            )
            if i is not None:
                self._connect(arms[i], arms[j], x[None], np.array([True]))
                left = [k for k in left if k not in (i, j)]
            for k in left:
                self.stop[(arms[k].run, arms[k].side)] = x[None]
            return
        landed = []
        for i in left:
            # 「B」や「3」のくびれのように、通り抜ける線へなめらかに合流するもの。
            smooth = [(c, a + b - i) for c, a, b in pairs if i in (a, b) and c < 2.0]
            if smooth:
                a, b = arms[i], arms[min(smooth)[1]]
                self.stop[(a.run, a.side)] = np.concatenate([_hermite(a.p, a.u, b.p, -b.u), b.p[None]])
            else:
                self._stop_on(arms[i], through, center)
                landed.append((arms[i].run, arms[i].side))
        # 「￥」の腕のように、ほとんど同じ所に突き当たるものは 1 点にそろえる。
        if len(landed) > 1:
            tips = np.array([self.stop[k][-1] for k in landed])
            x = tips.mean(axis=0)
            if np.hypot(*(tips - x).T).max() < 0.4 * w:
                for k in landed:
                    self.stop[k][-1] = x

    def _bend_cost(self, a: Arm, b: Arm) -> float | None:
        """2 本の端を 1 本の線としてつなぐときの無理の大きさ。向きが違いすぎれば `None`。"""
        turn = math.atan2(float(_cross(a.u, -b.u)), float(a.u @ -b.u))
        # 曲がったまま通り抜けるときの向きの変化は、差し引いて比べる。
        d = float(np.hypot(*(b.p - a.p)))
        turn = min(abs(turn), abs(turn - (a.k - b.k) / 2.0 * d))
        half = np.array([d / 2.0])
        off = abs(float(_cross(_unit(a.u - b.u), a.ahead(half)[0] - b.ahead(half)[0])))
        if turn > math.radians(38.0) or off > 0.9 * self.w:
            return None
        return (turn / math.radians(20.0)) ** 2 + (off / (0.4 * self.w)) ** 2

    def _near(self, a: Arm) -> np.ndarray:
        """区間のうち端に近い部分。端が最後になる順で返す。"""
        r = self.runs[a.run]
        p = r.p if a.side == 1 else r.p[::-1]
        back = np.hypot(*(p - p[-1]).T)
        far = np.nonzero(back > 5.0 * self.w)[0]
        return p[far[-1] :] if len(far) else p

    def _stop_on(self, a: Arm, through: list[np.ndarray], center: np.ndarray) -> None:
        """端を先へ伸ばして、通り抜ける線に突き当てる。"""
        reach = np.linspace(0.0, 5.0 * self.w, 101)
        # 曲がりのまま伸ばすと相手と平行になってしまって届かないことがある。そのときは、まっすぐ伸ばす。
        for ray in (a.ahead(reach), a.p + a.u * reach[:, None]):
            hits = [h for line in through for h in _polyline_crossings(ray, line)[:1]]
            if hits:
                s, _, x = min(hits, key=lambda h: h[0])
                self.stop[(a.run, a.side)] = np.concatenate([ray[1 : int(s) + 1], x[None]])
                return
        # それでも当たらなければ、いちばん近い点へつなぐ。
        pts = np.concatenate(through)
        x = pts[int(np.argmin(np.hypot(*(pts - center).T)))]
        self.stop[(a.run, a.side)] = x[None]

    def _common_point(self, arms: list[Arm], center: np.ndarray) -> np.ndarray:
        m, v = np.zeros((2, 2)), np.zeros(2)
        for a in arms:
            n = np.array([-a.u[1], a.u[0]])
            m += np.outer(n, n)
            v += n * float(n @ a.p)
        if abs(np.linalg.det(m)) > 1e-3:
            x = np.linalg.solve(m, v)
            if np.hypot(*(x - center)) < 1.5 * self.w:
                return x
        return center

    # -- 並べる --------------------------------------------------------------

    def _assemble(self) -> list[Path]:
        done: set[int] = set()
        paths = []
        starts = [
            (r, s)
            for r in range(len(self.runs))
            for s in (0, 1)
            if (r, s) not in self.link
        ]
        for r, s in starts:
            if r not in done:
                paths.append(self._follow(r, s, done))
        for r in range(len(self.runs)):
            if r not in done:
                paths.append(self._follow(r, 0, done, closed=True))
        return paths

    def _follow(self, r: int, s: int, done: set[int], closed: bool = False) -> Path:
        first = (r, s)
        pts, corner = [], []
        free = [first not in self.stop, True]
        head = self._ending(r, s)[::-1] if not closed else np.empty((0, 2))
        pts.append(head)
        corner.append(np.zeros(len(head), dtype=bool))
        while True:
            done.add(r)
            run = self.runs[r].p if s == 0 else self.runs[r].p[::-1]
            pts.append(run)
            corner.append(np.zeros(len(run), dtype=bool))
            out = (r, 1 - s)
            if out not in self.link:
                tail = self._ending(*out)
                pts.append(tail)
                corner.append(np.zeros(len(tail), dtype=bool))
                free[1] = out not in self.stop
                break
            r, s, mid, flags = self.link[out]
            pts.append(mid)
            corner.append(flags)
            if closed and (r, s) == first:
                break
        p, c = np.concatenate(pts), np.concatenate(corner)
        if closed:
            free = [False, False]
            if c.any():  # 角から始まるように回す
                k = int(np.nonzero(c)[0][0])
                p, c = np.roll(p, -k, axis=0), np.roll(c, -k)
            p, c = np.concatenate([p, p[:1]]), np.concatenate([c, c[:1]])
        else:
            c[0] = c[-1] = True
        return Path(p, c, closed, width=self.w, free=free)

    def _ending(self, run: int, side: int) -> np.ndarray:
        """区間の端の先につく点。突き当たりか、輪郭までの延長。"""
        if (run, side) in self.stop:
            return self.stop[(run, side)]
        a = self._arm(run, side)
        d = self.group.exit_distance(a.p, a.u, 1.5 * self.w)
        if d < 0.1:
            return np.empty((0, 2))
        return a.ahead(np.linspace(0.0, d, max(2, int(d / STEP) + 1))[1:])


# ---------------------------------------------------------------------------
# 5. 画どうしをつなぐ
# ---------------------------------------------------------------------------


def _bounds(p: np.ndarray, pad: float) -> tuple[float, float, float, float]:
    lo, hi = p.min(axis=0) - pad, p.max(axis=0) + pad
    return float(lo[0]), float(lo[1]), float(hi[0]), float(hi[1])


def _overlap(a: tuple[float, ...], b: tuple[float, ...]) -> bool:
    return a[0] <= b[2] and b[0] <= a[2] and a[1] <= b[3] and b[1] <= a[3]


class Joiner:
    """別の画に食い込んでいる端を、相手の中心線の上へ動かす。

    元の輪郭では、端は相手の線の太さの中のどこかで終わっている。1 本線にすると、そのままでは
    「届いていない」か「突き抜けている」かのどちらかになる。
    """

    def __init__(self, groups: list[Group], paths: list[Path]):
        self.groups, self.paths = groups, paths

    def run(self) -> None:
        ends = [(i, s) for i, p in enumerate(self.paths) if not p.closed for s in (0, 1) if p.free[s]]
        inside = {e: self._inside(*e) for e in ends}
        ends = [e for e in ends if inside[e]]
        done: set[tuple[int, int]] = set()
        for e in ends:  # 端どうしが重なっている所は、角にする
            if e in done:
                continue
            best = None
            for f in ((i, s) for i, p in enumerate(self.paths) if not p.closed for s in (0, 1) if p.free[s]):
                if f in done or f[0] == e[0] or self.paths[f[0]].group == self.paths[e[0]].group:
                    continue
                if self.paths[f[0]].group not in inside[e] and self.paths[e[0]].group not in inside.get(f, ()):
                    continue
                hit = self._corner(e, f)
                if hit is not None and (best is None or hit[0] < best[0]):
                    best = (*hit, f)
            if best is not None:
                _, te, tf, x, f = best
                self._move(e, x, te)
                self._move(f, x, tf)
                done |= {e, f}
        moves = []
        for e in ends:  # 残りは、相手の線の途中に突き当てる
            if e in done:
                continue
            hit = self._landing(e, inside[e])
            if hit is not None:
                moves.append((e, *hit))
        for e, t, x in moves:
            self._move(e, x, t)
        self._to_crossings([m[0] for m in moves])

    def _inside(self, i: int, side: int) -> set[int]:
        """端が食い込んでいる相手の組。"""
        p, u = self.paths[i].end(side)
        q = np.stack([p - u * 1.0, p - u * 0.25 * self.paths[i].width])
        out = set()
        for g, group in enumerate(self.groups):
            if g != self.paths[i].group and group.contains(q).any():
                out.add(g)
        return out

    def _corner(self, e: tuple[int, int], f: tuple[int, int]) -> tuple | None:
        (p, u), (q, v) = self.paths[e[0]].end(e[1]), self.paths[f[0]].end(f[1])
        w = max(self.paths[e[0]].width, self.paths[f[0]].width)
        d = q - p
        if np.hypot(*d) > 1.1 * w:
            return None
        den = float(_cross(u, v))
        if abs(den) < math.sin(math.radians(15.0)):
            return None
        te, tf = float(_cross(d, v)) / den, float(_cross(d, u)) / den
        reach = min(1.6 * w, 0.75 * w / abs(den) + 0.25 * w)
        if not (-reach < te < reach and -reach < tf < reach):
            return None
        x = p + u * te
        if min(te, tf) > 0.35 * w and not any(g.contains(x)[0] for g in self.groups):
            if np.hypot(*d) > 0.25 * w:
                return None  # 「AX」の足のように、先を切ってある 2 本が並んでいるだけ
            x = (p + q) / 2.0  # 「车」の左の折れのように、もう同じ所まで来ている
            te, tf = float((x - p) @ u), float((x - q) @ v)
        return abs(te) + abs(tf), te, tf, x

    def _landing(self, e: tuple[int, int], targets: set[int]) -> tuple[float, np.ndarray] | None:
        me = self.paths[e[0]]
        p, u = me.end(e[1])
        w = me.width
        back = min(1.8 * w, 0.6 * me.length())
        ray = np.stack([p - u * back, p + u * 1.8 * w])
        best = None
        for i, other in enumerate(self.paths):
            if other.group not in targets or i == e[0]:
                continue
            line = other.p
            # 相手の端のすぐ先に当たることもあるので、相手の線も少し伸ばして見る。
            if not other.closed:
                (a, ua), (b, ub) = other.end(0), other.end(1)
                line = np.concatenate([[a + ua * 0.5 * w], line, [b + ub * 0.5 * w]])
            for s, _, x in _polyline_crossings(ray, line):
                t = s * (back + 1.8 * w) - back
                if best is None or abs(t) < abs(best[0]):
                    best = (t, x)
        return best

    def _move(self, e: tuple[int, int], x: np.ndarray, t: float) -> None:
        """端を `x` へ動かす。`t` が負なら、その分だけ手前で切る。"""
        path = self.paths[e[0]]
        p, u = path.end(e[1])
        q = path.p if e[1] == 1 else path.p[::-1]
        c = path.corner if e[1] == 1 else path.corner[::-1]
        ahead = (q - x) @ u
        n = len(q) - 1  # 元の端は、伸ばすときも残さない
        while n > 1 and ahead[n - 1] > -0.5 and np.hypot(*(q[n - 1] - p)) < abs(t) + 2.0:
            n -= 1
        q, c = np.concatenate([q[:n], x[None]]), np.append(c[:n], True)
        if e[1] == 0:
            q, c = q[::-1], c[::-1]
        path.p, path.corner = q, c
        path.free[e[1]] = False

    def _to_crossings(self, ends: list[tuple[int, int]]) -> None:
        """「木」のように、端のすぐ近くで別の 2 本が交わっていたら、その交点から出るようにする。"""
        for i, side in ends:
            me = self.paths[i]
            x, u = me.end(side)
            # 横線・縦線の端を横へずらすと傾いてしまうので、斜めの線だけ。
            if me.length() < 3.0 * me.width or np.abs(u).min() < math.sin(PARALLEL):
                continue
            r = 0.75 * me.width
            box = (x[0] - r, x[1] - r, x[0] + r, x[1] + r)
            near = [
                p
                for j, p in enumerate(self.paths)
                if j != i and _overlap(_bounds(p.p, 0.0), box) and np.hypot(*(p.p - x).T).min() < r + 4.0 * STEP
            ]
            best = None
            for a in range(len(near)):
                for b in range(a + 1, len(near)):
                    for _, _, y in _polyline_crossings(near[a].p, near[b].p):
                        d = float(np.hypot(*(y - x)))
                        if 0.05 < d < r and (best is None or d < best[0]):
                            best = (d, y)
            if best is not None:
                _, y = best
                q = me.p if side == 1 else me.p[::-1]
                # 端の近くをまとめてずらす。離れた所の形は変えない。
                back = np.concatenate([np.cumsum(np.hypot(*(q[1:] - q[:-1]).T)[::-1])[::-1], [0.0]])
                w = np.clip(1.0 - back / min(8.0 * me.width, back[0]), 0.0, 1.0)[:, None]
                q = q + (y - x) * w
                me.p = q if side == 1 else q[::-1]


@dataclass
class Shape:
    """1 文字ぶんの部品。"""

    paths: list[Path]  # 線
    dots: list[tuple[np.ndarray, float]]  # 小さな点（中心, 半径）
    solids: list[tuple[Group, np.ndarray]]  # 塗りつぶしの面と、縁の点ごとの内側へ引っ込める量


def analyze(contours: list[Contour]) -> Shape:
    """輪郭を、線・点・塗りつぶしに分け、線は中心線にする。"""
    out = Shape([], [], [])
    thin: list[Group] = []
    for g in make_groups(contours):
        sk = Skeleton(g)
        kind = classify(g, sk)
        if kind == "dot":
            out.dots.append((sk.v[_widest(sk)], sk.max_radius))
            continue
        if kind == "solid":
            out.solids.append((g, sk.inset()))
            continue
        paths = GroupTracer(g, sk).trace()
        if not paths:  # 短いくさび形は中心線が残らない。消えないように、点か塗りとして出す
            if sk.max_radius < NOMINAL_WIDTH / 2.0:
                out.dots.append((sk.v[_widest(sk)], sk.max_radius))
            else:
                out.solids.append((g, sk.inset()))
            continue
        if kind == "comma":
            head = sk.v[_widest(sk)]
            out.dots.append((head, sk.max_radius))
            paths = [q for q in (_leave_head(p, head, 0.6 * sk.max_radius) for p in paths) if q is not None]
        for p in paths:
            p.group = len(thin)
        out.paths += paths
        thin.append(g)
    Joiner(thin, out.paths).run()
    return out


def _widest(sk: Skeleton) -> int:
    return int(sk.rv[int(np.argmax(sk.radius)), 0])


def _leave_head(path: Path, head: np.ndarray, r: float) -> Path | None:
    """読点の頭（丸い所）の中を通る部分を切り落として、しっぽだけにする。"""
    out = np.hypot(*(path.p - head).T) > r
    if not out.any():
        return None
    k = np.nonzero(out)[0]
    path.p, path.corner = path.p[k[0] : k[-1] + 1], path.corner[k[0] : k[-1] + 1].copy()
    path.corner[0] = path.corner[-1] = True
    return path


def classify(g: Group, sk: Skeleton) -> str:
    """組を、線（line）・小さな点（dot）・頭の丸い読点（comma）・塗りつぶし（solid）に見分ける。

    手がかりは、中に入るいちばん大きい円。線だけでできた組なら、鋭い角や交わる所でも、
    その半径は線の太さを大きくは超えない。
    """
    r = sk.max_radius
    fullness = g.area / (math.pi * r * r)  # その円でどれだけ埋まるか。円なら 1
    width = min(max(sk.width, NOMINAL_WIDTH), 4.0 / 3.0 * NOMINAL_WIDTH)
    if len(g.contours) == 1 and r < 2.1 * NOMINAL_WIDTH:
        if fullness < 1.2:
            return "dot"
        if r > 1.1 * sk.width and fullness < 2.65 and sk.parallel.any():
            return "comma"
    return "solid" if r > 1.35 * width else "line"
