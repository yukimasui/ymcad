#!/usr/bin/env python3
"""書き出した DXF が R12 (AC1009) として妥当かを独立に検証する。

`cad-core` のラウンドトリップテストは「自分で書いて自分で読む」ため、
自分の書き出しにバグがあっても通ってしまう。このスクリプトは
Rust の実装とは**別のロジック**で構造を検査し、その盲点を埋める。

LibreCAD / QCAD で開けるかの最終確認の代わりにはならないが、
ビューアが無い環境でも回せる。

使い方:
    cargo run --release            # アプリで図面を保存する
    python3 tools/validate_dxf_r12.py path/to/drawing.dxf
"""

import cmath
import math
import re
import sys
from collections import Counter
from pathlib import Path

# R12 (AC1009) には存在しないエンティティ。書き出していたら誤り。
NOT_IN_R12 = {
    "LWPOLYLINE", "ELLIPSE", "SPLINE", "MTEXT",
    "HATCH", "REGION", "LEADER", "TOLERANCE",
}
KNOWN_SECTIONS = {"HEADER", "TABLES", "ENTITIES", "BLOCKS", "CLASSES", "OBJECTS"}
STRUCTURAL = {"SECTION", "ENDSEC", "TABLE", "ENDTAB", "EOF"}
# $DWGCODEPAGE の名前と、Python のコーデック。ymcad が書くのはこの 2 つだけ（ADR-0076）。
CODE_PAGES = {"ANSI_932": "cp932", "ANSI_1252": "cp1252"}
# LTYPE の表に無くてもよい線種。
BUILT_IN_LINETYPES = {"CONTINUOUS", "BYLAYER", "BYBLOCK"}


def is_finite_number(text: str) -> bool:
    try:
        return math.isfinite(float(text))
    except ValueError:
        return False


def is_handle(text: str) -> bool:
    return re.fullmatch("[0-9A-F]{1,16}", text) is not None and int(text, 16) > 0


def name_key(name: str) -> str:
    """同じ名前かを比べる形。\\U+XXXX を字に戻し、大文字にそろえる（R12 の名前は区別しない）。"""

    def char(escapes: re.Match[str]) -> str:
        return bytes.fromhex(escapes[0].replace("\\U+", "")).decode("utf-16-be", "replace")

    return re.sub(r"(?:\\U\+[0-9A-Fa-f]{4})+", char, name).upper()


def read_text(path: Path, errors: list[str]) -> tuple[str, str]:
    """ファイルが名乗る文字コード（$DWGCODEPAGE）で読む。(本文, 名乗り) を返す。

    名乗りを信じて読むソフトで化けないように、名乗りの無い ASCII でない字も、読めないバイトも誤りにする。
    """
    raw = path.read_bytes()
    found = re.search(rb"\$DWGCODEPAGE\r?\n *3\r?\n([^\r\n]*)", raw)
    declared = found[1].decode("ascii", "replace") if found else ""
    codec = CODE_PAGES.get(declared, "ascii")
    if found and declared not in CODE_PAGES:
        errors.append(f"知らない文字コードを名乗っている: {declared!r}")
    try:
        return raw.decode(codec), declared
    except UnicodeDecodeError as e:
        line = raw.count(b"\n", 0, e.start) + 1
        if found:
            errors.append(f"{line} 行目を、名乗っている文字コード {declared} で読めない: {e}")
        else:
            errors.append(f"文字コードを名乗っていないのに、{line} 行目に ASCII でない字がある")
        return raw.decode(codec, "replace"), declared


def split_records(pairs: list[tuple[str, str]]) -> list[tuple[str, list[tuple[str, str]]]]:
    """グループコード 0 ごとに分ける。(種類, 続く対) の並びを返す。"""
    records: list[tuple[str, list[tuple[str, str]]]] = []
    for code, val in pairs:
        if code == "0":
            records.append((val, []))
        elif records:
            records[-1][1].append((code, val))
    return records


def check_handles(records: list, seed: str | None) -> list[str]:
    """番号（グループコード 5）が重ならず、どれも次の番号（$HANDSEED）より小さいこと。

    番号が重なった図形を捨てる読み手がある（ezdxf）。番号の無い物（レイヤなど）には $HANDSEED から
    番号を振るので、それが無いか小さいと、読んだ後で重なる。
    """
    # HEADER の 5 は $HANDSEED。
    handles = [v for kind, body in records if kind != "SECTION" for c, v in body if c == "5"]
    odd = sorted({h for h in handles if not is_handle(h)})
    if odd:
        return [f"番号（グループコード 5）が 1 以上の 16 進の数でない: {odd}"]
    errors = []
    numbers = Counter(int(h, 16) for h in handles)
    repeated = [f"{n:X}" for n, count in sorted(numbers.items()) if count > 1]
    if repeated:
        errors.append(f"番号（グループコード 5）が重なっている: {repeated}")
    if handles and seed is None:
        errors.append("番号（グループコード 5）を使っているのに、$HANDSEED が無い")
    elif handles and not (is_handle(seed) and int(seed, 16) > max(numbers)):
        errors.append(f"$HANDSEED が、使っている番号より大きくない: {seed!r}")
    return errors


def check_names(records: list) -> tuple[list[str], list[str]]:
    """INSERT が指す BLOCK がどれもあり、ブロックどうし・レイヤどうしの名前が重ならないこと。"""

    def names(kind: str) -> list[str]:
        return [dict(body).get("2", "") for k, body in records if k == kind]

    errors = []
    for kind, label in (("BLOCK", "ブロック"), ("LAYER", "レイヤ")):
        repeated = sorted(n for n, count in Counter(map(name_key, names(kind))).items() if count > 1)
        if repeated:
            errors.append(f"{label}の名前が重なっている: {repeated}")
    missing = sorted(set(map(name_key, names("INSERT"))) - set(map(name_key, names("BLOCK"))))
    if missing:
        errors.append(f"無いブロックを指す INSERT がある: {missing}")
    return errors, names("BLOCK")


def check_texts(records: list) -> list[str]:
    """文字に、置く場所・高さ・中身・ある書体がそろっていて、揃えを変えたら基準点もあること。"""
    errors = []
    styles = {dict(body).get("2", "").upper() for kind, body in records if kind == "STYLE"}
    for kind, body in records:
        if kind != "TEXT":
            continue
        attrs = dict(body)
        horizontal, vertical = attrs.get("72", "0"), attrs.get("73", "0")
        numbers = ["10", "20", "40"]
        if (horizontal, vertical) != ("0", "0"):
            numbers += ["11", "21"]
        numbers += [code for code in ("41", "50") if code in attrs]
        odd = [code for code in numbers if not is_finite_number(attrs.get(code, ""))]
        if odd:
            errors.append(f"TEXT の {odd} が無いか、有限の数値でない: {attrs}")
            continue
        for code, label in (("40", "高さ"), ("41", "幅の倍率")):
            if not float(attrs.get(code, "1")) > 0.0:
                errors.append(f"TEXT の{label}が正でない: {attrs}")
        if horizontal not in ("0", "1", "2") or vertical not in ("0", "1", "2", "3"):
            errors.append(f"TEXT の揃え (72, 73) = ({horizontal}, {vertical}) を ymcad は書かない")
        if not attrs.get("1", "").strip():
            errors.append(f"TEXT に中身がない: {attrs}")
        if attrs.get("7", "").upper() not in styles:
            errors.append(f"定義の無い書体を使う TEXT がある: {attrs.get('7')!r}")
    return errors


def is_text_crossed(attrs: dict, style: dict, lines: list[tuple[complex, complex]]) -> bool:
    """文字の真ん中から、文字の高さの半分と離れを足した所までに、線があるか。"""
    center = complex(float(attrs["11"]), float(attrs["21"]))
    room = (0.5 * float(style["140"]) + float(style["147"])) * float(style["40"])
    for a, b in lines:
        along = b - a
        t = ((center - a) * along.conjugate()).real / abs(along) ** 2
        if abs(a + along * min(max(t, 0.0), 1.0) - center) < 0.999 * room:
            return True
    return False


def check_dimensions(records: list) -> list[str]:
    """寸法が、測る点・絵のブロック・見た目を持ち、絵の数字が、測る点から計算した値と合うこと。"""
    errors = []
    styles = {dict(body).get("2", ""): dict(body) for kind, body in records if kind == "DIMSTYLE"}
    apps = {dict(body).get("2", "") for kind, body in records if kind == "APPID"}
    pictures: dict[str, list[str]] = {}
    strokes: dict[str, list[tuple[complex, complex]]] = {}
    block = ""
    for kind, body in records:
        attrs = dict(body)
        if kind == "BLOCK":
            block = attrs.get("2", "")
            pictures[block] = []
            strokes[block] = []
        elif kind == "ENDBLK":
            block = ""
        elif kind == "TEXT" and block:
            pictures[block].append(attrs.get("1", ""))
        elif kind == "LINE" and block:
            strokes[block].append(tuple(complex(float(attrs[a]), float(attrs[b])) for a, b in (("10", "20"), ("11", "21"))))
        if kind != "DIMENSION":
            continue
        name = attrs.get("2", "")
        if not re.fullmatch(r"\*D[0-9]+", name) or name not in pictures or name == block:
            errors.append(f"寸法の絵のブロックが、寸法より前に無い: {name!r}")
            continue
        style = styles.get(attrs.get("3", ""))
        if style is None:
            errors.append(f"定義の無い見た目を使う寸法がある: {attrs.get('3')!r}")
            continue
        # 拡張データ: 矢印の形・長さの桁・角度の桁・桁区切り。
        own = [(c, v) for c, v in body if int(c) >= 1000]
        limits = (4, 8, 8, 1)
        is_known = own[:1] == [("1001", "YMCAD")] and [c for c, _ in own[1:]] == ["1070"] * len(limits)
        if not is_known or not all(v.isdigit() and int(v) <= m for (_, v), m in zip(own[1:], limits)):
            errors.append(f"寸法 {name} の拡張データが、決めた並びでない: {own}")
            continue
        if "YMCAD" not in apps:
            errors.append("拡張データの名前 YMCAD が APPID の表に無い")
            continue
        # 文字の位置（DIMTAD・DIMTIH・DIMTOH・DIMTOFL）。線の上・線の間・線の間に水平。
        place = tuple(style.get(c, "") for c in ("77", "73", "74", "172"))
        if place not in {("1", "0", "0", "1"), ("0", "0", "0", "0"), ("0", "1", "1", "0")}:
            errors.append(f"寸法 {name} の文字の位置の指定が、決めた組でない: {place}")
            continue
        if place[0] == "0" and is_text_crossed(attrs, style, strokes[name]):
            errors.append(f"寸法 {name} の線が、線の間に置いた文字に当たっている")
            continue
        shape = int(attrs.get("70", "-1")) & 7
        points = {0: (10, 13, 14), 1: (10, 13, 14), 3: (10, 15), 4: (10, 15), 5: (10, 13, 14, 15)}
        if shape not in points:
            errors.append(f"寸法の種類 {attrs.get('70')} を ymcad は書かない")
            continue
        codes = [str(c + d) for c in (11, *points[shape]) for d in (0, 10)] + ["50"] * (shape == 0)
        if not all(is_finite_number(attrs.get(c, "")) for c in codes):
            errors.append(f"寸法 {name} の点か角度が無いか、有限の数値でない: {attrs}")
            continue
        at = {c: complex(float(attrs[str(c)]), float(attrs[str(c + 10)])) for c in points[shape]}
        if shape == 5:
            start, end, through = (cmath.phase(at[c] - at[15]) for c in (13, 14, 10))
            sweep = (end - start) % math.tau
            is_inside = (through - start) % math.tau <= sweep
            value = math.degrees(sweep if is_inside else math.tau - sweep)
        else:
            across = at[14] - at[13] if shape < 2 else at[15] - at[10]
            if shape == 0:
                across = (across * cmath.rect(1.0, -math.radians(float(attrs["50"])))).real
            value = abs(across) * float(style["144"])
        if "<>" not in attrs.get("1", "<>"):
            continue
        shown = " ".join(pictures[name]).replace(",", "")
        numbers = re.findall(r"[0-9]+(?:\.[0-9]+)?(?:e[0-9]+)?", shown)
        slack = 0.5 * 10.0 ** -int(own[3 if shape == 5 else 2][1]) + 1e-6
        if not any(math.isclose(float(n), value, rel_tol=1e-9, abs_tol=slack) for n in numbers):
            errors.append(f"寸法 {name} の絵の数字 {shown!r} が、測った値 {value} と合わない")
    return errors


def check_linetypes(records: list, scale: str | None) -> tuple[list[str], list[str]]:
    """レイヤの線種が定義されていて、定義の刻みの数と合計が合うこと。"""
    errors = []
    defined = []
    for kind, body in records:
        if kind != "LTYPE":
            continue
        attrs = dict(body)
        name = attrs.get("2", "")
        defined.append(name)
        dashes = [val for code, val in body if code == "49"]
        if not all(is_finite_number(v) for v in [*dashes, attrs.get("40", "")]):
            errors.append(f"線種 {name} の刻みか合計が有限の数値でない: {body}")
            continue
        if attrs.get("73") != str(len(dashes)):
            errors.append(f"線種 {name} の刻みの数が合わない: {attrs.get('73')} と {len(dashes)} 個")
        total = sum(abs(float(v)) for v in dashes)
        if not math.isclose(total, float(attrs["40"]), abs_tol=1e-9):
            errors.append(f"線種 {name} の刻みの合計が合わない: {attrs['40']} と {total}")
    used = {dict(body).get("6", "").upper() for kind, body in records if kind == "LAYER"}
    missing = sorted(used - {n.upper() for n in defined} - BUILT_IN_LINETYPES)
    if missing:
        errors.append(f"定義の無い線種を使うレイヤがある: {missing}")
    # 読み手は、レイヤを読んだ時に名前で線種を引く。
    tables = [dict(body).get("2") for kind, body in records if kind == "TABLE"]
    if "LAYER" in tables and "LTYPE" in tables[tables.index("LAYER") :]:
        errors.append("LTYPE の表が LAYER の表より後ろにある")
    if scale is not None and not (is_finite_number(scale) and float(scale) > 0.0):
        errors.append(f"$LTSCALE が正の数でない: {scale!r}")
    return errors, defined


def validate(path: Path) -> tuple[list[str], list[str], dict]:
    """(エラー, 警告, 概要) を返す。"""
    errors: list[str] = []
    warnings: list[str] = []
    text, declared_encoding = read_text(path, errors)
    # `splitlines` は改行でない字（U+2028 など）でも分けるので使わない。
    lines = [line.removesuffix("\r") for line in text.removesuffix("\n").split("\n")]

    # 1. すべての値は「グループコード行 + 値行」の対
    if len(lines) % 2 != 0:
        errors.append("行数が奇数。コードと値の対になっていない")
    pairs = [(lines[i].strip(), lines[i + 1]) for i in range(0, len(lines) - 1, 2)]
    for i, (code, _) in enumerate(pairs):
        if not code.lstrip("-").isdigit():
            errors.append(f"対 {i}: グループコード {code!r} が数値でない")

    # 2. SECTION / ENDSEC の対応
    depth = 0
    sections: list[str] = []
    for code, val in pairs:
        if code == "0" and val == "SECTION":
            depth += 1
        elif code == "0" and val == "ENDSEC":
            depth -= 1
            if depth < 0:
                errors.append("ENDSEC が SECTION より多い")
        elif code == "2" and depth == 1 and val in KNOWN_SECTIONS:
            sections.append(val)
    if depth != 0:
        errors.append(f"SECTION と ENDSEC が釣り合っていない (depth={depth})")
    for required in ("HEADER", "TABLES", "ENTITIES"):
        if required not in sections:
            errors.append(f"必須セクション {required} が無い")

    # 3. 終端
    if lines[-2:] != ["0", "EOF"]:
        errors.append("ファイルが '0' / 'EOF' で終わっていない")

    # 4. ヘッダ変数
    header = {}
    for i, (code, val) in enumerate(pairs):
        if code == "9" and i + 1 < len(pairs):
            header[val] = pairs[i + 1][1]
    if header.get("$ACADVER") != "AC1009":
        errors.append(f"$ACADVER が AC1009 でない: {header.get('$ACADVER')!r}")
    # 版を読んだ所で文字コードを決め直す読み手がある（LibreCAD）。
    if [v for v in header if v in ("$ACADVER", "$DWGCODEPAGE")] == ["$DWGCODEPAGE", "$ACADVER"]:
        errors.append("$DWGCODEPAGE が $ACADVER より前にある")
    for var in ("$INSBASE", "$EXTMIN", "$EXTMAX"):
        if var not in header:
            warnings.append(f"ヘッダ変数 {var} が無い。拒否する読み手がある")

    # 現在レイヤ（$CLAYER）は、レイヤの表にあること。
    layer_names = [
        pairs[i + 1][1]
        for i, pair in enumerate(pairs[:-1])
        if pair == ("0", "LAYER") and pairs[i + 1][0] == "2"
    ]
    if header.get("$CLAYER") not in layer_names:
        errors.append(f"$CLAYER {header.get('$CLAYER')!r} がレイヤの表に無い")

    # 5. R12 に無いエンティティ
    entities = [v for c, v in pairs if c == "0"]
    banned = NOT_IN_R12 & set(entities)
    if banned:
        errors.append(f"R12 に存在しないエンティティを書き出している: {sorted(banned)}")

    # 6. POLYLINE / VERTEX / SEQEND の入れ子
    i = 0
    while i < len(entities):
        if entities[i] == "POLYLINE":
            j = i + 1
            verts = 0
            while j < len(entities) and entities[j] == "VERTEX":
                verts += 1
                j += 1
            if j >= len(entities) or entities[j] != "SEQEND":
                errors.append(f"POLYLINE (位置 {i}) に SEQEND が続いていない")
            if verts < 2:
                errors.append(f"POLYLINE (位置 {i}) の VERTEX が {verts} 個しかない")
            i = j
        i += 1

    # 7. 頂点の座標とふくらみ（42 = 次の頂点までの円弧の、中心角 / 4 の正接）
    arcs = 0
    attrs: dict[str, str] | None = None
    for code, val in [*pairs, ("0", "")]:
        if code == "0":
            if attrs is not None:
                for want in ("10", "20"):
                    if want not in attrs:
                        errors.append(f"VERTEX に {want} が無い: {attrs}")
                for key in ("10", "20", "42"):
                    if key in attrs and not is_finite_number(attrs[key]):
                        errors.append(f"VERTEX の {key} が有限の数値でない: {attrs[key]!r}")
                bulge = attrs.get("42", "0")
                if is_finite_number(bulge) and float(bulge) != 0.0:
                    arcs += 1
            attrs = {} if val == "VERTEX" else None
        elif attrs is not None:
            attrs[code] = val

    # 8. レイヤ表と参照の整合
    declared: set[str] = set()
    referenced: set[str] = set()
    in_layer_table = False
    for code, val in pairs:
        if code == "2" and val == "LAYER":
            in_layer_table = True
            continue
        if code == "0" and val == "ENDTAB":
            in_layer_table = False
        if in_layer_table and code == "2":
            declared.add(val)
        if not in_layer_table and code == "8":
            referenced.add(val)
    missing = referenced - declared
    if missing:
        errors.append(f"レイヤ表に無いレイヤを参照している: {sorted(missing)}")

    # 9. R12 で安全なレイヤ名か
    for name in sorted(declared):
        if name != name.upper() or " " in name:
            warnings.append(f"レイヤ名 {name!r} が R12 で安全な形でない（大文字・空白なし）")

    # 10. 番号・名前・線種
    records = split_records(pairs)
    errors += check_handles(records, header.get("$HANDSEED"))
    name_errors, blocks = check_names(records)
    linetype_errors, linetypes = check_linetypes(records, header.get("$LTSCALE"))
    errors += name_errors + linetype_errors + check_texts(records)
    errors += check_dimensions(records)

    summary = {
        "lines": len(lines),
        "encoding": declared_encoding or "ASCII（名乗りなし）",
        "sections": sections,
        "entities": dict(Counter(e for e in entities if e not in STRUCTURAL)),
        "arcs": arcs,
        "blocks": blocks,
        "linetypes": linetypes,
        "declared_layers": sorted(declared),
        "referenced_layers": sorted(referenced),
    }
    return errors, warnings, summary


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__)
        return 2
    path = Path(sys.argv[1])
    if not path.is_file():
        print(f"ファイルがありません: {path}")
        return 2

    errors, warnings, summary = validate(path)

    print(f"検証対象: {path} ({summary['lines']} 行)")
    print(f"文字コード: {summary['encoding']}")
    print(f"セクション: {summary['sections']}")
    print(f"エンティティ: {summary['entities']}")
    print(f"ポリラインの円弧の区間: {summary['arcs']} 個")
    print(f"ブロック: {summary['blocks']}")
    print(f"線種の定義: {summary['linetypes']}")
    print(f"宣言レイヤ: {summary['declared_layers']}")
    print(f"参照レイヤ: {summary['referenced_layers']}")
    print()

    if errors:
        print("❌ エラー:")
        for e in errors:
            print("  -", e)
    else:
        print("✅ R12 構造の検証をすべて通過")
    if warnings:
        print("⚠ 警告:")
        for w in warnings:
            print("  -", w)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
