#!/usr/bin/env python3
"""書き出した SVG の構造と、紙の上の大きさを独立に検証する。

Rust とは別のロジックで SVG を読み、単位（mm）と座標の対応、紙からのはみ出し、図の寸法を確かめる。

使い方:
    cargo run -p cad-core --example write_pdf -- ruler.svg 50
    python3 tools/validate_svg.py ruler.svg --paper 420x297 --ruler
    python3 tools/validate_svg.py sample.svg --same-as sample.pdf

`--ruler` は write_pdf の図（100mm の正方形と半径 40mm の円、その中の塗り）だと決めて測る。
`--same-as` は、同じ図面から書いた PDF と、線と塗りを 1 つずつ突き合わせる（形・色・破線・太さ・順）。
"""

import argparse
import math
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

SVG = "{http://www.w3.org/2000/svg}"
NUMBER = r"-?\d+(?:\.\d+)?"
# 命令ごとの、引数の数。
ARGS = {"M": 2, "L": 2, "C": 6, "Z": 0}
# 描いてよい所を越えて書いてよい幅 [mm]（切り抜かれて見えない）。
SPILL = 10.0
# 定規の図の塗りの色。黒の 50% と 25%。
SOLID, PALE = 127, 191


def parse_path(data: str) -> list[tuple[str, tuple[float, ...]]]:
    """`d` を (命令, 引数) の列にする。読めない字があれば ValueError。"""
    if not re.fullmatch(rf"(?:[MLCZ]|{NUMBER}| )*", data):
        raise ValueError("知らない命令か数の書き方がある")
    steps = []
    for name, rest in re.findall(r"([MLCZ])([^MLCZ]*)", data):
        args = tuple(float(v) for v in rest.split())
        if len(args) != ARGS[name]:
            raise ValueError(f"{name} の引数が {len(args)} 個")
        steps.append((name, args))
    if not steps or steps[0][0] != "M":
        raise ValueError("M で始まっていない")
    return steps


def points(steps) -> list[tuple[float, float]]:
    return [p for _, args in steps for p in zip(args[::2], args[1::2])]


class Drawing:
    """読んだ SVG。`marks` は 1 つの線か塗り: (種類, 色, 破線, 道のり)。"""

    def __init__(self, path: Path):
        self.errors = []
        self.marks = []
        self.clip = None
        root = ET.parse(path).getroot()
        if root.tag != SVG + "svg":
            self.errors.append(f"根が svg ではない: {root.tag}")
        size = [re.fullmatch(rf"({NUMBER})mm", root.get(k, "")) for k in ("width", "height")]
        box = [float(v) for v in root.get("viewBox", "").split()]
        if not all(size) or len(box) != 4:
            raise ValueError("width / height（mm）か viewBox が無い")
        self.width, self.height = (float(m[1]) for m in size)
        if box != [0, 0, self.width, self.height]:
            self.errors.append(f"viewBox {box} が大きさ {self.width}x{self.height}mm と合わない")
        for child in root:
            tag = child.tag.removeprefix(SVG)
            if tag == "clipPath":
                rect = child[0]
                x, y, w, h = (float(rect.get(k)) for k in ("x", "y", "width", "height"))
                self.clip = (x, y, x + w, y + h)
            elif tag == "g":
                self.read_group(child)
            elif tag not in ("title", "rect"):
                self.errors.append(f"知らない要素: {tag}")

    def read_group(self, group):
        self.line_width = float(group.get("stroke-width"))
        if (group.get("clip-path") is None) != (self.clip is None):
            self.errors.append("切り抜きの定義と使う所がそろっていない")
        for path in group:
            try:
                steps = parse_path(path.get("d", ""))
            except ValueError as why:
                self.errors.append(f"{len(self.marks) + 1} 番目の path: {why}")
                continue
            is_fill = path.get("fill") is not None
            color = path.get("fill" if is_fill else "stroke", "")
            if not re.fullmatch(r"#[0-9a-f]{6}", color):
                self.errors.append(f"{len(self.marks) + 1} 番目の path の色が違う: {color!r}")
                continue
            if is_fill and path.get("fill-rule") != "evenodd":
                self.errors.append("塗りの決まりが偶奇でない（穴が塗られる）")
            dashes = tuple(float(v) for v in path.get("stroke-dasharray", "").split())
            if bool(dashes) != (path.get("stroke-linecap") == "butt"):
                self.errors.append("端が平らなのは破線だけのはず")
            rgb = tuple(int(color[i : i + 2], 16) for i in (1, 3, 5))
            self.marks.append(("fill" if is_fill else "line", rgb, dashes, steps))

    def check_inside(self):
        """紙（切り抜くなら、切り抜いた所の少し外）から出ていないこと。"""
        x0, y0, x1, y1 = (0, 0, self.width, self.height)
        if self.clip:
            cx0, cy0, cx1, cy1 = self.clip
            if min(cx0 - x0, cy0 - y0, x1 - cx1, y1 - cy1) < -0.001:
                self.errors.append(f"切り抜く所 {self.clip} が紙からはみ出している")
            x0, y0, x1, y1 = cx0 - SPILL, cy0 - SPILL, cx1 + SPILL, cy1 + SPILL
        for kind, _, _, steps in self.marks:
            half = self.line_width / 2 if kind == "line" and not self.clip else 0
            for x, y in points(steps):
                if not (x0 + half - 0.001 <= x <= x1 - half + 0.001) or not (
                    y0 + half - 0.001 <= y <= y1 - half + 0.001
                ):
                    self.errors.append(f"({x}, {y}) が紙からはみ出している")
                    return


def check_ruler(drawing: Drawing) -> list[str]:
    errors = []
    lines = [m for m in drawing.marks if m[0] == "line"]
    square = [p for p in points(lines[-2][3])]
    xs, ys = [p[0] for p in square], [p[1] for p in square]
    for name, length in (("横", max(xs) - min(xs)), ("縦", max(ys) - min(ys))):
        print(f"  100mm の辺（{name}）: {length:.4f}mm")
        if abs(length - 100) > 0.001:
            errors.append(f"100mm の辺（{name}）が {length:.4f}mm")
    middle = ((max(xs) + min(xs)) / 2, (max(ys) + min(ys)) / 2)
    if math.dist(middle, (drawing.width / 2, drawing.height / 2)) > 0.001:
        errors.append(f"正方形が紙の真ん中に無い: {middle}")
    radii = []
    at = None
    for name, args in lines[-1][3]:
        if name == "C":
            p = [at, args[0:2], args[2:4], args[4:6]]
            for i in range(17):
                t = i / 16
                w = ((1 - t) ** 3, 3 * t * (1 - t) ** 2, 3 * t * t * (1 - t), t**3)
                spot = [sum(k * q[axis] for k, q in zip(w, p)) for axis in (0, 1)]
                radii.append(math.dist(spot, middle))
        if args:
            at = args[-2:]
    if not radii:
        return [*errors, "円が無い"]
    print(f"  半径 40mm の円: {min(radii):.4f} 〜 {max(radii):.4f}mm")
    if min(radii) < 39.999 or max(radii) > 40.001:
        errors.append("円の半径が 40mm でない")
    # 上が上のままか。塗りは、薄い面（潰れる模様）、塗りつぶしの順（薄い面が上だと、塗りつぶしを隠す: ADR-0066）。
    # 場所は、正方形の左からと下から [mm]。
    faces = [("潰れる模様", PALE, 78, 46), ("塗りつぶし", SOLID, 30, 40)]
    fills = [m for m in drawing.marks if m[0] == "fill"]
    if [m[1] for m in fills] != [(gray,) * 3 for _, gray, _, _ in faces]:
        return [*errors, f"塗りの色か順が違う: {[m[1] for m in fills]}"]
    for (name, _, left, up), mark in zip(faces, fills):
        corner = (min(xs) + left, max(ys) - up)
        if min(math.dist(p, corner) for p in points(mark[3])) > 0.001:
            errors.append(f"{name}の左下の角が {corner} に無い（上下が逆？）")
    return errors


def read_pdf(path: Path):
    """ymcad の書いた PDF の、線と塗り。形は `Drawing.marks` と同じ（縦の向きだけ PDF のまま）。"""
    data = path.read_bytes()
    stream = re.search(rb"<< /Length (\d+) >>\nstream\n", data)
    body = data[stream.end() : stream.end() + int(stream[1])].decode("ascii")
    marks, steps, args = [], [], []
    colors = {"line": (0, 0, 0), "fill": (0, 0, 0)}
    dashes, line_width = (), None
    for token in re.findall(r"\[[^\]]*\]|\S+", body):
        if token.startswith("["):
            dashes = tuple(float(v) for v in token[1:-1].split())
            continue
        if re.fullmatch(NUMBER, token):
            args.append(float(token))
            continue
        if token in ("m", "l", "c", "h"):
            steps.append(({"m": "M", "l": "L", "c": "C", "h": "Z"}[token], tuple(args)))
        elif token in ("G", "RG", "g", "rg"):
            rgb = args * 3 if len(args) == 1 else args
            kind = "line" if token.isupper() else "fill"
            colors[kind] = tuple(round(v * 255) for v in rgb)
        elif token == "w":
            line_width = args[0]
        elif token == "S":
            marks.append(("line", colors["line"], dashes, steps))
            steps = []
        elif token == "f*":
            marks.append(("fill", colors["fill"], (), steps))
            steps = []
        args = []
    return marks, line_width


def check_same(drawing: Drawing, pdf: Path) -> list[str]:
    marks, line_width = read_pdf(pdf)
    print(f"  PDF と比べる: 線と塗りが {len(marks)} 個")
    if line_width != drawing.line_width:
        return [f"線の太さが違う: PDF {line_width} / SVG {drawing.line_width}"]
    if not marks or len(marks) != len(drawing.marks):
        return [f"線と塗りの数が違う: PDF {len(marks)} / SVG {len(drawing.marks)}"]
    for i, (a, b) in enumerate(zip(marks, drawing.marks), 1):
        if a[:3] != b[:3] or [s[0] for s in a[3]] != [s[0] for s in b[3]]:
            return [f"{i} 番目の線か塗りが違う: PDF {a[:3]} / SVG {b[:3]}"]
        for (x, y), (sx, sy) in zip(points(a[3]), points(b[3])):
            if abs(x - sx) > 0.0002 or abs(drawing.height - y - sy) > 0.0002:
                return [f"{i} 番目の場所が違う: PDF ({x}, {y}) / SVG ({sx}, {sy})"]
    return []


def main() -> int:
    parser = argparse.ArgumentParser(description="書き出した SVG を検証する")
    parser.add_argument("path", type=Path)
    parser.add_argument("--paper", help="紙の大きさ [mm]（例: 420x297）")
    parser.add_argument("--ruler", action="store_true", help="write_pdf の図として寸法を測る")
    parser.add_argument("--same-as", type=Path, help="同じ図面から書いた PDF")
    args = parser.parse_args()

    try:
        drawing = Drawing(args.path)
    except (ET.ParseError, ValueError) as why:
        print(f"NG: SVG として読めない: {why}")
        return 1
    drawing.check_inside()
    errors = drawing.errors
    if not drawing.marks:
        errors.append("何も描いていない")
    if args.paper:
        paper = tuple(float(v) for v in args.paper.split("x"))
        if (drawing.width, drawing.height) != paper:
            errors.append(f"紙の大きさが {drawing.width}x{drawing.height}mm（求めるのは {args.paper}）")
    if args.ruler and not errors:
        errors += check_ruler(drawing)
    if args.same_as and not errors:
        errors += check_same(drawing, args.same_as)
    for e in errors[:20]:
        print(f"NG: {e}")
    if not errors:
        print(f"OK: {args.path}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
