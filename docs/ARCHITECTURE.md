# アーキテクチャ

## クレート構成

```
ymcad/
├── crates/
│   ├── cad-core/   ジオメトリ・エンティティ・コマンド・ファイル入出力（UI 非依存、f64 のみ、依存パッケージ 0）
│   ├── cad-app/    egui アプリケーション（入力処理・描画）
│   └── cad-mcp/    MCP サーバー ymcad-mcp（標準入出力の JSON-RPC。LLM が図面ファイルを読み書きする）
└── spikes/
    └── ime-check/  Phase 0 の IME 検証用。ワークスペース外
```

依存の向きは **`cad-app` → `cad-core`** と **`cad-mcp` → `cad-core`** のみ。逆流は CI で検査している
（`cad-core` の依存は `cad-core` だけ、`cad-mcp` は `cad-app` と GUI のクレートに依存しない）。
`cad-mcp` を `cad-app` から独立させているのは、段階 2（起動中のアプリとつなぐ）で
`cad-app` → `cad-mcp` の向きに道具の実装を使い回すため（ADR-0046、`docs/MCP.md`）。

### なぜ 2 クレートに分けるか

`cad-core` を UI 非依存に保つことで、将来 wasm ビューアや CLI コンバータを
追加するときに図面モデルをそのまま再利用できる。本プロトタイプでは wasm ビルドは
非スコープだが、後から分離するのは高くつくので最初から分けている。

## `cad-core`

```
src/
├── lib.rs
├── error.rs          CadError
├── geom/
│   ├── tolerance.rs  EPS_LEN / EPS_ANGLE / EPS_REL と比較関数
│   ├── point.rs      Point2, Vec2
│   ├── line.rs       Line
│   ├── arc.rs        Arc, Circle
│   ├── xline.rs      Xline（両側に無限の作図線）
│   ├── polyline.rs   Polyline, PolyVertex（頂点とふくらみ）
│   ├── segment.rs    Segment, ArcSegment — ポリラインの 1 区間（直線か円弧。ADR-0056）
│   ├── aabb.rs       Aabb
│   ├── intersect.rs  交点計算
│   ├── corner.rs     角の処理（FILLET / CHAMFER）。図形への当てはめは corner/shape.rs（ADR-0081）
│   └── offset.rs     平行にずらした形（OFFSET）。ポリラインは offset/outline.rs（ADR-0061）
├── entity/
│   ├── id.rs         EntityId { index, generation }
│   ├── kind.rs       Geometry, Entity
│   └── store.rs      世代つきアリーナ
├── component/        コンポーネントの定義・配置・パラメータ（ADR-0028〜0031）
│   └── shown.rs      見えている中身と、その色・線種。描く・選ぶ・スナップ・全体表示・MCP の絵が通る（ADR-0077）
├── layer.rs          LayerId, Layer, LayerTable, AciColor, ColorSpec
├── settings.rs       DrawingSettings — 図面に 1 組の設定（これから置く寸法の見た目。ADR-0069）
├── integrity.rs      図面が成り立つ条件。図面に入れるときと、ファイルに書く前に見る（ADR-0067）
├── command/
│   ├── edit_ctx.rs   EditCtx — 変更できる唯一の経路
│   ├── edit_ctx/created.rs  Created — 作った物の ID の控え。新しく作るときは必ず通す（ADR-0051）
│   ├── mod.rs        trait Command, MacroCommand
│   ├── stack.rs      UndoStack
│   ├── basic.rs      AddEntities, DeleteEntities
│   ├── follow.rs     FollowDimensions — 動かした図形を測っている寸法も一緒に動かす（ADR-0069）
│   └── replace_geometry.rs  ReplaceGeometries — 既存の図形の形を ID を保って置き換える（ADR-0040）
├── native/           `.ymc` の読み書き（下の「ファイル形式」）
├── dxf/              DXF R12 の読み書き（交換用。ADR-0014 / ADR-0021 / ADR-0050 / ADR-0076）
├── text/
│   ├── font.rs       内蔵の線フォント（文字 → 折れ線）。データは assets/strokefont/
│   ├── layout.rs     組版（行の分け方・禁則・各行の場所）
│   └── shape.rs      図形としての文字（`Text`。線・枠・距離・変形）
├── geom/fill.rs      塗る所を台形に割る（偶奇）。画面・MCP・DXF・面積が使う（ADR-0062）
├── geom/hatch.rs     塗り（`Hatch`）と、模様の線を作る計算（ADR-0062）
├── dimension/        寸法（ADR-0068）。線も矢印も数字も `parts.rs` の `Dimension::parts` だけが作る
└── document.rs       Document
```

### ポリラインの区間

`Polyline` の頂点は `PolyVertex { point, bulge }` で、`bulge` が次の頂点までの円弧を表す（0 なら直線）。
**頂点だけを見て直線でつながない。** 形を扱うときは `Polyline::segments` が返す `Segment::{Line, Arc}` を
両方とも書く。折れ線でよい所は `Polyline::tessellate`、頂点だけが要る所は `Polyline::points` を使う。
円弧の区間（`ArcSegment`）は中心と半径を持たない（平らな弧で桁落ちするため。理由は
[ADR-0056](DECISIONS.md#adr-0056-ポリラインの円弧の区間は頂点ごとのふくらみで持ち中心と半径を経由せずに計算する)）。

### ファイル形式

保存形式は `.ymc`（自前バイナリ・無損失。[ADR-0026](DECISIONS.md#adr-0026-ネイティブ形式-ymc-を導入しdxf-を交換専用に降格する)）。
並びの詳細は `native/mod.rs` のモジュールドキュメント、Rust とは別実装の検査は `tools/validate_ymc.py`。
新しい版は前の版をすべて読める。逆に、知らない版は読まずに断る。

| 版 | 足したもの |
|---|---|
| v1 | レイヤ・グループ・図形（線分・円・円弧・作図線・ポリライン） |
| v2 | コンポーネントの定義とインスタンス |
| v3 | 定義のパラメータと、式の束縛 |
| v4 | ポリラインの円弧の区間（図形の種類 6。直線だけのポリラインは今までの種類 4 のまま。ADR-0056） |
| v5 | 文字（図形の種類 7 と、束縛の項目 21〜24。ADR-0074） |
| v6 | 寸法（図形の種類 8。ADR-0068）と、図面の設定（現在レイヤ。ADR-0082 / これから置く寸法の見た目。ADR-0069） |
| v7 | 塗り（図形の種類 9。ADR-0062） |
| v8 | 寸法の見た目に、文字の位置（線の上・線の間・線の間に水平。前の版は線の上。ADR-0090） |

## `cad-app`

```
src/
├── main.rs, cli.rs      起動と引数（`ymcad [ファイル]`）
├── app.rs               CadApp（eframe::App の実装）。1 フレームの流れと、下のものをつなぐ所
│
│   入力と操作
├── input.rs, shortcuts.rs   マウス・キーの解釈と、ショートカットの表
├── cmdline/             コマンドラインとカーソル横の入力（座標・寸法・候補・ヒント）
├── session.rs, session/ コマンドライン・ツール・選択をつなぐ状態機械。途中で 1 手戻る（`steps.rs`）、次の 1 点の決め方（`aim.rs`）
├── tools/               1 コマンド 1 つの状態機械（`Tool`）。図面を変えるのは `cad-core` の `Command` だけ
├── selection.rs, hover.rs, snap.rs, snap_list.rs, grips.rs, drafting.rs   選択・強調・スナップ・グリップ・直交と極
├── editing.rs, editing/ コンポーネントの編集。図面をファイルへ書くものは `ToSave` を通す（ADR-0067）
├── unseen.rs            結果が見えないことの知らせの文（ADR-0077 の決定 5）
├── layer_status.rs, name_filter.rs   隠れているレイヤの枚数と戻すメニュー・名前の絞り込み（ADR-0071）
├── text_editor.rs, session/typing.rs   文字をその場で打つ入力欄と、確定・取り消し（ADR-0058）
├── ribbon/, context_menu.rs, *_panel.rs, properties*.rs   リボン・右クリックのメニュー・右のパネル
│
│   描画
├── viewport.rs          モデル空間 ↔ スクリーン空間の変換（`f32` になるのはここだけ）
├── render.rs, render/   図面の描画。曲線は `curve.rs` の `Trace` を通す（ADR-0056）。描く先は `ink.rs` の `Ink`、描いた結果の控えは `layer.rs`（ADR-0089）、図面を GPU に置くのは `gpu/`（ADR-0092）
├── resolved.rs          見えている中身（形・色・線種）と、図形の範囲のキャッシュ
├── nearby.rs            拾うのとスナップで使う空間インデックス
├── parallel.rs          図形ごとの計算の手分け
├── jp_font.rs           日本語フォントを探して読み込む
│
│   ファイル
├── file_ops.rs, file_ops/   新規・開く・保存と、未保存・上書きの確認（ADR-0075）
├── file_dialog.rs       OS のダイアログを別のスレッドで開く（ADR-0047）
├── baseline.rs          開いた・保存したときの控え（更新時刻と、元のファイルにだけあるもの）
├── confirm.rs, notice.rs    確認の窓と、済んだことの知らせ
├── probe.rs             つながらない場所で止まらないように、時間を決めてファイルを調べる
├── autosave/            自動保存と、落ちたあとの復帰（ADR-0063）
├── settings.rs, recent.rs, storage.rs   覚える設定・最近使ったファイルと、その置き場所（ADR-0057）
│
│   テスト
├── app/behavior_tests/  使う人の操作（クリック・キー）から見た動き
└── ui_snapshot/         画面を PNG に撮る（`--ignored` で流す）
```

---

## 死守する設計原則

以下は後から変更するとコストが激増するため、Phase 1 で組み込み済み。

### 1. 座標はすべて f64

図面座標・内部計算はすべて `f64`。`f32` になるのは
`viewport.rs` の `model_to_screen` / `model_to_screen_vec` / `model_len_to_px` で
egui へ渡す直前だけ。

`cad-core` に `f32` が無いこと、`cad-app` の `as f32` が `viewport.rs` に閉じていることを
CI で検査している。

### 2. トレランスは `geom/tolerance.rs` に一元管理

長さの比較は **絶対値の下限 + 相対誤差** のハイブリッド。

```text
|a - b| <= max(EPS_LEN, EPS_REL * max(|a|, |b|))
```

純粋な絶対値比較にしない理由は [ADR-0003](DECISIONS.md#adr-0003-トレランスは絶対値下限--相対誤差のハイブリッドにする) を参照。
`crates/` 配下（`cad-core` と `cad-app`、テスト含む）にトレランスを直書きしていないことを CI で検査している。

### 3. エンティティストアは世代つきアリーナ

`EntityId { index: u32, generation: u32 }`。`Vec` の添字を ID にしない。

`slotmap` ではなく自前実装にした理由と、スロットを再利用しない方針については
[ADR-0004](DECISIONS.md#adr-0004-エンティティストアは-slotmap-ではなく自前のアリーナにする) を参照。

### 4. エンティティを変更できるのは Command だけ

**これが本プロジェクトの中核不変条件**で、規約ではなく型で強制している。

```
Document::apply / undo / redo
        ↓  EditCtx を組み立てて渡す
Command::execute / undo
        ↓  EditCtx のメソッド経由
EntityStore / LayerTable の pub(crate) な変更系メソッド
```

強制のしかたは 3 層:

1. `EntityStore` / `LayerTable` の変更系メソッドはすべて `pub(crate)`。
   `cad-app` は **別クレート**なので、Rust のモジュール可視性により名前を呼ぶことすらできない。
   lint ではなくコンパイルエラーで、`unsafe` 以外に抜け道が無い。
2. `EditCtx` はフィールドが private、`new` が `pub(crate)`、さらに private な ZST
   `Seal` を持つため構造体リテラルでも作れない。
3. `Command` は `&mut Document` ではなく `&mut EditCtx` を受け取る。
   コマンドから `Document::apply` を再帰的に呼べないので、Undo エントリの入れ子や
   再入が原理的に起こらない。複合操作は `MacroCommand` で表現する。

`Document` には `entities_mut` も `DerefMut` も **意図的に生やしていない**。
1 つでも抜け道を作った時点で Undo の正しさが失われる。

同じ理由で、`EditCtx` にも「新しい ID で足す」メソッドは無い。作るコマンドは `Created` を通し、
やり直しでは初回と同じ ID に戻す。ID が変わると、それを指す後のコマンドがやり直せなくなる
（[ADR-0051](DECISIONS.md#adr-0051-作るコマンドは初回の-id-を覚えやり直しでは同じ-id-に戻す)）。

### 5. モデル空間 → スクリーン空間の変換は 1 箇所

`viewport.rs` の `Viewport` に集約し、順変換と逆変換を必ずペアで提供する。

アフィン行列ではなく **相似変換（モデル空間の中心 + 一様スケール）** で保持している。
理由は [ADR-0005](DECISIONS.md#adr-0005-ビューポート変換は相似変換で保持する) を参照。

---

## 派生キャッシュの扱い

`Document` は変更のたびに増える `revision: u64` を持つ。
Phase 4 で導入する空間インデックスや描画キャッシュは、**`Document` の中には置かず**
`cad-app` 側の派生キャッシュとして持ち、`revision` をキーに再構築する。

こうすることで:

- すべてのコマンドがインデックスの更新を意識しなくてよい（コマンドの実装量が半分になる）
- Undo / Redo でも `revision` が進むので、巻き戻しでキャッシュが自動的に無効化される

**`revision` は同じ図面の中でしか比べられない。** 読み込んだ図面の `revision` はコマンドの適用回数で
決まり中身によらないので、NEW / OPEN で図面を入れ替えると別の図面どうしで一致しうる。入れ替えのたびに
`CadApp::drop_derived_state`（`app.rs`）が派生データを捨てる（ADR-0011 の追記）。

別のスレッドで作るものも、図面の版番号と組にして持つ。作っている間に図面が変わったら、受け取らずに捨てる
（`enclosed.rs`）。それ以外の手分け（`parallel.rs`）は、終わるまで待つので図面は変わらない。`Document` は
スレッドに渡せない（Undo の履歴が `Sync` でない）ので、図形の並び・レイヤの表・定義の表を渡す。

## 描画バックエンド

画面の部品と、仮の形・印・強調は、egui の `Painter` で描く。egui の三角形を GPU に渡すのは `wgpu`（eframe の既定）。

図面の図形には、描き方が 2 つある。どちらも `render::draw_entities` から入り、同じ絵になる。

| | GPU に置く（ADR-0092） | 三角形を作って渡す（ADR-0089） |
|---|---|---|
| 使うとき | 本物の GPU があるとき | GPU が無い・用意に失敗した・GPU のメモリに載らないとき |
| 場所 | `render/gpu.rs`・`gpu/`（`points.rs` が図形を点の列に、`build.rs` が作り直しの段取り、`lines.wgsl` がシェーダ） | `render/ink.rs`・`layer.rs` |
| ズーム・パン | 変換の値だけを渡す。大きく動いたら、次の点を何コマかに分けて作る | 三角形を全部作り直す |
| 図面・選択が変わったとき | そのコマで点を作り直す | そのコマで三角形を作り直す |

- どちらで描くかは起動時に `main.rs` が決め、端末に 1 行出す。環境変数 `YMCAD_GPU` の `1` / `0` で選べる
- 2,000 個以上の MOVE・COPY の途中の形も、GPU に置いて描く（`render::draw_moving`）
- 図形の描き方を変えるときは、両方を直す。食い違いは `render/gpu/tests/compare.rs` が画素で比べて
  見つける（CI でも流れる）
- egui が 1 コマで渡す三角形は、GPU のバッファの上限までにする（`render/limit.rs`）
- MSAA・深度バッファなど、eframe 全体に効く描画の設定は使わない

描画バックエンドをさらに変える場合は、事前にユーザーの確認を取る。
