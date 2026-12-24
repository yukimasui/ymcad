#!/usr/bin/env bash
# dist/ に ymcad の tar.gz と .deb を作る（x86_64 の Linux）。
set -euo pipefail

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd -- "$here/../.." && pwd)
sizes=(16 32 48 64 128 256 512)

die() {
    echo "build-tarball.sh: $*" >&2
    exit 1
}

bin_dir=""
out=$repo/dist
while (($#)); do
    case $1 in
        --bin-dir)
            [[ -n ${2-} ]] || die "--bin-dir には場所が要ります"
            bin_dir=$2
            shift 2
            ;;
        --out)
            [[ -n ${2-} ]] || die "--out には場所が要ります"
            out=$2
            shift 2
            ;;
        -h | --help)
            echo "使い方: build-tarball.sh [--bin-dir <ビルド済みの場所>] [--out <出力先>]"
            exit 0
            ;;
        *) die "知らない引数です: $1" ;;
    esac
done

[[ $(uname -m) == x86_64 ]] || die "x86_64 だけに対応しています"
for tool in cargo dpkg-deb objdump python3 rustc tar; do
    command -v "$tool" >/dev/null || die "$tool がありません"
done

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$repo/Cargo.toml")
[[ -n $version ]] || die "Cargo.toml から版を読めません"

# 実行ファイルに入る Rust の標準ライブラリの表示。ツールチェーンに付いてくる。
sysroot=$(cd -- "$repo" && rustc --print sysroot)
std_licenses=$sysroot/share/doc/rust/COPYRIGHT-library.html
[[ -f $std_licenses ]] || die "$std_licenses がありません（rustup のツールチェーンで作ってください）"

if [[ -z $bin_dir ]]; then
    (cd -- "$repo" && cargo build --release --locked -p cad-app -p cad-mcp)
    bin_dir=${CARGO_TARGET_DIR:-$repo/target}/release
fi
[[ -x $bin_dir/ymcad && -x $bin_dir/ymcad-mcp ]] || die "$bin_dir に ymcad と ymcad-mcp がありません"
# dpkg では 0.2.0-beta.1 が 0.2.0 より新しいので、先行版の区切りは ~ にする。
deb_version=${version/-/\~}

umask 022
work=$(mktemp -d)
trap 'rm -rf -- "${work:?}"' EXIT
mkdir -p -- "$out"

# --- tar.gz -----------------------------------------------------------------
name=ymcad-$version-x86_64-linux
top=$work/$name
mkdir -p -- "$top/icons/png"
install -m 755 -- "$bin_dir/ymcad" "$bin_dir/ymcad-mcp" "$here/install.sh" "$top/"
if command -v strip >/dev/null; then
    strip -- "$top/ymcad" "$top/ymcad-mcp"
fi
install -m 644 -- "$here/ymcad.desktop" "$here/ymcad-mime.xml" "$here/ymcad.metainfo.xml" \
    "$repo/LICENSE" "$repo/README.md" "$top/"
install -m 644 -- "$here/icons/ymcad.svg" "$top/icons/"
# 配るバイナリに入っている依存クレートとフォントの、著作権表示とライセンス文。
python3 -I "$here/third-party-licenses.py" --output "$top/THIRD-PARTY-LICENSES.txt"
install -m 644 -- "$std_licenses" "$top/RUST-STANDARD-LIBRARY-LICENSES.html"
for s in "${sizes[@]}"; do
    install -m 644 -- "$here/icons/png/ymcad-$s.png" "$top/icons/png/"
done
tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$out/$name.tar.gz" "$name"

# --- .deb -------------------------------------------------------------------
deb=$work/deb
install -D -m 755 -- "$top/ymcad" "$deb/usr/bin/ymcad"
install -D -m 755 -- "$top/ymcad-mcp" "$deb/usr/bin/ymcad-mcp"
install -D -m 644 -- "$top/ymcad.desktop" "$deb/usr/share/applications/ymcad.desktop"
install -D -m 644 -- "$top/ymcad-mime.xml" "$deb/usr/share/mime/packages/ymcad-mime.xml"
install -D -m 644 -- "$top/ymcad.metainfo.xml" "$deb/usr/share/metainfo/ymcad.metainfo.xml"
install -D -m 644 -- "$top/icons/ymcad.svg" "$deb/usr/share/icons/hicolor/scalable/apps/ymcad.svg"
for s in "${sizes[@]}"; do
    install -D -m 644 -- "$top/icons/png/ymcad-$s.png" \
        "$deb/usr/share/icons/hicolor/${s}x${s}/apps/ymcad.png"
done
install -D -m 644 -- "$top/THIRD-PARTY-LICENSES.txt" \
    "$deb/usr/share/doc/ymcad/THIRD-PARTY-LICENSES.txt"
install -D -m 644 -- "$top/RUST-STANDARD-LIBRARY-LICENSES.html" \
    "$deb/usr/share/doc/ymcad/RUST-STANDARD-LIBRARY-LICENSES.html"
{
    cat -- "$repo/LICENSE"
    printf '\n%s\n%s\n%s\n' "The licenses of the bundled third-party components are listed in" \
        "/usr/share/doc/ymcad/THIRD-PARTY-LICENSES.txt and, for the Rust standard library," \
        "/usr/share/doc/ymcad/RUST-STANDARD-LIBRARY-LICENSES.html"
} >"$deb/usr/share/doc/ymcad/copyright"

# 必要な glibc は、作った実行ファイルが実際に使う版から決める。
glibc=$(objdump -T "$top/ymcad" "$top/ymcad-mcp" | grep -o 'GLIBC_[0-9][0-9.]*' |
    sed 's/GLIBC_//' | sort -uV | tail -n 1)
[[ -n $glibc ]] || die "必要な glibc の版を読めません"
installed_kb=$(du -sk "$deb" | cut -f1)

# 窓・入力・描画のライブラリは実行中に dlopen するので ldd に出ない。ここに並べて書く。
# ファイルダイアログは D-Bus 越し（rfd の xdg-portal）で、GTK は要らない。
# 入れた後の索引の作り直しは dpkg のトリガーが行うので、保守スクリプトは置かない。
mkdir -p -- "$deb/DEBIAN"
cat >"$deb/DEBIAN/control" <<CONTROL
Package: ymcad
Version: $deb_version
Section: graphics
Priority: optional
Architecture: amd64
Maintainer: ymcad developers <ymcad@localhost>
Installed-Size: $installed_kb
Depends: libc6 (>= $glibc), libgcc-s1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6,
 libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-egl1, libdbus-1-3,
 libegl1 | libvulkan1
Recommends: fonts-noto-cjk, xdg-desktop-portal, libegl1, mesa-vulkan-drivers, shared-mime-info
Suggests: zenity
Homepage: https://github.com/yukimasui/ymcad
Description: lightweight 2D CAD
 Draw and edit 2D drawings with short commands, coordinate input and object
 snaps. Includes ymcad-mcp, an MCP server for reading and writing drawings.
CONTROL
dpkg-deb --root-owner-group --build "$deb" "$out/ymcad_${deb_version}_amd64.deb" >/dev/null

echo "$out/$name.tar.gz"
echo "$out/ymcad_${deb_version}_amd64.deb"
