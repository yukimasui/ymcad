#!/usr/bin/env python3
"""`compare.py` の 2 回の結果を比べて、良くなった・悪くなったファイルを出す。

直す前と直した後で同じ DXF を流し、**悪くなったものが無いか**を見るために使う。

    python -I diff_runs.py <前の summary.json> <後の summary.json> [--step 1.0] [--limit 40]

- 開けた・開けなくなった
- 欠け（再現率）・読んだうえでの間違い（対応）・余計な線・色違いが `--step` ポイント以上動いたもの
悪くなったファイルが 1 本でもあれば終了コード 1。
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

# 名前・キー・大きいほど良いか
METRICS = [("再現率", "recall", True), ("対応", "recall_supported", True), ("余計", "extra", False), ("色違い", "color_mismatch", False)]


def load(path: Path) -> dict[str, dict]:
    return {r["file"]: r for r in json.loads(path.read_text(encoding="utf-8"))}


def changes(a: dict, b: dict, step: float) -> tuple[list[str], list[str]]:
    """1 ファイルの（良くなった点, 悪くなった点）。"""
    good: list[str] = []
    bad: list[str] = []
    if a["ymcad"]["ok"] != b["ymcad"]["ok"]:
        if b["ymcad"]["ok"]:
            good.append("開けるようになった")
        else:
            bad.append(f"開けなくなった: {str(b['ymcad'].get('error'))[:120]}")
        return good, bad
    for name, key, higher in METRICS:
        x, y = a.get(key), b.get(key)
        if x is None or y is None:
            continue
        d = (y - x) * 100 * (1 if higher else -1)
        if abs(d) >= step:
            (good if d > 0 else bad).append(f"{name} {x * 100:.1f}% → {y * 100:.1f}%")
    return good, bad


def main() -> int:
    ap = argparse.ArgumentParser(description="compare.py の 2 回の結果を比べる")
    ap.add_argument("before", type=Path)
    ap.add_argument("after", type=Path)
    ap.add_argument("--step", type=float, default=1.0, help="これ以上動いたら出す [ポイント]")
    ap.add_argument("--limit", type=int, default=40, help="それぞれ何本まで出すか")
    opts = ap.parse_args()
    before, after = load(opts.before), load(opts.after)
    both = sorted(before.keys() & after.keys())
    better, worse = [], []
    for f in both:
        good, bad = changes(before[f], after[f], opts.step)
        if good:
            better.append((f, good))
        if bad:
            worse.append((f, bad))
    opened = [sum(r[f]["ymcad"]["ok"] for f in both) for r in (before, after)]
    print(f"両方にあるファイル {len(both)} 本（前だけ {len(before) - len(both)}・後だけ {len(after) - len(both)}）。開けた {opened[0]} → {opened[1]}")
    for title, rows in (("悪くなった", worse), ("良くなった", better)):
        print(f"\n{title}: {len(rows)} 本")
        for f, why in rows[: opts.limit]:
            print(f"  {f}: {'、'.join(why)}")
        if len(rows) > opts.limit:
            print(f"  … ほか {len(rows) - opts.limit} 本")
    return 1 if worse else 0


if __name__ == "__main__":
    raise SystemExit(main())
