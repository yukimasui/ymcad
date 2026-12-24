"""元のフォントに無い、図面で使う文字。

- `DRAWN` … 座標から描くもの。形は JIS B 0001（寸法補助記号）と JIS B 0021（幾何公差）の図記号にならう。
  単位は書き出しの目盛（大文字の高さ = 84、ベースラインが y = 0）
- `SAME`  … 元のフォントの別の文字と同じ形にするもの
- `SPACES` … 幅だけの空白
- `composed` … 元のフォントの字形を縮めたり重ねたりして作るもの

どれも、格子に載せるところは、ほかの字形と同じ道を通す。ヨーロッパの文字は `accented.py` で作る。
"""

from __future__ import annotations

import math
from collections.abc import Callable
from dataclasses import replace

import numpy as np

import solid
from centerline import Path
from lattice import SCALE, Stroke, chain, nearest, quantize

FULL_WIDTH = 115

# 書き出す字形 1 つ: (字送り, 線)
Drawn = tuple[int, list[Stroke]]


def _path(points: list[tuple[float, float]], corners: list[bool], closed: bool = False) -> Path:
    return Path(np.array(points, dtype=float) / SCALE, np.array(corners), closed, free=[False, False])


def line(*points: tuple[float, float]) -> Path:
    return _path(list(points), [True] * len(points), closed=points[0] == points[-1])


def arc(x: float, y: float, r: float, start: float, end: float) -> Path:
    """中心 (x, y)・半径 r の弧。角度は度で、左まわり。360 度なら輪。"""
    n = math.ceil(math.radians(end - start) * r / 0.4)
    a = np.radians(start + (end - start) * np.arange(n + 1) / n)
    points = [(x + r * math.cos(t), y + r * math.sin(t)) for t in a]
    if end - start >= 360.0:
        points[-1] = points[0]
        return _path(points, [False] * (n + 1), closed=True)
    return _path(points, [True, *[False] * (n - 1), True])


def arrow(x0: float, y0: float, x1: float, y1: float) -> list[Path]:
    """(x1, y1) に矢じりのある矢印。"""
    back = math.atan2(y0 - y1, x0 - x1)
    a, b = ((x1 + 18.0 * math.cos(back + s), y1 + 18.0 * math.sin(back + s)) for s in (0.4, -0.4))
    return [line((x0, y0), (x1, y1)), line(a, (x1, y1), b)]


# 文字 → (字送り, 線)
DRAWN: dict[str, tuple[int, list[Path]]] = {
    "⌀": (68, [arc(34, 42, 29, 0, 360), line((10, 0), (58, 84))]),  # 直径
    "⏤": (FULL_WIDTH, [line((21, 42), (93, 42))]),  # 真直度
    "⏥": (FULL_WIDTH, [line((15, 24), (75, 24), (99, 60), (39, 60), (15, 24))]),  # 平面度
    "⌭": (FULL_WIDTH, [arc(57, 42, 20, 0, 360), line((19, 16), (61, 88)), line((53, -4), (95, 68))]),  # 円筒度
    "⌓": (FULL_WIDTH, [arc(57, 24, 36, 0, 180), line((21, 24), (93, 24))]),  # 面の輪郭度
    "⫽": (FULL_WIDTH, [line((27, 10), (63, 74)), line((51, 10), (87, 74))]),  # 平行度
    "⌖": (FULL_WIDTH, [arc(57, 42, 22, 0, 360), line((19, 42), (95, 42)), line((57, 4), (57, 80))]),  # 位置度
    "⌯": (FULL_WIDTH, [line((15, 42), (99, 42)), line((30, 56), (84, 56)), line((30, 28), (84, 28))]),  # 対称度
    "⌰": (FULL_WIDTH, [*arrow(16, 14, 56, 74), *arrow(54, 14, 94, 74), line((16, 14), (54, 14))]),  # 全振れ
    "⌴": (FULL_WIDTH, [line((21, 64), (21, 20), (93, 20), (93, 64))]),  # ざぐり
    "⌵": (FULL_WIDTH, [line((21, 64), (57, 20), (93, 64))]),  # 皿ざぐり
    "↧": (FULL_WIDTH, [*arrow(57, 78, 57, 6), line((33, 78), (81, 78))]),  # 穴の深さ
    "⌲": (FULL_WIDTH, [line((27, 60), (87, 42), (27, 24), (27, 60)), line((12, 42), (102, 42))]),  # テーパ
    "⌳": (FULL_WIDTH, [line((18, 24), (96, 24), (18, 56), (18, 24))]),  # こう配
}

# 文字 → 同じ形で代える、元のフォントにある文字
SAME: dict[str, str] = {
    "ɸ": "φ",
    "ϕ": "φ",
    "‾": "¯",
    "⁄": "/",
    "∼": "～",
    "∙": "·",
    "⋅": "·",
    "˚": "°",
    "✔": "✓",
    "⟂": "⊥",
    "►": "▶",
    "◄": "◀",
    # キリル文字のうち、ラテン文字と同じ形のもの（І і Ї ї Ј ј Ѕ ѕ）
    "\u0406": "I",
    "\u0456": "i",
    "\u0407": "Ï",
    "\u0457": "ï",
    "\u0408": "J",
    "\u0458": "j",
    "\u0405": "S",
    "\u0455": "s",
}

# 空白 → 字送り（元のフォントの単位。1000 = 全角 1 文字）。元のフォントには、ふつうの空白と U+2002・U+2003 しか無い。
# ワープロなどから貼り付けた文字列に混ざっていることがある。
SPACES: dict[str, int] = {
    "\u2000": 500,
    "\u2001": 1000,
    "\u2004": 333,
    "\u2005": 250,
    "\u2006": 167,
    "\u2007": 521,  # 数字の幅
    "\u2008": 231,  # ピリオドの幅
    "\u2009": 200,
    "\u200a": 100,
    "\u202f": 200,
    "\u205f": 222,
}

# 上付き・下付き。元のフォントには「¹²³⁴」しか無い。
SMALL = "0123456789+−=()n"
SUPERSCRIPT = "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿ"
SUBSCRIPT = "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₙ"
NATIVE = {"1": "¹", "2": "²", "3": "³", "4": "⁴"}
# 分数。元のフォントには「½ ¼ ¾」しか無い。インチの寸法で使う。
FRACTIONS = {"⅓": "13", "⅔": "23", "⅛": "18", "⅜": "38", "⅝": "58", "⅞": "78"}


def drawn(c: str) -> Drawn:
    advance, paths = DRAWN[c]
    return advance, chain(quantize(paths, latin=False)[0])


def composed(width: Callable[[str], int], paths: Callable[[str], list[Path]]) -> dict[str, Drawn]:
    """元のフォントの字形から作る文字。`width` は字送り、`paths` は中心線を返す（どちらも元フォントの単位）。"""

    def small(c: str, x: float, y: float) -> list[Path]:
        """小さい字。(x, y) は字送りの左端とベースライン。大きさは元のフォントの「²」に合わせる。"""
        if c in NATIVE:
            return [_place(p, 1.0, 1.0, x, y - 451.0) for p in paths(NATIVE[c])]
        return [_place(p, 0.64, 0.6, x + 32.0, y) for p in paths(c)]

    out = {}
    for text, y in ((SUPERSCRIPT, 451.0), (SUBSCRIPT, -140.0)):
        for c, base in zip(text, SMALL):
            strokes, _ = quantize(small(base, 0.0, y), latin=False)
            out[c] = nearest((0.64 * width(base) + 64.0) * SCALE), chain(strokes)
    for c, (above, below) in FRACTIONS.items():
        x = 167.0 if above == "1" else 235.0  # 斜線の下の端
        slash = _path([(x * SCALE, 0.0), ((x + 430.0) * SCALE, 730.0 * SCALE)], [True, True])
        parts = [*small(above, 0.0, 297.0), slash, *small(below, x + 280.0, 0.0)]
        out[c] = nearest((x + 280.0 + 0.64 * width(below) + 64.0) * SCALE), chain(quantize(parts, latin=True)[0])
    # 中心線の記号: 左上の C と右下の L を重ねる。
    center = [_place(p, 0.8, 0.8, 40.0, 142.0) for p in paths("C")]
    center += [_place(p, 0.8, 0.8, 240.0, 3.3) for p in paths("L")]
    out["℄"] = nearest(680.0 * SCALE), chain(quantize(center, latin=True)[0])
    return out


def _place(p: Path, sx: float, sy: float, dx: float, dy: float) -> Path:
    return replace(p, p=p.p * [sx, sy] + [dx, dy])


# 「=」の左上と右下に点を足す（JIS X 0208 の文字なのに、元のフォントに無い）。
APPROXIMATELY = "≒"


def approximately(advance: int, equal: list[Stroke]) -> Drawn:
    """全角の「＝」から「≒」を作る。"""
    xs, ys = ([p[i] for s in equal for p in s] for i in (0, 1))
    gap = max(ys) - min(ys)
    out = list(equal)
    for x, y in ((min(xs) + 6, max(ys) + gap // 2 + 4), (max(xs) - 6, min(ys) - gap // 2 - 4)):
        out += solid.rings(x, y, 5.0)
    return advance, out
