# DXF の見本と、読み込みの比較

他の CAD やライブラリが書いた DXF を ymcad が正しく読めるかを、別の実装（[ezdxf](https://github.com/mozman/ezdxf)）が
描いた絵と重ねて確かめる道具（Issue #132）。DXF の読み込みを変えたら、変える前と後で流して見比べる。

通信と時間がかかる（見本 872 本・136 MB、4 コアで 20 分くらい）ので、CI では動かさない。

## 使い方

```bash
uv venv /tmp/dxf/venv && VIRTUAL_ENV=/tmp/dxf/venv uv pip install ezdxf==1.4.5 pillow==13.0.0 numpy==2.5.5
/tmp/dxf/venv/bin/python -I tools/dxf_corpus/fetch.py /tmp/dxf/files
/tmp/dxf/venv/bin/python -I tools/dxf_corpus/compare.py target/release/ymcad-mcp /tmp/dxf/files /tmp/dxf/after --jobs 3
```

変える前の `ymcad-mcp` でも流しておき（`/tmp/dxf/before`）、2 つの結果を比べる。悪くなったものがあれば終了コードが 1 になる。

```bash
/tmp/dxf/venv/bin/python -I tools/dxf_corpus/diff_runs.py /tmp/dxf/before/summary.json /tmp/dxf/after/summary.json
```

- 全体の表は `<出力先>/summary.md`、1 本ずつの絵は `<出力先>/png/`（参照・ymcad・差・警告の 4 枚を並べたもの）
- 数値の意味は `compare.py` の冒頭にある。**対応**が低い・**余計**が多いものが、読んだうえでの間違い。
  **再現率**は、ymcad に無い種類の図形（文字・ハッチングなど）を読まないだけでも下がる。寸法・表・引き出し線の
  文字と、塗り（SOLID・矢印）の内側は、線だけ・輪郭だけを出しているので、**対応**には数えない（再現率は下がる）
- 途中では `--only <名前の一部>` で絞る

## 見本（`files.tsv`）

| 分類 | 本数 | 中身 |
|---|---|---|
| `practical` | 158 | 実務に近い図面（間取り・機械・配管・基板など） |
| `library` | 83 | 部品・図枠 |
| `fixture` | 552 | 機能ごとの試験用（ほかの DXF ライブラリの試験データ） |
| `robust` | 79 | わざと壊したもの・珍しい書き方 |

**DXF 本体はリポジトリに入れない**（それぞれの出どころのライセンスに従うもの）。入れるのは、コミットを固定した URL と
sha256 だけ。足すときは `分類<TAB>-<TAB>URL` の行を書いて `fetch.py` を流すと、書くべき sha256 が出る。

取ってきたものは**信用しないデータ**として扱う。空のディレクトリに置き、大きさと時間に上限を付け、python は必ず `-I` で動かし
（置き場所にある `json.py` などを読み込ませない）、`ymcad-mcp` は 1 本ごとに別のプロセスでメモリの上限を付けて動かす。

## 参照の側が間違っているもの

ezdxf 1.4.5 の描画も完全ではない。直せるもの（重みつきの SPLINE、凍結したレイヤの INSERT、図形のブロックが無い寸法など）は
`compare.py` で直しているが、次のものは ymcad の絵のほうが正しい。

- 小数点がカンマのファイル（`nothing-decimal-comma-separated`）… カンマの後ろを捨てる
- スプラインをあてはめたポリライン・平滑化したメッシュの制御点、ポリフェースの見えない辺 … 描いてしまう（ADR-0056 から、ymcad は外す）
- 寸法の中の、ブロックに従う色とレイヤ 0 の線 … 黒で描く（ymcad は、寸法の色か、寸法のレイヤの色。「色違い」が 2〜6 割になる）
- らせん（HELIX）… 描かない（ymcad の線は「余計」になる）
- 互いに参照し合うブロック … 参照の絵を作れない
