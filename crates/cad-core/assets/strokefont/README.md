# ymcad Stroke — 内蔵の線フォント

図面の文字を描くための、1 本線の字形です。`cad-core` に埋め込まれ、画面・PNG / SVG・PDF・DXF の
分解で同じ形を使います（読む側は `crates/cad-core/src/text/font.rs`）。

| ファイル | 中身 |
|---|---|
| `ymcad-stroke.bin` | 字形のデータ。**生成物なので手で直さない** |
| `jisx0208.txt` | JIS X 0208 の区点表（1 行 = 1 区）。抜けが無いことを確かめるテストだけが使う。これも生成物 |
| `OFL.txt` | ライセンスの全文（元のフォントに付いているものをそのまま） |
| `COPYRIGHT.txt` | 由来と、元のフォントの著作権表示 |

## 由来とライセンス

**Noto Sans CJK JP**（可変フォント版、Version 2.004、いちばん細い Thin）の輪郭から、中心線を抜き出して
作りました。元のフォントと同じ **SIL Open Font License 1.1** で配布します（ymcad 本体の MIT ではありません）。

- 元のフォント: <https://github.com/notofonts/noto-cjk>（コミット `f8d157532fbfaeda587e826d4cd5b21a49186f7c`、
  `Sans/Variable/OTF/NotoSansCJKjp-VF.otf`）
- 名前は「ymcad Stroke」です。予約されている名前（Source）は使いません
- **実行ファイルを配るときは、`OFL.txt` と `COPYRIGHT.txt` も一緒に配ってください**（データが埋め込まれているため）。
  Linux の配布物には `packaging/linux/third-party-licenses.py` が自動で入れます（ファイルの名前で探すので、
  変えないこと）。プログラムからは `cad_core::text::font` の `LICENSE` と `COPYRIGHT` で読めます

### 変えたこと

- 太さのある輪郭を、太さの無い中心線（折れ線）に置き換えた
- 大文字の高さを 84 目盛とする整数の格子に載せた。横線・縦線はまっすぐにそろえた
- 欧文は、ベースライン・小文字の高さ・大文字の高さに、横線も丸もそろえた
  （元のフォントでは太さと丸みのぶんだけずれている）
- 塗りつぶしの字形（■ ● ▲ など）は輪郭と 1 目盛おきの横線に、小さな点は同心の輪にした
- 元のフォントに無い、図面で使う文字を足した（⌀ ⌴ ⌵ ↧ ℄ ⏤ ⏥ ⌭ ⌓ ⌖ ⌯ ⌰ ⌲ ⌳ ⫽ ≒、上付き・下付きの数字 ⁶ ₂ など）
- 元のフォントに無いヨーロッパの文字（č ł ş ą ğ ő など）を、元の字と記号を組み合わせて作った
- 字送りは元のフォント（Thin）のまま（目盛に丸めただけ）。漢字とかなは、どの太さの書体でも同じ字送りになる。
  欧文は太い書体ほど広い（数字は Regular で 6% 強）ので、太い書体に置き換えて描くときは、こちらの字送りで
  1 字ずつ置く

## 形式

リトルエンディアン。単位は「大文字の高さ = 84」、y は上向き、ベースラインが y = 0、字送りの左端が x = 0。

```text
magic        8 bytes  "YMSTROKE"
version      u16 = 1
cap_height   u16 = 84
glyph_count  u32
index        glyph_count 個 × { codepoint u32, offset u32 }   codepoint の昇順。offset は data の先頭から
data         字形: advance u8 | { point_count u8 (2 以上) | point_count 個 × (x i8, y i8) } の繰り返し | 0u8（終わり）
```

字形は索引と同じ順に、すき間なく並びます（ある字形の終わりが次の字形の始まりで、最後の字形の終わりが
ファイルの終わり）。

## 作り直しかた

`tools/strokefont/README.md` を見てください。同じ元フォントからは、いつも同じバイト列ができます。
