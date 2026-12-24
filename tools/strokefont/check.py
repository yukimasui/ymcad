#!/usr/bin/env python3
"""できあがった線フォントを、元のフォントと突き合わせる。

    python3 tools/strokefont/check.py <NotoSansCJKjp-VF.otf> crates/cad-core/assets/strokefont/ymcad-stroke.bin

生成スクリプトの中で確かめても、輪郭の読み方を間違えていれば、間違えたまま合ってしまう
（向きが逆の輪郭を「穴」として捨てて線が抜けた 8 字は、それで見逃していた）。そこで、FreeType が描いた
元の字と、書き出したファイルの線を、画素で見比べる。

- 抜け     … インクの画素から、いちばん近い線までの距離（線の太さの半分は引く）
- はみ出し … 線の画素から、いちばん近いインクまでの距離

どちらも元のフォントの単位（大文字の高さ = 733）。`LIMIT` を超える字があれば終了コード 1。
元のフォントに無い、合成した字は見ない。
"""

from __future__ import annotations

import argparse
import multiprocessing
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import numpy as np  # noqa: E402
from fontTools.ttLib import TTFont  # noqa: E402
from PIL import Image, ImageDraw, ImageFont  # noqa: E402
from scipy.ndimage import distance_transform_edt  # noqa: E402

# 生成側からは表だけを借りる（欧文の高さのそろえ方を、元に戻して比べるため）。
from build import LATIN  # noqa: E402
from lattice import LATIN_Y, SCALE  # noqa: E402

PX = 250  # 全角 1 文字の画素数
UNIT = 1000 / PX  # 1 画素の大きさ
SIZE, ORIGIN = (430, 420), (120, 290)
HALF_WIDTH = 15.0
# これより離れた点があれば NG。漢字から線を 1 本抜くと、ほとんどの字で超える。
LIMIT = 50.0
# 絵の細かい字は、1 本の線にまとめたぶんだけ離れる（どちらも、目で見て形が分かることを確かめた）。
LOOSE = {0x2675: 90.0, 0x2676: 90.0}  # ♵ ♶

Glyph = tuple[int, list[list[tuple[int, int]]]]


def read(path: Path) -> dict[int, Glyph]:
    """文字 → (字送り, 線)。字形は頭から順に読み、索引とずれていないかも見る。"""
    blob = path.read_bytes()
    magic, version, _, count = struct.unpack_from("<8sHHI", blob)
    if (magic, version) != (b"YMSTROKE", 1):
        raise ValueError("知らない形式です")
    data = blob[16 + 8 * count :]
    out: dict[int, Glyph] = {}
    at, last = 0, -1
    for u, offset in struct.iter_unpack("<II", blob[16 : 16 + 8 * count]):
        if u <= last or offset != at:
            raise ValueError(f"U+{u:04X} の索引が正しくありません")
        advance, strokes = data[at], []
        at += 1
        while n := data[at]:
            xy = struct.unpack_from(f"<{2 * n}b", data, at + 1)
            strokes.append(list(zip(xy[::2], xy[1::2])))
            at += 1 + 2 * n
        at += 1
        last = u
        out[u] = advance, strokes
    if at != len(data):
        raise ValueError("末尾に余りがあります")
    return out


_glyphs: dict[int, Glyph]
_font: ImageFont.FreeTypeFont
_widths: dict[int, int]


def _open(font: str, path: Path) -> None:
    global _glyphs, _font, _widths
    _glyphs = read(path)
    _font = ImageFont.truetype(font, PX, layout_engine=ImageFont.Layout.BASIC)
    source = TTFont(font, lazy=True)
    metrics = source["hmtx"].metrics
    _widths = {u: metrics[name][0] for u, name in source.getBestCmap().items() if u in _glyphs}


def _compare(u: int) -> tuple[int, float, float, bool]:
    """(文字, 抜け, はみ出し, 字送りが合っているか)"""
    advance, strokes = _glyphs[u]
    right = abs(_widths[u] * SCALE - advance) <= 0.51
    heights, at = zip(*LATIN_Y)
    latin = any(a <= u <= b for a, b in LATIN)

    ink, lines = Image.new("L", SIZE), Image.new("L", SIZE)
    ImageDraw.Draw(ink).text(ORIGIN, chr(u), fill=255, font=_font, anchor="ls")
    pen = ImageDraw.Draw(lines)
    for stroke in strokes:
        ys = [float(np.interp(y, at, heights)) if latin else y / SCALE for _, y in stroke]
        pen.line([(ORIGIN[0] + x / SCALE / UNIT, ORIGIN[1] - y / UNIT) for (x, _), y in zip(stroke, ys)], fill=255)
    a, b = np.asarray(ink) > 110, np.asarray(lines) > 0
    if not a.any() or not b.any():
        empty = 0.0 if a.any() == b.any() else float("inf")
        return u, empty, empty, right
    miss = distance_transform_edt(~b)[a].max() * UNIT - HALF_WIDTH
    extra = distance_transform_edt(~a)[b].max() * UNIT
    return u, float(miss), float(extra), right


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("font", help="元のフォント（NotoSansCJKjp-VF.otf）")
    parser.add_argument("path", type=Path, help="調べる ymcad-stroke.bin")
    parser.add_argument("--jobs", type=int, default=2, help="同時に動かすプロセスの数")
    args = parser.parse_args()

    _open(args.font, args.path)
    with multiprocessing.Pool(args.jobs, _open, (args.font, args.path)) as pool:
        found = pool.map(_compare, sorted(_widths), chunksize=64)

    bad = [u for u, _, _, right in found if not right]
    print(f"{len(found)} 字を見比べました（合成した字など {len(_glyphs) - len(found)} 字は対象外）")
    print(f"字送りが違う字: {' '.join(map(chr, bad)) or 'なし'}")
    for name, k in (("抜け", 1), ("はみ出し", 2)):
        worst = sorted(found, key=lambda r: -r[k])[:40]
        print(f"{name}の大きい順: " + " ".join(f"{chr(r[0])}{r[k]:.0f}" for r in worst))
        bad += [r[0] for r in found if r[k] > LOOSE.get(r[0], LIMIT)]
    if bad:
        print(f"NG: {len(set(bad))} 字が、元の字と合っていません", file=sys.stderr)
        return 1
    print(f"OK: どの字も、ずれは {LIMIT:.0f} 以下です（{' '.join(map(chr, LOOSE))} だけは {max(LOOSE.values()):.0f}）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
