//! DXF の `HATCH` を塗りとして読むこと（ADR-0062）。輪と模様の読み方は `dxf/read/hatch/tests.rs`。

use cad_core::dxf::{read, write};
use cad_core::geom::tolerance::eq_len;
use cad_core::geom::{Hatch, HatchFill, Point2};
use cad_core::{Document, Geometry};

/// グループコードと値を、空白で区切って交互に書いたもの。
fn pairs(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.chunks(2).map(|w| w.join("\n") + "\n").collect()
}

fn drawing(blocks: &str, entities: &str) -> read::ReadReport {
    let text = pairs(&format!(
        "0 SECTION 2 BLOCKS {blocks} 0 ENDSEC 0 SECTION 2 ENTITIES {entities} 0 ENDSEC 0 EOF"
    ));
    read::read_from_str(&text).expect("読めるはず")
}

/// (0,0)〜(4,2) の長方形。0 度の線の模様で、間隔 1。長さ 1.5 の線と 0.5 のすき間。
fn hatch(extra: &str) -> String {
    format!(
        "0 HATCH 5 1A 100 AcDbEntity 8 0 100 AcDbHatch 10 0 20 0 30 0 {extra} 2 DASH 70 0 71 0 \
         91 1 92 3 72 0 73 1 93 4 10 0 20 0 10 4 20 0 10 4 20 2 10 0 20 2 97 0 75 0 76 1 \
         52 0 41 1 77 0 78 1 53 0 43 0 44 0.5 45 0 46 1 79 2 49 1.5 49 -0.5 98 0"
    )
}

/// 図面にある塗り（部品の中のものは、置いた形で）。
fn hatches(doc: &Document) -> Vec<Hatch> {
    let mut out = Vec::new();
    for (_, e) in doc.entities().iter() {
        let shapes = match &e.geom {
            Geometry::Instance(i) => cad_core::component::resolve(i, doc.definitions()),
            geom => vec![geom.clone()],
        };
        out.extend(shapes.into_iter().filter_map(|g| match g {
            Geometry::Hatch(h) => Some(h),
            _ => None,
        }));
    }
    out
}

fn one(doc: &Document) -> Hatch {
    let mut all = hatches(doc);
    assert_eq!(all.len(), 1);
    all.remove(0)
}

fn area(h: &Hatch) -> f64 {
    h.area().unwrap()
}

/// 塗りの線は、全部で 2 本の行 × 長さ (1.5 + 1.5)。
fn drawn(h: &Hatch) -> f64 {
    h.pattern_lines().unwrap().iter().map(|l| l.length()).sum()
}

#[test]
fn a_hatch_is_one_filled_shape() {
    let report = drawing("", &hatch(""));
    let h = one(&report.document);
    assert!(eq_len(area(&h), 8.0) && eq_len(drawn(&h), 6.0));
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    // DXF に書くと、線のまとまりになる。
    let lost: Vec<_> = report
        .lost
        .iter()
        .map(|l| (&*l.name, l.count, l.is_drawn))
        .collect();
    assert_eq!(lost, [("ハッチング", 1, true)]);
}

#[test]
fn a_hatch_facing_back_is_mirrored() {
    let h = one(&drawing("", &hatch("210 0 220 0 230 -1")).document);
    assert!(h.is_inside(Point2::new(-3.0, 1.0)) && !h.is_inside(Point2::new(3.0, 1.0)));
    let lines = h.pattern_lines().unwrap();
    assert!(eq_len(drawn(&h), 6.0));
    // 破線も、右端（元の左端）から始まる。
    let starts = lines.iter().filter(|l| eq_len(l.a.x.max(l.b.x), 0.0));
    assert_eq!(starts.count(), 2);
}

/// 縦横の倍率が違う参照でも、輪と模様を一緒に伸ばす。
#[test]
fn a_hatch_in_a_block_follows_the_scale() {
    let block = format!("0 BLOCK 8 0 2 PART 70 0 10 0 20 0 {} 0 ENDBLK", hatch(""));
    let insert = |scale: &str| format!("0 INSERT 8 0 2 PART 10 100 20 0 {scale}");
    for (scale, sx, sy) in [
        ("41 2 42 2", 2.0, 2.0),
        ("41 3 42 0.5", 3.0, 0.5),
        ("41 -1 42 1", -1.0, 1.0),
    ] {
        let h = one(&drawing(&block, &insert(scale)).document);
        assert!(eq_len(area(&h), 8.0 * f64::abs(sx * sy)), "{scale}");
        assert!(eq_len(drawn(&h), 6.0 * f64::abs(sx)), "{scale}");
        assert!(eq_len(h.pattern().unwrap().1, sy), "{scale}");
        assert!(h.is_inside(Point2::new(100.0 + 2.0 * sx, sy)), "{scale}");
    }
}

#[test]
fn what_cannot_be_filled_exactly_is_said() {
    let gradient = hatch("").replace("70 0", "70 1") + " 450 1 451 0 460 0 461 0 452 0 453 2";
    // 線 2 本だけの、閉じない輪。
    let open = "0 HATCH 8 0 100 AcDbHatch 70 1 91 1 92 1 93 2 72 1 10 0 20 0 11 5 21 0 \
                72 1 10 5 20 0 11 5 21 5 97 0 75 0 76 1 98 0";
    let report = drawing("", &(gradient + " " + open));
    assert_eq!(one(&report.document).fill, HatchFill::Solid);
    assert_eq!(report.document.entities().len(), 2);
    assert_eq!(
        report.warnings,
        [
            "輪が閉じていないなどで塗れないハッチング 1 件は、輪郭だけを読み込みました",
            "グラデーション 1 件は、1 色の塗りにしました",
        ]
    );
}

/// 自分で書いた塗りつぶしは、四角の輪郭の集まりにならない。
#[test]
fn a_solid_written_by_ymcad_comes_back_filled() {
    let round = "0 HATCH 8 0 100 AcDbHatch 70 1 91 1 92 3 72 1 73 1 93 2 10 -2 20 0 42 1 10 2 20 0 42 1 97 0 75 0";
    let first = drawing("", round).document;
    let written = write::write_to_string(&first);
    let again = read::read_from_str(&written.text).unwrap();
    assert!(again.warnings.is_empty(), "{:?}", again.warnings);
    let pieces = hatches(&again.document);
    assert!(pieces.len() > 10 && pieces.iter().all(|h| h.fill == HatchFill::Solid));
    let sum: f64 = pieces.iter().map(area).sum();
    assert!((sum - area(&one(&first))).abs() < 0.01, "{sum}");
    // もう一度書いても、増えない。
    let twice = write::write_to_string(&again.document).text;
    let count = |text: &str| text.matches("\nSOLID\n").count();
    assert_eq!(count(&twice), count(&written.text));
}
