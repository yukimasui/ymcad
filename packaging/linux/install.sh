#!/usr/bin/env bash
# ymcad を入れる / 外す。管理者の権限は要らない（既定は ~/.local）。
set -euo pipefail
shopt -s nullglob

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
sizes=(16 32 48 64 128 256 512)

usage() {
    cat <<'USAGE'
使い方: install.sh [--prefix <場所>] [--bin-dir <場所>] [--uninstall]

  --prefix <場所>   入れる先（既定: ~/.local）
  --bin-dir <場所>  ymcad と ymcad-mcp のある場所
                    （既定: このスクリプトと同じ場所、無ければ target/release）
  --uninstall       入れたものを外す（図面・設定・控えは消さない）
USAGE
}

die() {
    echo "install.sh: $*" >&2
    exit 1
}

prefix=""
bin_dir=""
uninstall=0
while (($#)); do
    case $1 in
        --prefix)
            [[ -n ${2-} && $2 != -* ]] || die "--prefix には場所が要ります"
            prefix=$2
            shift 2
            ;;
        --bin-dir)
            [[ -n ${2-} && $2 != -* ]] || die "--bin-dir には場所が要ります"
            bin_dir=$2
            shift 2
            ;;
        --uninstall)
            uninstall=1
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *) die "知らない引数です: $1" ;;
    esac
done

if [[ -z $prefix ]]; then
    # sudo で流すと root のホームに入り、利用者のアプリの一覧に出ない。
    if [[ -n ${SUDO_USER-} && $SUDO_USER != root ]]; then
        die "sudo を付けずに実行してください（自分のホームに入れるのに管理者の権限は要りません）。" \
            "別の場所に入れるなら --prefix で指定してください"
    fi
    [[ -n ${HOME-} ]] || die "HOME がありません。--prefix で場所を指定してください"
    prefix=$HOME/.local
fi
# .desktop には絶対パスを書くので、ここでそろえる。
[[ $prefix == /* ]] || prefix=$PWD/$prefix
while [[ $prefix == */ && $prefix != / ]]; do prefix=${prefix%/}; done
[[ $prefix != *$'\n'* ]] || die "改行を含む場所には入れられません"
# .desktop の Exec に書けない（= は仕様で禁止、% は GLib が読み込めない）。
((uninstall)) || [[ $prefix != *[%=]* ]] || die "% や = を含む場所には入れられません"
# "/" に入れるときに "//bin" にならないように。
root=${prefix%/}

share=$root/share
apps=$share/applications
mime=$share/mime
hicolor=$share/icons/hicolor
state=$share/ymcad
dirs_list=$state/created-dirs
dxf_record=$state/dxf-default
doc=$share/doc/ymcad
user_mimeapps=${XDG_CONFIG_HOME:-${HOME-}/.config}/mimeapps.list

# 入れるファイルの一覧。外すときもこれを使う。
installed_files() {
    printf '%s\n' \
        "$root/bin/ymcad" \
        "$root/bin/ymcad-mcp" \
        "$apps/ymcad.desktop" \
        "$mime/packages/ymcad-mime.xml" \
        "$share/metainfo/ymcad.metainfo.xml" \
        "$doc/THIRD-PARTY-LICENSES.txt" \
        "$hicolor/scalable/apps/ymcad.svg"
    local s
    for s in "${sizes[@]}"; do
        printf '%s\n' "$hicolor/${s}x${s}/apps/ymcad.png"
    done
}

# 一覧や関連付けの索引を作り直す。道具が無ければ何もしない。
refresh_caches() {
    if command -v update-desktop-database >/dev/null && [[ -d $apps ]]; then
        update-desktop-database "$apps" || echo "注意: update-desktop-database が失敗しました" >&2
    fi
    if command -v update-mime-database >/dev/null && [[ -d $mime/packages ]]; then
        update-mime-database "$mime" || echo "注意: update-mime-database が失敗しました" >&2
    fi
    if [[ -d $hicolor ]]; then
        touch -c "$hicolor" 2>/dev/null || true
        # キャッシュを新しく作ると、後から入るほかのアプリのアイコンを隠したり、外した後に
        # 残ったりするので、もともとある場所だけ作り直す。
        if command -v gtk-update-icon-cache >/dev/null && [[ -f $hicolor/icon-theme.cache ]]; then
            gtk-update-icon-cache -q -f -t "$hicolor" ||
                echo "注意: gtk-update-icon-cache が失敗しました" >&2
        fi
    fi
}

# 無いフォルダーを作り、作ったものを控える（外すときに空なら消す）。
# 途中で失敗しても控えに残るように、作る前に書く。
ensure_dir() {
    local d=$1
    local missing=()
    while [[ -n $d && ! -d $d ]]; do
        missing+=("$d")
        d=${d%/*}
    done
    ((${#missing[@]})) || return 0
    printf '%s\n' "${missing[@]}" >>"$dirs_list"
    mkdir -p -- "$1"
}

# 控えを置くフォルダーだけは、控えを書く前に作る。
ensure_state_dir() {
    local d=$state
    local missing=()
    while [[ -n $d && ! -d $d ]]; do
        missing+=("$d")
        d=${d%/*}
    done
    if ! mkdir -p -- "$state"; then
        for d in "${missing[@]}"; do
            rmdir -- "$d" 2>/dev/null || true
        done
        die "$state を作れません"
    fi
    ((${#missing[@]})) && printf '%s\n' "${missing[@]}" >>"$dirs_list"
    # 何も作らなくても、入れた印として控えは置く。
    : >>"$dirs_list"
}

# いま .dxf を開くアプリ。分からなければ空。
dxf_default() {
    command -v xdg-mime >/dev/null || return 0
    xdg-mime query default image/vnd.dxf 2>/dev/null || true
}

# MimeType に並べただけでも、自分で選んでいない人の既定が ymcad に変わることがあるので戻す。
keep_dxf_default() {
    local before=$1 after had_list=0
    after=$(dxf_default)
    if [[ $after == ymcad.desktop && -n $before && $before != ymcad.desktop ]]; then
        [[ -e $user_mimeapps ]] && had_list=1
        if xdg-mime default "$before" image/vnd.dxf; then
            # 外すときに、ここで足した行を消すための控え。
            printf '%s\n%s\n' "$before" "$had_list" >"$dxf_record"
            after=$(dxf_default)
        fi
    fi
    if [[ -z $after ]]; then
        echo ".dxf の既定のアプリは設定していませんが、変わっていないかは確かめられませんでした。"
        echo "ファイルマネージャの「別のアプリで開く」で確かめてください。"
    elif [[ $after != ymcad.desktop ]]; then
        echo ".dxf の既定のアプリは ${after%.desktop} のままです（ymcad は「別のアプリで開く」の候補に出ます）。"
    elif [[ -n $before && $before != ymcad.desktop ]]; then
        echo "注意: .dxf の既定のアプリが ymcad になり、${before%.desktop} に戻せませんでした。" >&2
    else
        echo ".dxf を開くアプリがほかに無いので、.dxf は ymcad で開きます。"
    fi
}

# keep_dxf_default が足した行を消す。利用者がその後で選び直していれば触らない。
forget_dxf_default() {
    [[ -f $dxf_record ]] || return 0
    local rec=() rest
    mapfile -t rec <"$dxf_record"
    rm -f -- "$dxf_record"
    [[ -n ${rec[0]-} && -f $user_mimeapps ]] || return 0
    rest=$(grep -vxF -e "image/vnd.dxf=${rec[0]}" -e "image/vnd.dxf=${rec[0]};" -- "$user_mimeapps" || true)
    if [[ ${rec[1]-} == 0 ]] && ! grep -qvE '^(\[.*\])?$' <<<"$rest"; then
        rm -f -- "$user_mimeapps"
    else
        printf '%s\n' "$rest" >"$user_mimeapps"
    fi
}

# Exec の引数としての引用（Desktop Entry の仕様）。最後に文字列の値としてもう一度 \ を重ねる。
exec_quote() {
    local s=$1
    s=${s//\\/\\\\}
    s=${s//\"/\\\"}
    s=${s//\`/\\\`}
    s=${s//\$/\\\$}
    s=${s//\\/\\\\}
    printf '"%s"' "$s"
}

do_uninstall() {
    # 控えが無ければ入れていない。利用者が自分で置いた同じ名前のものを消さない。
    if [[ ! -f $dirs_list ]]; then
        echo "$prefix には、この install.sh で入れた ymcad はありません。何も消していません。"
        return 0
    fi
    local f
    while IFS= read -r f; do
        rm -f -- "$f"
    done < <(installed_files)

    forget_dxf_default
    refresh_caches

    # 自分しか使っていなかった場所は、索引を作る道具が残したものも消す。
    # ほかのアプリの .desktop は下のフォルダーにもある（Wine など）。
    if [[ -d $apps && -z $(find -H "$apps" -name '*.desktop' -print -quit) ]]; then
        rm -f -- "${apps:?}/mimeinfo.cache"
    fi
    local rest=("$mime"/packages/*)
    if [[ -d $mime/packages ]] && ((${#rest[@]} == 0)); then
        rm -f -- "${mime:?}"/{XMLnamespaces,aliases,generic-icons,globs,globs2,icons} \
            "${mime:?}"/{magic,mime.cache,subclasses,treemagic,types,version} \
            "${mime:?}/application/x-ymcad.xml"
    fi

    local dirs=() d
    mapfile -t dirs < <(LC_ALL=C sort -ru -- "$dirs_list")
    rm -f -- "$dirs_list"
    # 逆順なので深いほうから消える。中身があるフォルダーは残る。
    for d in "${dirs[@]}"; do
        rmdir -- "$d" 2>/dev/null || true
    done
    echo "ymcad を $prefix から外しました（図面・設定・控えは残しています）。"
}

do_install() {
    if [[ -z $bin_dir ]]; then
        if [[ -x $here/ymcad && -x $here/ymcad-mcp ]]; then
            bin_dir=$here
        else
            bin_dir=$here/../../target/release
        fi
    fi
    if [[ ! -x $bin_dir/ymcad || ! -x $bin_dir/ymcad-mcp ]]; then
        cat >&2 <<MSG
install.sh: $bin_dir に ymcad と ymcad-mcp がありません。
リポジトリの一番上で次を流してから、もう一度実行してください。

    cargo build --release

できた場所がほかなら --bin-dir で指定できます。
MSG
        exit 1
    fi

    # 途中で止まって半端に入らないよう、先に全部あることを確かめる。
    local sources=(ymcad.desktop ymcad-mime.xml ymcad.metainfo.xml icons/ymcad.svg) f s
    for s in "${sizes[@]}"; do
        sources+=("icons/png/ymcad-$s.png")
    done
    for f in "${sources[@]}"; do
        [[ -f $here/$f ]] || die "$here/$f がありません"
    done

    local dxf_before
    dxf_before=$(dxf_default)

    ensure_state_dir
    ensure_dir "$root/bin"
    ensure_dir "$apps"
    ensure_dir "$mime/packages"
    # update-mime-database が作る場所。先に作って控えておき、外すときに残さない。
    ensure_dir "$mime/application"
    ensure_dir "$share/metainfo"
    ensure_dir "$hicolor/scalable/apps"
    for s in "${sizes[@]}"; do
        ensure_dir "$hicolor/${s}x${s}/apps"
    done
    install -m 755 -- "$bin_dir/ymcad" "$root/bin/ymcad"
    install -m 755 -- "$bin_dir/ymcad-mcp" "$root/bin/ymcad-mcp"
    install -m 644 -- "$here/ymcad-mime.xml" "$mime/packages/ymcad-mime.xml"
    install -m 644 -- "$here/ymcad.metainfo.xml" "$share/metainfo/ymcad.metainfo.xml"
    install -m 644 -- "$here/icons/ymcad.svg" "$hicolor/scalable/apps/ymcad.svg"
    for s in "${sizes[@]}"; do
        install -m 644 -- "$here/icons/png/ymcad-$s.png" "$hicolor/${s}x${s}/apps/ymcad.png"
    done

    if [[ -f $here/THIRD-PARTY-LICENSES.txt ]]; then
        ensure_dir "$doc"
        install -m 644 -- "$here/THIRD-PARTY-LICENSES.txt" "$doc/THIRD-PARTY-LICENSES.txt"
    fi

    # アプリの一覧の PATH に ~/.local/bin が無いことがあるので、Exec は絶対パスにする。
    local exec_line line tmp
    exec_line="Exec=$(exec_quote "$root/bin/ymcad") %f"
    # 直に書くと、置き先がリンクのときにリンク先を壊すので、作ってから置き換える。
    tmp=$(mktemp)
    while IFS= read -r line; do
        if [[ $line == Exec=* ]]; then
            line=$exec_line
        fi
        printf '%s\n' "$line"
    done <"$here/ymcad.desktop" >"$tmp"
    install -m 644 -- "$tmp" "$apps/ymcad.desktop"
    rm -f -- "${tmp:?}"

    refresh_caches

    echo "ymcad を $prefix に入れました。アプリの一覧から起動できます。"
    keep_dxf_default "$dxf_before"
    case ":${PATH-}:" in
        *":$root/bin:"*) ;;
        *)
            echo
            echo "端末で ymcad と打って起動するには、$root/bin を PATH に足してください。例:"
            echo "    echo 'export PATH=\"$root/bin:\$PATH\"' >> ~/.profile"
            ;;
    esac
}

if ((uninstall)); then
    do_uninstall
else
    do_install
fi
