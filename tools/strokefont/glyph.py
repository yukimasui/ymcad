"""輪郭 1 文字ぶんを、書き出せる線の並びにする。"""

from __future__ import annotations

import solid
from centerline import analyze, outlines
from lattice import Stroke, chain, quantize


def trace(commands: list[tuple[str, tuple]], latin: bool) -> list[Stroke]:
    """ペンの命令列を、格子点の折れ線の並びにする。`latin` なら、欧文の高さのそろえ方をする。"""
    contours = outlines(commands)
    if not contours:
        return []
    shape = analyze(contours)
    loops = [solid.outline(g, inset) for g, inset in shape.solids]
    strokes, flats = quantize([*shape.paths, *(p for ps in loops for p in ps)], latin)
    k = len(shape.paths)
    out = chain(strokes[:k])
    for center, radius in shape.dots:
        out += solid.dot(center, radius, flats, latin)
    for ps in loops:
        edges = [s for s in strokes[k : k + len(ps)] if len(s) > 2]
        k += len(ps)
        if edges:
            out += edges + solid.hatch(edges)
    return out
