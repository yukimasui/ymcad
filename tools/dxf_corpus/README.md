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
  **再現率**は、ymcad に無い種類の図形（画像・マルチラインなど）を読まないだけでも下がる
- ymcad は塗りつぶしを 50%、線にすると潰れる細かい模様を 25〜50% の濃さで描く。もとの色が淡い模様は、描いていても
  「欠け」に数えることがある（`bjnortier_dxf/…/testHatch.dxf`）
- 文字は、フォントが違うと画素が合わない。**対応**には数えず、文字のあるあたりの線は**余計**にも数えない。次の道具で比べる
- 途中では `--only <名前の一部>` で絞る

## 文字の比較（`compare_text.py`）

ブロック・寸法・引き出し線を展開した後の文字を 1 つずつ、ezdxf が読んだものと突き合わせる。中身が同じで、基準点のずれが
高さの 2 割以内、向きと高さも同じものを「合う」と数える。甘く見て合うとしたもの（180 度逆・途中で高さや揃えが変わるもの・
引き出し線）と、ezdxf が読めずに比べていないものは、件数を分けて出す。872 本で 3〜4 分。

文字の枠の下端（「下」と「中」の揃え）は、比べる相手の ezdxf の決め方でなく、AutoCAD の図面と LibreCAD の
絵の実測（ADR-0080 の決定 2）に合わせてある。書いたソフトで違い、ezdxf は、いつも「下」で字の下端、「中」でベースラインを使う。

```bash
cargo build --release -p cad-core --example dump_text
/tmp/dxf/venv/bin/python -I tools/dxf_corpus/compare_text.py target/release/examples/dump_text /tmp/dxf/files /tmp/dxf/text.json --jobs 4
```

合わなかったものの一覧と理由（中身・位置・向き・高さ）は、書き出した JSON にファイルごとに入る。残っているもののうち、
分かっているのは次のとおり。

- `^a` のような小文字の制御文字 … ezdxf は記号に直す。ymcad はそのまま出す（ADR-0080）
- `ACAD_PROXY_ENTITY` の中の文字 … ezdxf は、付いている絵を展開する。ymcad は読まない
- LibreCAD の書いた、回転が 6.283…（ラジアンの一周）の `MTEXT` … ezdxf は 6.283 度に傾ける
- 並べた参照（MINSERT）の、中央・右揃えの属性 … ezdxf は、揃えの基準点をずらし忘れて、全部を 1 つ目のマスの近くに置く
- `%%127`〜`%%129`（昔の CAD の °・±・⌀）… ezdxf はそのまま出す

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
- 絵の無い、2 点に沿った寸法（種類 1）… 水平の寸法として描き、値も変わる（`dimstyle/dimensions.dxf` の 14.1421 が 10 になる）
- 互いに参照し合うブロック … 参照の絵を作れない
