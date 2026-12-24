"""元のフォントに無いヨーロッパの文字（č ł ş ą など）を、ある文字の輪郭を組み合わせて作る。

元のフォントの欧文は、日本語・中国語（ピンイン）・ベトナム語に要るものだけで、Latin Extended-A の
128 字のうち 98 字が無い。よその国の図面では地名・人名・注記に普通に出てくるので、元の字と、
「ǎ」や「ä」から取り出した記号の輪郭で組み立てる。できた輪郭は、ほかの字形と同じ道を通して中心線にする。
"""

from __future__ import annotations

import math
import unicodedata
from collections.abc import Callable

from centerline import NOMINAL_WIDTH

# 輪郭 1 本ぶんのペンの命令（moveTo 〜 closePath）
Contour = list[tuple[str, tuple]]

# 結合文字 → それを取り出す文字と、その元の字（小文字用・大文字用）
DONORS = {
    "\u0300": ("àa", "ÀA"),
    "\u0301": ("áa", "ÁA"),
    "\u0302": ("âa", "ÂA"),
    "\u0303": ("ãa", "ÃA"),
    "\u0306": ("ăa", "ĂA"),
    "\u0308": ("äa", "ÄA"),
    "\u030a": ("åa", "ÅA"),
    "\u030c": ("ǎa", "ǍA"),
    "\u0327": ("çc", "ÇC"),
}
DOT, DOUBLE_ACUTE, COMMA, OGONEK = "\u0307", "\u030b", "\u0326", "\u0328"

# 記号を付ける横位置。書いていない字は、字の幅の真ん中。
ABOVE = {"L": 150, "l": 130, "h": 130, "g": 265, "j": 124}
BELOW = {"l": 135, "r": 122, "T": 287, "t": 215}
# オゴネク（ą の足の下のかぎ）が生える横位置
FOOT = {"A": 540, "a": 426, "E": 430, "e": 330, "I": 128, "i": 122, "U": 400, "u": 452}
# 記号が、セディーユではなく字の下の点（コンマ）になる字
COMMA_BELOW = "GKkLlNnRr"
# ギリシアの大文字は、記号を左上に置く。そのぶん字を右へずらす。
TONOS = {"Α": 40, "Ε": 125, "Η": 125, "Ι": 125, "Ο": 60, "Υ": 175, "Ω": 60}
# アクセントだけの文字
SPACING = {"ˆ": "\u0302", "˜": "\u0303", "˘": "\u0306", "˝": DOUBLE_ACUTE, "˛": OGONEK}
# ここで作る文字
WANTED = [
    *SPACING,
    *map(chr, range(0x0100, 0x0180)),  # Latin Extended-A
    *"ȘșȚț",  # ルーマニア語
    *map(chr, range(0x0386, 0x03CF)),  # ギリシア
    *"ЃѓЌќЄєҐґЎў",  # ウクライナ語など
]


def _box(contours: list[Contour]) -> tuple[float, float, float, float]:
    points = [p for c in contours for _, args in c for p in args]
    xs, ys = zip(*points)
    return min(xs), min(ys), max(xs), max(ys)


def _place(contours: list[Contour], dx: float, dy: float, sx: float = 1.0, sy: float = 1.0) -> list[Contour]:
    return [[(op, tuple((x * sx + dx, y * sy + dy) for x, y in args)) for op, args in c] for c in contours]


def _center(contours: list[Contour]) -> float:
    x0, _, x1, _ = _box(contours)
    return (x0 + x1) / 2.0


def _pen(*points: tuple[float, float]) -> Contour:
    """点をつないだ線を、太さのある輪郭にする。塗りの向きは元のフォントと同じ左まわり。"""
    side: list[list[tuple[float, float]]] = [[], []]
    for k, (x, y) in enumerate(points):
        (ax, ay), (bx, by) = points[max(k - 1, 0)], points[min(k + 1, len(points) - 1)]
        d = math.hypot(bx - ax, by - ay)
        nx, ny = -(by - ay) / d * NOMINAL_WIDTH / 2.0, (bx - ax) / d * NOMINAL_WIDTH / 2.0
        side[0].append((x - nx, y - ny))
        side[1].append((x + nx, y + ny))
    outline = side[0] + side[1][::-1]
    return [("moveTo", (outline[0],)), *(("lineTo", (p,)) for p in outline[1:]), ("closePath", ())]


class Composer:
    """`contours` は元のフォントの字の輪郭、`width` は字送り。"""

    def __init__(self, contours: Callable[[str], list[Contour]], width: Callable[[str], float]):
        self.contours, self.width = contours, width

    def compose(self, c: str) -> tuple[float, list[Contour]] | None:
        """文字 `c` の (字送り, 輪郭)。作れなければ `None`。"""
        made = self._special(c)
        if made is not None:
            return made
        if c in SPACING:
            mark = SPACING[c]
            shape = self._below("a", mark) if mark == OGONEK else self._mark(mark, False)
            return 586.0, _place(shape, 293.0 - _center(shape), 0)
        base, *marks = unicodedata.normalize("NFD", c)
        return self._marked(base, marks[0]) if len(marks) == 1 else None

    def _marked(self, base: str, mark: str) -> tuple[float, list[Contour]] | None:
        body, width = self.contours(base), self.width(base)
        if mark == "\u0327" and base in COMMA_BELOW:
            mark = COMMA
        if mark in (COMMA, OGONEK, "\u0327"):
            return width, body + self._below(base, mark)
        if base in TONOS and mark == "\u0301":
            return width + TONOS[base], _place(body, TONOS[base], 0) + _place(self._mark(mark, False), -224, -60)
        if base in "ij":
            body = [k for k in body if _box([k])[1] < 100]  # 点を取る
        shape = self._mark(mark, base.isupper() or base in "hl")
        if shape is None:
            return None
        x = ABOVE.get(base, _center(body))
        return width, body + _place(shape, x - _center(shape), 70 if base in "hl" else 0)

    def _mark(self, mark: str, upper: bool) -> list[Contour] | None:
        if mark == DOT:
            return self._mark("\u0308", upper)[:1]
        if mark == DOUBLE_ACUTE:
            one = self._mark("\u0301", upper)
            return _place(one, -65, 0) + _place(one, 65, 0)
        if mark not in DONORS:
            return None
        donor, base = DONORS[mark][upper]
        plain = self.contours(base)
        return [k for k in self.contours(donor) if k not in plain]

    def _below(self, base: str, mark: str) -> list[Contour]:
        if mark == OGONEK:
            x = FOOT[base]
            curve = [(0, 14), (-28, -20), (-52, -62), (-62, -104), (-54, -142), (-30, -166), (4, -172), (40, -164)]
            return [_pen(*((x + dx, y) for dx, y in curve))]
        x = BELOW.get(base, _center(self.contours(base)))
        if mark == COMMA:
            comma = _place(self.contours(","), 0, 0, 0.8, 0.8)
            return _place(comma, x - _center(comma), -60 - _box(comma)[3])
        shape = self._mark(mark, False)
        return _place(shape, x + 14 - _center(shape), 0)

    def _special(self, c: str) -> tuple[float, list[Contour]] | None:
        get, width = self.contours, self.width

        def quote(base: str, x: float, dy: float, extra: float) -> tuple[float, list[Contour]]:
            """ď ľ ť のように、右肩に「’」が付くもの。"""
            mark = get("’")
            return width(base) + extra, get(base) + _place(mark, x - _box(mark)[0], dy)

        def crossed(base: str, *line: tuple[float, float]) -> tuple[float, list[Contour]]:
            return width(base), [*get(base), _pen(*line)]

        match c:
            case "ı":
                return width("i"), [k for k in get("i") if _box([k])[1] < 100]
            case "ď":
                return quote("d", 540, 24, 95)
            case "ľ":
                return quote("l", 196, 24, 90)
            case "ť":
                return quote("t", 262, 50, 50)
            case "Ľ":
                return quote("L", 262, -44, 0)
            case "ģ":
                turned = get("‘")
                return width("g"), get("g") + _place(turned, ABOVE["g"] - _center(turned), 65)
            case "Ł":
                return crossed("L", (22, 286), (282, 436))
            case "ł":
                return crossed("l", (14, 330), (230, 470))
            case "Ħ":
                return crossed("H", (24, 560), (676, 560))
            case "ħ":
                return crossed("h", (14, 650), (300, 650))
            case "Ŧ":
                return crossed("T", (136, 372), (438, 372))
            case "ŧ":
                return crossed("t", (20, 286), (276, 286))
            case "Ĳ":
                return width("I") + width("J"), get("I") + _place(get("J"), width("I"), 0)
            case "ĳ":
                return width("i") + width("j"), get("i") + _place(get("j"), width("i"), 0)
            case "Ŀ":
                return width("L"), get("L") + _place(get("·"), 110, 30)
            case "ŀ":
                return width("l") + 70, get("l") + _place(get("·"), -20, 30)
            case "Є":
                return width("Э"), _place(get("Э"), width("Э"), 0, -1.0)
            case "є":
                return width("э"), _place(get("э"), width("э"), 0, -1.0)
            case "Ґ":
                return crossed("Г", (483, 696), (483, 840))
            case "ґ":
                return crossed("г", (391, 498), (391, 626))
        return None
