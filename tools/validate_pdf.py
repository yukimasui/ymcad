#!/usr/bin/env python3
"""書き出した PDF の構造と、紙の上の大きさを独立に検証する。

Rust のテストは「書いた数字」しか見ないので、単位の取り違えや目次の位置のずれを見逃す。
このスクリプトは Rust とは別のロジックで PDF を読み、`pdftoppm`（poppler）があれば
画像にして、線の位置を画素で測る。

使い方:
    cargo run -p cad-core --example write_pdf -- ruler.pdf 50
    python3 tools/validate_pdf.py ruler.pdf --paper 420x297 --ruler

`--ruler` は write_pdf の図（100mm の正方形と半径 40mm の円、その中の塗り）だと決めて測る。
`--need-image` を付けると、`pdftoppm` が無いときに失敗にする（CI で、黙って飛ばさないため）。
"""

import argparse
import math
import re
import shutil
import subprocess
import sys
from pathlib import Path

# 1mm がちょうど 10 画素になる解像度。
DPI = 254
PX_PER_MM = 10

# ページの中身に出てよい命令と、引数の数（None は数えない）。
OPERATORS = {
    "cm": 6, "re": 4, "W": 0, "n": 0, "J": 1, "j": 1, "w": 1, "d": None,
    "G": 1, "RG": 3, "g": 1, "rg": 3, "m": 2, "l": 2, "c": 6, "h": 0, "S": 0, "f*": 0,
}


def check_structure(data: bytes, paper: tuple[float, float] | None) -> list[str]:
    errors = []
    if not data.startswith(b"%PDF-1."):
        errors.append("先頭が %PDF-1.x ではない")
    if not data.endswith(b"%%EOF\n"):
        errors.append("末尾が %%EOF ではない")
    start = re.search(rb"startxref\n(\d+)\n%%EOF\n$", data)
    if not start:
        return [*errors, "startxref が無い"]
    table_at = int(start[1])
    header = re.match(rb"xref\n0 (\d+)\n", data[table_at:])
    if not header:
        return [*errors, f"startxref の {table_at} バイト目に xref が無い"]
    count = int(header[1])
    rows_at = table_at + header.end()
    rows = [data[rows_at + 20 * i : rows_at + 20 * (i + 1)] for i in range(count)]
    if not data[rows_at + 20 * count :].startswith(b"trailer\n"):
        errors.append("xref の行が 20 バイトずつで終わっていない")
    if rows[0] != b"0000000000 65535 f \n":
        errors.append(f"xref の先頭の行が違う: {rows[0]!r}")
    objects = {}
    for number, row in enumerate(rows[1:], 1):
        entry = re.fullmatch(rb"(\d{10}) 00000 n \n", row)
        if not entry:
            errors.append(f"xref の {number} 番の形が違う: {row!r}")
            continue
        at = int(entry[1])
        head = b"%d 0 obj\n" % number
        if not data[at:].startswith(head):
            errors.append(f"xref の {number} 番の位置 {at} に、そのオブジェクトが無い")
            continue
        objects[number] = data[at + len(head) :]
    trailer = data[rows_at + 20 * count :]
    if b"/Size %d " % count not in trailer:
        errors.append("trailer の /Size が xref の数と違う")
    page = objects.get(3, b"").split(b"endobj")[0]
    box = re.search(rb"/MediaBox \[0 0 ([\d.]+) ([\d.]+)\]", page)
    if not box:
        errors.append("ページに /MediaBox が無い")
    elif paper:
        size = [float(v) / 72 * 25.4 for v in box.groups()]
        if any(abs(a - b) > 0.001 for a, b in zip(size, paper)):
            errors.append(f"紙の大きさが {size[0]:.3f} x {size[1]:.3f}mm（求めるのは {paper}）")
    stream = re.match(rb"<< /Length (\d+) >>\nstream\n", objects.get(4, b""))
    if not stream:
        return [*errors, "ページの中身が無い"]
    body = objects[4][stream.end() :]
    length = int(stream[1])
    if not body[length:].startswith(b"endstream\nendobj\n"):
        errors.append(f"/Length {length} の所で中身が終わっていない")
    return errors + check_content(body[:length].decode("ascii"))


def check_content(text: str) -> list[str]:
    """命令の名前・引数の数・順番（線を始める前に続けない）。"""
    errors = []
    args = []
    drawing = False
    for token in re.sub(r"\[[^\]]*\]", "0", text).split():
        if re.fullmatch(r"-?\d+(\.\d+)?", token):
            args.append(float(token))
            continue
        if token not in OPERATORS:
            errors.append(f"知らない命令: {token}")
        elif OPERATORS[token] is not None and OPERATORS[token] != len(args):
            errors.append(f"{token} の引数が {len(args)} 個")
        if token == "m":
            drawing = True
        elif token in ("l", "c", "h") and not drawing:
            errors.append(f"m の前に {token} がある")
        elif token in ("S", "f*"):
            if not drawing:
                errors.append(f"何も描かずに {token} がある")
            drawing = False
        args = []
        if len(errors) > 10:
            break
    if drawing or args:
        errors.append("描きかけのまま終わっている")
    return errors


class Image:
    """pdftoppm の灰色の画像（PGM）。"""

    def __init__(self, path: Path):
        done = subprocess.run(
            ["pdftoppm", "-r", str(DPI), "-gray", str(path)], capture_output=True, check=True
        )
        header = re.match(rb"P5\n(\d+) (\d+)\n255\n", done.stdout)
        assert header, "pdftoppm の画像を読めない"
        self.width, self.height = int(header[1]), int(header[2])
        self.pixels = done.stdout[header.end() :]

    def ink(self, x: int, y: int) -> int:
        """画素の濃さ（白 0 〜 黒 255）。"""
        return 255 - self.pixels[y * self.width + x]

    def center(self, x: float, y: float, dx: float, dy: float, reach: int = 20) -> float:
        """(x, y) から (dx, dy) の向きへ前後 `reach` 画素の、線の濃さの重心（(x, y) からの距離）。"""
        total = weight = 0.0
        for i in range(-4 * reach, 4 * reach + 1):
            t = i / 4
            ink = self.ink(int(x + dx * t), int(y + dy * t))
            total += ink
            weight += ink * t
        return weight / total if total else math.inf


def check_ruler(path: Path) -> list[str]:
    image = Image(path)
    print(f"  画像: {image.width} x {image.height} 画素（1mm = {PX_PER_MM} 画素）")
    errors = []
    if (image.width, image.height) != (4200, 2970):
        errors.append(f"A3 横が 4200 x 2970 画素にならない: {image.width} x {image.height}")
        return errors
    # 正方形の 4 辺。角と円を避けた高さで測る。画素の中心は 0.5 ずれる。
    left = 1600 + image.center(1600, 1030, 1, 0)
    right = 2600 + image.center(2600, 1030, 1, 0)
    top = 985 + image.center(1650, 985, 0, 1)
    bottom = 1985 + image.center(1650, 1985, 0, 1)
    for name, px in (("横", right - left), ("縦", bottom - top)):
        print(f"  100mm の辺（{name}）: {px:.2f} 画素 = {px / PX_PER_MM:.3f}mm")
        if abs(px - 1000) > 0.5:
            errors.append(f"100mm の辺（{name}）が {px / PX_PER_MM:.3f}mm")
    middle = ((left + right) / 2, (top + bottom) / 2)
    if math.dist(middle, (2100, 1485)) > 1:
        errors.append(f"正方形が紙の真ん中に無い: {middle}")
    radii = []
    for degree in range(0, 360, 3):
        c, s = math.cos(math.radians(degree)), math.sin(math.radians(degree))
        radii.append(400 + image.center(middle[0] + 400 * c, middle[1] + 400 * s, c, s, 15))
    print(f"  半径 40mm の円: {min(radii):.2f} 〜 {max(radii):.2f} 画素")
    if min(radii) < 399 or max(radii) > 401:
        errors.append(f"円の半径が {min(radii):.2f} 〜 {max(radii):.2f} 画素（400 のはず）")
    return errors + check_hatches(image)


def check_hatches(image: Image) -> list[str]:
    """塗りの濃さと、模様の線の場所。座標は、正方形の左下からの mm。"""
    errors = []
    for name, x, y, want in (
        ("塗りつぶし（濃さ 50%）", 32.5, 50, 128),
        ("塗りつぶしの穴", 40, 50, 0),
        ("塗りの間", 52.5, 50, 0),
        ("模様の線の間", 65, 50, 0),
        ("潰れる模様（濃さ 25%）", 82, 50, 64),
    ):
        ink = image.ink(int(1600 + PX_PER_MM * x), int(1985 - PX_PER_MM * y))
        print(f"  {name}: {ink}")
        if abs(ink - want) > 3:
            errors.append(f"{name}の濃さが {ink}（{want} のはず）")
    for y in (42.5, 47.5, 52.5, 57.5):
        off = image.center(2250, 1985 - PX_PER_MM * y, 0, 1)
        if abs(off) > 1:
            errors.append(f"模様の線が、高さ {y}mm から {off / PX_PER_MM:.2f}mm ずれている")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description="書き出した PDF を検証する")
    parser.add_argument("path", type=Path)
    parser.add_argument("--paper", help="紙の大きさ [mm]（例: 420x297）")
    parser.add_argument("--ruler", action="store_true", help="write_pdf の図として寸法を測る")
    parser.add_argument("--need-image", action="store_true", help="pdftoppm が無ければ失敗にする")
    args = parser.parse_args()

    paper = tuple(float(v) for v in args.paper.split("x")) if args.paper else None
    errors = check_structure(args.path.read_bytes(), paper)
    if args.ruler and not errors:
        if shutil.which("pdftoppm"):
            errors += check_ruler(args.path)
        elif args.need_image:
            errors.append("pdftoppm が無い")
        else:
            print("  pdftoppm が無いので、画像では測っていない")
    for e in errors:
        print(f"NG: {e}")
    if not errors:
        print(f"OK: {args.path}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
