#!/usr/bin/env python3
"""ymcad のネイティブ形式（.ymc）を Rust とは独立に検査する。

なぜ必要か
----------
ラウンドトリップテストは「自分で書いて自分で読む」ため、**書き出し側のバグを
見逃す**。書き手と読み手が同じ誤解をしていれば往復は成立してしまう。
`validate_dxf_r12.py` がこの盲点を埋めるために存在するのと同じ理由で、
ネイティブ形式にもこのスクリプトが必要になる。

**バイナリではこの盲点はテキストより深い。** DXF なら保存したファイルを
エディタで開けば構造が目で見えるが、バイナリは開いても分からない。

いちばん効く検査は「**ファイル末尾でぴったり尽きること**」。
書き出し漏れ・過剰があれば、余りバイトか不足として必ず露見する。

使い方
------
    python3 tools/validate_ymc.py drawing.ymc
    python3 tools/validate_ymc.py drawing.ymc --expect line=3,arc=1,xline=1
    python3 tools/validate_ymc.py drawing.ymc --verbose

終了コード 0 で合格、1 で不合格。
"""

from __future__ import annotations

import argparse
import math
import struct
import sys
import unicodedata
from decimal import Decimal
from pathlib import Path

# crates/cad-core/src/native/mod.rs と一致していること。
MAGIC = b"YMCAD\x1a\0\0"
MAX_KNOWN_VERSION = 8
# コンポーネント定義セクションが入った最初の版。
VERSION_WITH_COMPONENTS = 2
# パラメータと束縛が入った最初の版。
VERSION_WITH_PARAMS = 3
# 円弧の区間を持つポリライン（図形の種類 6）が入った最初の版。
VERSION_WITH_BULGES = 4
# 文字（図形の種類 7 と、束縛スロット 21〜24）が入った最初の版。
VERSION_WITH_TEXT = 5
# 寸法（図形の種類 8）が入った最初の版。
VERSION_WITH_DIMENSIONS = 6
# 図面の設定（現在レイヤと、これから置く寸法の見た目）が入った最初の版。
VERSION_WITH_SETTINGS = 6
# 塗り（図形の種類 9）が入った最初の版。
VERSION_WITH_HATCHES = 7
# 寸法の文字の位置が入った最初の版。
VERSION_WITH_DIM_TEXT_PLACE = 8

KIND_NAMES = {
    0: "line",
    1: "circle",
    2: "arc",
    3: "xline",
    4: "polyline",  # 直線だけ
    5: "instance",
    6: "polyline_arcs",  # 円弧の区間（ふくらみ）を 1 つでも持つポリライン
    7: "text",
    8: "dimension",
    9: "hatch",
}
# 束縛スロットの最後の番号。
LAST_SLOT = 20
LAST_SLOT_WITH_TEXT = 24
# 寸法の種類ごとの、点の数（長さは a・b・寸法線、半径と直径は中心・円の上、角度は頂点・a・b・円弧）。
DIM_POINT_COUNT = {0: 3, 1: 2, 2: 2, 3: 4}
DIM_LINEAR = 0
# 値の前と後に付く記号。
DIM_SYMBOLS = {0: ("", ""), 1: ("R", ""), 2: ("φ", ""), 3: ("", "°")}
# これ以上の数は指数で書く。Rust 側の DimStyle::format の TOO_LARGE と揃える。
DIM_TOO_LARGE = 1e15
MAX_DIM_ARROW = 4
MAX_DIM_DECIMALS = 8
# 末尾の 0 を消す | 3 桁ごとに区切る。
DIM_KNOWN_FLAGS = 0b11
# 寸法の文字の位置（0: 線の上、1: 線の間、2: 線の間に水平に）。
MAX_DIM_TEXT_PLACE = 2
# 塗り方。
HATCH_SOLID = 0
HATCH_LINES = 1
# 文字の中身の字数の上限。
MAX_TEXT_CHARS = 100_000
# 長さを 0 とみなす幅。Rust 側の geom/tolerance.rs の EPS_LEN / EPS_REL と揃える。
EPS_LEN = 1e-9
EPS_REL = 1e-12
LINETYPE_NAMES = {0: "continuous", 1: "dashed", 2: "center", 3: "hidden"}

COLOR_BY_LAYER = 0
COLOR_ACI = 1
OPTION_NONE = 0
OPTION_SOME = 1

FLAG_VISIBLE = 1 << 0
FLAG_LOCKED = 1 << 1

# 配置のフラグ。
PLACEMENT_FLIPPED = 1 << 0

# パラメータ値の種別。
VALUE_NUMBER = 0
VALUE_BOOL = 1
VALUE_CHOICE = 2

# パラメータの型（形式 v3）。
PARAM_NUMBER = 0
PARAM_BOOL = 1
PARAM_CHOICE = 2

# 式の節点（形式 v3）。子の個数はタグから決まる（前置記法）。
EXPR_CHILDREN = {
    0: 0,  # literal（値が続く）
    1: 0,  # var（名前が続く）
    2: 1,  # unary
    3: 2,  # binary
    4: 3,  # if
    5: 1,  # call1
    6: 2,  # call2
}
# 演算子・関数の番号の上限（これを超えたら未知）。
MAX_UNOP = 1
MAX_BINOP = 11
MAX_FUNC1 = 9
MAX_FUNC2 = 3
# 式の入れ子の上限。Rust 側の expr::MAX_LEVELS と揃える。
MAX_EXPR_DEPTH = 64

# 図形ごとの固定長ペイロードに含まれる f64 の個数。
# polyline・polyline_arcs・instance・text・dimension・hatch は可変長なので別扱い。
FIXED_F64_COUNT = {0: 4, 1: 3, 2: 5, 3: 4}


class ValidationError(Exception):
    """検査に失敗した。"""


class Cursor:
    """バイト列を前から読み進める。範囲外は必ず例外にする。"""

    def __init__(self, data: bytes) -> None:
        self.data = data
        self.pos = 0

    def take(self, n: int) -> bytes:
        if n < 0:
            raise ValidationError(f"{self.pos} バイト目: 負の長さ {n}")
        end = self.pos + n
        if end > len(self.data):
            raise ValidationError(
                f"{self.pos} バイト目: ファイルが途中で終わっています"
                f"（{n} バイト必要、残り {len(self.data) - self.pos} バイト）"
            )
        out = self.data[self.pos : end]
        self.pos = end
        return out

    def u8(self) -> int:
        return self.take(1)[0]

    def u32(self) -> int:
        return struct.unpack("<I", self.take(4))[0]

    def f64(self) -> float:
        return struct.unpack("<d", self.take(8))[0]

    def string(self) -> str:
        length = self.u32()
        raw = self.take(length)
        try:
            return raw.decode("utf-8")
        except UnicodeDecodeError as e:
            raise ValidationError(
                f"{self.pos - length} バイト目: UTF-8 として解釈できません"
            ) from e

    def remaining(self) -> int:
        return len(self.data) - self.pos


def validate(data: bytes, verbose: bool = False) -> tuple[dict[str, int], str | None, float | None]:
    """形式を検査し、図形種別ごとの件数と、現在レイヤの名前（v5 までは None）を返す。"""
    c = Cursor(data)

    magic = c.take(len(MAGIC))
    if magic != MAGIC:
        raise ValidationError(
            f"識別子が違います: {magic!r}（期待 {MAGIC!r}）"
        )

    version = c.u32()
    if version == 0:
        raise ValidationError("形式バージョンが 0 です")
    if version > MAX_KNOWN_VERSION:
        raise ValidationError(
            f"未知の形式バージョン {version}"
            f"（このスクリプトが知っているのは {MAX_KNOWN_VERSION} まで）"
        )
    if verbose:
        print(f"形式バージョン: {version}")

    # ---- レイヤ表 ----
    layer_count = c.u32()
    layer_names: list[str] = []
    for i in range(layer_count):
        name = c.string()
        color = c.u8()
        flags = c.u8()
        linetype = c.u8()

        if linetype not in LINETYPE_NAMES:
            raise ValidationError(f"レイヤ {i}（{name}）: 未知の線種 {linetype}")
        # 未定義ビットが立っていたら、書き手と読み手の解釈がずれている兆候。
        unknown = flags & ~(FLAG_VISIBLE | FLAG_LOCKED)
        if unknown:
            raise ValidationError(
                f"レイヤ {i}（{name}）: 未定義のフラグビット {unknown:#04x}"
            )
        if name in layer_names:
            raise ValidationError(f"レイヤ名が重複しています: {name}")
        layer_names.append(name)

        if verbose:
            print(
                f"  レイヤ[{i}] {name!r} 色={color} "
                f"表示={bool(flags & FLAG_VISIBLE)} ロック={bool(flags & FLAG_LOCKED)} "
                f"線種={LINETYPE_NAMES[linetype]}"
            )

    if layer_count == 0:
        raise ValidationError("レイヤが 1 つもありません（レイヤ 0 は必ず存在するはず）")
    if "0" not in layer_names:
        raise ValidationError('既定レイヤ "0" がありません')

    # ---- グループ表 ----
    group_count = c.u32()
    group_names: list[str] = []
    for i in range(group_count):
        name = c.string()
        if name in group_names:
            raise ValidationError(f"グループ名が重複しています: {name}")
        group_names.append(name)
        if verbose:
            print(f"  グループ[{i}] {name!r}")

    # ---- エンティティ ----
    counts: dict[str, int] = {name: 0 for name in KIND_NAMES.values()}
    used_groups: set[int] = set()
    used_definitions: set[int] = set()

    entity_count = c.u32()
    for i in range(entity_count):
        read_entity(c, f"エンティティ {i}", version, layer_count, group_count,
                    counts, used_groups, used_definitions)

    # ---- コンポーネント定義（形式 v2 以降） ----
    #
    # 定義はエンティティより後ろにある。v1 のファイルはここが無いだけなので、
    # バージョンで分岐すれば前半をそのまま読める。
    definition_count = 0
    definition_names: list[str] = []
    # 定義ごとの、中身が参照している定義の番号。
    references: list[set[int]] = []
    if version >= VERSION_WITH_COMPONENTS:
        definition_count = c.u32()
        for i in range(definition_count):
            name = c.string()
            if name in definition_names:
                raise ValidationError(f"コンポーネント定義名が重複しています: {name}")
            definition_names.append(name)
            c.f64()  # 基点 x
            c.f64()  # 基点 y
            used_before, used_definitions = used_definitions, set()
            n = c.u32()
            for j in range(n):
                read_entity(c, f"定義 {i}（{name}）の要素 {j}", version, layer_count,
                            group_count, counts, used_groups, used_definitions)

            references.append(used_definitions)
            used_definitions = used_before | used_definitions

            # ---- 形式 v3 以降: パラメータと束縛 ----
            n_params = 0
            n_bindings = 0
            if version >= VERSION_WITH_PARAMS:
                declared: set[str] = set()
                n_params = c.u32()
                for k in range(n_params):
                    pname = read_param(c, f"定義 {i}（{name}）のパラメータ {k}")
                    if pname in declared:
                        raise ValidationError(
                            f"定義 {i}（{name}）: パラメータ名が重複 {pname!r}"
                        )
                    declared.add(pname)

                n_bindings = c.u32()
                seen_slots: set[tuple[int, int, int]] = set()
                for k in range(n_bindings):
                    where = f"定義 {i}（{name}）の束縛 {k}"
                    entity_index = c.u32()
                    if entity_index >= n:
                        raise ValidationError(
                            f"{where}: 要素の参照が範囲外 {entity_index}（要素数 {n}）"
                        )
                    slot, extra = read_slot(c, where, version)
                    key = (entity_index, slot, extra)
                    if key in seen_slots:
                        raise ValidationError(f"{where}: 同じ座標への束縛が重複しています")
                    seen_slots.add(key)
                    used = read_expr(c, where, 0)
                    # 束縛の式が宣言されていないパラメータを参照していないこと。
                    unknown = used - declared
                    if unknown:
                        raise ValidationError(
                            f"{where}: 宣言されていないパラメータを参照 {sorted(unknown)}"
                        )

            if verbose:
                print(
                    f"  定義[{i}] {name!r} 要素 {n} 件 "
                    f"パラメータ {n_params} 件 束縛 {n_bindings} 件"
                )

    # 定義の参照が範囲内であること。**前方参照があるので最後にまとめて検査する。**
    for index in sorted(used_definitions):
        if index >= definition_count:
            raise ValidationError(
                f"コンポーネント定義の参照が範囲外 {index}（定義数 {definition_count}）"
            )
    check_acyclic(definition_names, references)

    # ---- 形式 v6 以降: 図面の設定 ----
    current_layer = None
    dim_scale = None
    if version >= VERSION_WITH_SETTINGS:
        index = c.u32()
        if index >= layer_count:
            raise ValidationError(
                f"現在レイヤの参照が範囲外 {index}（レイヤ数 {layer_count}）"
            )
        current_layer = layer_names[index]
        if verbose:
            print(f"  現在レイヤ {current_layer!r}")
        if read_option(c, "図面の設定", "見た目"):
            style, _ = read_dim_style(c, "図面の設定", version)
            if not all(math.isfinite(v) for v in style):
                raise ValidationError(f"図面の設定（寸法）: 有限でない数があります（{style}）")
            dim_scale = style[2]
            if verbose:
                print(f"  寸法の尺度 {dim_scale}")

    # ---- 最も効く検査: 末尾でぴったり尽きること ----
    if c.remaining() != 0:
        raise ValidationError(
            f"{c.remaining()} バイトが読み残されています。"
            "書き出しと読み込みでレイアウトの解釈がずれています"
        )

    # メンバーのいないグループは Rust 側が復元しないので、あれば書き出しの無駄。
    orphans = [group_names[i] for i in range(group_count) if i not in used_groups]
    if orphans:
        print(
            f"警告: メンバーのいないグループが書かれています（読み戻すと消えます）: {orphans}",
            file=sys.stderr,
        )

    if verbose:
        print(f"エンティティ {entity_count} 件（定義の中身を含む内訳）: {counts}")
    return counts, current_layer, dim_scale


def check_acyclic(names: list[str], references: list[set[int]]) -> None:
    """どの定義も、自分自身を（直接・間接に）含まないこと。

    含んでいると、アプリはその配置を外して開く（保存した図面と違うものになる）。
    何も参照していない定義を順に外していき、外せないものが残れば輪がある。
    """
    left = set(range(len(references)))
    while leaves := {i for i in left if not references[i] & left}:
        left -= leaves
    if left:
        raise ValidationError(
            f"自分自身を含むコンポーネント定義があります: {[names[i] for i in sorted(left)]}"
        )


def read_param(c: Cursor, where: str) -> str:
    """パラメータの宣言を読んで検査し、名前を返す。"""
    name = c.string()
    if not name.strip():
        raise ValidationError(f"{where}: パラメータ名が空です")
    ty = c.u8()
    if ty == PARAM_CHOICE:
        n = c.u32()
        if n == 0:
            raise ValidationError(f"{where}（{name}）: 選択肢の候補がありません")
        options = [c.string() for _ in range(n)]
        if len(set(options)) != len(options):
            raise ValidationError(f"{where}（{name}）: 選択肢の候補が重複しています")
    elif ty not in (PARAM_NUMBER, PARAM_BOOL):
        raise ValidationError(f"{where}（{name}）: 未知のパラメータ型 {ty}")

    tag = c.u8()
    if tag == OPTION_SOME:
        lo, hi = c.f64(), c.f64()
        if not (lo <= hi):
            raise ValidationError(f"{where}（{name}）: 範囲が逆です（{lo} > {hi}）")
    elif tag != OPTION_NONE:
        raise ValidationError(f"{where}（{name}）: 未知の範囲指定 {tag}")

    read_expr(c, f"{where}（{name}）の既定値", 0)
    return name


def read_slot(c: Cursor, where: str, version: int) -> tuple[int, int]:
    """束縛のスロットを読む。(タグ, 付随する頂点番号) を返す。"""
    slot = c.u8()
    if slot > (LAST_SLOT_WITH_TEXT if version >= VERSION_WITH_TEXT else LAST_SLOT):
        raise ValidationError(f"{where}: 未知の束縛スロット {slot}")
    # ポリラインの頂点だけ番号が続く。
    if slot in (15, 16):
        return slot, c.u32()
    return slot, 0


def read_expr(c: Cursor, where: str, depth: int) -> set[str]:
    """式を前置記法で読み、参照しているパラメータ名を返す。"""
    if depth >= MAX_EXPR_DEPTH:
        raise ValidationError(f"{where}: 式の入れ子が深すぎます")

    tag = c.u8()
    if tag not in EXPR_CHILDREN:
        raise ValidationError(f"{where}: 未知の式の種別 {tag}")

    if tag == 0:  # literal
        vt = c.u8()
        if vt == VALUE_NUMBER:
            c.f64()
        elif vt == VALUE_BOOL:
            b = c.u8()
            if b not in (0, 1):
                raise ValidationError(f"{where}: 真偽値が 0/1 ではありません（{b}）")
        elif vt == VALUE_CHOICE:
            c.string()
        else:
            raise ValidationError(f"{where}: 未知の値の種別 {vt}")
        return set()

    if tag == 1:  # var
        return {c.string()}

    # 演算子・関数の番号を先に読む。
    if tag == 2:
        if c.u8() > MAX_UNOP:
            raise ValidationError(f"{where}: 未知の単項演算子")
    elif tag == 3:
        if c.u8() > MAX_BINOP:
            raise ValidationError(f"{where}: 未知の二項演算子")
    elif tag == 5:
        if c.u8() > MAX_FUNC1:
            raise ValidationError(f"{where}: 未知の関数（1 引数）")
    elif tag == 6:
        if c.u8() > MAX_FUNC2:
            raise ValidationError(f"{where}: 未知の関数（2 引数）")

    used: set[str] = set()
    for _ in range(EXPR_CHILDREN[tag]):
        used |= read_expr(c, where, depth + 1)
    return used


def read_text(c: Cursor, where: str, version: int) -> list[float]:
    """文字の中身を読んで検査し、有限でなければならない数の並びを返す。"""
    if version < VERSION_WITH_TEXT:
        raise ValidationError(
            f"{where}: 形式 v{version} に文字はありません（v{VERSION_WITH_TEXT} から）"
        )
    x, y, height, rotation = (c.f64() for _ in range(4))
    align = c.u8()
    if align > 8:
        raise ValidationError(f"{where}: 未知の文字の揃え {align}")
    width_factor, line_spacing = c.f64(), c.f64()
    sizes = {"高さ": height, "幅の倍率": width_factor, "行送りの倍率": line_spacing}
    tag = c.u8()
    if tag == OPTION_SOME:
        sizes["折り返しの幅"] = c.f64()
    elif tag != OPTION_NONE:
        raise ValidationError(f"{where}: 未知の折り返しの指定 {tag}")
    for name, value in sizes.items():
        if not value > 0.0:
            raise ValidationError(f"{where}（文字）: {name}が正ではありません（{value}）")
    content = c.string()
    if len(content) > MAX_TEXT_CHARS:
        raise ValidationError(f"{where}（文字）: 中身が長すぎます（{len(content)} 字）")
    if not content.strip():
        raise ValidationError(f"{where}（文字）: 中身がありません")
    if any(unicodedata.category(ch) == "Cc" and ch != "\n" for ch in content):
        raise ValidationError(f"{where}（文字）: 改行のほかの制御文字があります（{content!r}）")
    return [x, y, rotation, *sizes.values()]


def read_option(c: Cursor, where: str, what: str) -> bool:
    """値の有無のタグ。"""
    tag = c.u8()
    if tag not in (OPTION_NONE, OPTION_SOME):
        raise ValidationError(f"{where}（寸法）: {what}の有無が 0/1 ではありません（{tag}）")
    return tag == OPTION_SOME


def read_dim_style(c: Cursor, where: str, version: int) -> tuple[list[float], tuple[int, int, int]]:
    """寸法の見た目を読んで検査する。返すのは、有限でなければならない数の並びと、(桁, 角度の桁, フラグ)。"""
    text, arrow, offset, overrun, gap, scale, factor = (c.f64() for _ in range(7))
    sizes = {"文字の高さ": text, "矢印の大きさ": arrow, "尺度": scale, "倍率": factor}
    for name, value in sizes.items():
        if not value > 0.0:
            raise ValidationError(f"{where}（寸法）: {name}が正ではありません（{value}）")
    for name, value in {"離れ": offset, "出": overrun, "文字の離れ": gap}.items():
        if not value >= 0.0:
            raise ValidationError(f"{where}（寸法）: {name}が負です（{value}）")
    arrow_shape, decimals, angle_decimals, flags = (c.u8() for _ in range(4))
    if arrow_shape > MAX_DIM_ARROW:
        raise ValidationError(f"{where}: 未知の寸法の矢印 {arrow_shape}")
    if max(decimals, angle_decimals) > MAX_DIM_DECIMALS:
        raise ValidationError(f"{where}（寸法）: 小数の桁が多すぎます")
    if flags & ~DIM_KNOWN_FLAGS:
        raise ValidationError(f"{where}: 寸法に未定義のフラグビット {flags:#04x}")
    if version >= VERSION_WITH_DIM_TEXT_PLACE and (place := c.u8()) > MAX_DIM_TEXT_PLACE:
        raise ValidationError(f"{where}: 未知の寸法の文字の位置 {place}")
    return [*sizes.values(), offset, overrun, gap], (decimals, angle_decimals, flags)


def is_on_ray(vertex: complex, to: complex, p: complex) -> bool:
    """`p` が、`vertex` から `to` への半直線の上にあるとみなせるか（Rust 側の is_on_ray と同じ決まり）。"""
    side, v = to - vertex, p - vertex
    if side == 0:
        return False
    along = v * (side / abs(side)).conjugate()
    largest = max(abs(c) for q in (vertex, to, p) for c in (q.real, q.imag))
    reach = max(abs(v) / abs(side), 1.0)
    return along.real > 0 and abs(along.imag) <= max(EPS_LEN, EPS_REL * largest) * reach


def dim_measured(shape: int, flat: list[float]) -> float:
    """測った値。長さは図面の単位、角度は度。`flat` は測る点と、長さの寸法の向き。"""
    points = [complex(x, y) for x, y in zip(flat[::2], flat[1::2])]
    if shape == DIM_LINEAR:
        across = points[1] - points[0]
        if len(flat) % 2:
            return abs(across.real * math.cos(flat[-1]) + across.imag * math.sin(flat[-1]))
        return math.hypot(across.real, across.imag)
    if shape in (1, 2):
        return shape * math.dist(flat[:2], flat[2:4])
    vertex, a, b, arc_at = points
    start, end, through = (math.atan2((p - vertex).imag, (p - vertex).real) for p in (a, b, arc_at))
    sweep = (end - start) % math.tau
    is_inside = (through - start) % math.tau <= sweep
    # 円弧が辺の上を通るなら、180 度以下の側。
    if is_on_ray(vertex, a, arc_at) or is_on_ray(vertex, b, arc_at):
        is_inside = sweep <= math.pi
    return math.degrees(sweep if is_inside else math.tau - sweep)


def dim_digits(value: float, decimals: int, trims: bool, commas: bool) -> str:
    """値を、寸法に出す字にしたもの（Rust 側の DimStyle::format と同じ決まり。値は負にならない）。"""
    if math.isinf(value):
        return "inf"
    if value >= DIM_TOO_LARGE:
        exact = Decimal(repr(value))
        digits = "".join(map(str, exact.as_tuple().digits)).rstrip("0")
        fraction = f".{digits[1:]}" if digits[1:] else ""
        return f"{digits[0]}{fraction}e{exact.adjusted()}"
    nudge = min(max(EPS_LEN, EPS_REL * value), 0.01 * 10.0**-decimals)
    whole, _, fraction = f"{value + nudge:.{decimals}f}".partition(".")
    if trims:
        fraction = fraction.rstrip("0")
    if commas:
        whole = f"{int(whole):,}"
    return f"{whole}.{fraction}" if fraction else whole


def dim_label(shape: int, digits: str, template: str | None) -> str:
    """寸法に出る字。ひな形の `<>` に、記号を付けた値を入れる（ひな形が付けた記号は二重にしない）。"""
    before, after = DIM_SYMBOLS[shape]
    head, *rest = (template if template is not None else "<>").split("<>")
    out = [head]
    for i, part in enumerate(rest):
        last = "".join(out[-2:])[-1:]
        has_symbol = last in tuple("φΦøØ⌀∅") if before == "φ" else last == before or not before
        # 続けて書いた `<><>` では、次の `<>` の前に記号は無い。
        has_after = bool(after) and part.startswith(after)
        out.append(("" if has_symbol else before) + digits + ("" if has_after else after))
        out.append(part)
    return "".join(out)


def read_dimension(c: Cursor, where: str, version: int) -> list[float]:
    """寸法の中身を読んで検査し、有限でなければならない数の並びを返す。"""
    if version < VERSION_WITH_DIMENSIONS:
        raise ValidationError(
            f"{where}: 形式 v{version} に寸法はありません（v{VERSION_WITH_DIMENSIONS} から）"
        )
    shape = c.u8()
    if shape not in DIM_POINT_COUNT:
        raise ValidationError(f"{where}: 未知の寸法の種類 {shape}")
    flat = [c.f64() for _ in range(2 * DIM_POINT_COUNT[shape])]
    if shape == DIM_LINEAR and read_option(c, where, "向き"):
        flat.append(c.f64())
    measured_by = list(flat)
    template = None
    if read_option(c, where, "ひな形"):
        template = c.string()
        if not template.strip():
            raise ValidationError(f"{where}（寸法）: ひな形が空です")
        if any(unicodedata.category(ch) == "Cc" and ch != "\n" for ch in template):
            raise ValidationError(f"{where}（寸法）: ひな形に制御文字があります（{template!r}）")
    if read_option(c, where, "文字の場所"):
        flat += [c.f64(), c.f64()]

    style, (decimals, angle_decimals, flags) = read_dim_style(c, where, version)
    text, _, scale, factor = style[:4]
    numbers = [*flat, *style]
    if not all(map(math.isfinite, numbers)):
        return numbers  # 呼び出し側が断る。
    if text * scale <= EPS_LEN:
        raise ValidationError(f"{where}（寸法）: 文字の高さ × 尺度が小さすぎます（{text * scale}）")
    is_angle = shape == 3
    try:
        value = dim_measured(shape, measured_by) * (1.0 if is_angle else factor)
    except OverflowError:
        value = math.nan
    if math.isnan(value):
        raise ValidationError(f"{where}（寸法）: 座標が大きすぎて測れません")
    digits = dim_digits(value, angle_decimals if is_angle else decimals, bool(flags & 1), bool(flags & 2))
    label = dim_label(shape, digits, template)
    if len(label) > MAX_TEXT_CHARS:
        raise ValidationError(f"{where}（寸法）: 値を入れた文字が長すぎます（{len(label)} 字）")
    return numbers


def check_loop_size(flat: list[float], where: str) -> None:
    """輪の広さと長さが、数で表せる大きさか。座標が 1 つずつ有限でも、掛けたり足したりすると溢れることがある。"""
    points = list(zip(flat[0::3], flat[1::3]))
    length = reach = 0.0
    for (ax, ay), (bx, by), bulge in zip(points, points[1:] + points[:1], flat[2::3]):
        # ymcad と同じく 2 乗してから足す（`hypot` は溢れない）。
        chord = math.sqrt((bx - ax) * (bx - ax) + (by - ay) * (by - ay))
        reach = max(reach, abs(bulge) * chord / 2.0)  # 弦から弧の頂点までの高さ。
        length += chord * (math.atan(bulge) * (bulge + 1.0 / bulge) if bulge else 1.0)
    width, height = (max(axis) - min(axis) + 2.0 * reach for axis in zip(*points))
    if not (math.isfinite(width * height) and math.isfinite(length)):
        raise ValidationError(f"{where} が大きすぎます")


def read_hatch(c: Cursor, where: str, version: int) -> list[float]:
    """塗りの中身を読んで検査し、有限でなければならない数の並びを返す。"""
    if version < VERSION_WITH_HATCHES:
        raise ValidationError(
            f"{where}: 形式 v{version} に塗りはありません（v{VERSION_WITH_HATCHES} から）"
        )
    numbers: list[float] = []
    loop_count = c.u32()
    if loop_count == 0:
        raise ValidationError(f"{where}（塗り）: 輪がありません")
    for i in range(loop_count):
        n = c.u32()
        flat = [c.f64() for _ in range(3 * n)]
        # 円弧の区間があれば 2 つの頂点で囲める（半円 2 つで円）。
        if n < (2 if any(b != 0.0 for b in flat[2::3]) else 3):
            raise ValidationError(f"{where}（塗り）: 輪 {i} の頂点が足りません（{n}）")
        numbers += flat
        if all(map(math.isfinite, flat)):
            check_loop_size(flat, f"{where}（塗り）: 輪 {i}")
    fill = c.u8()
    if fill == HATCH_SOLID:
        return numbers
    if fill != HATCH_LINES:
        raise ValidationError(f"{where}（塗り）: 未知の塗り方 {fill}")
    family_count = c.u32()
    if family_count == 0:
        raise ValidationError(f"{where}（塗り）: 模様の線がありません")
    for i in range(family_count):
        angle, base_x, base_y, dx, dy = (c.f64() for _ in range(5))
        dashes = [c.f64() for _ in range(c.u32())]
        numbers += [angle, base_x, base_y, dx, dy, *dashes]
        if not all(map(math.isfinite, numbers)):
            continue  # 呼び出し側が断る。
        # 隣の線への移動のうち、線に直角な成分が線の間隔。
        spacing = dy * math.cos(angle) - dx * math.sin(angle)
        if spacing == 0.0 or not math.isfinite(spacing):
            raise ValidationError(f"{where}（塗り）: 模様 {i} の線の間隔が使えません（{spacing}）")
        if dashes and not any(dashes):
            raise ValidationError(f"{where}（塗り）: 模様 {i} の破線の長さが 0 です")
        if dashes and all(d < 0.0 for d in dashes):
            raise ValidationError(f"{where}（塗り）: 模様 {i} の破線がすき間だけです")
        if not math.isfinite(sum(map(abs, dashes))):
            raise ValidationError(f"{where}（塗り）: 模様 {i} の破線の長さの合計が大きすぎます")
    return numbers


def read_entity(
    c: Cursor,
    where: str,
    version: int,
    layer_count: int,
    group_count: int,
    counts: dict[str, int],
    used_groups: set[int],
    used_definitions: set[int],
) -> None:
    """エンティティ 1 件を読んで検査する。

    図面直下の要素と定義の中身で**同じ形**なので、同じ関数で読む。
    分けると片方だけ直し忘れる。
    """
    kind = c.u8()
    if kind not in KIND_NAMES:
        raise ValidationError(f"{where}: 未知の図形種別 {kind}")
    name = KIND_NAMES[kind]
    counts[name] += 1

    if kind == 4:  # polyline
        closed = c.u8()
        if closed not in (0, 1):
            raise ValidationError(f"{where}: closed が 0/1 ではありません（{closed}）")
        vertex_count = c.u32()
        pairs = [(c.f64(), c.f64()) for _ in range(vertex_count)]
        flat = [v for pair in pairs for v in pair]
    elif kind == 6:  # polyline_arcs
        if version < VERSION_WITH_BULGES:
            raise ValidationError(
                f"{where}: 形式 v{version} に図形種別 {kind} はありません"
                f"（v{VERSION_WITH_BULGES} から）"
            )
        closed = c.u8()
        if closed not in (0, 1):
            raise ValidationError(f"{where}: closed が 0/1 ではありません（{closed}）")
        vertex_count = c.u32()
        flat = [c.f64() for _ in range(3 * vertex_count)]
        bulges = flat[2::3]
        # 直線だけのポリラインは種類 4 で書く約束（前の版とバイト列を変えないため）。
        if not any(b != 0.0 for b in bulges):
            raise ValidationError(f"{where}: ふくらみが 1 つも無いのに種別 {kind} です")
        # 開いた線の最後の頂点から出る区間は無いので、ふくらみは 0 にそろえて書く約束。
        if closed == 0 and bulges[-1] != 0.0:
            raise ValidationError(
                f"{where}: 開いたポリラインの最後の頂点にふくらみがあります（{bulges[-1]}）"
            )
    elif kind == 5:  # instance
        def_index = c.u32()
        used_definitions.add(def_index)
        # 基点 2 + 回転 1 + 倍率 1。
        flat = [c.f64() for _ in range(4)]
        scale = flat[3]
        if not (scale > 0.0):
            raise ValidationError(f"{where}: 配置の倍率が正ではありません（{scale}）")
        flags = c.u8()
        unknown = flags & ~PLACEMENT_FLIPPED
        if unknown:
            raise ValidationError(f"{where}: 配置に未定義のフラグビット {unknown:#04x}")
        # パラメータの個別上書き。
        n = c.u32()
        seen: set[str] = set()
        for _ in range(n):
            key = c.string()
            if key in seen:
                raise ValidationError(f"{where}: パラメータ上書きの名前が重複 {key!r}")
            seen.add(key)
            tag = c.u8()
            if tag == VALUE_NUMBER:
                c.f64()
            elif tag == VALUE_BOOL:
                b = c.u8()
                if b not in (0, 1):
                    raise ValidationError(f"{where}: 真偽値が 0/1 ではありません（{b}）")
            elif tag == VALUE_CHOICE:
                c.string()
            else:
                raise ValidationError(f"{where}: 未知のパラメータ値の種別 {tag}")
    elif kind == 7:  # text
        flat = read_text(c, where, version)
    elif kind == 8:  # dimension
        flat = read_dimension(c, where, version)
    elif kind == 9:  # hatch
        flat = read_hatch(c, where, version)
    else:
        flat = [c.f64() for _ in range(FIXED_F64_COUNT[kind])]

    # 座標に NaN / Inf が入っていたら、どこかで壊れている。
    for v in flat:
        if v != v or v in (float("inf"), float("-inf")):
            raise ValidationError(f"{where}（{name}）: 座標が有限ではありません")

    # 半径は正であること。
    if kind in (1, 2) and flat[2] <= 0.0:
        raise ValidationError(f"{where}（{name}）: 半径が正ではありません（{flat[2]}）")

    # 作図線の方向は単位ベクトルであること（Rust 側の不変条件と同じ検査）。
    if kind == 3:
        dx, dy = flat[2], flat[3]
        length = (dx * dx + dy * dy) ** 0.5
        if abs(length - 1.0) > 1e-9:
            raise ValidationError(
                f"{where}（作図線）: 方向が単位ベクトルではありません（長さ {length}）"
            )

    layer_index = c.u32()
    if layer_index >= layer_count:
        raise ValidationError(
            f"{where}: レイヤ参照が範囲外 {layer_index}（レイヤ数 {layer_count}）"
        )

    color_tag = c.u8()
    if color_tag == COLOR_ACI:
        c.u8()
    elif color_tag != COLOR_BY_LAYER:
        raise ValidationError(f"{where}: 未知の色指定 {color_tag}")

    group_tag = c.u8()
    if group_tag == OPTION_SOME:
        group_index = c.u32()
        if group_index >= group_count:
            raise ValidationError(
                f"{where}: グループ参照が範囲外 {group_index}（グループ数 {group_count}）"
            )
        used_groups.add(group_index)
    elif group_tag != OPTION_NONE:
        raise ValidationError(f"{where}: 未知のグループ指定 {group_tag}")


def parse_expect(text: str) -> dict[str, int]:
    """`line=3,arc=1` 形式を辞書にする。"""
    out: dict[str, int] = {}
    for part in text.split(","):
        part = part.strip()
        if not part:
            continue
        if "=" not in part:
            raise ValidationError(f"--expect の書式が不正です: {part!r}（name=count 形式）")
        name, _, value = part.partition("=")
        name = name.strip()
        if name not in KIND_NAMES.values():
            raise ValidationError(
                f"--expect に未知の図形種別: {name!r}（{sorted(KIND_NAMES.values())} のいずれか）"
            )
        out[name] = int(value)
    return out


def main() -> int:
    parser = argparse.ArgumentParser(
        description="ymcad のネイティブ形式（.ymc）を検査する"
    )
    parser.add_argument("path", type=Path, help="検査する .ymc ファイル")
    parser.add_argument(
        "--expect",
        help="期待する図形の内訳（例: line=3,arc=1）。指定した種別だけ照合する",
    )
    parser.add_argument("--expect-current-layer", help="期待する現在レイヤの名前")
    parser.add_argument("--expect-dim-scale", type=float, help="期待する、これから置く寸法の尺度")
    parser.add_argument("--verbose", action="store_true", help="中身を表示する")
    args = parser.parse_args()

    try:
        data = args.path.read_bytes()
    except OSError as e:
        print(f"NG: ファイルを読めません: {e}", file=sys.stderr)
        return 1

    try:
        counts, current_layer, dim_scale = validate(data, verbose=args.verbose)
        if args.expect:
            want = parse_expect(args.expect)
            for name, n in want.items():
                if counts[name] != n:
                    raise ValidationError(
                        f"{name} の件数が合いません: 期待 {n}、実際 {counts[name]}"
                    )
        if args.expect_current_layer not in (None, current_layer):
            raise ValidationError(
                f"現在レイヤが違います: 期待 {args.expect_current_layer!r}、実際 {current_layer!r}"
            )
        if args.expect_dim_scale not in (None, dim_scale):
            raise ValidationError(
                f"寸法の尺度が違います: 期待 {args.expect_dim_scale}、実際 {dim_scale}"
            )
    except ValidationError as e:
        print(f"NG: {e}", file=sys.stderr)
        return 1

    total = sum(counts.values())
    print(f"OK: {args.path} は妥当な .ymc です（{len(data)} バイト、図形 {total} 件）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
