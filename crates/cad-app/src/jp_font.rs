//! システムから日本語対応フォントを探して egui に追加する。
//!
//! egui の同梱フォント (Ubuntu-Light / Hack) は CJK グリフを持たないため、
//! これを行わないと日本語がすべて豆腐 (□) になり、IME 検証そのものが成立しない。
//!
//! 既定フォントの **後ろ** に追加するため、ラテン文字は egui 既定の見た目を保ち、
//! グリフが無い CJK のみがこのフォントにフォールバックする。
//!
//! 探す順は、決め打ちの場所 → フォルダーをたどって見つけた日本版の書体 → `fc-match`（fontconfig）
//! → フォルダーの他地域版。`fc-match` は、日本の書体があっても中国語系を返すことがある。
//! どれで見つけたものも、「あ」と「漢」の字形を持つことを確かめてから使う（ADR-0065）。
//! egui は読めないフォントを渡すと panic するので、この確認は壊れたファイルを弾く役も持つ。

use std::ffi::OsString;
use std::io::Read as _;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 見つからないときに出す文。日本語は □ になって読めないので英語で書く。
pub const MISSING_MESSAGE: &str = "No Japanese font found. Install one: \
     Ubuntu/Debian: fonts-noto-cjk / Fedora: google-noto-sans-cjk-fonts / Arch: noto-fonts-cjk";

/// 決め打ちの探索候補。`(パス, .ttc 内のフェイス番号)`。先頭から順に調べる。
///
/// Noto Sans CJK は TrueType Collection なので番号の指定が必要（0 が日本語版）。
/// Ubuntu / Debian の見た目を変えないため、ほかの配布物の場所は後ろに足す。
const CANDIDATES: &[(&str, u32)] = &[
    // Ubuntu / Debian
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-VF.otf.ttc", 0),
    ("/usr/share/fonts/truetype/fonts-japanese-gothic.ttf", 0),
    (
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
        0,
    ),
    // Arch
    ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 0),
    // Fedora（静的な版と可変の版）
    (
        "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
        0,
    ),
    (
        "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
        0,
    ),
    // openSUSE
    ("/usr/share/fonts/truetype/NotoSansCJKjp-Regular.otf", 0),
];

/// `fc-match` を待つ上限。初回は索引作りで長くかかることがある。
const FC_MATCH_TIMEOUT: Duration = Duration::from_secs(3);
/// フォルダーをたどるときに見る項目の数の上限。
const SCAN_LIMIT: usize = 20_000;
/// フォルダーをたどる深さの上限。
const SCAN_DEPTH: usize = 6;
/// これより大きいファイルは読まない（日本語フォントは大きくても数十 MB）。
const MAX_FONT_BYTES: u64 = 256 * 1024 * 1024;

/// 実際に読み込めたフォントの情報。画面に表示して検証時の手がかりにする。
pub struct LoadedFont {
    pub path: PathBuf,
    pub index: u32,
}

/// 探す場所。テストは本物の環境に触れないように差し替える。
struct Sources<'a> {
    candidates: Vec<(PathBuf, u32)>,
    /// `fc-match` の出力（ファイル・番号・対応言語を 1 行ずつ）。聞けなければ `None`。
    fc_match: &'a dyn Fn() -> Option<Vec<u8>>,
    dirs: Vec<PathBuf>,
}

/// 使えると確かめたフォント。
struct Found {
    path: PathBuf,
    index: u32,
    bytes: Vec<u8>,
    /// 可変フォントか（太さを指定する必要がある）。
    variable: bool,
}

/// 日本語フォントを `ctx` に追加する。見つからなければ `None`。
pub fn install(ctx: &egui::Context) -> Option<LoadedFont> {
    let found = find(&Sources {
        candidates: CANDIDATES
            .iter()
            .map(|&(path, index)| (PathBuf::from(path), index))
            .collect(),
        fc_match: &run_fc_match,
        dirs: font_dirs(|name| std::env::var_os(name)),
    })?;

    let mut tweak = egui::FontTweak::default();
    if found.variable {
        // 可変フォントの既定は細字のことがあるので、標準の太さにする。
        tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", 400.0)]);
    }

    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "jp".to_owned(),
        Arc::new(egui::FontData {
            font: found.bytes.into(),
            index: found.index,
            tweak,
        }),
    );

    // 既定フォントの後ろに置く = ラテンは既定、CJK だけここへフォールバック。
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("jp".to_owned());
    }

    ctx.set_fonts(fonts);

    Some(LoadedFont {
        path: found.path,
        index: found.index,
    })
}

fn find(sources: &Sources<'_>) -> Option<Found> {
    if let Some(found) = sources
        .candidates
        .iter()
        .find_map(|(path, index)| check(path, *index))
    {
        return Some(found);
    }
    let scanned = scan(&sources.dirs, SCAN_LIMIT);
    let first_of = |other_region: bool| {
        scanned
            .iter()
            .filter(|(other, _)| *other == other_region)
            .find_map(|(_, path)| check(path, 0))
    };
    first_of(false)
        .or_else(|| {
            let (path, index) = parse_fc_match(&(sources.fc_match)()?)?;
            check(&path, index)
        })
        .or_else(|| first_of(true))
}

/// 読めて、日本語の字形を持つフォントなら返す。
fn check(path: &Path, index: u32) -> Option<Found> {
    let meta = std::fs::metadata(path).ok()?;
    // 名前付きパイプなどを開くと返ってこないので、普通のファイルだけ読む。
    if !meta.is_file() || meta.len() > MAX_FONT_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let info = sfnt::inspect(&bytes, index, &['あ', '漢'])?;
    Some(Found {
        path: path.to_owned(),
        index,
        bytes,
        variable: info.variable,
    })
}

/// `fc-match` に日本語の書体を聞く。
fn run_fc_match() -> Option<Vec<u8>> {
    let mut command = Command::new("fc-match");
    command.args([
        "--format=%{file}\\n%{index}\\n%{lang}\\n",
        "sans-serif:lang=ja",
    ]);
    output_within(command, FC_MATCH_TIMEOUT)
}

/// 上限の時間内に成功して終わったときだけ、標準出力を返す。超えたら止める。
fn output_within(mut command: Command, limit: Duration) -> Option<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + limit;
    // 孫プロセスが標準出力を握ったままだと読み終わらないので、読むのは別のスレッドにする。
    let mut stdout = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if stdout.read_to_end(&mut out).is_ok() {
            // 上限を過ぎて受け手がいなければ、捨てる。
            let _ = sender.send(out);
        }
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let rest = deadline.saturating_duration_since(Instant::now());
                return receiver.recv_timeout(rest).ok();
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                // 止められなくても、起動は先へ進める。
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// `fc-match` の出力から、日本語に対応するフォントのファイルと番号を取る。
fn parse_fc_match(out: &[u8]) -> Option<(PathBuf, u32)> {
    let mut lines = out.split(|&b| b == b'\n');
    let file = lines.next().filter(|f| !f.is_empty())?;
    let index: u32 = std::str::from_utf8(lines.next()?).ok()?.parse().ok()?;
    // 日本語のフォントが 1 つも無くても何かが返るので、対応言語を確かめる。
    let lang = std::str::from_utf8(lines.next()?).ok()?;
    if !lang.split('|').any(|l| l == "ja") {
        return None;
    }
    // 上位 16 ビットは可変フォントの名前付きの形の番号。
    Some((
        PathBuf::from(OsString::from_vec(file.to_vec())),
        index & 0xFFFF,
    ))
}

/// フォントを置くフォルダー。利用者のものを先にする。
fn font_dirs(var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = absolute("HOME");
    let mut dirs = Vec::new();
    dirs.extend(absolute("XDG_DATA_HOME").map(|d| d.join("fonts")));
    if let Some(home) = home {
        dirs.push(home.join(".local/share/fonts"));
        dirs.push(home.join(".fonts"));
    }
    dirs.push(PathBuf::from("/usr/share/fonts"));
    dirs.push(PathBuf::from("/usr/local/share/fonts"));
    dirs.dedup();
    dirs
}

/// フォルダーをたどり、日本語フォントらしい名前のファイルを、使いたい順に返す。
/// 組の 1 つ目は、他地域版（中国・台湾・香港・韓国向けなど）かどうか。
fn scan(dirs: &[PathBuf], limit: usize) -> Vec<(bool, PathBuf)> {
    let mut left = limit;
    let mut found = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = dirs.iter().rev().map(|d| (d.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .take(left)
            .filter_map(|e| Some(e.ok()?.path()))
            .collect();
        left -= paths.len();
        // 読み出しの順は決まっていないので、並べて毎回同じ結果にする。
        paths.sort();
        for path in paths {
            if path.is_dir() {
                if depth < SCAN_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if let Some(rank) = rank(&path) {
                found.push((rank, path));
            }
        }
    }
    // 安定な並べ替えなので、同じ順位は先にたどったフォルダーが先。
    found.sort_by_key(|(rank, _)| *rank);
    found
        .into_iter()
        .map(|((other_region, ..), path)| (other_region, path))
        .collect()
}

/// ファイル名から使いたい順（小さいほど先）を決める。対象外は `None`。
fn rank(path: &Path) -> Option<(bool, usize, u8)> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
        return None;
    }
    let name: String = path
        .file_stem()?
        .to_str()?
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    const FAMILIES: &[&str] = &[
        "notosanscjk",
        "notosansjp",
        "sourcehansans",
        "ipaexg",
        "ipag",
        "ipap",
        "takaogothic",
        "takaopgothic",
        "vlgothic",
        "vlpgothic",
        "bizudgothic",
        "bizudpgothic",
        "mplus",
        // ここから下は、ゴシックが無いときの代わり。
        "bizud",
        "takao",
        "ipa",
    ];
    let family = FAMILIES.iter().position(|f| name.starts_with(f))?;
    let other_region = ["cjkkr", "cjksc", "cjktc", "cjkhk"]
        .iter()
        .any(|r| name.contains(r))
        || name.strip_prefix("sourcehansans").is_some_and(|rest| {
            ["cn", "sc", "tw", "tc", "hk", "hc", "hw", "k"]
                .iter()
                .any(|r| rest.starts_with(r))
        });
    let weight = if name.contains("regular") {
        0
    } else if ["thin", "light", "medium", "bold", "black", "heavy"]
        .iter()
        .any(|w| name.contains(w))
    {
        2
    } else {
        1
    };
    Some((other_region, family, weight))
}

/// sfnt（TrueType / OpenType）の必要なところだけを読む。壊れた入力では `None` を返す。
mod sfnt {
    pub struct Info {
        pub variable: bool,
    }

    fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
        data.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    fn u16_at(data: &[u8], at: usize) -> Option<u16> {
        bytes(data, at).map(u16::from_be_bytes)
    }

    fn u32_at(data: &[u8], at: usize) -> Option<u32> {
        bytes(data, at).map(u32::from_be_bytes)
    }

    fn offset_at(data: &[u8], at: usize) -> Option<usize> {
        usize::try_from(u32_at(data, at)?).ok()
    }

    /// `index` 番のフォントが輪郭を持ち、`chars` の字形がすべてあれば返す。
    pub fn inspect(data: &[u8], index: u32, chars: &[char]) -> Option<Info> {
        let index = usize::try_from(index).ok()?;
        let start = if bytes(data, 0)? == *b"ttcf" {
            if index >= offset_at(data, 8)? {
                return None;
            }
            offset_at(data, index.checked_mul(4)?.checked_add(12)?)?
        } else if index == 0 {
            0
        } else {
            return None;
        };
        let version: [u8; 4] = bytes(data, start)?;
        if !matches!(&version, b"\0\x01\0\0" | b"OTTO" | b"true") {
            return None;
        }

        let mut cmap = None;
        let mut outlines = false;
        let mut variable = false;
        for i in 0..usize::from(u16_at(data, start.checked_add(4)?)?) {
            let record = start.checked_add(12 + i * 16)?;
            let tag: [u8; 4] = bytes(data, record)?;
            let offset = offset_at(data, record.checked_add(8)?)?;
            let length = offset_at(data, record.checked_add(12)?)?;
            let table = data.get(offset..offset.checked_add(length)?)?;
            match &tag {
                b"cmap" => cmap = Some(table),
                // ビットマップだけのフォントは、egui では何も描かれない。
                b"glyf" | b"CFF " | b"CFF2" => outlines = true,
                b"fvar" => variable = true,
                _ => {}
            }
        }
        let cmap = cmap?;
        let has_all = chars.iter().all(|&c| has_glyph(cmap, u32::from(c)));
        (outlines && has_all).then_some(Info { variable })
    }

    fn has_glyph(cmap: &[u8], c: u32) -> bool {
        let Some(count) = u16_at(cmap, 2) else {
            return false;
        };
        (0..usize::from(count)).any(|i| {
            let record = 4 + i * 8;
            let unicode = matches!(
                (u16_at(cmap, record), u16_at(cmap, record + 2)),
                (Some(0), Some(_)) | (Some(3), Some(1 | 10))
            );
            let subtable = offset_at(cmap, record + 4).and_then(|at| cmap.get(at..));
            match subtable {
                Some(t) if unicode => match u16_at(t, 0) {
                    Some(4) => format4(t, c).is_some_and(|g| g != 0),
                    Some(12) => format12(t, c).is_some_and(|g| g != 0),
                    _ => false,
                },
                _ => false,
            }
        })
    }

    fn format4(t: &[u8], c: u32) -> Option<u32> {
        let c = u16::try_from(c).ok()?;
        let seg_x2 = usize::from(u16_at(t, 6)?);
        for at in (0..seg_x2).step_by(2) {
            if u16_at(t, 14 + at)? < c {
                continue;
            }
            let start = u16_at(t, 16 + seg_x2 + at)?;
            if start > c {
                return None;
            }
            let delta = u16_at(t, 16 + seg_x2 * 2 + at)?;
            let range_at = 16 + seg_x2 * 3 + at;
            let range = usize::from(u16_at(t, range_at)?);
            if range == 0 {
                return Some(u32::from(c.wrapping_add(delta)));
            }
            let glyph = u16_at(t, range_at + range + usize::from(c - start) * 2)?;
            return Some(u32::from(if glyph == 0 {
                0
            } else {
                glyph.wrapping_add(delta)
            }));
        }
        None
    }

    fn format12(t: &[u8], c: u32) -> Option<u32> {
        for i in 0..offset_at(t, 12)? {
            let group = i.checked_mul(12)?.checked_add(16)?;
            let start = u32_at(t, group)?;
            let end = u32_at(t, group.checked_add(4)?)?;
            if (start..=end).contains(&c) {
                return u32_at(t, group.checked_add(8)?)?.checked_add(c - start);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
