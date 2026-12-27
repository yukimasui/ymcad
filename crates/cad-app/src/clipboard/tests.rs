use super::*;
use cad_core::command::{AddEntities, DefineComponent, InsertInstance, SetDefinitionContents};
use cad_core::component::{Binding, Placement, Slot};
use cad_core::expr::parse;
use cad_core::geom::{Line, Xline};
use cad_core::{Entity, Instance, LayerId};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn drawing(geoms: Vec<Geometry>) -> Document {
    let mut doc = Document::new();
    let entities = geoms.into_iter().map(|g| Entity::new(g, LayerId::ZERO));
    let add = AddEntities::many("TEST", entities.collect());
    doc.apply(Box::new(add)).expect("足せる");
    doc
}

fn line(a: Point2, b: Point2) -> Geometry {
    Geometry::Line(Line::new(a, b))
}

fn all(doc: &Document) -> Vec<EntityId> {
    doc.entities().ids().collect()
}

fn encoded(doc: &Document) -> String {
    encode(doc, &all(doc), None).expect("写せる")
}

/// 任意のバイト列を載せた文字列。
fn wrap(bytes: &[u8]) -> String {
    let mut text = PREFIX.to_owned();
    base64::encode(bytes, &mut text);
    text
}

/// 版・基点・図面のバイト列。
fn payload(drawing: &[u8]) -> Vec<u8> {
    let mut bytes = vec![VERSION];
    bytes.extend([0; 16]);
    bytes.extend(drawing);
    bytes
}

#[test]
fn base64_matches_the_standard_examples() {
    for (plain, text) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ] {
        let mut out = String::new();
        base64::encode(plain.as_bytes(), &mut out);
        assert_eq!(out, text);
        assert_eq!(base64::decode(text).as_deref(), Some(plain.as_bytes()));
    }
    let every: Vec<u8> = (0..=u8::MAX).collect();
    let mut out = String::new();
    base64::encode(&every, &mut out);
    assert_eq!(base64::decode(&out), Some(every));
    for broken in [
        "Zg", "Zg=", "Z===", "Zm9v\n", "Zm=v", "Zm9-", "図形", "====",
    ] {
        assert_eq!(base64::decode(broken), None, "{broken:?}");
    }
}

/// 1 行の文字列になり、同じ図形・同じ基点で戻る。前後の空白は気にしない。
#[test]
fn shapes_survive_the_trip() {
    let doc = drawing(vec![
        line(p(0.1, 1.0 / 3.0), p(5.0, 7.0)),
        line(p(-2.0, 1.0), p(5.0, 9.0)),
    ]);
    let text = encoded(&doc);
    assert!(is_clip(&text) && text.is_ascii() && !text.contains(char::is_whitespace));
    let clip = decode(&format!(" {text}\n")).expect("読める");
    assert_eq!((clip.len(), clip.base()), (2, p(-2.0, 1.0 / 3.0)));
    let geoms: Vec<_> = doc.entities().iter().map(|(_, e)| e.geom.clone()).collect();
    assert_eq!(clip.ghost(Vec2::ZERO), geoms);

    let text = encode(&doc, &all(&doc)[..1], Some(p(9.0, 9.0))).expect("写せる");
    let clip = decode(&text).expect("読める");
    assert_eq!((clip.len(), clip.base()), (1, p(9.0, 9.0)), "指した基点");

    let xline = drawing(vec![Geometry::Xline(Xline::horizontal(p(3.0, 4.0)))]);
    let clip = decode(&encoded(&xline)).expect("読める");
    assert_eq!(clip.base(), p(3.0, 4.0), "作図線だけ");
}

/// 壊れた文字列・別物・座標が数でない図形は、理由をつけて断る。どこで切れても、どこが化けても落ちない。
#[test]
fn whatever_is_on_the_clipboard_is_refused_with_a_reason() {
    let why = |text: &str| decode(text).expect_err("断る");
    for text in ["", "LINE", "100,50", "ymcad-clip"] {
        assert_eq!(why(text), NOTHING, "{text:?}");
    }
    let doc = drawing(vec![line(p(0.0, 0.0), p(5.0, 7.0))]);
    let good = encoded(&doc);
    for text in [PREFIX.to_owned(), format!("{PREFIX}図形"), wrap(b"\x01")] {
        assert_eq!(why(&text), BROKEN, "{text:?}");
    }
    assert_eq!(why(&wrap(&payload(b"YMCAD"))), BROKEN);
    assert_eq!(
        why(&wrap(&payload(&write_to_bytes(&Document::new())))),
        NOTHING
    );
    for end in PREFIX.len()..good.len() {
        assert_eq!(why(&good[..end]), BROKEN, "{end} 文字で切れた");
    }
    let bytes = base64::decode(&good[PREFIX.len()..]).expect("正しい");
    for i in 0..bytes.len() {
        for flip in [0x01, 0x80, 0xff] {
            let mut bytes = bytes.clone();
            bytes[i] ^= flip;
            // 数の下の桁が変わっただけなら読める。どちらでも落ちなければよい。
            let _ = decode(&wrap(&bytes));
        }
    }

    let mut newer = bytes.clone();
    newer[0] = VERSION + 1;
    assert!(why(&wrap(&newer)).contains("新しい"));
    let mut newer = bytes.clone();
    newer[HEADER + 8] = u8::MAX;
    assert!(why(&wrap(&newer)).contains("新しい"), "図面の版");
    let mut far = bytes;
    far[1..9].copy_from_slice(&f64::NAN.to_le_bytes());
    assert_eq!(why(&wrap(&far)), BROKEN, "基点が数でない");
    let edge = drawing(vec![line(p(f64::MAX, 0.0), p(0.0, 0.0))]);
    assert_eq!(why(&encoded(&edge)), BROKEN, "ずらすと無限大になる");
    // 図面には入れられないので、書いた後の数を置き換える。
    let mark = 1234.5_f64.to_le_bytes();
    let bytes = write_to_bytes(&drawing(vec![line(p(1234.5, 0.0), p(5.0, 0.0))]));
    let at = bytes.windows(8).position(|w| w == mark).expect("書いた数");
    for bad in [f64::NAN, f64::INFINITY] {
        let mut nowhere = bytes.clone();
        nowhere[at..at + 8].copy_from_slice(&bad.to_le_bytes());
        assert_eq!(why(&wrap(&payload(&nowhere))), BROKEN, "{bad}");
    }
}

/// 長すぎる文字列と、入れ子で膨れ上がる図面は、展開する前に断る。
#[test]
fn too_much_is_refused_before_expanding() {
    let huge = format!("{PREFIX}{}", "A".repeat(MAX_TEXT));
    assert_eq!(decode(&huge).expect_err("断る"), TOO_BIG);

    let mut doc = Document::new();
    let mut contents = vec![Entity::new(line(p(0.0, 0.0), p(1.0, 0.0)), LayerId::ZERO); 10];
    for depth in 0..10 {
        let name = depth.to_string();
        let define = DefineComponent::new("TEST", name.as_str(), Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name(&name).expect("ある");
        let part = Instance::new(def, Placement::at(Point2::ORIGIN));
        contents = vec![Entity::new(Geometry::Instance(part), LayerId::ZERO); 10];
        if depth == 9 {
            let at = Placement::at(Point2::ORIGIN);
            let insert = InsertInstance::new("TEST", def, at, LayerId::ZERO);
            doc.apply(Box::new(insert)).expect("配置");
        }
    }
    // 1 つだけなら、分けることはできない。
    let refused = Err(ONE_IS_TOO_BIG.to_owned());
    assert_eq!(encode(&doc, &all(&doc), None), refused);
    let text = wrap(&payload(&write_to_bytes(&doc)));
    assert_eq!(decode(&text).expect_err("断る"), TOO_BIG);
}

/// 図形が少なくても、頂点や束縛の多い定義を並べたものは、開く前に断る。
#[test]
fn heavy_components_are_refused_before_expanding() {
    let polyline = |n: u32| {
        let points = (0..n).map(|i| p(f64::from(i), f64::from(i % 7)));
        Geometry::Polyline(Polyline::new(points.collect(), false))
    };
    let placed = |contents: Geometry, bindings: usize, count: usize| {
        let mut doc = Document::new();
        let contents = vec![Entity::new(contents, LayerId::ZERO)];
        let define = DefineComponent::new("TEST", "重い", Point2::ORIGIN, contents.clone());
        doc.apply(Box::new(define)).expect("定義");
        let def = doc.definitions().by_name("重い").expect("ある");
        let expr = parse("1 + 2").expect("式");
        let bindings = vec![Binding::new(0, Slot::PolylineVx(0), expr); bindings];
        let origin = Point2::ORIGIN;
        let bind = SetDefinitionContents::with_bindings("TEST", def, origin, contents, bindings);
        doc.apply(Box::new(bind)).expect("束縛");
        let part = Geometry::Instance(Instance::new(def, Placement::at(origin)));
        let parts = vec![Entity::new(part, LayerId::ZERO); count];
        let add = AddEntities::many("TEST", parts);
        doc.apply(Box::new(add)).expect("配置");
        doc
    };
    for doc in [
        placed(polyline(10_000), 0, 2_400),
        placed(polyline(2), 10_000, 1_000),
    ] {
        let started = std::time::Instant::now();
        assert_eq!(encode(&doc, &all(&doc), None), Err(TOO_BIG.to_owned()));
        let text = wrap(&payload(&write_to_bytes(&doc)));
        assert_eq!(decode(&text).expect_err("断る"), TOO_BIG);
        // 開いてしまうと、最適化なしのビルドでは何十秒もかかる。
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }

    // 頂点の多い 1 本や、数の多いふつうの図面は写せる。
    let long = drawing(vec![polyline(200_000)]);
    let many = drawing(vec![line(p(1.0, 2.0), p(5.0, 7.0)); 100_000]);
    let doors = placed(polyline(20), 0, 5_000);
    for doc in [long, many, doors] {
        let clip = decode(&encoded(&doc)).expect("写せる");
        assert_eq!(clip.len(), doc.entities().len());
        assert_eq!(clip.ghost(Vec2::ZERO).len(), 1, "動かす間は枠だけ");
    }
}

/// 多すぎる図形の仮の形は、全体の枠だけにする。
#[test]
fn many_shapes_are_shown_as_a_frame() {
    let lines = (0..=MAX_GHOST).map(|_| line(p(1.0, 2.0), p(5.0, 7.0)));
    let clip = decode(&encoded(&drawing(lines.collect()))).expect("読める");
    let frame = Geometry::Polyline(Polyline::rectangle(p(2.0, 2.0), p(6.0, 7.0)));
    assert_eq!(clip.ghost(Vec2::new(1.0, 0.0)), [frame]);
}

/// 負の半径を直せずに残した部品（ほかの配置では、直すと形が変わる）も、一部の配置だけを写して貼れる。写した
/// 図面だけを見ると直せるので、読むときに直したことを知らせる。それは壊れているのとは違う。
#[test]
fn a_part_with_a_negative_radius_left_in_it_can_be_pasted() {
    use cad_core::command::{SetBinding, SetDefinitionParams};
    use cad_core::component::{ParamDecl, Value};
    use cad_core::geom::Arc;
    use cad_core::native::read::LEFT_NEGATIVE;

    let mut doc = Document::new();
    let arc = Geometry::Arc(Arc::new(p(3.0, 4.0), 8.5, 0.5, 2.0));
    let contents = vec![Entity::new(arc, LayerId::ZERO)];
    let define = DefineComponent::new("TEST", "弧", Point2::ORIGIN, contents);
    doc.apply(Box::new(define)).expect("定義");
    let def = doc.definitions().by_name("弧").expect("作った");
    let params = vec![ParamDecl::number("半径", 2.0)];
    doc.apply(Box::new(SetDefinitionParams::new("TEST", def, params)))
        .expect("宣言");
    let radius = Binding::new(0, Slot::ArcR, parse("半径").expect("解析"));
    doc.apply(Box::new(SetBinding::new("TEST", def, radius)))
        .expect("束縛");
    // 使える半径の配置と、使えずに書いてある半径が出る配置。
    let parts = [5.0, -1.0].map(|r| {
        let mut part = Instance::new(def, Placement::at(Point2::ORIGIN));
        part.overrides.insert("半径".to_owned(), Value::Number(r));
        Entity::new(Geometry::Instance(part), LayerId::ZERO)
    });
    doc.apply(Box::new(AddEntities::many("TEST", parts.to_vec())))
        .expect("配置");
    let mut bytes = write_to_bytes(&doc);
    let written = 8.5_f64.to_le_bytes();
    let at = bytes.windows(8).position(|b| b == written).expect("半径");
    bytes[at..at + 8].copy_from_slice(&(-8.5_f64).to_le_bytes());
    let (doc, warnings) = read_with_warnings(&bytes).expect("開ける");
    assert_eq!(warnings, [LEFT_NEGATIVE]);

    let ids = all(&doc);
    for ids in [&ids[..], &ids[..1], &ids[1..]] {
        let text = encode(&doc, ids, None).expect("写せる");
        assert_eq!(decode(&text).expect("貼れる").len(), ids.len());
    }
}
