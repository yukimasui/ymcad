#!/usr/bin/env python3
"""DXF の文字コードの変換表 crates/cad-core/src/dxf/codepages.bin を作る・確かめる。

なぜ必要か
----------
R2004 以前の DXF はシフト JIS などで書かれている。cad-core は依存パッケージを持たない
（設計原則 10）ので、変換表を自分で持つ。手で写すと間違えるので、Python の標準の
コーデックから作る（ADR-0070）。書き出すとき（ADR-0076）も、同じ表を逆に引いて使う。

表の形（読む側は crates/cad-core/src/dxf/encoding.rs）
------------------------------------------------------
どの値も Unicode の符号位置で、2 バイトのリトルエンディアン。

1. PAGES の順に、1 バイト目 0x80〜0xFF の 128 個ずつ。
   0 は読めないバイト、1 は 2 バイト文字の 1 バイト目
2. PAGES の先頭の DOUBLE 個について、1 バイト目 0x81〜0xFE の順に、2 バイト目 0x40〜0xFE の
   191 個ずつ。0 は文字の無い所

0x7F までは、どの文字コードも ASCII と同じなので表に入れない（作るときに確かめる）。

使い方
------
    python3 tools/make_codepages.py           # 表を作り直す
    python3 tools/make_codepages.py --check   # いまの表を、標準のコーデックと全部の符号位置で比べる

どちらも、文字コードごとの要約値を出す（書くのに使う文字コードは、逆に引いた結果の要約値も）。
PAGES・WRITTEN を変えたら、encoding.rs の PAGES と、同じファイルのテストの要約値も合わせること。
"""

import sys
from pathlib import Path

TABLE = Path(__file__).resolve().parent.parent / "crates/cad-core/src/dxf/codepages.bin"

# 先頭の DOUBLE 個が 2 バイト文字を持つ。
PAGES = [
    "cp932", "cp936", "cp949", "cp950",
    "cp1250", "cp1251", "cp1252", "cp1253", "cp1254", "cp1255", "cp1256", "cp1257", "cp1258",
    "cp874", "cp437", "cp850", "cp852", "cp866", "latin-1", "mac-roman",
]
DOUBLE = 4
# 書き出すのに使う文字コード。
WRITTEN = ["cp932", "cp1252"]

HIGH = range(0x80, 0x100)
LEADS = range(0x81, 0xFF)
TRAILS = range(0x40, 0xFF)

UNDEFINED = 0
LEAD = 1


def char_of(codec: str, data: bytes) -> int:
    """`data` がちょうど 1 文字ならその符号位置。読めない・1 文字でないなら 0。"""
    try:
        text = data.decode(codec)
    except UnicodeDecodeError:
        return UNDEFINED
    return ord(text) if len(text) == 1 else UNDEFINED


def build() -> bytes:
    units: list[int] = []
    for i, codec in enumerate(PAGES):
        assert bytes(range(0x80)).decode(codec) == bytes(range(0x80)).decode("ascii"), codec
        for b in HIGH:
            unit = char_of(codec, bytes([b]))
            if unit == UNDEFINED and i < DOUBLE and any(char_of(codec, bytes([b, t])) for t in range(0x100)):
                unit = LEAD
            units.append(unit)
    for codec in PAGES[:DOUBLE]:
        units += [char_of(codec, bytes([lead, trail])) for lead in LEADS for trail in TRAILS]
    return b"".join(u.to_bytes(2, "little") for u in units)


def lookup(table: bytes, page: int, data: bytes) -> int:
    """表を引く（encoding.rs と同じ引き方）。`data` は 1 文字ぶんの 1〜2 バイト。"""
    def unit(index: int) -> int:
        return int.from_bytes(table[2 * index : 2 * index + 2], "little")

    first = unit(page * len(HIGH) + data[0] - HIGH.start)
    if first != LEAD:
        return first if len(data) == 1 else UNDEFINED
    if len(data) == 1 or data[1] not in TRAILS:
        return UNDEFINED
    cell = (data[0] - LEADS.start) * len(TRAILS) + data[1] - TRAILS.start
    return unit(len(PAGES) * len(HIGH) + page * len(LEADS) * len(TRAILS) + cell)


def inputs(page: int):
    """その文字コードで 1 文字になりうる、0x80 以上で始まるバイト列の全部。"""
    for first in HIGH:
        yield bytes([first])
        if page < DOUBLE:
            for second in range(0x100):
                yield bytes([first, second])


def digest(units) -> int:
    """2 バイトの値の並びの要約（FNV-1a 64 ビット）。"""
    h = 0xCBF29CE484222325
    for unit in units:
        for b in unit.to_bytes(2, "little"):
            h = ((h ^ b) * 0x100000001B3) % (1 << 64)
    return h


# 書くときに番号を調べる字。ASCII とサロゲートのほかの、U+FFFF までの全部。
CHARS = [c for c in range(0x80, 0x10000) if not 0xD800 <= c < 0xE000]


def code_of(codec: str, c: int) -> int:
    """文字 `c` の番号。書けないか、読み戻すと別の字になる（`〜` → `～` のような片道の変換）なら 0。"""
    try:
        data = chr(c).encode(codec)
    except UnicodeEncodeError:
        return UNDEFINED
    return int.from_bytes(data, "big") if char_of(codec, data) == c else UNDEFINED


def reverse(table: bytes, page: int) -> dict[int, int]:
    """表を逆に引いたもの（encoding.rs と同じ決まり。番号が 2 つ以上ある字は、いちばん小さい番号）。"""
    codes: dict[int, int] = {}
    for data in sorted(inputs(page), key=lambda data: int.from_bytes(data, "big")):
        codes.setdefault(lookup(table, page, data), int.from_bytes(data, "big"))
    return codes


def main() -> int:
    check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] and not check:
        print(__doc__, file=sys.stderr)
        return 2
    table = build()
    if check:
        if not TABLE.is_file() or TABLE.read_bytes() != table:
            print(f"{TABLE} が、作り直したものと違います", file=sys.stderr)
            return 1
        for page, codec in enumerate(PAGES):
            for data in inputs(page):
                if lookup(table, page, data) != char_of(codec, data):
                    print(f"{codec}: {data.hex()} がコーデックと違います", file=sys.stderr)
                    return 1
        for codec in WRITTEN:
            codes = reverse(table, PAGES.index(codec))
            for c in CHARS:
                if codes.get(c, UNDEFINED) != code_of(codec, c):
                    print(f"{codec}: U+{c:04X} の番号がコーデックと違います", file=sys.stderr)
                    return 1
    else:
        TABLE.write_bytes(table)
    # 要約値は、表ではなくコーデックから求める。
    for page, codec in enumerate(PAGES):
        print(f"{codec:10} {digest(char_of(codec, data) for data in inputs(page)):#018x}")
    for codec in WRITTEN:
        print(f"{codec:10} {digest(code_of(codec, c) for c in CHARS):#018x}（書く側）")
    print(f"{'一致' if check else '作成'}: {TABLE}（{len(table)} バイト）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
