#!/usr/bin/env python3
"""DXF の文字を、別の実装（ezdxf）が読んだものと 1 つずつ突き合わせる（Issue #10、ADR-0080）。

文字の絵はフォントで変わるので、`compare.py` のように画素では比べられない。ブロックを展開した後の文字 1 つずつについて、
中身・位置・向き・高さを比べる。

- 中身は、空白と、分数の区切り（`/` `^` `#`）を除いて同じか
- 位置は、揃えの基準点が枠のどこに来るかで比べる（枠の幅はフォントで違うので）。ずれは、高さに対する割合
- 向きは、字の並ぶ直線の向き。裏返しの字は、ymcad では読める字で同じ場所に出すので、枠が同じ場所なら合っているとみなす
- 引き出し線の文字は、ezdxf では、元の CAD が組んだ 1 行ずつの文字になるので、ymcad の同じ文字の枠の中にあれば合っているとみなす
- 甘く見て合っているとみなしたもの（引き出し線、途中で高さや段落の揃えが変わるもの、180 度逆のもの）は、件数を分けて出す
- 文字コードを ezdxf が取り違えたときは、正しい文字コードで読み直した中身と比べる

使い方:

    python -I compare_text.py <dump_text のパス> <DXF のディレクトリ> <出力先の .json> [--jobs 3] [--only 名前の一部]
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import json
import math
import re
import resource
import subprocess
import sys
from pathlib import Path

# ezdxf で読むのと比べるのにかけてよい時間 [秒] と、メモリ [バイト]。
SECONDS = 90
MEMORY = 4 << 30
# ベースラインから下の、字の下端まで。高さに対する割合（ymcad の `DESCENDER` と同じ）。
DESCENDER = 0.3
# ベースラインの下に出る字。`MTEXT` の枠は、最後の行にこれがあるときだけ、下へ伸びる（ADR-0080）。
DESCENDING = set("gjpqyçQ@$|/,;()[]{}ДЦЩдруфцщ")
KINDS = ("TEXT", "MTEXT", "ATTRIB", "ATTDEF")
# 合っているとみなしたものの数え方。1 つ目が厳しく見たもので、残りは甘く見たもの。
OK = {
    "ok": "中身・位置・向き・高さが同じ",
    "turned": "180 度逆",
    "loose": "途中で高さや段落の揃えが変わる（位置は高さ 1 つ分まで、高さは見ない）",
    "leader": "引き出し線（ymcad の文字の枠の中にある）",
}
SPECIAL = str.maketrans({"Ø": "⌀", "/": None, "^": None, "#": None})


def normalized(content: str) -> str:
    return "".join(content.translate(SPECIAL).split()).replace("\u200b", "")


def readings(content: str, encoding: str) -> list[str]:
    """`content` と、ファイルの文字コードを取り違えていたとしたときの、正しい読み。"""
    found = [content]
    for right in () if content.isascii() else ("cp932", "utf-8"):
        try:
            found.append(content.encode(encoding, "surrogateescape").decode(right))
        except (UnicodeError, LookupError):
            pass
    return [normalized(c) for c in found]


def is_hidden(entity) -> bool:
    # ezdxf の知らない種類は、`invisible` を聞くだけで例外になる。
    return entity.dxf.is_supported("invisible") and bool(entity.dxf.get("invisible", 0))


def decomposed(entities, doc, broken, depth=0):
    """ブロックや寸法を展開した図形と、引き出し線の中のものか。展開できなかったものの種類は `broken` に足す。"""
    import ezdxf
    from ezdxf.disassemble import recursive_decompose

    for entity in entities:
        if is_hidden(entity):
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
                yield from decomposed([insert], doc, broken, depth + 1)
            continue
        is_leader = entity.dxftype() in ("MULTILEADER", "MLEADER")
        try:
            yield from ((part, is_leader) for part in recursive_decompose([entity]))
        except (ArithmeticError, TypeError, ValueError, RecursionError, ezdxf.DXFError):
            # つぶれた参照、置く場所の無い参照、互いに指し合うブロック。残りの図形は比べる。
            broken.append(entity.dxftype())


def lifts(path: str) -> tuple[float, float, float]:
    """`MTEXT` の「上」「中」「下」で、字の下に出る部分のどれだけを上げるか。書いたソフトで違う（ADR-0080）。"""
    with open(path, "rb") as file:
        code, comment = file.readline().strip(), file.readline().strip()
    if code == b"999" and comment.startswith(b"dxflib 2."):
        return 0.0, 0.0, 0.0
    return 0.0, 0.0 if code == b"999" and comment.startswith(b"dxfrw ") else 0.5, 1.0


def reference(entity, lift):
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
        at, fx = Vec3(dxf.insert), cell % 3 / 2
        # 段落の揃えは、折り返しの幅の中での揃え。揃えの基準点が、枠のほかの端へ移る。
        paragraph = re.search(r"\\p[^;]*q([lrc])", raw)
        if paragraph and dxf.get("width", 0):
            to = {"l": 0.0, "c": 0.5, "r": 1.0}[paragraph[1]]
            at, fx = at + along * ((to - fx) * dxf.width), to
        content = plain_mtext(raw).replace("%%%", "%")
        last = content.split("\n")[-1]
        return {
            "kind": kind,
            "content": content,
            "at": at,
            "along": along,
            "up": normal.cross(along),
            "height": dxf.get("char_height", 0) or 0,
            "fraction": (fx, 1 - cell // 3 / 2),
            "lift": DESCENDER * lift[cell // 3] * (not DESCENDING.isdisjoint(last)),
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
    is_fitted = h in (3, 5) and second is not None and not first.isclose(Vec3(second))
    if is_fitted:
        at, along = first, (Vec3(second) - first).normalize()
    along = Vec3(ocs.to_wcs(along))
    up = normal.cross(along)
    flags = dxf.get("text_generation_flag", 0)
    fx = {1: 0.5, 2: 1.0, 4: 0.5}.get(h, 0.0)
    if flags & 2 and not is_fitted:
        along = -along
    if flags & 4:
        up = -up
    if flags & 2 and is_fitted and flags & 4:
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


def is_reversed(ref, row) -> bool:
    """字の並ぶ向きが逆か（裏返しの字と、逆さに読んだ字）。"""
    return (row[2] - row[0]) * ref["along"].x + (row[3] - row[1]) * ref["along"].y < 0


def is_line_of(ref, row, encoding) -> bool:
    """`ref` が、文字 `row` の中の 1 行か（中身が含まれ、枠の中にあるか）。"""
    from ezdxf.math import Vec3

    if not any(text in normalized(row[8]) for text in readings(ref["content"], encoding)):
        return False
    left, right, top = (Vec3(row[i], row[i + 1]) for i in (0, 2, 4))
    at = Vec3(ref["at"].x, ref["at"].y) - left
    # 横は、元の CAD の字の幅が違うぶん（4 割まで）だけ、枠の外でもよい。
    return all(
        -slack - row[6] / 2 <= at.dot(side.normalize()) <= side.magnitude + slack + row[6] / 2
        for side, slack in ((right - left, 0.4 * (right - left).magnitude), (top - left, 0.0))
        if side.magnitude
    )


def read_reference(path: str):
    import ezdxf.recover

    try:
        doc, _ = ezdxf.recover.readfile(path, errors="surrogateescape")
    except Exception:
        # 先頭のごみなどで recover が読めないものは、比べない。
        return None
    found, failed, broken = [], 0, []
    lift = lifts(path)
    for space in (doc.modelspace(), doc.paperspace()):
        count = 0
        for entity, is_leader in decomposed(space, doc, broken):
            count += 1
            if entity.dxftype() not in KINDS or is_hidden(entity):
                continue
            try:
                ref = reference(entity, lift)
            except Exception:
                failed += 1
                continue
            if ref and normalized(ref["content"]):
                found.append(ref | {"is_leader": is_leader})
        if count:
            # 用紙の図形は、モデル空間が空のときだけ比べる。
            break
    return found, failed, broken, doc.encoding


def unescaped(content: str) -> str:
    return content.replace("\\\\", "\0").replace("\\n", "\n").replace("\0", "\\")


def compare(binary: str, path: str) -> dict:
    out = {"file": Path(path).name}
    try:
        run = subprocess.run([binary, path], capture_output=True, text=True, timeout=SECONDS, encoding="utf-8")
    except subprocess.TimeoutExpired:
        return {**out, "error": "ymcad の時間切れ"}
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
    refs, failed, broken, encoding = read
    out |= {"ymcad": len(rows), "ezdxf": len(refs), "failed": failed, "broken": broken, "bad": []}
    out |= dict.fromkeys(OK, 0)
    waiting = collections.defaultdict(list)
    for row in rows:
        waiting[normalized(row[8])].append(row)
    left = []
    for ref in refs:
        if ref["is_leader"]:
            left.append(ref)
            continue
        same = next(filter(None, map(waiting.get, readings(ref["content"], encoding))), None)
        if not same:
            left.append(ref)
            continue
        scores = [difference(ref, row) for row in same]
        best = min(range(len(same)), key=lambda i: scores[i][0])
        row, (shift, turn, ratio) = same.pop(best), scores[best]
        wrong = {"位置": shift > 0.2, "向き": turn > 0.01, "高さ": abs(ratio - 1) > 0.02}
        wrong = [name for name, is_wrong in wrong.items() if is_wrong]
        is_loose = bool(wrong) and ref["is_free"] and shift < 1 and "向き" not in wrong
        if wrong and not is_loose:
            detail = {"why": "・".join(wrong), "shift": round(shift, 3), "ratio": round(ratio, 3)}
            out["bad"].append({**detail, "kind": ref["kind"], "raw": ref["raw"][:80]})
        else:
            out["loose" if is_loose else "turned" if is_reversed(ref, row) else "ok"] += 1
    rest = [row for same in waiting.values() for row in same]
    used = set()
    for ref in left:
        holders = [i for i, row in enumerate(rest) if ref["is_leader"] and is_line_of(ref, row, encoding)]
        if holders:
            used.add(holders[0])
            out["leader"] += 1
            continue
        out["bad"].append({"why": "中身", "kind": ref["kind"], "raw": ref["raw"][:200], "plain": ref["content"][:200]})
    out["extra"] = [row[8][:80] for i, row in enumerate(rest) if i not in used]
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
    except subprocess.TimeoutExpired:
        # ymcad の時間切れは、`compare` が先に見つける。
        return {"file": Path(path).name, "skipped": "ezdxf の時間切れ"}
    except json.JSONDecodeError:
        last = run.stderr.decode("utf-8", "replace").strip().split("\n")[-1]
        return {"file": Path(path).name, "skipped": f"比べる道具が止まった: {last[:80]}"}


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
    args.out.write_text(json.dumps(results, ensure_ascii=False, indent=1), encoding="utf-8", errors="replace")

    compared = [r for r in results if r.get("ezdxf")]
    total = sum(r["ezdxf"] for r in compared)
    counts = {key: sum(r[key] for r in compared) for key in OK}
    ok = sum(counts.values())
    print(f"{len(results)} 本。文字のある {len(compared)} 本の {total} 個のうち、合うもの {ok}（{ok / max(total, 1):.1%}）")
    for key, name in OK.items():
        print(f"  {name}: {counts[key]}（{counts[key] / max(total, 1):.1%}）")
    failed = sum(r.get("failed", 0) for r in results)
    broken = collections.Counter(kind for r in results for kind in r.get("broken", []))
    print(f"ezdxf で読めず、比べていないもの: 文字 {failed} 個、展開できない図形 {sum(broken.values())} 個 {dict(broken)}")
    print(f"ymcad だけにある文字 {sum(len(r.get('extra', [])) for r in results)} 個")
    print(f"開く時間の合計 {sum(r.get('ms', 0) for r in results):.0f} ms")
    for key, name in (("error", "ymcad で開けない"), ("skipped", "比べていない")):
        print(f"{name}ファイル: {sum(key in r for r in results)} 本")
        for reason, count in collections.Counter(r[key] for r in results if key in r).most_common(10):
            print(f"  {count} 本: {reason!r}")
    why = collections.Counter((b["kind"], b["why"]) for r in results for b in r.get("bad", []))
    for (kind, reason), count in why.most_common():
        print(f"  {kind} の{reason}: {count}")


if __name__ == "__main__":
    main()
