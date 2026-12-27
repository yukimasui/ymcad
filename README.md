# ymcad

**AutoCAD ライクな操作性を持つ 2D 専用 CAD。Rust + egui 製、Ubuntu ネイティブ。**

[![CI](https://github.com/yukimasui/ymcad/actions/workflows/ci.yml/badge.svg)](https://github.com/yukimasui/ymcad/actions/workflows/ci.yml)
![Rust](https://img.shields.io/badge/Rust-1.95-000000?logo=rust&logoColor=white)
![License](https://img.shields.io/badge/License-MIT-blue)

![ymcad の画面。暗いキャンバスに線分・円・矩形・三角形を作図し、下部にステータスバーとコマンドラインが並ぶ](docs/images/screenshot.png)

<sub>ステータスバーには倍率・要素数・レイヤ・選択数・OSNAP の状態と、直近の描画時間が常に出ています。</sub>

## なぜ作ったか

仕事では 2D CAD を日常的に使っています。ただ、**趣味で使うには市販ソフトは高すぎ、
そして高機能すぎました。** サブスクリプションの年額を払い続けても、自分が実際に触るのは
全機能のごく一部です。

一方で、既存の無償 CAD に乗り換えると今度は**操作の癖を覚え直すコスト**がかかります。
`L` + `Enter` で線を引き、`@100<45` で相対極座標を打ち、右→左ドラッグで交差選択する ——
体に入った操作をそのまま使いたい。

そこで、**AI エージェントによる開発で、自分に必要な機能だけをコンパクトに作る**ことにしました。
機能の取捨選択を自分で握れるなら、「高すぎる」も「高機能すぎる」も同時に解けます。

この方針は README の飾りではなく、実装の隅々まで効いています。たとえば
AutoCAD のダイナミックブロックの「アクション」は GUI 上でパラメータと動きを紐付ける仕組みですが、
ymcad ではこれを**テキストの式**に置き換えました（[ADR-0031](docs/DECISIONS.md)）。
自分ひとりが使うツールなら、GUI でプログラミングさせるより式を書かせたほうが速いからです。

## 何ができるか

| | |
|---|---|
| **作図** | LINE / CIRCLE（3 点・接する円も）/ ARC（中心・両端・直前の線の続きから）/ RECTANGLE（幅と高さ・中心から・傾けて・角丸）/ POLYGON（正多角形）/ POLYLINE（線分と円弧）/ XLINE（無限作図線）/ TEXT（文字。日本語・複数行。その場で打ち、ダブルクリックで直す）/ DIM（寸法。図形か 2 点をクリックするだけで、長さ・直径・半径・角度を見分ける）/ HATCH（囲まれた所をクリックするだけで塗る。模様は絵で選ぶ） |
| **編集** | ERASE / MOVE / COPY / STRETCH / ROTATE / SCALE / MIRROR / TRIM / EXTEND / FILLET / CHAMFER / OFFSET / JOIN（端のつながる線を 1 本に）/ BREAK（2 点の間を消す）/ LENGTHEN（長さを変える）/ ARRAY（縦横・円形に等間隔で並べる）/ ALIGN（相手の位置と向きに合わせる）/ MATCHPROP（見た目を写す）。`Ctrl+C` / `Ctrl+X` / `Ctrl+V` で別の図面・別のウィンドウへも写せる |
| **計測** | DIST（2 点の長さ・横と縦の差・角度と、続けて指した合計）/ AREA（囲まれた所や図形の面積と周の長さ。合計と引き算も）/ LIST（選んだ図形の値の一覧）/ ID（点の座標） |
| **選択** | クリック / 窓選択（左→右）/ 交差選択（右→左）/ GROUP |
| **基本の操作** | `Ctrl+Z` / `Ctrl+Y`（256 段。コマンドの途中では 1 手ずつ戻る）、`Delete`、右クリックで確定（何もしていないときはメニュー）。コマンドの途中の選択肢は、画面下のボタンか `Shift` + 右クリックで選べる |
| **スナップ** | 端点・中点・中心・図心・四半円点・交点・挿入点・垂線・接点・最近点（近い点に吸い付き、暴れない）。種類ごとの ON/OFF、次の 1 点だけの指定、2 点の中点 |
| **作図補助** | 直交モード（`F8`）・極トラッキング（`F10`、15° 刻み・補助線と角度表示）。独立したスイッチで、両方オンなら直交が優先。点の指定中は `Shift` を押している間だけ直交を一時的に反転。グリッドへの吸い付き（`F9`、見えている目に合わせる）と表示の切り替え（`F7`） |
| **レイヤ** | 色・表示/非表示・ロック・線種をパネルで管理。名前を探さずに、図形を指して「このレイヤだけ表示」「隠す」「ロック」「現在レイヤにする」もできる |
| **コンポーネント** | 定義 + 配置。型付きパラメータと式で駆動。インプレース編集 |
| **入出力** | `.ymc`（ネイティブ・無損失）/ `.dxf`（R12・交換用）。保存していない変更も自動保存し、急に終わっても次の起動で開き直せる |
| **印刷** | `Ctrl+P` で紙の見本を見ながら、尺度・用紙を決めて PDF かプリンタへ。`EXPORT` で SVG・PNG にも |
| **リボン** | 画面上端のタブつきアイコンバー（ホーム / コンポーネント / 表示・ファイル）と、どのタブでも押せる UNDO / REDO / SAVE。似たコマンドと、円・円弧の描き方の種類は、ボタンの ▾（右クリックでも）のメニューに入っている。押すとコマンド名を打ったのと同じく始まる。アイコンは差し替えられる SVG |
| **一覧** | `F1` でコマンドとキーの一覧。「丸」のような言葉で探して、そのまま始められる |
| **その他** | コマンドライン UI、カーソル横の動的入力（`F12` で切替）と候補のコマンドの説明（ステータスバーの `HINT` で切替）、寸法入力（長さ・角度の欄と `Tab` での固定）、直接距離入力、座標直接入力、自動段階グリッド |

操作の詳細（コマンド一覧・キーバインド・各コマンドの振る舞い）は
**[操作マニュアル](docs/MANUAL.md)** にまとめてあります。

### 市販ソフトと違えた点

- **TRIM / EXTEND で切断エッジを選ばない。** 図面上の他の図形が自動的に境界になるので、
  いきなりクリックから始められます。何本もなぞってまとめて切ることもできます
- **コンポーネント化しても図形が消えない。** AutoCAD の `BLOCK` は選択を消しますが、
  ymcad は選択をその場で配置に置き換えます（Figma と同じ挙動）
- **パラメータは式で駆動する。** `if 両開き then 幅 / 2 else 幅` のように書けて、
  **識別子に日本語が使えます**（`幅`、`扉の向き`）
- **日常操作は打たない。** 値の変更・配置・リセットはすべてパネルのマウス操作で、
  文字を打つのは名前を付けるときだけです。日本語入力を挟むと手が止まるためです

## 設計で守っていること

AI エージェントに実装を任せる以上、**「壊れてはいけないもの」を文章の規約ではなく
機械検査で守る**必要がありました。CI で毎回検査している不変条件がこれです。

| 検査項目 | 内容 |
|---|---|
| 依存方向 | コアの依存パッケージが 0 であること。MCP サーバーが GUI とアプリに依存しないこと |
| 精度 | コアと MCP サーバーに `f32` が一切出てこないこと（`f64` 一貫） |
| 縮小変換の局所化 | `as f32` が `viewport.rs`（描画直前の 1 箇所）の外に出ないこと |
| トレランス | `1e-9` 等の直書きが `geom/tolerance.rs` の外に無いこと（テストコードも対象） |

このほか、設計の骨格として次を型で強制しています。

- **エンティティを変更できるのは `Command` だけ。** `EditCtx` を唯一の経路とし、
  `pub(crate)` + private ZST の封印 + `&mut EditCtx`（`&mut Document` ではない）の
  3 層で、Undo 履歴を経由しない変更をコンパイルエラーにしています
- **エンティティストアは世代つきアリーナ。** `Vec` の添字を ID にしないので、
  削除済み ID の使い回しによる誤参照が起きません
- **派生データ（ラバーバンド・空間インデックス・描画キャッシュ）は `Document` に入れない。**
  UI 側に持ち、`Document::revision()` をキーに再構築します

### ラウンドトリップテストの盲点を埋める

ファイル入出力のテストは「自分で書いて自分で読む」ため、**書き手と読み手が同じ誤解を
していれば往復が成立してしまい、書き出しのバグを見逃します。**

そこで `tools/` に **Rust とは独立した Python 実装の検証スクリプト**を置き、CI で走らせています。
バイナリ形式の `.ymc` はエディタで開いても構造が見えないぶん、この盲点がテキスト形式より
深いためです。いちばん効いた検査は「**パースが末尾でぴったり尽きること**」でした。

```bash
cargo run -p cad-core --example write_sample -- /tmp/sample.ymc
python3 tools/validate_ymc.py /tmp/sample.ymc --verbose
```

## 規模

| | |
|---|---|
| Rust コード | 約 38,000 行（コア 24,800 / UI 13,300） |
| テスト | **1,029 件**（`cargo test --workspace`、全通過） |
| 設計判断の記録 | ADR **33 件**（[`docs/DECISIONS.md`](docs/DECISIONS.md)） |
| コアの依存パッケージ | **0**（将来 wasm ビューアを載せる余地を残すため） |

## 入れ方

x86_64 の Linux 向けです。どの方法でも、アプリの一覧に ymcad が出て、`.ymc` をダブルクリックで
開けるようになります。`.dxf` は「別のアプリで開く」の候補に加わるだけで、既定のアプリは変えません
（ほかに開けるアプリが無い環境では、ymcad が選ばれます）。`install.sh --prefix` で自分のホーム以外へ
入れた場合は、ほかの利用者の既定を変えないように、`.dxf` の候補には登録しません。配るパッケージには、使っている部品の
ライセンス表示 `THIRD-PARTY-LICENSES.txt` が入っています。

`tar.gz` と `.deb` は、版のタグを打つと [Releases](https://github.com/yukimasui/ymcad/releases) に
付きます。まだ版が無いときは「自分で作る」で入れてください。

### `.deb`（Ubuntu / Debian）

```bash
sudo apt install ./ymcad_0.1.0_amd64.deb   # 版の数字はダウンロードしたものに合わせる
```

外すときは `sudo apt remove ymcad` です。

### `tar.gz`（管理者の権限なしで、自分のホームへ）

```bash
tar -xzf ymcad-0.1.0-x86_64-linux.tar.gz
cd ymcad-0.1.0-x86_64-linux
./install.sh              # ~/.local へ入れる。--prefix <場所> で変えられる
```

`sudo` は要りません。外すときは、同じフォルダーで次を流します（入れたものだけを消します。
図面と設定は残ります。別の場所へ入れた場合は `--prefix` も同じものを付けます）。

```bash
./install.sh --uninstall
```

### 自分で作る

Rust（1.95 以上。[rustup](https://rustup.rs/)）と、次のパッケージが要ります。

```bash
# Ubuntu / Debian
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev
# Fedora
sudo dnf install gcc pkgconf-pkg-config libxkbcommon-devel wayland-devel
# Arch
sudo pacman -S base-devel libxkbcommon wayland
```

```bash
git clone https://github.com/yukimasui/ymcad.git
cd ymcad
cargo build --release
packaging/linux/install.sh
```

配るための `tar.gz` と `.deb` は `packaging/linux/build-tarball.sh` で `dist/` にできます
（[`packaging/linux/README.md`](packaging/linux/README.md)）。
Fedora と Arch の手順は実機で確かめていません。

### 日本語のフォントとファイルダイアログ

日本語のフォントが 1 つも無いと文字が □ になり、起動時にコマンドラインへ英語で案内が出ます。

```bash
sudo apt install fonts-noto-cjk                # Ubuntu / Debian
sudo dnf install google-noto-sans-cjk-fonts    # Fedora
sudo pacman -S noto-fonts-cjk                  # Arch
```

Noto Sans CJK のよくある置き場所を調べ、無ければ `~/.local/share/fonts` や `/usr/share/fonts`
などから日本語の書体を名前で探し、それも無ければ fontconfig（`fc-match`）に聞きます。

ファイルを開く・保存するダイアログは xdg-desktop-portal（GNOME・KDE などのデスクトップには
入っています）を使い、無ければ zenity を使います。**WSL** やデスクトップ環境の無い構成では
どちらも無いことが多いので、zenity を入れてください（無いと、ダイアログを出せなかったことと
対処がコマンドラインに出ます）。

```bash
sudo apt install zenity   # WSL など、xdg-desktop-portal の無い環境のファイルダイアログ用
```

## ビルドと実行

```bash
cargo build --release
cargo run --release
```

できる実行ファイルは `target/release/ymcad` です。`ymcad 図面.ymc`（`.dxf` も可）で図面を開いて起動し、
`ymcad --help` で使い方が出ます。

Wayland で直接動かしていると、ファイルをウィンドウへ落として開くことはできません
（[操作マニュアル](docs/MANUAL.md#起動と図面の開き方)）。

Wayland で不調な場合は X11 (XWayland) へフォールバックできます。

```bash
WAYLAND_DISPLAY= cargo run --release
```

> `WINIT_UNIX_BACKEND` は winit 0.30 で廃止されています。winit は `WAYLAND_DISPLAY` が
> 空なら `DISPLAY` を見て X11 を選ぶため、上記のように環境変数を空にして起動します。

## ドキュメント

| | |
|---|---|
| [`docs/MANUAL.md`](docs/MANUAL.md) | 操作マニュアル（コマンド一覧・キーバインド・ファイル形式） |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | アーキテクチャと死守する設計原則 |
| [`docs/DECISIONS.md`](docs/DECISIONS.md) | ADR。**採らなかった選択肢とその理由**を必ず残しています |
| [`docs/MCP.md`](docs/MCP.md) | MCP サーバー `ymcad-mcp`（Claude Code への登録・道具の一覧・安全策） |
| [`docs/PROGRESS.md`](docs/PROGRESS.md) | 現在地・積み残し・既知の落とし穴 |
| [`docs/ROADMAP.md`](docs/ROADMAP.md) | 非スコープの整理（3D / 幾何拘束ソルバ / DWG など） |

## 構成

```
crates/
├── cad-core/   ジオメトリ・エンティティ・コマンド・ファイル入出力（UI 非依存・依存パッケージ 0）
├── cad-app/    egui アプリケーション（入力処理・描画。リボンのアイコン SVG は assets/icons/）
└── cad-mcp/    MCP サーバー ymcad-mcp（LLM が図面ファイルを開いて調べ、保存する。docs/MCP.md）
tools/          書き出したファイルや MCP サーバーを Rust とは別実装で検証する Python スクリプト、
                内蔵の線フォントを作るスクリプト（strokefont/）
docs/           マニュアル・アーキテクチャ・ADR・進捗
```

## 開発

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

これらに加えて、上で述べた別実装での書き出し検証と、アーキテクチャ不変条件の
機械検査が CI で自動的に走ります。

## ライセンス

MIT。内蔵の線フォント（`crates/cad-core/assets/strokefont/`）だけは、元にした Noto Sans CJK と同じ
SIL Open Font License 1.1 です。
