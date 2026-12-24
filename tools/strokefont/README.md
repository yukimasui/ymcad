# tools/strokefont — 線フォントを作る

Noto Sans CJK JP の輪郭から中心線を抜き出して、内蔵の線フォント
（`crates/cad-core/assets/strokefont/`）を作ります。字形の形式とライセンスはそちらの `README.md` に
書いてあります。普段は動かす必要はありません。字形を直すとき・文字を足すときだけ使います。

## 流し方

```bash
# 1. 元のフォント（約 30 MB。リポジトリには入れない）
mkdir -p /tmp/strokefont && cd /tmp/strokefont
curl -LO https://raw.githubusercontent.com/notofonts/noto-cjk/f8d157532fbfaeda587e826d4cd5b21a49186f7c/Sans/Variable/OTF/NotoSansCJKjp-VF.otf
echo "ab2728702f90d2ae900309f299dc3c2b075010888a1a8a67fbd5b4c6aff713a0  NotoSansCJKjp-VF.otf" | sha256sum -c

# 2. Python の包み（作ったときの版。pillow は check.py だけが使う）
python3 -m venv venv
venv/bin/pip install fonttools==4.69.1 numpy==2.5.5 scipy==1.18.1 pillow==13.0.0

# 3. 作る（リポジトリの直下で。4 コアで 10〜15 分）
/tmp/strokefont/venv/bin/python tools/strokefont/build.py --jobs 4 \
    /tmp/strokefont/NotoSansCJKjp-VF.otf crates/cad-core/assets/strokefont

# 4. 確かめる
/tmp/strokefont/venv/bin/python tools/strokefont/check.py --jobs 4 \
    /tmp/strokefont/NotoSansCJKjp-VF.otf crates/cad-core/assets/strokefont/ymcad-stroke.bin
cargo test -p cad-core font
```

何度流しても、`--jobs` を変えても、同じバイト列になります（包みの版は、作ったときと同じにしてください。
CPU の種類が違うと、計算の丸めの差で 1 目盛ずれる点が出ることはありえます。未確認）。

文字を足すときは、元のフォントにあるなら `build.py` の `RANGES` に、無いなら `extra.py`（記号）か
`accented.py`（ヨーロッパの文字）に書きます。

元のフォントのライセンスは SIL Open Font License 1.1
（同じコミットの `Sans/LICENSE`、sha256 `6a73f9541c2de74158c0e7cf6b0a58ef774f5a780bf191f2d7ec9cc53efe2bf2`）です。
作ったものも同じライセンスで配布します。

## 仕組み

| ファイル | すること |
|---|---|
| `build.py` | 入れる文字の範囲、並列の実行、書き出し |
| `centerline.py` | 輪郭 → 中心線。ひげ取り、分かれ目の作り直し、端の補正、線・点・塗りの見分け |
| `lattice.py` | 中心線 → 整数の格子の折れ線。横線・縦線と、欧文の高さをそろえる |
| `solid.py` | 点と塗りつぶしを、塗って見える線にする |
| `extra.py` | 元のフォントに無い、図面で使う文字（⌀ ⌴ ≒ ⁶ ₂ など） |
| `accented.py` | 元のフォントに無い、ヨーロッパの文字（č ł ş ą など） |
| `glyph.py` | `centerline.py`・`lattice.py`・`solid.py` をつないで、1 文字ぶんの線を作る |
| `check.py` | できあがった線を、FreeType が描いた元の字と画素で見比べる。作る側とは別の読み方をする |

### 可変フォント版を使う理由

静的な Thin（`NotoSansCJKjp-Thin.otf`）と形は同じですが（全字形の 1/7 で輪郭の範囲と字送りを突き合わせ、
差は 0.004 単位以下）、可変フォント版の輪郭は**画ごとに重なったまま**残っています（「木」なら 4 本）。
画ごとに中心線を求められるので、T 字や十字で線が引っ張られて曲がる問題が、漢字とかなではそもそも起きません。

### 中心線の求め方

輪郭を 4 単位おきの点にして、そのボロノイ図のうち字の中にある辺を中軸とします。辺ごとに、両側で触れている
輪郭の点が分かるので、「両側の縁が平行 = 線の途中」と「角や分かれ目の影響を受けている所」を区別できます。

- **ひげ**: 分かれ目からのはみ出しが線の太さの 0.45 倍より短い枝と、先へ行くほど一定の割合で細くなる枝を捨てます。
  先まで太さがほぼ変わらない枝は、短くても本物の線として残します（「a」の右下の足など）。
  濁点や点は別の輪郭なので、対象になりません
- **分かれ目**: 影響を受けている所を捨てて、残った線の向きと曲がりから引き直します。まっすぐ通り抜ける組を先に決め、
  残りはそこへ突き当てます
- **端**: 線の向きに、輪郭の縁まで伸ばします。別の画に食い込んでいる端は、相手の中心線の上に載せます
- **塗り**: 中に入るいちばん大きい円の半径が、線の太さの 1.35 倍を超えたら塗りつぶしとみなします。
  小さくて丸いもの（円の面積の 1.2 倍以内）は点、丸い頭と細いしっぽのあるもの（「、」「,」）は点 + 線にします

### 格子への載せ方

1 目盛は文字の高さの 1/84 なので、点を 1 つずつ丸めると横線が傾き、丸がでこぼこになります。先に横線・縦線・
曲線の出っ張りの座標を整数に決め、端と角を格子点に決め、その間をなめらかにずらしてから、曲線の近くの格子点だけを
通る折れ線を動的計画法で選びます。

点を増やすほど曲線に近づきますが、短い線分は、格子に載せると向きがばらつきます。そのまま細かくすると小さく
波打って見えるので、曲線からのずれと点の数のほかに、線分の向きのずれも損に数えます（`TILT_COST`）。

## 見た目の確かめ方

字形を変えたら、小さい字（大文字の高さ 9〜12 px）と大きい字（90 px）の両方で見てください。
`cad-core` のテストは、抜けている文字・傾いた横線・そろっていない欧文を、`check.py` は、抜けた線・余計な線・
字送りの違いを見つけますが、形のよしあしは分かりません。
