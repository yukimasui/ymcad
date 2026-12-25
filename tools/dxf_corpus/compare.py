#!/usr/bin/env python3
"""DXF の読み込みを、別の実装（ezdxf）の描画と 1 枚ずつ比べる。

なぜ必要か
----------
自分で書いた DXF を自分で読むだけでは、他の CAD が吐いた DXF の欠け・化けに気づけない。
ここでは ezdxf（`ezdxf.addons.drawing`）が描いた絵を参照とし、`ymcad-mcp` の
`open_drawing` → `render` の絵と、**同じモデル座標の窓**で重ねて比べる。

やること（1 ファイルにつき）
----------------------------
1. ezdxf の recover で読み、モデル空間（非表示レイヤは出さない）の線・塗りを記録する。
   モデル空間が空でペーパー空間に絵があるときは、アクティブなペーパー空間を参照にする（`space: paper`）
2. `ymcad-mcp` を 1 ファイルごとに起動して開く（時間・最大メモリ・警告を記録する）。
   `render` が大きさの上限で断られたら、窓を 4 分割して繋ぐ
3. 窓は「参照の範囲と ymcad の範囲の和」に余白を付けたもの。離れた所の数個の図形で絵が点になる
   ときは、図形の大半（端点の 1〜99%）が入る範囲に寄せる（`window_reason: main`）。窓を絞ったときは、
   全体の窓でも粗く比べ（`whole`）、窓の外に余計なものがあれば `extra` に入れる（`extra_outside`）
4. 数値（どれも画素の割合。近い = `--tolerance` px 以内）
   - `recall`            … 参照の絵のうち、ymcad の線の近くにある割合（1.0 なら欠けなし）
   - `recall_supported`  … 同じく、ymcad が読む種類（`--supported`）だけの参照で。
                           これが 1.0 より低いのは**読んだうえでの間違い**（読み飛ばしではない）
   - `extra`             … ymcad の線のうち、参照の絵の近くに無い割合（余計な線）
   - `missing_by_kind`   … 種類ごとの、参照の画素と欠けた画素
   - `color_mismatch`    … 対応する種類の線のうち、色が違う割合と、多い組（参照の色 → ymcad の色）
5. 並べた PNG: 左上 = 参照、右上 = ymcad、左下 = 差（赤 = 欠け、青 = 余計、灰 = 一致）、右下 = 警告と件数

出力
----
    <出力先>/png/<ファイル>.png   … 並べた絵
    <出力先>/json/<ファイル>.json … 1 ファイルぶんの結果
    <出力先>/summary.json・summary.md

使い方
------
    python -I compare.py <ymcad-mcp のパス> <DXF のディレクトリ> <出力先>
        [--only 文字列 ...] [--jobs 2] [--color] [--region x0,y0,x1,y1]

要るもの（ezdxf・pillow・numpy）の入れ方は README.md。DXF のディレクトリに `fetch.py` の `manifest.json` が
あれば、一覧に分類を出す。

`--only` は相対パスに含まれる文字列で絞る（複数なら、どれかに当たるもの）。`--merge` を足すと、前に流した残りの
結果と合わせて全体の一覧も書き直す（足さなければ `<出力先>/partial/` に、絞った分だけの一覧を書く）。

DXF は信用しないデータとして扱う: 画像の参照先は開かない、`ymcad-mcp` の root は DXF のあるディレクトリだけ、
1 ファイルごとに別プロセスにして時間とメモリに上限を付ける。
"""

from __future__ import annotations

import argparse
import base64
import collections
import concurrent.futures
import fnmatch
import io
import json
import math
import os
import queue
import re
import resource
import signal
import subprocess
import sys
import textwrap
import threading
import time
from pathlib import Path

# ymcad の DXF 読み込みが図形として扱う種類（INSERT は中身の種類で数えるので入れない）。
DEFAULT_SUPPORTED = (
    "LINE,CIRCLE,ARC,POLYLINE,LWPOLYLINE,SPLINE,ELLIPSE,HELIX,XLINE,3DFACE,SOLID,TRACE,"
    "DIMENSION,ARC_DIMENSION,LARGE_RADIAL_DIMENSION,ACAD_TABLE,LEADER,MULTILEADER"
)

# ymcad が線だけを出す種類。文字と矢印の塗りは「対応する種類」の絵に数えない。
LINES_ONLY_KINDS = {"DIMENSION", "ARC_DIMENSION", "LARGE_RADIAL_DIMENSION", "ACAD_TABLE", "LEADER", "MULTILEADER"}

# 文字の種類。字の形はフォントで違うので、どちらの絵でも点数に入れない（`compare_text.py` で比べる）。
TEXT_KINDS = {"TEXT", "MTEXT", "ATTRIB", "ATTDEF"}

# ymcad が輪郭だけを出す種類。塗りの内側は「対応する種類」の絵に数えない。
OUTLINE_KINDS = {"SOLID", "TRACE"}

# 画像の大きさ。縦横とも 8 で割れること（render が断られたときに 3 回まで 4 分割するため）。
WIDTH, HEIGHT = 1200, 896

# 背景（白）との差がこれより大きい画素を「描かれた」とみなす（0〜255。アンチエイリアスの薄い縁を除く）。
INK_THRESHOLD = 40

# 色の距離（RGB の 0〜441）がこれより大きければ「色が違う」（`color_check`）。
COLOR_THRESHOLD = 40

# 無限に伸びる種類。範囲を決めるときに数えない。
INFINITE_KINDS = {"XLINE", "RAY"}

# それ自身が塗りである種類（背景と同じ白でも、下の絵を消すためのものではない）。
FILL_KINDS = {"HATCH", "MPOLYGON", "SOLID", "TRACE", "3DFACE", "POLYLINE", "LWPOLYLINE"}


# ---- ymcad-mcp -----------------------------------------------------------------


class McpError(Exception):
    """サーバーの起動・通信の失敗、時間切れ。"""


class Client:
    """`ymcad-mcp` と標準入出力の JSON-RPC で話す最小のクライアント。"""

    def __init__(self, binary: Path, root: Path, memory_gb: float) -> None:
        limit = int(memory_gb * 1024**3)

        def limit_memory() -> None:
            resource.setrlimit(resource.RLIMIT_AS, (limit, limit))

        self.proc = subprocess.Popen(
            [str(binary), "--root", str(root)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            preexec_fn=limit_memory,  # noqa: PLW1509 単一スレッドで呼ぶ
        )
        self.next_id = 1
        self.lines: queue.Queue[bytes | None] = queue.Queue()
        self.stderr_tail = b""
        threading.Thread(target=self._pump, daemon=True).start()
        threading.Thread(target=self._pump_err, daemon=True).start()

    def _pump(self) -> None:
        assert self.proc.stdout is not None
        for line in self.proc.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def _pump_err(self) -> None:
        assert self.proc.stderr is not None
        for line in self.proc.stderr:
            self.stderr_tail = (self.stderr_tail + line)[-2000:]

    def request(self, method: str, params: dict, timeout: float) -> dict:
        req_id = self.next_id
        self.next_id += 1
        self._send({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params})
        try:
            line = self.lines.get(timeout=timeout)
        except queue.Empty:
            self.kill()
            raise McpError(f"{method} が {timeout:.0f} 秒で終わらない") from None
        if line is None:
            code = self.proc.wait()
            tail = self.stderr_tail.decode("utf-8", "replace").strip()[-300:]
            raise McpError(f"{method} の途中でサーバーが落ちた（終了コード {code}）: {tail}")
        return json.loads(line)

    def _send(self, msg: dict) -> None:
        assert self.proc.stdin is not None
        try:
            self.proc.stdin.write(json.dumps(msg, ensure_ascii=False).encode("utf-8") + b"\n")
            self.proc.stdin.flush()
        except BrokenPipeError:
            raise McpError("サーバーが落ちている") from None

    def start(self) -> None:
        self.request(
            "initialize",
            {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "dxf_corpus", "version": "1"}},
            30,
        )
        self._send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def call(self, name: str, arguments: dict, timeout: float) -> dict:
        reply = self.request("tools/call", {"name": name, "arguments": arguments}, timeout)
        if "result" not in reply:
            raise McpError(f"{name}: {reply.get('error')}")
        return reply["result"]

    def peak_mb(self) -> float | None:
        """これまでの最大の実メモリ [MB]（Linux）。"""
        try:
            status = Path(f"/proc/{self.proc.pid}/status").read_text()
        except OSError:
            return None
        m = re.search(r"VmHWM:\s+(\d+) kB", status)
        return round(int(m.group(1)) / 1024, 1) if m else None

    def kill(self) -> None:
        self.proc.kill()
        self.proc.wait()

    def close(self) -> None:
        if self.proc.poll() is None:
            try:
                assert self.proc.stdin is not None
                self.proc.stdin.close()
                self.proc.wait(timeout=5)
            except (subprocess.TimeoutExpired, BrokenPipeError):
                self.kill()


def error_text(result: dict) -> str | None:
    """道具の結果が失敗なら、その説明。"""
    if not result.get("isError"):
        return None
    return " ".join(c.get("text", "") for c in result.get("content", []))


# ---- 参照（ezdxf）の記録 ---------------------------------------------------------


def load_reference(path: Path):
    """ezdxf で読む。`(doc, auditor)`。バイナリ DXF は recover が扱わないので readfile で読む。"""
    import ezdxf
    from ezdxf import recover

    keep_dimensions_without_block()
    use_exact_splines()
    with open(path, "rb") as fp:
        binary = fp.read(18) == b"AutoCAD Binary DXF"
    if binary:
        doc = ezdxf.readfile(path)
        return doc, doc.audit(), []
    try:
        doc, auditor = recover.readfile(path)
        return doc, auditor, []
    except Exception as e:  # noqa: BLE001 壊れたファイルでは ezdxf の中の色々な例外で落ちる
        first = e
    BARE_DIMENSIONS.clear()
    try:
        # サブクラスの印（100）が無い図形は、ymcad を含め多くのソフトが読めるのに ezdxf は読まない。足して読む。
        doc, auditor = recover.read(io.BytesIO(add_subclass_markers(path.read_bytes())))
        return doc, auditor, ["サブクラスの印（100）の無い図形に足して読んだ"]
    except Exception:  # noqa: BLE001
        BARE_DIMENSIONS.clear()
    try:
        # 行のずれたファイルなど。読める所だけ読む（データが欠けうるので印を付ける）。
        doc, auditor = recover.explore(path)
        return doc, auditor, ["構造が壊れているので読める所だけ読んだ"]
    except Exception:  # noqa: BLE001
        raise first from None


# 図形に共通のグループコード（`AcDbEntity`）。これより後ろは種類ごとのサブクラスに属する。
COMMON_CODES = {"5", "6", "8", "48", "60", "62", "67", "92", "102", "160", "284", "310", "330", "347", "348", "360", "370", "380", "390", "410", "420", "430", "440"}

# サブクラスの印を足す種類と、その名前。
SUBCLASSES = {
    "LWPOLYLINE": "AcDbPolyline",
    "SPLINE": "AcDbSpline",
    "ELLIPSE": "AcDbEllipse",
    "MTEXT": "AcDbMText",
    "HATCH": "AcDbHatch",
    "LEADER": "AcDbLeader",
    "MULTILEADER": "AcDbMLeader",
    "MLINE": "AcDbMline",
}


def add_subclass_markers(data: bytes) -> bytes:
    """サブクラスの印（100）の無い図形に印を足す。ezdxf は新しい種類の図形を、これが無いと読まない。

    R12 を名乗るファイルでは ezdxf が印を捨てるので、版も R2000（文字が UTF-8 なら R2007）に書き換える。
    """
    try:
        data.decode("utf-8")
        version = b"AC1021"
    except UnicodeDecodeError:
        version = b"AC1015"
    head = re.search(rb"\$ACADVER\s+1\s+(AC\d+)", data)
    if head is None:
        data = b"0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\n" + version + b"\n0\nENDSEC\n" + data
    elif head[1] < b"AC1015":
        data = data[: head.start(1)] + version + data[head.end(1) :]
    lines = data.split(b"\n")
    out: list[bytes] = []
    i, wait = 0, None
    while i + 1 < len(lines):
        code, value = lines[i].strip().decode("latin-1"), lines[i + 1].strip().decode("latin-1")
        if code == "0":
            end = i + 2
            while end + 1 < len(lines) and lines[end].strip() != b"0":
                end += 2
            marked = any(lines[k].strip() == b"100" for k in range(i + 2, end, 2))
            wait = None if marked else SUBCLASSES.get(value)
            out += lines[i : i + 2]
            if wait:
                out += [b"100", b"AcDbEntity"]
        else:
            if wait and code not in COMMON_CODES:
                out += [b"100", wait.encode()]
                wait = None
            out += lines[i : i + 2]
        i += 2
    return b"\n".join(out + lines[i:])


# 図形のブロックを持たない寸法（`keep_dimensions_without_block` が見つけ、`prepare_document` が描く）。
BARE_DIMENSIONS: list = []


def keep_dimensions_without_block() -> None:
    """図形のブロック（2 = `*D…`）の無い寸法を ezdxf に捨てさせない。

    ezdxf は読むときにこの寸法を消すが、AutoCAD などは寸法値から描き直す。参照でも描き直して比べる。
    """
    from ezdxf.entities.dimension import Dimension

    original = Dimension.audit

    def audit(self, auditor) -> None:
        if not self.is_dimensional_constraint and self.dxf.get("geometry", "*") not in auditor.doc.blocks:
            BARE_DIMENSIONS.append(self)
            return
        original(self, auditor)

    Dimension.audit = audit  # type: ignore[method-assign]


def use_exact_splines() -> None:
    """重みつき・3 次以外・端が固定でない B スプラインを、曲線の上の点を結んだ折れ線で描かせる。

    ezdxf はこれらを「点を通る 3 次ベジエ」で近似するので、角（多重の節点）や重みのある所で大きく外れる。
    """
    from ezdxf.path import tools

    original = tools.add_spline

    def add_spline(path, spline, level=4, reset=True) -> None:
        if spline.degree == 3 and not spline.is_rational and spline.is_clamped:
            original(path, spline, level=level, reset=reset)
            return
        knots = [float(t) for t in spline.knots()]
        ends = knots[spline.degree], knots[spline.count]  # 曲線のある範囲（端が固定でなければ節点の全体より狭い）
        breaks = sorted({t for t in knots if ends[0] <= t <= ends[1]})
        points = [spline.point(a + (b - a) * i / 32) for a, b in zip(breaks, breaks[1:]) for i in range(32)]
        points.append(spline.point(ends[1]))
        if len(path) == 0 and reset:
            path.start = points[0]
        for v in points:
            path.line_to(v)

    tools.add_spline = add_spline


def prepare_document(doc) -> list[str]:
    """ezdxf が描けずに落ちる・色を決められない書き方を、絵が変わらない範囲で直す。直した内容を返す。"""
    notes = []
    flat = missing = 0
    known = {la.dxf.name.lower() for la in doc.layers}
    for e in list(doc.entitydb.values()):
        if e.dxftype() == "INSERT" and e.dxf.get("zscale", 1.0) == 0:
            e.dxf.zscale = 1.0  # 2D の絵に Z の倍率は関係しない。0 だと行列の逆が無くて落ちる
            flat += 1
        layer = e.dxf.get("layer") if e.dxf is not None and e.dxf.is_supported("layer") else None
        if layer and layer.lower() not in known:
            known.add(layer.lower())
            doc.layers.add(layer)  # 色 7（白背景では黒）
            missing += 1
    drawn = 0
    for dim in BARE_DIMENSIONS:
        try:
            if not doc.dimstyles.has_entry(dim.dxf.get("dimstyle", "Standard")):
                dim.dxf.discard("dimstyle")
            dim.override().render()
            drawn += 1
        except Exception:  # noqa: BLE001 種類によっては描き直せない。無いまま比べる
            pass
    if BARE_DIMENSIONS:
        notes.append(f"図形のブロックが無い寸法 {len(BARE_DIMENSIONS)} 件のうち {drawn} 件を描き直した")
    if flat:
        notes.append(f"Z の倍率が 0 の INSERT {flat} 件を 1 にした")
    if missing:
        notes.append(f"表に無いレイヤ {missing} 個を色 7 で足した")
    return notes


def record_reference(doc, layout):
    """`layout` を描いた線・塗りを、種類（INSERT は中身の種類）と色つきで順に記録する。"""
    import numpy as np
    from ezdxf.addons.drawing import Frontend, RenderContext
    from ezdxf.addons.drawing.backend import Backend
    from ezdxf.addons.drawing.config import BackgroundPolicy, Configuration, ImagePolicy, LinePolicy
    from ezdxf.fonts import fonts

    class Recorder(Backend):
        """描画の命令を記録するだけのバックエンド（窓が決まってからラスタにする）。"""

        def __init__(self) -> None:
            super().__init__()
            self.ops: list[tuple[str, str, str, object]] = []
            self.kind = "?"

        def _refresh(self) -> None:
            for e, _ in self.entity_stack:
                if e.dxftype() != "INSERT":
                    self.kind = e.dxftype()
                    return
            self.kind = "INSERT"

        def enter_entity(self, entity, properties) -> None:
            super().enter_entity(entity, properties)
            self._refresh()

        def exit_entity(self, entity) -> None:
            super().exit_entity(entity)
            self._refresh()

        def set_background(self, color) -> None:
            pass

        def _lines(self, segs: list[tuple[float, float, float, float]], color: str) -> None:
            if self.ops:
                op, kind, c, data = self.ops[-1]
                if op == "L" and kind == self.kind and c == color:
                    data.extend(segs)  # type: ignore[attr-defined]
                    return
            self.ops.append(("L", self.kind, color, list(segs)))

        def draw_point(self, pos, properties) -> None:
            self.ops.append(("P", self.kind, properties.color, (pos.x, pos.y)))

        def draw_line(self, start, end, properties) -> None:
            self._lines([(start.x, start.y, end.x, end.y)], properties.color)

        def draw_solid_lines(self, lines, properties) -> None:
            self._lines([(s.x, s.y, e.x, e.y) for s, e in lines], properties.color)

        def draw_path(self, path, properties) -> None:
            if len(path):
                self.ops.append(("H", self.kind, properties.color, [path]))

        def draw_filled_paths(self, paths, properties) -> None:
            paths = [p for p in paths if len(p)]
            if paths:
                self.ops.append(("F", self.kind, properties.color, paths))

        def draw_filled_polygon(self, points, properties) -> None:
            v = np.array(points.np_vertices(), dtype=float)
            if len(v) >= 3:
                self.ops.append(("G", self.kind, properties.color, v))

        def draw_image(self, image_data, properties) -> None:
            pass

        def clear(self) -> None:
            self.ops.clear()

    skipped: collections.Counter[str] = collections.Counter()

    class Reference(Frontend):
        def skip_entity(self, entity, msg: str) -> None:
            if msg != "invisible":
                skipped[f"{entity.dxftype()}: {msg}"] += 1

        def draw_entity(self, entity, properties) -> None:
            depth = len(out.entity_stack)
            try:
                super().draw_entity(entity, properties)
            except RecursionError:
                raise  # 互いに参照し合うブロック。ここで受けると、段ごとに枝分かれして終わらなくなる
            except Exception as ex:  # noqa: BLE001 描けない図形が 1 つあっても、残りは描く
                skipped[f"{entity.dxftype()}: {type(ex).__name__}"] += 1
                del out.entity_stack[depth:]

    ctx = RenderContext(doc)
    frozen = {la.dxf.name.lower() for la in doc.layers if la.is_frozen()}
    cjk = next((n for n in ("ipag.ttf", "NotoSansCJK-Regular.ttc", "NotoSansJP-Regular.ttf") if fonts.font_manager.has_font(n)), None)

    def adjust(entity, p) -> None:
        # フリーズしたレイヤの INSERT は、中身のレイヤによらず全体が消える（AutoCAD と同じ）。
        # ezdxf は INSERT のレイヤの状態を見ないので、ここで直す。
        if entity.dxftype() == "INSERT" and p.layer.lower() in frozen:
            p.is_visible = False
        # 日本語などを含む文字は、SHX のビッグフォントの代わりに日本語の字形のある字体で描く。
        if cjk and entity.dxftype() in ("TEXT", "ATTRIB", "ATTDEF", "MTEXT"):
            text = entity.text if entity.dxftype() == "MTEXT" else entity.dxf.get("text", "")
            if any(ord(c) > 0x2E7F for c in text):
                p.font = fonts.font_manager.get_font_face(cjk)

    config = Configuration(
        background_policy=BackgroundPolicy.WHITE,
        line_policy=LinePolicy.SOLID,  # 破線は別に見る（画面単位の破線とモデル単位の破線を比べない）
        image_policy=ImagePolicy.RECT,  # 画像の参照先は開かない
        infinite_line_length=1e7,
        hatching_timeout=5.0,
        circle_approximation_count=256,
    )
    out = Recorder()
    frontend = Reference(ctx, out, config=config)
    frontend.push_property_override_function(adjust)
    frontend.draw_layout(layout)
    return out.ops, dict(skipped)


def op_points(op: str, data):
    """命令の範囲を決めるための点（端点・制御点）の配列。"""
    import numpy as np

    if op == "L":
        return np.asarray(data, dtype=float).reshape(-1, 2)
    if op == "P":
        return np.asarray([data], dtype=float)
    if op == "G":
        return data
    return np.concatenate([p.np_vertices() for p in data])


def reference_extents(ops):
    """参照の絵の範囲と、端点の 1〜99% が入る範囲。何も無ければ `(None, None)`。"""
    import numpy as np

    chunks, sample = [], []
    for op, kind, _, data in ops:
        if kind in INFINITE_KINDS:
            continue
        pts = op_points(op, data)
        pts = pts[np.isfinite(pts).all(axis=1)]
        if not len(pts):
            continue
        box = np.array([pts.min(axis=0), pts.max(axis=0)])
        chunks.append(box)
        # 文字（塗りの集まり）は点が多いので、範囲の 2 点だけを数える。
        sample.append(box if op == "F" else pts)
    if not chunks:
        # 構築線・半直線だけの図面。通る点のまわりを見る。
        for op, kind, _, data in ops:
            if kind in INFINITE_KINDS and op == "L":
                x0, y0, x1, y1 = data[0]
                x, y = ((x0 + x1) / 2, (y0 + y1) / 2) if kind == "XLINE" else (x0, y0)
                chunks.append(np.array([[x - 5, y - 5], [x + 5, y + 5]]))
        if not chunks:
            return None, None
        sample = chunks
    boxes = np.concatenate(chunks)
    full = (*boxes.min(axis=0), *boxes.max(axis=0))
    pts = np.concatenate(sample)
    lo, hi = np.percentile(pts, [1, 99], axis=0)
    return tuple(map(float, full)), (float(lo[0]), float(lo[1]), float(hi[0]), float(hi[1]))


# ---- 窓とラスタ --------------------------------------------------------------------


def union(a, b):
    if a is None:
        return b
    if b is None:
        return a
    return (min(a[0], b[0]), min(a[1], b[1]), max(a[2], b[2]), max(a[3], b[3]))


def fit_window(box, margin: float = 0.03):
    """範囲に余白を付け、画像の縦横比にぴったり合わせた窓 `(x0, y0, x1, y1)`。"""
    x0, y0, x1, y1 = box
    w, h = x1 - x0, y1 - y0
    span = max(w, h)
    if span <= 0:
        span = 2.0
    pad = span * margin
    w, h = max(w, span * 1e-3) + 2 * pad, max(h, span * 1e-3) + 2 * pad
    if w * HEIGHT > h * WIDTH:
        h = w * HEIGHT / WIDTH
    else:
        w = h * WIDTH / HEIGHT
    cx, cy = (x0 + x1) / 2, (y0 + y1) / 2
    return (cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2)


def choose_window(ref_full, ref_main, ymcad_box):
    """比べる窓・その決め方・窓を絞ったときは両方の全体が入る窓（絞らなければ `None`）。"""
    box, reason = ref_full, "reference"
    if ref_full is None:
        return (fit_window(ymcad_box), "ymcad", None) if ymcad_box else (None, "empty", None)
    whole = fit_window(union(ref_full, ymcad_box) if ymcad_box else ref_full)
    full_w, full_h = ref_full[2] - ref_full[0], ref_full[3] - ref_full[1]
    main_w, main_h = ref_main[2] - ref_main[0], ref_main[3] - ref_main[1]
    if max(main_w, main_h) > 0 and max(main_w, main_h) < 0.2 * max(full_w, full_h):
        pad = 0.25 * max(main_w, main_h)
        return fit_window((ref_main[0] - pad, ref_main[1] - pad, ref_main[2] + pad, ref_main[3] + pad)), "main", whole
    if ymcad_box is not None:
        both = union(box, ymcad_box)
        grow = max(both[2] - both[0], both[3] - both[1]) / max(full_w, full_h, 1e-300)
        if grow <= 3.0:
            if grow > 1.02:
                reason = "union"
            box = both
        else:
            return fit_window(box), "reference（ymcad の範囲は 3 倍より広い）", whole
    return fit_window(box), reason, None


def clip_segments(seg, lo: float, hi_x: float, hi_y: float):
    """線分の配列（px）を矩形で切る（Liang–Barsky）。巨大な座標をラスタライザへ渡さないため。"""
    import numpy as np

    x0, y0, x1, y1 = seg.T
    dx, dy = x1 - x0, y1 - y0
    t0, t1 = np.zeros(len(seg)), np.ones(len(seg))
    ok = np.isfinite(seg).all(axis=1)
    with np.errstate(divide="ignore", invalid="ignore"):
        for p, q in ((-dx, x0 - lo), (dx, hi_x - x0), (-dy, y0 - lo), (dy, hi_y - y0)):
            r = q / p
            ok &= ~((p == 0) & (q < 0))
            t0 = np.where(p < 0, np.maximum(t0, r), t0)
            t1 = np.where(p > 0, np.minimum(t1, r), t1)
    ok &= t0 <= t1
    out = np.stack([x0 + t0 * dx, y0 + t0 * dy, x0 + t1 * dx, y0 + t1 * dy], axis=1)
    return out[ok]


class Raster:
    """参照の絵。全体・対応する種類・種類ごとのマスクと、色つきの絵を同時に作る。"""

    def __init__(self, window, supported: set[str]) -> None:
        from PIL import Image, ImageDraw

        self.x0, _, self.x1, self.y1 = window
        self.ppu = WIDTH / (self.x1 - self.x0)
        self.supported = supported
        self._new = lambda: Image.new("L", (WIDTH, HEIGHT), 0)
        self._draw = ImageDraw.Draw
        self.rgb = Image.new("RGB", (WIDTH, HEIGHT), (255, 255, 255))
        self.all = self._new()
        self.sup = self._new()
        self.kinds: dict[str, object] = {}
        # 文字のあるあたり。
        self.text = self._new()

    def _mark_text(self, pts) -> None:
        """文字の範囲（画素）と、そのまわりを覚える。ymcad の字は、幅が 3 割ほど違うことがある。"""
        import numpy as np

        pts = pts[np.isfinite(pts).all(axis=1)]
        if len(pts):
            (x0, y0), (x1, y1) = pts.min(axis=0), pts.max(axis=0)
            dx, dy = 0.3 * (x1 - x0) + (y1 - y0), y1 - y0
            box = np.clip([x0 - dx, y0 - dy, x1 + dx, y1 + dy], -10.0, 10.0 * WIDTH)
            self._draw(self.text).rectangle(box.tolist(), fill=255)

    def to_px(self, pts):
        import numpy as np

        return np.stack([(pts[:, 0] - self.x0) * self.ppu, (self.y1 - pts[:, 1]) * self.ppu], axis=1)

    def _masks(self, kind: str):
        if kind not in self.kinds:
            self.kinds[kind] = self._new()
        targets = [self.all, self.kinds[kind]]
        if kind in self.supported:
            targets.append(self.sup)
        return targets

    def _segments(self, seg, kind: str, rgb) -> None:
        import numpy as np

        seg = seg[np.isfinite(seg).all(axis=1)]
        margin = 8.0
        if (abs(seg) > 4 * WIDTH).any():
            seg = clip_segments(seg, -margin, WIDTH + margin, HEIGHT + margin)
        draws = [(self._draw(self.rgb), rgb)] + [(self._draw(m), 255) for m in self._masks(kind)]
        for x0, y0, x1, y1 in seg.tolist():
            for d, fill in draws:
                if abs(x1 - x0) < 1 and abs(y1 - y0) < 1:
                    d.rectangle((x0 - 0.5, y0 - 0.5, x0 + 0.5, y0 + 0.5), fill=fill)
                else:
                    d.line((x0, y0, x1, y1), fill=fill, width=2)

    def _fill(self, rings, kind: str, rgb, erase: bool) -> None:
        """偶奇規則で塗る。`erase` なら下の絵を消す（WIPEOUT・背景色の塗り）。"""
        import numpy as np
        from PIL import Image

        rings = [np.clip(r, -10.0 * WIDTH, 10.0 * WIDTH) for r in rings if len(r) >= 3 and np.isfinite(r).all()]
        if not rings:
            return
        pts = np.concatenate(rings)
        bx0 = max(int(math.floor(pts[:, 0].min())), 0)
        by0 = max(int(math.floor(pts[:, 1].min())), 0)
        bx1 = min(int(math.ceil(pts[:, 0].max())) + 1, WIDTH)
        by1 = min(int(math.ceil(pts[:, 1].max())) + 1, HEIGHT)
        if bx0 >= bx1 or by0 >= by1:
            return
        size = (bx1 - bx0, by1 - by0)
        if len(rings) == 1:
            mask = Image.new("L", size, 0)
            self._draw(mask).polygon([(x - bx0, y - by0) for x, y in rings[0].tolist()], fill=255)
        else:
            acc = np.zeros((size[1], size[0]), dtype=bool)
            for r in rings:
                # 輪の範囲だけで XOR する（輪が多いハッチで全面を毎回触らない）。
                rx0 = max(int(r[:, 0].min()) - 1, bx0)
                ry0 = max(int(r[:, 1].min()) - 1, by0)
                rx1 = min(int(r[:, 0].max()) + 2, bx1)
                ry1 = min(int(r[:, 1].max()) + 2, by1)
                if rx0 >= rx1 or ry0 >= ry1:
                    continue
                one = Image.new("1", (rx1 - rx0, ry1 - ry0), 0)
                self._draw(one).polygon([(x - rx0, y - ry0) for x, y in r.tolist()], fill=1)
                acc[ry0 - by0 : ry1 - by0, rx0 - bx0 : rx1 - bx0] ^= np.asarray(one)
            mask = Image.fromarray(np.where(acc, 255, 0).astype("uint8"))
        at = (bx0, by0)
        if erase:
            self.rgb.paste((255, 255, 255), at, mask)
            for m in [self.all, self.sup, *self.kinds.values()]:
                m.paste(0, at, mask)  # type: ignore[attr-defined]
            return
        self.rgb.paste(rgb, at, mask)
        for m in self._masks(kind):
            if m is self.sup and kind in LINES_ONLY_KINDS:
                continue
            if m is self.sup and kind in OUTLINE_KINDS:
                for r in rings:
                    self._draw(m).line([tuple(p) for p in [*r.tolist(), r[0].tolist()]], fill=255, width=2)
                continue
            m.paste(255, at, mask)

    def draw(self, ops) -> None:
        import numpy as np

        flat = 0.25 / self.ppu
        for op, kind, color, data in ops:
            rgb = tuple(int(color[i : i + 2], 16) for i in (1, 3, 5))
            if len(color) == 9 and int(color[7:9], 16) < 16:
                continue  # ほぼ透明
            if op in ("F", "H") and kind in TEXT_KINDS | LINES_ONLY_KINDS:
                self._mark_text(np.concatenate([self.to_px(flatten(p, flat)) for p in data]))
            if op == "L":
                self._segments(self.to_px(np.asarray(data, dtype=float).reshape(-1, 2)).reshape(-1, 4), kind, rgb)
            elif op == "P":
                (x, y) = self.to_px(np.asarray([data], dtype=float))[0].tolist()
                if -9 < x < WIDTH + 9 and -9 < y < HEIGHT + 9:
                    for d, fill in [(self._draw(self.rgb), rgb)] + [(self._draw(m), 255) for m in self._masks(kind)]:
                        d.rectangle((x - 1, y - 1, x + 1, y + 1), fill=fill)
            elif op == "H":
                for path in data:
                    for sub in path.sub_paths() if path.has_sub_paths else [path]:
                        pts = self.to_px(flatten(sub, flat))
                        if len(pts) >= 2:
                            self._segments(np.concatenate([pts[:-1], pts[1:]], axis=1), kind, rgb)
            else:
                rings = [data] if op == "G" else [flatten(s, flat) for p in data for s in (p.sub_paths() if p.has_sub_paths else [p])]
                # 下の絵を消すのは WIPEOUT と、文字の背景の塗り（背景色の多角形）だけ。白いハッチ・SOLID は絵として数える
                # （白は、暗い背景の CAD では見える色。QCAD は既定のレイヤを白のトゥルーカラーで書く）。
                erase = kind == "WIPEOUT" or (op == "G" and rgb == (255, 255, 255) and kind not in FILL_KINDS)
                self._fill([self.to_px(r) for r in rings if len(r)], kind, rgb, erase)


def flatten(path, distance: float):
    import numpy as np

    if not path.has_curves:
        return np.asarray(path.np_vertices(), dtype=float)
    return np.asarray([(v.x, v.y) for v in path.flattening(distance)], dtype=float)


# ---- ymcad の描画 ------------------------------------------------------------------


def render_view(client: Client, window, width: int, height: int, timeout: float, depth: int = 0):
    """窓を描いた RGB の画像。大きさの上限で断られたら 4 分割して繋ぐ。`(画像, 呼び出しの回数, 失敗の説明)`。"""
    from PIL import Image

    x0, y0, x1, y1 = window
    result = client.call(
        "render",
        {"format": "png", "width": width, "height": height, "background": "light", "region": {"min": [x0, y0], "max": [x1, y1]}},
        timeout,
    )
    err = error_text(result)
    if err is None:
        data = next(c["data"] for c in result["content"] if c["type"] == "image")
        return Image.open(io.BytesIO(base64.b64decode(data))).convert("RGB"), 1, None
    image = Image.new("RGB", (width, height), (255, 255, 255))
    if "上限" not in err or depth >= 3 or width % 2 or height % 2:
        return image, 1, err
    calls, first_error = 1, None
    xm, ym = (x0 + x1) / 2, (y0 + y1) / 2
    w, h = width // 2, height // 2
    for px, py, box in ((0, 0, (x0, ym, xm, y1)), (w, 0, (xm, ym, x1, y1)), (0, h, (x0, y0, xm, ym)), (w, h, (xm, y0, x1, ym))):
        part, n, e = render_view(client, box, w, h, timeout, depth + 1)
        image.paste(part, (px, py))
        calls += n
        first_error = first_error or e
    return image, calls, first_error


def run_ymcad(binary: Path, dxf: Path, opts, choose) -> dict:
    """開いて描く。`choose(ymcad の範囲)` が、比べる窓と、絞ったときの全体の窓を返す。"""
    out: dict = {"ok": False}
    client = Client(binary, dxf.parent, opts.memory_gb)
    try:
        client.start()
        t = time.perf_counter()
        opened = client.call("open_drawing", {"path": str(dxf)}, opts.timeout)
        out["open_ms"] = round((time.perf_counter() - t) * 1000, 1)
        out["peak_mb"] = client.peak_mb()
        err = error_text(opened)
        if err:
            out["error"] = err.replace(str(dxf.parent) + "/", "")
            return out
        s = opened["structuredContent"]
        out.update(ok=True, entities=s["entity_count"], layers=s["layer_count"], components=s["component_count"], encoding=s.get("encoding"))
        # 1 行目は「DXF は交換用」の決まり文句なので除く。
        out["warnings"] = [w for w in s["warnings"] if not w.startswith("DXF R12 は交換用")]
        out["unread"] = s["unread"]
        # ymcad が見せる範囲（非表示レイヤを除く）。余白の 5% を戻す。
        probe = client.call("render", {"format": "svg", "width": 16, "height": 16}, opts.timeout)
        box = None
        info = client.call("drawing_info", {}, opts.timeout)["structuredContent"]
        if probe.get("structuredContent", {}).get("entities_drawn"):
            box = visible_box(probe["structuredContent"]["view"], info["bbox"])
        elif error_text(probe) and info["bbox"]:
            b = info["bbox"]
            box = (b["min"]["x"], b["min"]["y"], b["max"]["x"], b["max"]["y"])
        out["extent"] = box
        layers = client.call("list_layers", {}, opts.timeout)
        if not error_text(layers):
            out["layer_visible"] = {la["name"]: la["visible"] for la in layers["structuredContent"]["layers"]}
        window, whole = choose(box)
        if window is None:
            return out
        t = time.perf_counter()
        image, calls, render_error = render_view(client, window, WIDTH, HEIGHT, opts.timeout)
        out["render_ms"] = round((time.perf_counter() - t) * 1000, 1)
        out["render_calls"] = calls
        if render_error:
            out["render_error"] = render_error
        out["image"] = image
        if whole:
            out["whole_image"] = render_view(client, whole, WIDTH, HEIGHT, opts.timeout)[0]
        out["peak_mb"] = client.peak_mb()
    except McpError as e:
        out["ok"] = False
        out["error"] = str(e)
        out["crashed"] = True
    finally:
        client.close()
    return out


def visible_box(view: dict, bbox: dict | None):
    """`render` の自動の表示範囲（正方形・余白 5%）と図面の範囲から、見えている図形の範囲を見積もる。"""
    v = (view["min"]["x"], view["min"]["y"], view["max"]["x"], view["max"]["y"])
    if bbox is None:
        return v
    b = (bbox["min"]["x"], bbox["min"]["y"], bbox["max"]["x"], bbox["max"]["y"])
    return (max(v[0], b[0]), max(v[1], b[1]), min(v[2], b[2]), min(v[3], b[3]))


# ---- 比較と並べた絵 ------------------------------------------------------------------


def compare_images(ref: Raster | None, ymcad_rgb, tol: int) -> dict:
    """参照と ymcad の絵を重ねた数値と、差の絵を作るためのマスク。"""
    import numpy as np
    from PIL import Image, ImageFilter

    def dilate(mask, r: int):
        return np.asarray(Image.fromarray(np.where(mask, 255, 0).astype("uint8")).filter(ImageFilter.MaxFilter(2 * r + 1))) > 0

    ym_rgb = np.asarray(ymcad_rgb).astype("int16")
    ym = (255 - ym_rgb).max(axis=2) > INK_THRESHOLD
    ref_all = np.asarray(ref.all) > 0 if ref else np.zeros_like(ym)
    ref_sup = np.asarray(ref.sup) > 0 if ref else np.zeros_like(ym)
    near_ym, near_ref = dilate(ym, tol), dilate(ref_all, tol)
    if ref:
        near_ref |= np.asarray(ref.text) > 0

    def ratio(a, b):
        return round(float(a) / float(b), 4) if b else None

    out = {
        "ref_px": int(ref_all.sum()),
        "ymcad_px": int(ym.sum()),
        "recall": ratio((ref_all & near_ym).sum(), ref_all.sum()),
        "recall_supported": ratio((ref_sup & near_ym).sum(), ref_sup.sum()),
        "extra": ratio((ym & ~near_ref).sum(), ym.sum()),
        "missing_by_kind": {},
    }
    if ref:
        for kind, m in sorted(ref.kinds.items()):
            px = np.asarray(m) > 0
            out["missing_by_kind"][kind] = [int(px.sum()), int((px & ~near_ym).sum())]
        out.update(color_check(np.asarray(ref.rgb).astype("int16"), ref_sup, ym_rgb, ym))
    out["masks"] = (ref_all, ym, near_ym, near_ref)
    return out


def readable_on_white(rgb):
    """ymcad が白い背景に描く色（`AciColor::rgb_on`）。

    黄や水色のように白に沈む色は、背景との明るさの比（WCAG）が 3 になるまで、色みを保って濃くする。
    白い線（ymcad では黒になる）は、白のまま返す。
    """
    import numpy as np

    v = rgb / 255
    light = np.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4)
    luminance = light @ (0.2126, 0.7152, 0.0722)
    wanted = 1.05 / 3 - 0.05
    sinks = (luminance > wanted) & (rgb.min(axis=2) < 255)
    light *= np.where(sinks, wanted / np.maximum(luminance, wanted), 1.0)[..., None]
    v = np.where(light <= 0.0031308, light * 12.92, 1.055 * light ** (1 / 2.4) - 0.055)
    return np.rint(v * 255).astype("int16")


def color_check(ref_rgb, ref_sup, ym_rgb, ym) -> dict:
    """対応する種類の線のうち、すぐ隣（1 px）まで見ても同じ色の線が無い割合と、多い組。

    ymcad の線は縁がぼかしてあり、色が背景の白と混ざる。白との差が、参照の色の白との差の 0.6〜1 倍に
    なっている画素が隣にあれば「同じ色」とみなす（1.5 px の線なら、必ずどこかの画素が 0.75 倍以上になる）。
    参照が白い線（白背景では見えない）は数えない。
    """
    import numpy as np

    h, w = ref_sup.shape
    want = (255 - readable_on_white(ref_rgb)).astype(float)
    norm = (want**2).sum(axis=2)
    sel = ref_sup & (norm > 0)
    best = np.full((h, w), 1e9)
    near = np.zeros((h, w), dtype=bool)
    ink = np.full((h, w), -1.0)  # いちばん濃い隣の画素（色の組の表示に使う）
    ink_rgb = np.full((h, w, 3), 255, dtype="int16")
    for dy in (-1, 0, 1):
        for dx in (-1, 0, 1):
            sy, sx = slice(max(dy, 0), h + min(dy, 0)), slice(max(dx, 0), w + min(dx, 0))
            ty, tx = slice(max(-dy, 0), h + min(-dy, 0)), slice(max(-dx, 0), w + min(-dx, 0))
            on = ym[sy, sx]
            got = (255 - ym_rgb[sy, sx]).astype(float)
            alpha = np.clip((got * want[ty, tx]).sum(axis=2) / np.maximum(norm[ty, tx], 1.0), 0.6, 1.0)
            d = np.sqrt(((got - alpha[..., None] * want[ty, tx]) ** 2).sum(axis=2))
            d[~on] = 1e9
            best[ty, tx] = np.minimum(best[ty, tx], d)
            near[ty, tx] |= on
            strength = np.where(on, got.max(axis=2), -1.0)
            stronger = strength > ink[ty, tx]
            ink[ty, tx] = np.where(stronger, strength, ink[ty, tx])
            ink_rgb[ty, tx][stronger] = ym_rgb[sy, sx][stronger]
    sel &= near
    n = int(sel.sum())
    if not n:
        return {"color_mismatch": None, "color_pairs": []}
    bad = sel & (best > COLOR_THRESHOLD)
    pairs: collections.Counter[str] = collections.Counter()
    step = max(int(bad.sum()) // 20000, 1)
    for (r, g, b), (r2, g2, b2) in zip(ref_rgb[bad][::step].tolist(), ((ink_rgb[bad][::step] // 16) * 16).tolist()):
        pairs[f"#{r:02x}{g:02x}{b:02x} -> #{r2:02x}{g2:02x}{b2:02x}"] += 1
    total = sum(pairs.values())
    return {
        "color_mismatch": round(int(bad.sum()) / n, 4),
        "color_pairs": [[k, round(c / total, 3)] for k, c in pairs.most_common(5)],
    }


def find_font(size: int):
    from PIL import ImageFont

    for name in ("NotoSansCJK-Regular.ttc", "ipag.ttf", "NotoSansJP-Regular.ttf", "DejaVuSans.ttf"):
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            continue
    return ImageFont.load_default(size)


def compose(result: dict, ref: Raster | None, ymcad_rgb, masks, color: bool):
    """参照・ymcad・差・説明の 4 枚を並べた絵。"""
    import numpy as np
    from PIL import Image, ImageDraw

    blank = Image.new("RGB", (WIDTH, HEIGHT), (255, 255, 255))

    def black(mask):
        return Image.fromarray(np.where(mask[..., None], 0, 255).astype("uint8").repeat(3, axis=2))

    if masks is not None:
        ref_all, ym, near_ym, near_ref = masks
        left = ref.rgb if (color and ref) else black(ref_all)
        right = ymcad_rgb if color else black(ym)
        diff = np.full((HEIGHT, WIDTH, 3), 255, dtype="uint8")
        diff[ym & near_ref] = (190, 190, 190)
        diff[ref_all & near_ym] = (150, 150, 150)
        diff[ref_all & ~near_ym] = (220, 0, 0)
        diff[ym & ~near_ref] = (0, 70, 255)
        diff = Image.fromarray(diff)
    else:
        left = (ref.rgb if color else black(np.asarray(ref.all) > 0)) if ref else blank
        right, diff = blank, blank
    gap, bar = 6, 26
    sheet = Image.new("RGB", (WIDTH * 2 + gap, (HEIGHT + bar) * 2 + gap), (90, 90, 90))
    d = ImageDraw.Draw(sheet)
    font, small = find_font(20), find_font(19)

    def panel(img, x: int, y: int, title: str) -> None:
        d.rectangle((x, y, x + WIDTH - 1, y + bar - 1), fill=(225, 232, 240))
        d.text((x + 6, y), title, font=font, fill=(0, 0, 0))
        sheet.paste(img, (x, y + bar))

    y2 = HEIGHT + bar + gap
    space = "ペーパー空間" if result["ezdxf"].get("space") == "paper" else "モデル空間"
    panel(left, 0, 0, f"参照（ezdxf・{space}）")
    panel(right, WIDTH + gap, 0, "ymcad" + ("" if result["ymcad"]["ok"] else " — 開けない"))
    panel(diff, 0, y2, "差（赤 = 欠け、青 = 余計、灰 = 一致）")
    note = blank.copy()
    nd = ImageDraw.Draw(note)
    y = 8
    for line in describe(result):
        for part in textwrap.wrap(line, 78 if line.isascii() else 58) or [""]:
            if y > HEIGHT - 26:
                break
            nd.text((10, y), part, font=small, fill=(0, 0, 0))
            y += 25
    panel(note, WIDTH + gap, y2, result["file"][-100:])
    return sheet


def percent(v) -> str:
    return "—" if v is None else f"{v * 100:.1f}%"


def describe(r: dict) -> list[str]:
    """並べた絵の右下に書く説明。"""
    e, y = r["ezdxf"], r["ymcad"]
    lines = [f"{r['bytes'] / 1000:.0f} KB・{r.get('acadver') or '版なし'}・{r.get('codepage') or '文字コード指定なし'}{'・バイナリ' if r.get('binary') else ''}・{y.get('encoding') or '—'} として読んだ"]
    if y["ok"]:
        lines.append(f"開くまで {y['open_ms']} ms・最大 {y['peak_mb']} MB・図形 {y['entities']}・レイヤ {y['layers']}・部品 {y['components']}")
        lines.append(
            f"再現率 {percent(r.get('recall'))}（対応する種類だけなら {percent(r.get('recall_supported'))}）・余計な線 {percent(r.get('extra'))}・色違い {percent(r.get('color_mismatch'))}"
        )
    else:
        lines.append(f"ymcad: {y.get('error')}")
    if not e["ok"]:
        lines.append(f"ezdxf: {e.get('error')}")
    counts = "、".join(f"{k} {n}" for k, n in e.get("counts", {}).items())
    lines.append(f"図形（ファイルの{'ペーパー' if e.get('space') == 'paper' else 'モデル'}空間）: {counts or 'なし'}")
    missing = missing_kinds(r)
    if missing:
        lines.append("欠けた絵の内訳: " + "、".join(f"{k} {percent(s)}" for k, s in missing[:8]))
    for w in y.get("warnings", []):
        lines.append("警告: " + w)
    if r.get("color_pairs") and r["color_mismatch"] >= 0.02:
        lines.append("色違い: " + "、".join(f"{k} ({percent(s)})" for k, s in r["color_pairs"][:4]))
    if r.get("hidden_layers_shown"):
        lines.append("非表示なのに出ているレイヤ: " + "、".join(r["hidden_layers_shown"][:8]))
    if y.get("render_error"):
        lines.append("描画: " + y["render_error"])
    if e.get("notes"):
        lines.append("参照を作るために直したこと: " + "、".join(e["notes"]))
    if e.get("skipped"):
        lines.append("ezdxf が描かなかった: " + "、".join(f"{k} {n}" for k, n in list(e["skipped"].items())[:6]))
    if r.get("extra_outside"):
        lines.append(f"余計な線は、この窓の外（全体の窓 {tuple(round(v, 1) for v in r['whole']['window'])} で見た割合）")
    lines.append(f"窓: {r.get('window_reason')} {tuple(round(v, 3) for v in r['window']) if r.get('window') else ''}")
    return lines


def missing_kinds(r: dict) -> list[tuple[str, float]]:
    """欠けた画素の、参照の全画素に対する割合を種類ごとに（多い順、0.1% 以上）。"""
    total = r.get("ref_px") or 0
    if not total:
        return []
    out = [(k, miss / total) for k, (_, miss) in r.get("missing_by_kind", {}).items() if miss / total >= 0.001]
    return sorted(out, key=lambda kv: -kv[1])


# ---- 1 ファイル -------------------------------------------------------------------------


def run_one(opts) -> dict:
    """1 ファイルを比べて結果を返す（子プロセスで動く）。"""
    dxf = Path(opts.worker)
    out_dir = Path(opts.out)
    result: dict = {"file": opts.name, "bytes": dxf.stat().st_size, "ezdxf": {"ok": False}, "ymcad": {"ok": False}}
    ops, doc = [], None
    ref_full = ref_main = None
    t = time.perf_counter()
    try:
        doc, auditor, notes = load_reference(dxf)
        e = result["ezdxf"]
        e["notes"] = notes + prepare_document(doc)
        e["fixes"], e["errors"] = len(auditor.fixes), len(auditor.errors)
        result["acadver"], result["codepage"] = doc.dxfversion, doc.header.get("$DWGCODEPAGE", "")
        with open(dxf, "rb") as fp:
            result["binary"] = fp.read(18) == b"AutoCAD Binary DXF"
        layout, e["space"] = doc.modelspace(), "model"
        if not len(layout):
            paper = active_paperspace(doc)
            if paper is not None:
                layout, e["space"] = paper, "paper"
        e["counts"] = dict(collections.Counter(x.dxftype() for x in layout).most_common(20))
        ops, e["skipped"] = record_reference(doc, layout)
        ref_full, ref_main = reference_extents(ops)
        e["extent"] = ref_full
        e["ok"] = True
    except Exception as ex:  # noqa: BLE001 参照が作れなくても ymcad の側は記録する
        result["ezdxf"]["error"] = f"{type(ex).__name__}: {str(ex)[:300]}"
    result["ezdxf"]["seconds"] = round(time.perf_counter() - t, 2)

    def choose(ymcad_box):
        whole = None
        if opts.region:
            box = [float(v) for v in opts.region.split(",")]
            result["window"], result["window_reason"] = fit_window(box, 0.0), "指定"
        else:
            result["window"], result["window_reason"], whole = choose_window(ref_full, ref_main, ymcad_box)
        if whole:
            result["whole"] = {"window": whole}
        return result["window"], whole

    y = run_ymcad(Path(opts.binary), dxf, opts, choose)
    image, whole_image = y.pop("image", None), y.pop("whole_image", None)
    visible = y.pop("layer_visible", None)
    result["ymcad"] = y
    if "window" not in result:
        choose(None)
    ref = None
    if ops and result["window"]:
        ref = Raster(result["window"], set(opts.supported.split(",")))
        ref.draw(ops)
    masks = None
    if image is not None:
        cmp = compare_images(ref, image, opts.tolerance)
        masks = cmp.pop("masks")
        if not result["ezdxf"]["ok"]:
            cmp["extra"] = None  # 参照が無いので、余計かどうかは分からない
        result.update(cmp)
    if whole_image is not None and ops:
        # 絞った窓の外に、参照に無いものを描いていないか（全体を粗く見る）。
        far = Raster(result["whole"]["window"], set(opts.supported.split(",")))
        far.draw(ops)
        cmp = compare_images(far, whole_image, opts.tolerance)
        result["whole"].update({k: cmp[k] for k in ("recall", "recall_supported", "extra")})
        if (cmp["extra"] or 0) > max(result["extra"] or 0, 0.02):
            result["extra"], result["extra_outside"] = cmp["extra"], True
    if doc is not None and visible is not None:
        hidden = {la.dxf.name.lower() for la in doc.layers if la.is_frozen() or la.is_off()}
        result["hidden_layers_shown"] = sorted(n for n, v in visible.items() if v and n.lower() in hidden)
    sheet = compose(result, ref, image, masks, opts.color)
    png = out_dir / "png" / (flat_name(opts.name) + ".png")
    sheet.save(png, optimize=False, compress_level=6)
    return result


def active_paperspace(doc):
    """図形のあるペーパー空間（アクティブなものを先に）。VIEWPORT だけなら無いものとみなす。"""
    from ezdxf.layouts import Paperspace

    layouts = [la for la in doc.layouts if isinstance(la, Paperspace)]
    try:
        active = doc.active_layout()
    except Exception:  # noqa: BLE001 壊れたファイルでは引けないことがある
        active = None
    layouts.sort(key=lambda la: la is not active)
    for la in layouts:
        if any(x.dxftype() != "VIEWPORT" for x in la):
            return la
    return None


def flat_name(rel: str) -> str:
    return rel.replace("/", "__")


# ---- 全体 --------------------------------------------------------------------------------


def spawn(opts, dxf: Path, rel: str) -> dict:
    """子プロセスで 1 ファイルを比べる。時間切れなら子ごと止める。"""
    cmd = [sys.executable, "-I", str(Path(__file__).resolve()), str(opts.binary), str(opts.dxf_dir), str(opts.out)]
    cmd += ["--worker", str(dxf), "--name", rel, "--timeout", str(opts.timeout), "--memory-gb", str(opts.memory_gb)]
    cmd += ["--tolerance", str(opts.tolerance), "--supported", opts.supported]
    if opts.color:
        cmd.append("--color")
    if opts.region:
        cmd += [f"--region={opts.region}"]
    limit = opts.timeout * 4 + 120
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    try:
        stdout, stderr = proc.communicate(timeout=limit)
        lines = stdout.decode("utf-8", "replace").strip().splitlines()
        if proc.returncode == 0 and lines:
            return json.loads(lines[-1])
        note = stderr.decode("utf-8", "replace").strip()[-400:]
        why = f"比較の子プロセスが落ちた（終了コード {proc.returncode}）: {note}"
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.communicate()
        why = f"比較が {limit:.0f} 秒で終わらない（参照の側の可能性がある）"
    return {"file": rel, "bytes": dxf.stat().st_size, "ezdxf": {"ok": False, "error": why}, "ymcad": {"ok": False, "error": why}, "harness_error": why}


def write_summary(results: list[dict], out: Path, tolerance: int) -> None:
    results = sorted(results, key=lambda r: (r["ymcad"]["ok"], r.get("recall") if r.get("recall") is not None else 2.0, r["file"]))
    (out / "summary.json").write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8")
    ok = [r for r in results if r["ymcad"]["ok"]]
    scored = [r for r in ok if r.get("recall") is not None]
    md = [
        "# DXF の比較",
        "",
        f"- ファイル {len(results)} 本。ymcad で開けた {len(ok)} 本・開けない {len(results) - len(ok)} 本。参照を作れなかった {sum(not r['ezdxf']['ok'] for r in results)} 本",
        f"- 再現率 = 参照の絵のうち ymcad の線から {tolerance} px 以内にある割合。「対応」は ymcad が読む種類だけ（低ければ読んだうえでの間違い）",
        "",
    ]
    bins = [(0.98, 1.01), (0.9, 0.98), (0.5, 0.9), (0.0, 0.5)]
    md += ["| 分類 | 本数 | 開けない | 絵なし | 98%以上 | 90〜98% | 50〜90% | 50%未満 | 対応種類が 98% 未満 | 余計な線 2% 超 |", "|---|---|---|---|---|---|---|---|---|---|"]
    for cls in sorted({r.get("class", "") for r in results}):
        g = [r for r in results if r.get("class", "") == cls]
        s = [r for r in g if r in scored]
        cells = [str(sum(lo <= r["recall"] < hi for r in s)) for lo, hi in bins]
        bad_sup = sum(r["recall_supported"] is not None and r["recall_supported"] < 0.98 for r in s)
        extra = sum((r.get("extra") or 0) > 0.02 for r in g)
        closed = sum(not r["ymcad"]["ok"] for r in g)
        md.append(f"| {cls or '—'} | {len(g)} | {closed} | {len(g) - closed - len(s)} | {' | '.join(cells)} | {bad_sup} | {extra} |")
    unread: collections.Counter[str] = collections.Counter()
    files: collections.Counter[str] = collections.Counter()
    ink: collections.Counter[str] = collections.Counter()
    for r in ok:
        for k, n in r["ymcad"].get("unread", {}).items():
            unread[k] += n
            files[k] += 1
        for k, share in missing_kinds(r):
            ink[k] += share
    md += ["", "## 欠けた絵の種類（参照の絵に占める割合をファイルで足したもの）", "", "| 種類 | 欠けの合計（1.0 = 1 ファイルの絵の全部） | 読まなかったファイル | 件数 |", "|---|---|---|---|"]
    for k, v in ink.most_common(30):
        md.append(f"| {k} | {v:.2f} | {files.get(k, 0)} | {unread.get(k, 0)} |")
    slow = sorted(ok, key=lambda r: -r["ymcad"]["open_ms"])[:10]
    md += ["", "## 開くのが遅い順", "", "| ファイル | 大きさ | 開く | 最大メモリ | 描く | 図形 |", "|---|---|---|---|---|---|"]
    for r in slow:
        y = r["ymcad"]
        md.append(f"| {r['file']} | {r['bytes'] / 1e6:.1f} MB | {y['open_ms']:.0f} ms | {y['peak_mb']} MB | {y.get('render_ms', 0):.0f} ms | {y['entities']} |")
    md += ["", "## 1 本ずつ（悪い順）", "", "| ファイル | 分類 | 版 | 開く | 再現率 | 対応 | 余計 | 色違い | 欠けた種類 / 開けない理由 |", "|---|---|---|---|---|---|---|---|---|"]
    for r in results:
        y = r["ymcad"]
        opened = f"{y['open_ms']:.0f} ms" if y["ok"] else "**×**"
        why = "、".join(f"{k} {percent(s)}" for k, s in missing_kinds(r)[:4]) if y["ok"] else str(y.get("error"))[:160]
        md.append(
            f"| {r['file']} | {r.get('class', '')} | {r.get('acadver', '')}{'（バイナリ）' if r.get('binary') else ''} | {opened} | {percent(r.get('recall'))} | {percent(r.get('recall_supported'))} | {percent(r.get('extra'))} | {percent(r.get('color_mismatch'))} | {why.replace('|', '/')} |"
        )
    (out / "summary.md").write_text("\n".join(md) + "\n", encoding="utf-8")


def main() -> int:
    ap = argparse.ArgumentParser(description="DXF の読み込みを ezdxf の描画と比べる（使い方は冒頭の説明）")
    ap.add_argument("binary", type=Path, help="ymcad-mcp のパス")
    ap.add_argument("dxf_dir", type=Path, help="DXF を探すディレクトリ（下の階層も見る）")
    ap.add_argument("out", type=Path, help="出力先")
    ap.add_argument("--only", nargs="*", default=[], help="相対パスにこの文字列（* も可）を含むものだけ")
    ap.add_argument("--merge", action="store_true", help="--only で絞った結果を、出力先に残っている前の結果と合わせて全体の一覧を書き直す")
    ap.add_argument("--jobs", type=int, default=2, help="同時に比べる数")
    ap.add_argument("--timeout", type=float, default=60.0, help="ymcad-mcp の 1 回の呼び出しの上限 [秒]")
    ap.add_argument("--memory-gb", type=float, default=6.0, help="ymcad-mcp のメモリの上限 [GB]")
    ap.add_argument("--tolerance", type=int, default=3, help="「近い」とみなす距離 [px]")
    ap.add_argument("--supported", default=DEFAULT_SUPPORTED, help="ymcad が読む種類（カンマ区切り）")
    ap.add_argument("--color", action="store_true", help="上の 2 枚を元の色で描く（既定は黒に統一）")
    ap.add_argument("--region", help="窓を x0,y0,x1,y1（モデル座標）に固定する（拡大して確かめるとき）")
    ap.add_argument("--worker", help=argparse.SUPPRESS)
    ap.add_argument("--name", help=argparse.SUPPRESS)
    opts = ap.parse_args()
    opts.out = opts.out.resolve()
    opts.binary = opts.binary.resolve()
    # ezdxf の字体のキャッシュを、利用者のホームではなく出力先に作る。
    os.environ["XDG_CACHE_HOME"] = str(opts.out / ".cache")
    if opts.worker:
        noise, sys.stdout = sys.stdout, sys.stderr  # ezdxf が print するので、結果の行と混ぜない
        result = run_one(opts)
        print(json.dumps(result, ensure_ascii=False), file=noise)
        return 0

    for sub in ("png", "json", ".cache"):
        (opts.out / sub).mkdir(parents=True, exist_ok=True)
    root = opts.dxf_dir.resolve()
    found = sorted(p for p in root.rglob("*") if p.is_file() and p.suffix.lower() == ".dxf")
    pairs = [(p, str(p.relative_to(root))) for p in found]
    if opts.only:
        pairs = [(p, rel) for p, rel in pairs if any(o in rel or fnmatch.fnmatch(rel, f"*{o}*") for o in opts.only)]
    if not pairs:
        print("比べる DXF がありません", file=sys.stderr)
        return 1
    manifest = root / "manifest.json"
    meta = {m["file"]: m for m in json.loads(manifest.read_text(encoding="utf-8"))} if manifest.is_file() else {}
    # 字体のキャッシュを先に 1 回だけ作る（子が同時に書いて壊さないように）。
    warm = "from ezdxf.fonts import fonts; fonts.font_manager.has_font('x')"
    subprocess.run([sys.executable, "-I", "-c", warm], check=True, env=os.environ)

    results: list[dict] = []
    with concurrent.futures.ThreadPoolExecutor(opts.jobs) as pool:
        futures = {pool.submit(spawn, opts, p, rel): rel for p, rel in pairs}
        for i, f in enumerate(concurrent.futures.as_completed(futures), 1):
            rel = futures[f]
            r = f.result()
            if rel in meta:
                r["class"], r["url"] = meta[rel]["class"], meta[rel]["url"]
            results.append(r)
            (opts.out / "json" / (flat_name(rel) + ".json")).write_text(json.dumps(r, ensure_ascii=False, indent=1), encoding="utf-8")
            y = r["ymcad"]
            state = f"再現率 {percent(r.get('recall'))}・対応 {percent(r.get('recall_supported'))}・余計 {percent(r.get('extra'))}" if y["ok"] else f"開けない: {str(y.get('error'))[:90]}"
            print(f"[{i}/{len(pairs)}] {rel}: {state}", flush=True)
    if opts.merge:
        results = [json.loads(p.read_text(encoding="utf-8")) for p in sorted((opts.out / "json").glob("*.json"))]
    if (not opts.only or opts.merge) and not opts.region:
        write_summary(results, opts.out, opts.tolerance)
    else:
        # 絞ったときは全体の一覧を上書きしない。
        (opts.out / "partial").mkdir(exist_ok=True)
        write_summary(results, opts.out / "partial", opts.tolerance)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
