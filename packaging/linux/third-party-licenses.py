#!/usr/bin/env python3
"""配るバイナリ（ymcad と ymcad-mcp）に入る依存の、ライセンス表示を 1 つのファイルにまとめる。

実行時の依存だけをたどる（dev・build の依存と proc-macro は入らない）。知らないライセンスや
コピーレフトのライセンスだけの依存があれば、何も書かずに失敗する。標準ライブラリだけで動く。
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOTS = ("cad-app", "cad-mcp")
TARGET = "x86_64-unknown-linux-gnu"

# 表示を添えれば、バイナリにして配れるライセンス。
ALLOWED = {
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "ISC",
    "MIT",
    "MIT-0",
    "OFL-1.1",
    "Ubuntu-font-1.0",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
}

# クレートに文のファイルが無いときに添える標準の文。Apache-2.0 は長いので、
# ほかのクレートが持っている文を使う。
STANDARD = {
    "MIT": """MIT License

Copyright (c) the authors listed above

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and
associated documentation files (the "Software"), to deal in the Software without restriction,
including without limitation the rights to use, copy, modify, merge, publish, distribute,
sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or
substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT
NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT
OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
""",
    "Zlib": """zlib License

Copyright (c) the authors listed above

This software is provided 'as-is', without any express or implied warranty. In no event will the
authors be held liable for any damages arising from the use of this software.

Permission is granted to anyone to use this software for any purpose, including commercial
applications, and to alter it and redistribute it freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not claim that you wrote the
   original software. If you use this software in a product, an acknowledgment in the product
   documentation would be appreciated but is not required.
2. Altered source versions must be plainly marked as such, and must not be misrepresented as being
   the original software.
3. This notice may not be removed or altered from any source distribution.
""",
    "ISC": """ISC License

Copyright (c) the authors listed above

Permission to use, copy, modify, and/or distribute this software for any purpose with or without
fee is hereby granted, provided that the above copyright notice and this permission notice appear
in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS
SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE
AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT,
NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE
OF THIS SOFTWARE.
""",
}


def choose(expression):
    """SPDX の式を読み、許したライセンスだけで満たせるなら選んだ ID の一覧、無理なら None。"""
    tokens = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))
    pos = 0

    def peek():
        return tokens[pos] if pos < len(tokens) else None

    def take():
        nonlocal pos
        pos += 1
        return tokens[pos - 1]

    def any_of():
        result = all_of()
        while peek() == "OR":
            take()
            other = all_of()
            result = result if result is not None else other
        return result

    def all_of():
        result = one()
        while peek() == "AND":
            take()
            other = one()
            result = None if result is None or other is None else result + other
        return result

    def one():
        token = take()
        if token == "(":
            result = any_of()
            if take() != ")":
                raise ValueError("括弧が閉じていない")
            return result
        if peek() == "WITH":
            take()
            token = f"{token} WITH {take()}"
        return [token] if token in ALLOWED else None

    try:
        result = any_of()
    except (IndexError, ValueError):
        return None
    return result if pos == len(tokens) else None


def shipped_packages(metadata):
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    members = set(metadata["workspace_members"])
    stack = [i for i in members if packages[i]["name"] in ROOTS]
    if len(stack) != len(ROOTS):
        sys.exit(f"ワークスペースに {', '.join(ROOTS)} がありません")
    seen = set()
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if all(k["kind"] is not None for k in dep["dep_kinds"]):
                continue
            targets = packages[dep["pkg"]]["targets"]
            if any("proc-macro" in t["kind"] for t in targets):
                continue
            stack.append(dep["pkg"])
    return sorted(
        (packages[i] for i in seen - members), key=lambda p: (p["name"], p["version"])
    )


def license_files(package):
    root = Path(package["manifest_path"]).parent
    found = []
    for path in sorted(root.iterdir()):
        if re.match(r"(?i)(licen[cs]e|copying|copyright|notice|unlicense)", path.name):
            found += sorted(path.rglob("*")) if path.is_dir() else [path]
    found += sorted(root.glob("fonts/*.txt"))
    if package.get("license_file"):
        found.append(root / package["license_file"])
    return [p for p in dict.fromkeys(found) if p.is_file() and p.suffix != ".rs"]


def asset_license_files(repo):
    """リポジトリに置いた素材（crates/*/assets/）のライセンス文。無ければ空。"""
    return sorted(
        path
        for path in repo.glob("crates/*/assets/**/*")
        if path.is_file() and re.match(r"(?i)(licen[cs]e|copying|copyright|notice|ofl|ufl)", path.name)
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()

    repo = Path(__file__).resolve().parents[2]
    manifest = repo / "Cargo.toml"
    metadata = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--locked",
             "--filter-platform", TARGET, "--manifest-path", str(manifest)],
            check=True,
            stdout=subprocess.PIPE,
        ).stdout
    )
    packages = shipped_packages(metadata)

    texts = []  # (見出し, 本文)
    numbers = {}  # 空白をならした本文 -> 番号

    def number(title, body):
        key = " ".join(body.split())
        if key not in numbers:
            texts.append((title, body.strip("\n")))
            numbers[key] = len(texts)
        return numbers[key]

    apache = None
    for package in packages:
        for path in license_files(package):
            body = path.read_text(encoding="utf-8", errors="replace")
            head = body[:400]
            if "Apache License" in head and "Version 2.0" in head and len(body) > 9000:
                apache = apache or body
    standard = dict(STANDARD)
    if apache:
        standard["Apache-2.0"] = apache
        standard["Apache-2.0 WITH LLVM-exception"] = apache

    entries = []
    problems = []
    without_text = []
    for package in packages:
        name = f"{package['name']} {package['version']}"
        expression = package.get("license")
        chosen = choose(expression) if expression else None
        if chosen is None:
            problems.append(f"{name}: {expression or package.get('license_file') or 'ライセンス不明'}")
            continue
        refs = [number(f"{package['name']} の {p.name}", p.read_text(encoding="utf-8", errors="replace"))
                for p in license_files(package)]
        note = ""
        if not refs:
            for lic in chosen:
                if lic in standard:
                    refs.append(number(f"{lic}（標準の文）", standard[lic]))
            if len(refs) < len(chosen):
                without_text.append(f"{name}: {expression}")
                note = "  ライセンス文: 文なし\n"
            else:
                note = "  （クレートに文のファイルが無いので標準の文を添える）\n"
        lines = [name, f"  ライセンス: {expression}"]
        source = package.get("repository") or f"https://crates.io/crates/{package['name']}"
        lines.append(f"  入手先: {source}")
        if package.get("authors"):
            lines.append(f"  作者: {', '.join(package['authors'])}")
        if refs:
            lines.append("  ライセンス文: " + ", ".join(f"[{n}]" for n in dict.fromkeys(refs)))
        entries.append("\n".join(lines) + "\n" + note)

    if problems:
        sys.exit("配れるか分からないライセンスの依存があります:\n  " + "\n  ".join(problems))
    for line in without_text:
        print(f"注意: ライセンス文が無い: {line}", file=sys.stderr)

    assets = []
    for path in asset_license_files(repo):
        name = path.relative_to(repo).as_posix()
        n = number(name, path.read_text(encoding="utf-8", errors="replace"))
        assets.append(f"{name}\n  ライセンス文: [{n}]\n")

    rule = "=" * 78
    out = [
        "ymcad と ymcad-mcp に含まれる、ほかの人が作った部品のライセンス表示",
        "（依存クレートと、画面の文字に使う同梱フォント。ymcad 自身は MIT: LICENSE）",
        "Rust の標準ライブラリの表示は、同じ場所の RUST-STANDARD-LIBRARY-LICENSES.html。",
        "",
        f"部品 {len(entries)} 件。[番号] は下の「ライセンス文」の番号。",
        "",
        *entries,
        *(["ymcad に取り込んだ素材（フォントから作ったデータなど）", "", *assets] if assets else []),
        rule,
        "ライセンス文",
        rule,
    ]
    for n, (title, body) in enumerate(texts, 1):
        out += ["", f"[{n}] {title}", "-" * 78, body]
    args.output.write_text("\n".join(out) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
