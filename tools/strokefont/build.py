#!/usr/bin/env python3
"""内蔵の線フォント「ymcad Stroke」を作る。

    python3 tools/strokefont/build.py <NotoSansCJKjp-VF.otf> crates/cad-core/assets/strokefont

書き出すもの:

- `ymcad-stroke.bin` … 字形（形式は `crates/cad-core/assets/strokefont/README.md`）
- `jisx0208.txt`     … JIS X 0208 の区点表。抜けが無いことを `cad-core` のテストが確かめるのに使う

同じフォントからは、いつも同じバイト列ができる。
"""

from __future__ import annotations

import argparse
import hashlib
import multiprocessing
import struct
import sys
import time
from pathlib import Path

# `python3 -I` で動かすと、このファイルの場所が読み込みの対象にならない。
sys.path.insert(0, str(Path(__file__).resolve().parent))

from fontTools.pens.recordingPen import DecomposingRecordingPen  # noqa: E402
from fontTools.ttLib import TTFont  # noqa: E402

import accented  # noqa: E402
import extra  # noqa: E402
from centerline import analyze, outlines  # noqa: E402
from glyph import trace  # noqa: E402
from lattice import CAP_HEIGHT, SCALE, Stroke, nearest  # noqa: E402

SOURCE_SHA256 = "ab2728702f90d2ae900309f299dc3c2b075010888a1a8a67fbd5b4c6aff713a0"

MAGIC = b"YMSTROKE"
VERSION = 1
# 1 本の線の点の数は u8。超える線は、端の点を共有する 2 本に分ける。
MAX_POINTS = 255

# 入れる範囲（両端を含む）。フォントに無い文字は飛ばす。
RANGES = [
    (0x0020, 0x007E),  # 基本ラテン
    (0x00A0, 0x00FF),  # Latin-1
    (0x0100, 0x02FF),  # Latin Extended-A・B、発音記号、アクセントだけの文字
    (0x0370, 0x03FF),  # ギリシア
    (0x0400, 0x04FF),  # キリル
    (0x1E00, 0x1EFF),  # Latin Extended Additional（ベトナム語）
    (0x2000, 0x206F),  # 一般句読点
    (0x2070, 0x209F),  # 上付き・下付き
    (0x20A0, 0x20CF),  # 通貨
    (0x2100, 0x214F),  # 文字様記号（℃ № ℡）
    (0x2150, 0x218F),  # 数字の形（Ⅳ）
    (0x2190, 0x21FF),  # 矢印
    (0x2200, 0x22FF),  # 数学記号
    (0x2300, 0x23FF),  # 技術記号
    (0x2460, 0x24FF),  # 囲み英数字
    (0x2500, 0x259F),  # 罫線、ブロック（█ ▒）
    (0x25A0, 0x25FF),  # 幾何学模様
    (0x2600, 0x26FF),  # その他の記号
    (0x2700, 0x27BF),  # 装飾記号（✓ ❶）
    (0x2900, 0x29FF),  # 補助矢印（⤴ ⤵）、数学記号（⦿）
    (0x2B00, 0x2BFF),  # その他の記号と矢印（⬅）
    (0x2E80, 0x2FDF),  # 部首（PDF から写した文字列では「高」が「⾼」になっていることがある）
    (0x3000, 0x302D),  # CJK の記号と句読点（302E・302F はハングルの声点）
    (0x3030, 0x3030),  # 3031・3032 は縦書きの 2 文字ぶんのくの字点で、高さが収まらない
    (0x3033, 0x303F),
    (0x3040, 0x309F),  # ひらがな
    (0x30A0, 0x30FF),  # カタカナ
    (0x3100, 0x312F),  # 注音符号（中国の文字コードにある）
    (0x31F0, 0x31FF),  # カタカナ拡張
    (0x3220, 0x325F),  # 囲み CJK（3200〜321E・3260〜327F はハングル）
    (0x3280, 0x32FF),
    (0x3300, 0x33FF),  # CJK 互換（㎜ ㍍）
    (0x4E00, 0x9FFF),  # CJK 統合漢字
    (0xF900, 0xFAFF),  # CJK 互換漢字
    (0xFB00, 0xFB06),  # 合字（ﬁ ﬂ）
    (0xFE10, 0xFE1F),  # 縦書き用の記号
    (0xFE30, 0xFE6F),  # 縦書き用の括弧、小さい記号
    (0xFF01, 0xFF9F),  # 全角・半角（FFA0〜FFDC はハングル）
    (0xFFE0, 0xFFEE),
]
# JIS に無いが、人名や店名で使う漢字（「吉」「第」の異体字）。JIS にあるものは `jisx0213_kanji` で足す。
NAMES = "𠮷㐧"

# ベースライン・小文字の高さ・大文字の高さをそろえる範囲（上付きの「²³¹」は除く）。
LATIN = [
    (0x0020, 0x0029),
    (0x002B, 0x00B1),  # 「*」は、下の足が小文字の高さに引っ張られて長くなるので外す
    (0x00B4, 0x00B8),
    (0x00BA, 0x02FF),
    (0x0370, 0x04FF),
    (0x1E00, 0x1EFF),
    (0xFB00, 0xFB06),
    (0xFF01, 0xFF5E),
]


def jisx0208() -> list[str]:
    """区点の順の文字。空いている点は全角の空白（1 区 1 点と同じ）で埋める。"""
    rows = []
    for row in range(1, 85):
        cells = []
        for cell in range(1, 95):
            try:
                cells.append(bytes([0xA0 + row, 0xA0 + cell]).decode("euc_jp"))
            except UnicodeDecodeError:
                cells.append("\u3000")
        rows.append("".join(cells))
    return rows


def jisx0213_kanji() -> list[int]:
    """第 3・第 4 水準の漢字のうち、`RANGES` に無いもの（「𠮟」「𡈽」など）。"""
    found = set()
    for plane in (b"", b"\x8f"):
        for a in range(0xA1, 0xFF):
            for b in range(0xA1, 0xFF):
                try:
                    s = (plane + bytes([a, b])).decode("euc_jis_2004")
                except UnicodeDecodeError:
                    continue
                if len(s) == 1 and (0x3400 <= ord(s) <= 0x4DBF or ord(s) >= 0x20000):
                    found.add(ord(s))
    return sorted(found)


class Source:
    """元のフォント。可変フォントなら、何も指定しないときの太さ（Thin）で読む。"""

    def __init__(self, path: str):
        self.font = TTFont(path, lazy=True)
        self.names = self.font.getBestCmap()
        self.glyphs = self.font.getGlyphSet()

    def width(self, u: int) -> int:
        """字送り（元のフォントの単位）。"""
        return self.glyphs[self.names[u]].width

    def advance(self, u: int) -> int:
        """字送り（目盛）。"""
        return nearest(self.width(u) * SCALE)

    def outline(self, u: int) -> list[tuple[str, tuple]]:
        pen = DecomposingRecordingPen(self.glyphs)
        self.glyphs[self.names[u]].draw(pen)
        return pen.value

    def contours(self, u: int) -> list[list[tuple[str, tuple]]]:
        """輪郭 1 本ずつに分けた命令。"""
        out: list[list[tuple[str, tuple]]] = []
        for op in self.outline(u):
            if op[0] == "moveTo":
                out.append([])
            out[-1].append(op)
        return out

    def strokes(self, u: int) -> list[Stroke]:
        return trace(self.outline(u), latin=any(a <= u <= b for a, b in LATIN))


def encode(u: int, advance: int, strokes: list[Stroke]) -> bytes:
    """字形 1 つを書き出しの形にする。"""
    out = bytearray(struct.pack("<B", advance))
    for s in strokes:
        while len(s) > MAX_POINTS:
            out += _stroke(u, s[:MAX_POINTS])
            s = s[MAX_POINTS - 1 :]
        out += _stroke(u, s)
    out.append(0)
    return bytes(out)


def _stroke(u: int, s: Stroke) -> bytes:
    try:
        return struct.pack(f"<B{2 * len(s)}b", len(s), *(v for p in s for v in p))
    except struct.error as e:
        raise ValueError(f"U+{u:04X} が i8 に収まりません: {s}") from e


_source: Source


def _open(path: str) -> None:
    global _source
    _source = Source(path)


def _build(u: int) -> tuple[int, bytes, int, int]:
    advance, strokes = _source.advance(u), _source.strokes(u)
    return u, encode(u, advance, strokes), len(strokes), sum(map(len, strokes))


def extras(source: Source) -> dict[int, tuple[int, list[Stroke]]]:
    """元のフォントに無い文字。元のフォントにあるなら、そちらを使う。"""
    out = {c: extra.drawn(c) for c in extra.DRAWN}
    for c, same in extra.SAME.items():
        out[c] = source.advance(ord(same)), source.strokes(ord(same))
    for c, width in extra.SPACES.items():
        out[c] = nearest(width * SCALE), []
    composer = accented.Composer(lambda c: source.contours(ord(c)), lambda c: source.width(ord(c)))
    for c in accented.WANTED:
        made = composer.compose(c) if ord(c) not in source.names else None
        if made:
            width, contours = made
            out[c] = nearest(width * SCALE), trace([op for k in contours for op in k], latin=True)
    out |= extra.composed(
        lambda c: source.width(ord(c)),
        lambda c: analyze(outlines(source.outline(ord(c)))).paths,
    )
    equal = ord("＝")
    out[extra.APPROXIMATELY] = extra.approximately(source.advance(equal), source.strokes(equal))
    return {ord(c): g for c, g in out.items() if ord(c) not in source.names}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("font", type=Path, help="元のフォント（NotoSansCJKjp-VF.otf）")
    parser.add_argument("out", type=Path, help="書き出すディレクトリ")
    parser.add_argument("--jobs", type=int, default=2, help="同時に動かすプロセスの数（結果は変わらない）")
    args = parser.parse_args()

    if hashlib.sha256(args.font.read_bytes()).hexdigest() != SOURCE_SHA256:
        print("注意: README に書いたものと違うフォントです。結果も変わります", file=sys.stderr)
    source = Source(str(args.font))
    wanted = [*(u for a, b in RANGES for u in range(a, b + 1)), *jisx0213_kanji(), *map(ord, NAMES)]
    wanted = sorted(u for u in wanted if u in source.names)

    began = time.time()
    data: dict[int, bytes] = {}
    strokes = points = 0
    with multiprocessing.Pool(args.jobs, _open, (str(args.font),)) as pool:
        for u, body, n, m in pool.imap(_build, wanted, chunksize=32):
            data[u] = body
            strokes += n
            points += m
            if len(data) % 1000 == 0:
                print(f"{len(data)} / {len(wanted)} 字（{time.time() - began:.0f} 秒）", file=sys.stderr)
    for u, (advance, lines) in sorted(extras(source).items()):
        data[u] = encode(u, advance, lines)
        strokes += len(lines)
        points += sum(map(len, lines))

    index, body = bytearray(), bytearray()
    for u in sorted(data):
        index += struct.pack("<II", u, len(body))
        body += data[u]
    blob = MAGIC + struct.pack("<HHI", VERSION, CAP_HEIGHT, len(data)) + index + body

    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "ymcad-stroke.bin").write_bytes(blob)
    (args.out / "jisx0208.txt").write_text("\n".join(jisx0208()) + "\n", encoding="utf-8")
    print(
        f"{len(data)} 字、{len(blob):,} バイト。1 字あたり {strokes / len(data):.1f} 本・{points / len(data):.1f} 点\n"
        f"sha256 {hashlib.sha256(blob).hexdigest()}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
