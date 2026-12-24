#!/usr/bin/env python3
"""DXF の見本を、`files.tsv` の一覧のとおりに集める。

    python -I fetch.py <置き場所> [--jobs 6]

出力は `<置き場所>/<出どころ>/<名前>.dxf` と、`compare.py` が読む `<置き場所>/manifest.json`。
もう置いてあるものは取り直さない。失敗したものがあれば、同じコマンドをもう 1 度流す。

一覧の 1 行は `分類<TAB>sha256<TAB>URL`。足すときは sha256 を `-` にして流すと、書くべき値を表示する。
URL はコミットを固定したものにする（中身が変わらないように）。

取ってくるものは信用しないデータとして扱う: 空のディレクトリ（か、前に自分が集めた所）にだけ置く・
開かない・大きさと時間に上限を付ける・sha256 が一覧と違えば置かない。
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import http.client
import json
import re
import time
import urllib.parse
import urllib.request
from pathlib import Path

FILES = Path(__file__).resolve().parent / "files.tsv"
MANIFEST = "manifest.json"

MAX_BYTES = 80 * 1024 * 1024
MAX_SECONDS = 180


def place(url: str) -> str:
    """URL から、置き場所の中の相対パスを決める。リポジトリの中の階層は、1 つのファイル名にまとめる。"""
    host, _, rest = urllib.parse.unquote(url).removeprefix("https://").partition("/")
    if host == "gitlab.com":
        repo, _, rest = rest.partition("/-/raw/")
        path = rest.split("/", 1)[1]
    else:
        owner, name, _commit, path = rest.split("/", 3)
        repo = f"{owner}/{name}"
    folder, name = (re.sub(r"[^0-9A-Za-z._+-]+", "_", s) for s in (repo.replace("/", "_"), path.replace("/", "__")))
    return f"{folder}/{name[:-4][-110:].lstrip('._')}.dxf"


def download(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"User-Agent": "dxf-corpus-fetch"})
    deadline = time.monotonic() + MAX_SECONDS
    data = bytearray()
    with urllib.request.urlopen(request, timeout=60) as reply:
        while chunk := reply.read(1 << 16):
            data += chunk
            if len(data) > MAX_BYTES:
                raise ValueError("大きすぎる")
            if time.monotonic() > deadline:
                raise ValueError("時間がかかりすぎる")
    return bytes(data)


def fetch(root: Path, row: dict) -> str:
    """1 本を置く。返すのは、伝えることがあればその文。"""
    path = root / row["file"]
    if path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == row["sha256"]:
        return ""
    data = download(row["url"])
    digest = hashlib.sha256(data).hexdigest()
    if row["sha256"] not in (digest, "-"):
        raise ValueError(f"一覧の sha256 と違う（{digest}）")
    path.parent.mkdir(exist_ok=True)
    path.write_bytes(data)
    return "" if row["sha256"] == digest else f"sha256 は {digest}"


def main() -> int:
    ap = argparse.ArgumentParser(description="DXF の見本を files.tsv の一覧のとおりに集める")
    ap.add_argument("root", type=Path, help="置き場所（空か、前に集めた所）")
    ap.add_argument("--jobs", type=int, default=6, help="同時に取る数")
    opts = ap.parse_args()
    opts.root.mkdir(parents=True, exist_ok=True)
    if any(opts.root.iterdir()) and not (opts.root / MANIFEST).is_file():
        ap.error(f"{opts.root} は空ではありません")

    lines = [s.split("\t") for s in FILES.read_text(encoding="utf-8").splitlines() if not s.startswith("#")]
    rows = [{"file": place(url), "class": cls, "sha256": digest, "url": url} for cls, digest, url in lines]
    (opts.root / MANIFEST).write_text(json.dumps(rows, ensure_ascii=False, indent=1), encoding="utf-8")
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(opts.jobs) as pool:
        jobs = {pool.submit(fetch, opts.root, row): row for row in rows}
        for job in concurrent.futures.as_completed(jobs):
            try:
                note = job.result()
            except (OSError, ValueError, http.client.HTTPException) as e:
                failed += 1
                note = f"取れない: {e}"
            if note:
                print(f"{jobs[job]['url']}: {note}", flush=True)
    print(f"{len(rows)} 本のうち {len(rows) - failed} 本がそろっています（{opts.root}）")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
