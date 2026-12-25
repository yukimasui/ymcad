#!/usr/bin/env python3
"""DXF の文字を、別の実装（ezdxf）が読んだものと 1 つずつ突き合わせる（Issue #10、ADR-0080）。

文字の絵はフォントで変わるので、`compare.py` のように画素では比べられない。ブロックを展開した後の文字 1 つずつについて、
中身・位置・向き・高さを比べる。

- 中身は、空白と、分数の区切り（`/` `^` `#`）を除いて同じか
- 位置は、揃えの基準点が枠のどこに来るかで比べる（枠の幅はフォントで違うので）。ずれは、高さに対する割合
- 向きは、字の並ぶ直線の向き。裏返しの字は、ymcad では読める字で同じ場所に出すので、枠が同じ場所なら合っているとみなす
- `rows` は、折り返しのある `MTEXT` の行の数。元の CAD が組んだ高さを書いてあるファイルだけで比べる

使い方:

    python -I compare_text.py <dump_text のパス> <DXF のディレクトリ> <出力先の .json> [--jobs 3] [--only 名前の一部]
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import json
import math
import resource
import subprocess
import sys
from pathlib import Path

# ezdxf で読むのと比べるのにかけてよい時間 [秒] と、メモリ [バイト]。
SECONDS = 90
MEMORY = 4 << 30
# ベースラインから下の、字の下端まで。高さに対する割合（ymcad の `DESCENDER` と同じ）。
DESCENDER = 0.3
KINDS = ("TEXT", "MTEXT", "ATTRIB", "ATTDEF")
SPECIAL = str.maketrans({"Ø": "⌀", "/": None, "^": None, "#": None})


def normalized(content: str) -> str:
    return "".join(content.translate(SPECIAL).split()).replace("\u200b", "")


def decomposed(entities, doc, depth=0):
    """ブロックや寸法を展開した図形。"""
    from ezdxf.disassemble import recursive_decompose

    for entity in entities:
        if entity.dxf.get("invisible", 0):
            continue
        if entity.dxftype() == "ACAD_TABLE" and depth < 5:
            # ezdxf は表を展開しない。絵のブロックを、そこに置いた参照として読む。
            name = entity.dxf.get("geometry") or entity.dxf.get("block_name")
            tag = [t.value for sub in entity.xtags.subclasses for t in sub if t.code == 2] if entity.xtags else []
            name = name or (tag[0] if tag else None)
            if name in doc.blocks:
                from ezdxf.entities import Insert

                at = entity.dxf.get("insert", (0, 0, 0))
                insert = Insert.new(dxfattribs={"name": name, "insert": at}, doc=doc)
                yield from decomposed([insert], doc, depth + 1)
            continue
        yield from recursive_decompose([entity])


def reference(entity):
    """文字 1 つの、中身・基準点・字の並ぶ向き・字の上の向き・高さ・枠の中での基準点の位置。"""
    from ezdxf.math import Vec3
    from ezdxf.tools.text import plain_mtext, plain_text

    kind = entity.dxftype()
    if kind in ("ATTRIB", "ATTDEF"):
        if kind == "ATTRIB" and entity.is_invisible:
            return None
        if kind == "ATTRIB" and entity.has_embedded_mtext_entity:
            entity = entity.virtual_mtext_entity()
    dxf = entity.dxf
    normal = Vec3(dxf.get("extrusion", (0, 0, 1))).normalize()
    if abs(normal.z) < 0.999:
        return None
    if entity.dxftype() == "MTEXT":
        along = Vec3(entity.get_text_direction()).normalize()
        cell = min(max(dxf.get("attachment_point", 1), 1), 9) - 1
        raw = entity.text
        return {
            "kind": kind,
            "content": plain_mtext(raw).replace("%%%", "%"),
            "at": Vec3(dxf.insert),
            "along": along,
            "up": normal.cross(along),
            "height": dxf.get("char_height", 0) or 0,
            "fraction": (cell % 3 / 2, 1 - cell // 3 / 2),
            "lift": 0.0,
            "raw": raw,
            "is_free": "\\H" in raw or "\\p" in raw,
        }
    ocs = entity.ocs()
    h, v = dxf.get("halign", 0), dxf.get("valign", 0)
    second = dxf.get("align_point")
    first = Vec3(dxf.get("insert", (0, 0, 0)))
    angle = math.radians(dxf.get("rotation", 0))
    along = Vec3.from_angle(angle)
    at = first if (h, v) == (0, 0) or second is None else Vec3(second)
    if h in (3, 5) and second is not None and not first.isclose(Vec3(second)):
        at, along = first, (Vec3(second) - first).normalize()
    along = Vec3(ocs.to_wcs(along))
    up = normal.cross(along)
    flags = dxf.get("text_generation_flag", 0)
    fx = {1: 0.5, 2: 1.0, 4: 0.5}.get(h, 0.0)
    if flags & 2 and h not in (3, 5):
        along = -along
    if flags & 4:
        up = -up
    if flags & 2 and h in (3, 5) and flags & 4:
        along, fx = -along, 1.0
    raw = dxf.tag if kind == "ATTDEF" else dxf.text
    fy = 0.5 if h == 4 else {2: 0.5, 3: 1.0}.get(v, 0.0)
    return {
        "kind": kind,
        "content": plain_text(raw),
        "at": Vec3(ocs.to_wcs(at)),
        "along": along,
        "up": up,
        "height": dxf.get("height", 0) or 0,
        "fraction": (fx, fy),
        "lift": DESCENDER if v == 1 and h != 4 else 0.0,
        "raw": raw,
        "is_free": False,
    }


def difference(ref, row):
    """基準点のずれ（高さに対する割合）と、向きの違い（正弦）と、高さの比。"""
    from ezdxf.math import Vec3

    left, right, top = (Vec3(row[i], row[i + 1]) for i in (0, 2, 4))
    across, up = right - left, top - left
    fx, fy = ref["fraction"]
    if across.dot(ref["along"]) < 0:
        fx = 1 - fx
    lift = ref["lift"] * ref["height"]
    base = Vec3(ref["at"].x, ref["at"].y) + ref["up"] * lift
    if up.dot(ref["up"]) < 0:
        fy = 1 - fy
    at = left + across * fx + up * fy
    along = across.normalize() if across.magnitude else Vec3(1, 0)
    height = ref["height"] or row[6]
    return (at - Vec3(base.x, base.y)).magnitude / height, abs(along.cross(ref["along"]).z), row[6] / height


def read_reference(path: str):
    import ezdxf.recover

    try:
        doc, _ = ezdxf.recover.readfile(path, errors="surrogateescape")
    except Exception:
        # 先頭のごみなどで recover が読めないものは、比べない。
        return None
    found, failed = [], 0
    for space in (doc.modelspace(), doc.paperspace()):
        count = 0
        for entity in decomposed(space, doc):
            count += 1
            if entity.dxftype() not in KINDS or entity.dxf.get("invisible", 0):
                continue
            try:
                ref = reference(entity)
            except Exception:
                failed += 1
                continue
            if ref and normalized(ref["content"]):
                found.append(ref)
        if count:
            # 用紙の図形は、モデル空間が空のときだけ比べる。
            break
    return found, failed


def unescaped(content: str) -> str:
    return content.replace("\\\\", "\0").replace("\\n", "\n").replace("\0", "\\")


def compare(binary: str, path: str) -> dict:
    out = {"file": Path(path).name}
    run = subprocess.run([binary, path], capture_output=True, text=True, timeout=SECONDS, encoding="utf-8")
    if run.returncode:
        return {**out, "error": run.stderr[-200:]}
    head, *lines = run.stdout.split("\n")[:-1]
    ms, warnings = head.split("\t")
    out["ms"] = float(ms)
    out["warnings"] = lines[: int(warnings)]
    rows = []
    for line in lines[int(warnings) :]:
        *numbers, content = line.split("\t", 8)
        rows.append([*map(float, numbers), unescaped(content)])
    read = read_reference(path)
    if read is None:
        return {**out, "ymcad": len(rows), "skipped": "ezdxf が読めない"}
    refs, failed = read
    out |= {"ymcad": len(rows), "ezdxf": len(refs), "failed": failed, "ok": 0, "bad": []}
    waiting = collections.defaultdict(list)
    for row in rows:
        waiting[normalized(row[8])].append(row)
    left = []
    for ref in refs:
        same = waiting.get(normalized(ref["content"]))
        if not same:
            left.append(ref)
            continue
        scores = [difference(ref, row) for row in same]
        best = min(range(len(same)), key=lambda i: scores[i][0])
        row, (shift, turn, ratio) = same.pop(best), scores[best]
        wrong = []
        if shift > 0.2 and not (ref["is_free"] and shift < 1):
            wrong.append("位置")
        if turn > 0.01:
            wrong.append("向き")
        if abs(ratio - 1) > 0.02 and not ref["is_free"]:
            wrong.append("高さ")
        if wrong:
            detail = {"why": "・".join(wrong), "shift": round(shift, 3), "ratio": round(ratio, 3)}
            out["bad"].append({**detail, "kind": ref["kind"], "raw": ref["raw"][:80]})
        else:
            out["ok"] += 1
    for ref in left:
        out["bad"].append({"why": "中身", "kind": ref["kind"], "raw": ref["raw"][:200], "plain": ref["content"][:200]})
    out["extra"] = [row[8][:80] for rest in waiting.values() for row in rest]
    return out


def worker(args) -> dict:
    binary, path = args
    try:
        run = subprocess.run(
            [sys.executable, "-I", __file__, "--one", binary, path],
            capture_output=True,
            timeout=SECONDS * 2,
            preexec_fn=lambda: resource.setrlimit(resource.RLIMIT_AS, (MEMORY, MEMORY)),
        )
        return json.loads(run.stdout)
    except Exception as e:
        return {"file": Path(path).name, "skipped": f"比べられない: {type(e).__name__}"}


def main() -> None:
    if sys.argv[1:2] == ["--one"]:
        json.dump(compare(*sys.argv[2:4]), sys.stdout)
        return
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary")
    parser.add_argument("files", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--only", default="")
    args = parser.parse_args()
    paths = sorted(str(p) for p in args.files.rglob("*") if p.suffix.lower() == ".dxf" and args.only in p.name)
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(worker, [(args.binary, p) for p in paths]))
    args.out.write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8")

    compared = [r for r in results if r.get("ezdxf")]
    total, ok = (sum(r[key] for r in compared) for key in ("ezdxf", "ok"))
    print(f"{len(results)} 本。文字のある {len(compared)} 本の {total} 個のうち、合うもの {ok}（{ok / max(total, 1):.1%}）")
    print(f"ymcad だけにある文字 {sum(len(r.get('extra', [])) for r in results)} 個")
    print(f"開く時間の合計 {sum(r.get('ms', 0) for r in results):.0f} ms")
    for key in ("error", "skipped"):
        for reason, count in collections.Counter(r[key] for r in results if key in r).most_common(10):
            print(f"  {key}: {count} 本: {reason!r}")
    why = collections.Counter((b["kind"], b["why"]) for r in results for b in r.get("bad", []))
    for (kind, reason), count in why.most_common():
        print(f"  {kind} の{reason}: {count}")


if __name__ == "__main__":
    main()
