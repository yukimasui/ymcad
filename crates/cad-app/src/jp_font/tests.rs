//! 本物のフォントにも `fc-match` にも利用者のフォルダーにも触れない。

use super::*;
use crate::test_util::TempDir;

/// cmap の形式。
#[derive(Clone, Copy)]
enum Cmap {
    Format4,
    Format12,
}

fn be16(out: &mut Vec<u8>, v: u16) {
    out.extend(v.to_be_bytes());
}

fn be32(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_be_bytes());
}

fn cmap(chars: &[char], format: Cmap) -> Vec<u8> {
    let mut codes: Vec<u16> = chars
        .iter()
        .map(|&c| u16::try_from(u32::from(c)).unwrap())
        .collect();
    codes.sort_unstable();
    let mut sub = Vec::new();
    match format {
        Cmap::Format4 => {
            codes.push(0xFFFF);
            let n = u16::try_from(codes.len()).unwrap();
            for v in [4, 16 + n * 8, 0, n * 2, 0, 0, 0] {
                be16(&mut sub, v);
            }
            codes.iter().for_each(|&c| be16(&mut sub, c));
            be16(&mut sub, 0);
            codes.iter().for_each(|&c| be16(&mut sub, c));
            // 字形番号が 1 になる差分（番兵は 0）。
            codes
                .iter()
                .for_each(|&c| be16(&mut sub, if c == 0xFFFF { 1 } else { 1u16.wrapping_sub(c) }));
            codes.iter().for_each(|_| be16(&mut sub, 0));
        }
        Cmap::Format12 => {
            let n = u32::try_from(codes.len()).unwrap();
            be16(&mut sub, 12);
            be16(&mut sub, 0);
            for v in [16 + n * 12, 0, n] {
                be32(&mut sub, v);
            }
            for &c in &codes {
                for v in [u32::from(c), u32::from(c), 1] {
                    be32(&mut sub, v);
                }
            }
        }
    }
    let mut table = Vec::new();
    for v in [0, 1, 3, 10] {
        be16(&mut table, v);
    }
    be32(&mut table, 12);
    table.extend(sub);
    table
}

/// `cmap` と `tags` のテーブルだけを持つ sfnt。`base` はファイル内の開始位置。
fn font_at(base: usize, chars: &[char], format: Cmap, tags: &[&[u8; 4]]) -> Vec<u8> {
    let cmap = cmap(chars, format);
    let count = 1 + tags.len();
    let data_at = base + 12 + count * 16;
    let mut out = Vec::new();
    be32(&mut out, 0x0001_0000);
    for v in [u16::try_from(count).unwrap(), 0, 0, 0] {
        be16(&mut out, v);
    }
    let mut record = |tag: &[u8; 4], len: usize| {
        out.extend(tag);
        be32(&mut out, 0);
        be32(&mut out, u32::try_from(data_at).unwrap());
        be32(&mut out, u32::try_from(len).unwrap());
    };
    record(b"cmap", cmap.len());
    tags.iter().for_each(|tag| record(tag, 0));
    out.extend(cmap);
    out
}

fn japanese() -> Vec<u8> {
    font_at(0, &['あ', '漢'], Cmap::Format4, &[b"glyf"])
}

fn inspect(data: &[u8], index: u32) -> Option<bool> {
    sfnt::inspect(data, index, &['あ', '漢']).map(|i| i.variable)
}

#[test]
fn both_cmap_formats_are_read() {
    for format in [Cmap::Format4, Cmap::Format12] {
        let font = font_at(0, &['あ', '漢'], format, &[b"CFF "]);
        assert_eq!(inspect(&font, 0), Some(false));
        let variable = font_at(0, &['あ', '漢'], format, &[b"CFF2", b"fvar"]);
        assert_eq!(inspect(&variable, 0), Some(true));
    }
}

#[test]
fn fonts_without_the_glyphs_or_outlines_are_rejected() {
    for format in [Cmap::Format4, Cmap::Format12] {
        assert_eq!(inspect(&font_at(0, &['あ'], format, &[b"glyf"]), 0), None);
        assert_eq!(
            inspect(&font_at(0, &['漢', 'A'], format, &[b"glyf"]), 0),
            None
        );
    }
    let bitmap = font_at(0, &['あ', '漢'], Cmap::Format4, &[b"EBDT"]);
    assert_eq!(inspect(&bitmap, 0), None);
}

#[test]
fn collection_index_selects_the_face() {
    let latin_len = font_at(20, &['A'], Cmap::Format4, &[b"glyf"]).len();
    let mut ttc = b"ttcf".to_vec();
    for v in [0x0001_0000, 2, 20, u32::try_from(20 + latin_len).unwrap()] {
        be32(&mut ttc, v);
    }
    ttc.extend(font_at(20, &['A'], Cmap::Format4, &[b"glyf"]));
    ttc.extend(font_at(
        20 + latin_len,
        &['あ', '漢'],
        Cmap::Format4,
        &[b"glyf"],
    ));
    assert_eq!(inspect(&ttc, 0), None);
    assert_eq!(inspect(&ttc, 1), Some(false));
    assert_eq!(inspect(&ttc, 2), None);
    assert_eq!(inspect(&japanese(), 1), None);
}

#[test]
fn broken_files_are_rejected_without_panicking() {
    for format in [Cmap::Format4, Cmap::Format12] {
        let font = font_at(0, &['あ', '漢'], format, &[b"glyf"]);
        for len in 0..font.len() {
            assert_eq!(inspect(&font[..len], 0), None, "長さ {len}");
        }
        // 1 バイトずつ壊しても panic しない。
        for at in 0..font.len() {
            let mut broken = font.clone();
            broken[at] = 0xFF;
            let _ = inspect(&broken, 0);
        }
    }
    assert_eq!(inspect(b"ttcf\0\x01\0\0\xff\xff\xff\xff", u32::MAX), None);
}

fn write(dir: &TempDir, name: &str, data: &[u8]) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, data).unwrap();
    path
}

fn fc_answer(path: &Path, index: &str, lang: &str) -> Vec<u8> {
    format!("{}\n{index}\n{lang}\n", path.display()).into_bytes()
}

fn found(
    candidates: &[&Path],
    fc: &dyn Fn() -> Option<Vec<u8>>,
    dirs: &[PathBuf],
) -> Option<PathBuf> {
    find(&Sources {
        candidates: candidates.iter().map(|p| (p.to_path_buf(), 0)).collect(),
        fc_match: fc,
        dirs: dirs.to_vec(),
    })
    .map(|f| f.path)
}

#[test]
fn candidates_then_japanese_folders_then_fc_match_then_other_regions() {
    let dir = TempDir::new("jp_font_order");
    let broken = write(&dir, "broken.ttf", b"not a font");
    let fixed = write(&dir, "fixed.ttf", &japanese());
    let fc_font = write(&dir, "fc.ttf", &japanese());
    let scanned = write(&dir, "fonts/a/ipaexg.ttf", &japanese());
    let other = write(&dir, "other/SourceHanSansCN-Regular.otf", &japanese());
    let dirs = vec![dir.path().join("other"), dir.path().join("fonts")];
    let only_other = vec![dir.path().join("other")];
    let answer = fc_answer(&fc_font, "0", "en|ja");
    let fc = || Some(answer.clone());
    let never = || panic!("fc-match を呼んではいけない");

    assert_eq!(found(&[&broken, &fixed], &never, &dirs), Some(fixed));
    assert_eq!(found(&[&broken], &never, &dirs), Some(scanned));
    assert_eq!(found(&[], &fc, &only_other), Some(fc_font));
    assert_eq!(found(&[], &|| None, &only_other), Some(other));
    assert_eq!(found(&[], &|| None, &[]), None);
}

#[test]
fn fc_match_answers_are_checked() {
    let path = Path::new("/x/a.ttc");
    let parse = |index, lang| parse_fc_match(&fc_answer(path, index, lang));
    assert_eq!(parse("0", "ja|zh-cn"), Some((path.to_path_buf(), 0)));
    // 可変フォントの番号は上位 16 ビットを捨てる。
    assert_eq!(parse("196610", "ja"), Some((path.to_path_buf(), 2)));
    assert_eq!(parse("0", "en|zh-cn|jv"), None);
    assert_eq!(parse("x", "ja"), None);
    assert_eq!(parse_fc_match(b""), None);

    // 言語が合っても字形が無ければ使わない。
    let dir = TempDir::new("jp_font_fc");
    let latin = write(
        &dir,
        "latin.ttf",
        &font_at(0, &['A'], Cmap::Format4, &[b"glyf"]),
    );
    let answer = fc_answer(&latin, "0", "ja");
    assert_eq!(found(&[], &|| Some(answer.clone()), &[]), None);
}

#[test]
fn folder_scan_orders_by_family_region_and_weight() {
    let dir = TempDir::new("jp_font_scan");
    for name in [
        "ipag.ttf",
        "SourceHanSansCN-Regular.otf",
        "SourceHanSansJP-Regular.otf",
        "NotoSansCJKsc-Regular.otf",
        "z/NotoSansCJK-Bold.ttc",
        "z/NotoSansCJKkr-Regular.otf",
        "z/NotoSansCJKjp-Regular.otf",
        "DejaVuSans.ttf",
        "NotoSansCJK.txt",
    ] {
        write(&dir, name, b"");
    }
    let names: Vec<String> = scan(&[dir.path().to_path_buf()], SCAN_LIMIT)
        .iter()
        .map(|(_, p)| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "NotoSansCJKjp-Regular.otf",
            "NotoSansCJK-Bold.ttc",
            "SourceHanSansJP-Regular.otf",
            "ipag.ttf",
            // ここから他地域版。
            "NotoSansCJKsc-Regular.otf",
            "NotoSansCJKkr-Regular.otf",
            "SourceHanSansCN-Regular.otf",
        ]
    );
    assert!(scan(&[dir.path().to_path_buf()], 0).is_empty());
}

#[test]
fn slow_or_failing_commands_give_nothing() {
    let sh = |script: &str| {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    };
    let long = Duration::from_secs(30);
    assert_eq!(output_within(sh("printf ok"), long), Some(b"ok".to_vec()));
    assert_eq!(output_within(sh("printf ok; exit 1"), long), None);
    assert_eq!(
        output_within(Command::new("/nonexistent/fc-match"), long),
        None
    );
    let started = Instant::now();
    let mut sleep = Command::new("sleep");
    sleep.arg("30");
    assert_eq!(output_within(sleep, Duration::from_millis(50)), None);
    // 子はすぐ終わっても、孫が標準出力を握っていれば待たない。
    let held = output_within(sh("sleep 30 & printf ok"), Duration::from_millis(200));
    assert_eq!(held, None);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn font_dirs_put_the_user_first_and_skip_relative_paths() {
    let dirs = font_dirs(|name| match name {
        "HOME" => Some(OsString::from("/home/u")),
        "XDG_DATA_HOME" => Some(OsString::from("relative")),
        _ => None,
    });
    let expected = [
        "/home/u/.local/share/fonts",
        "/home/u/.fonts",
        "/usr/share/fonts",
        "/usr/local/share/fonts",
    ];
    assert_eq!(dirs, expected.map(PathBuf::from));
}
