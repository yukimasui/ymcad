# Linux のパッケージ

| ファイル | 中身 |
|---|---|
| `install.sh` | 自分のホーム（`~/.local`）へ入れる / 外す。`--help` で使い方 |
| `build-tarball.sh` | `dist/` に `tar.gz` と `.deb` を作る |
| `ymcad.desktop` | アプリの一覧に出すための定義 |
| `ymcad-mime.xml` | `.ymc`（`application/x-ymcad`）の登録 |
| `ymcad.metainfo.xml` | ソフトウェアセンター向けの説明（AppStream） |
| `third-party-licenses.py` | 依存クレートと同梱フォントのライセンス表示を作る（`build-tarball.sh` が使う） |
| `icons/` | `ymcad.svg` と、そこから作った PNG |

配り方と ID の決め方は `docs/DECISIONS.md` の ADR-0065。ID はすべて `ymcad`
（`.desktop`・アイコン・Wayland の app_id・X11 の WM_CLASS）で、変えるときは `main.rs` の
`with_app_id` と一緒に変える。

## アイコンの PNG を作り直す

`icons/ymcad.svg` を直したら、次を流して PNG もコミットする（`librsvg2-bin` が要る）。
`png/ymcad-256.png` は実行ファイルにも埋め込まれる（ウィンドウのアイコン）。

```bash
for s in 16 32 48 64 128 256 512; do
  rsvg-convert -w $s -h $s packaging/linux/icons/ymcad.svg -o packaging/linux/icons/png/ymcad-$s.png
done
```

16px でもつぶれていないことを目で確かめる。

## 確かめ方

```bash
desktop-file-validate packaging/linux/ymcad.desktop
appstreamcli validate --no-net packaging/linux/ymcad.metainfo.xml
shellcheck packaging/linux/*.sh
# 本物の ~/.local に触れずに試す
packaging/linux/install.sh --prefix /tmp/ymcad-try --bin-dir target/debug
packaging/linux/install.sh --prefix /tmp/ymcad-try --uninstall
```

リリースは `v<版>`（`Cargo.toml` の版と同じ）のタグを打つと `.github/workflows/release.yml` が作る。
