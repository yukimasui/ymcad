//! 大きな図面を、乱数の種を決めて作る（速さを測る・前と後の結果を比べるため）。
//!
//! 図形の密度は数によらず同じにする（用紙を広げる）。ほとんどは水平・垂直の短い線で、たまに用紙を横切る
//! 長い線がある。

use cad_core::command::{
    AddEntities, AddLayer, Command, DefineComponent, InsertInstance, MacroCommand,
    SetLayerProperties,
};
use cad_core::component::Placement;
use cad_core::dimension::{DimShape, DimStyle, Dimension};
use cad_core::geom::{
    Arc, Circle, Hatch, HatchFill, HatchLine, Line, Point2, PolyVertex, Polyline, Vec2,
};
use cad_core::{AciColor, Document, Entity, Geometry, LayerId, Text};

use super::Lcg;

/// 図形 1 つあたりの用紙の広さの平方根。
const PITCH: f64 = 100.0;

/// 図面の中身。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contents {
    /// 線分だけ。
    Lines,
    /// 線分・円・円弧・ポリライン（角丸の四角と、弧の混ざった折れ線）。
    Curves,
    /// `Curves` に、文字・寸法・塗りが 1 割混ざる。
    Mixed,
    /// 中身が 10 個のコンポーネントの配置だけ。
    Instances,
    /// `Curves` を 200 枚のレイヤに分け、1 割は隠す。
    Layers,
}

impl Contents {
    pub const ALL: [Self; 5] = [
        Self::Lines,
        Self::Curves,
        Self::Mixed,
        Self::Instances,
        Self::Layers,
    ];
}

/// `count` 個の図形の図面。用紙は原点を左下とする正方形で、一辺は [`side`]。
pub fn drawing(contents: Contents, count: u32, seed: u32) -> Document {
    let mut rng = Lcg::new(seed);
    let mut doc = Document::new();
    let layer_count = if contents == Contents::Layers { 200 } else { 6 };
    let mut layers = vec![LayerId::ZERO];
    for i in 1..layer_count {
        let color = AciColor(u8::try_from(i % 7 + 1).expect("1〜7"));
        doc.apply(Box::new(AddLayer::new(format!("L{i:03}"), color)))
            .expect("レイヤを足せる");
        layers.push(doc.layers().iter().last().expect("足した").0);
    }
    if contents == Contents::Instances {
        place_instances(&mut doc, count, &mut rng);
        return forget_history(doc);
    }
    let side = side(count);
    let entities = (0..count).map(|_| {
        let geom = shape(contents, side, &mut rng);
        let layer = layers[usize::try_from(rng.below(layer_count)).expect("枚数")];
        Entity::new(geom, layer)
    });
    let entities = entities.collect();
    doc.apply(Box::new(AddEntities::many("TEST", entities)))
        .expect("図形を足せる");
    if contents == Contents::Layers {
        for layer in layers.iter().skip(1).step_by(10) {
            let hide = SetLayerProperties::new(*layer).visible(false);
            doc.apply(Box::new(hide)).expect("隠せる");
        }
    }
    forget_history(doc)
}

/// 開いた直後の図面と同じく、履歴を持たない形にする。
fn forget_history(doc: Document) -> Document {
    let bytes = cad_core::native::write::write_to_bytes(&doc);
    cad_core::native::read::read_from_bytes(&bytes).expect("読み直せる")
}

/// 用紙の一辺。
pub fn side(count: u32) -> f64 {
    f64::from(count).sqrt() * PITCH
}

fn place_instances(doc: &mut Document, count: u32, rng: &mut Lcg) {
    let mut ids = Vec::new();
    for i in 0..5 {
        let parts = (0..10).map(|_| {
            let geom = curve_or_line(PITCH, rng);
            Entity::new(geom, LayerId::ZERO)
        });
        let name = format!("部品{i}");
        let define = DefineComponent::new(
            "COMPONENT",
            &name,
            Point2::ORIGIN,
            parts.collect::<Vec<_>>(),
        );
        doc.apply(Box::new(define)).expect("定義できる");
        ids.push(doc.definitions().by_name(&name).expect("作った"));
    }
    let side = side(count * 10);
    let places = (0..count).map(|_| -> Box<dyn Command> {
        let at = point(side, rng);
        let turn = f64::from(rng.below(4)) * std::f64::consts::FRAC_PI_2;
        let placement = Placement::new(at, turn, 1.0, false).expect("置ける");
        let def = ids[usize::try_from(rng.below(5)).expect("5 未満")];
        Box::new(InsertInstance::new("INSERT", def, placement, LayerId::ZERO))
    });
    let places = places.collect();
    doc.apply(Box::new(MacroCommand::new("TEST", places)))
        .expect("置ける");
}

fn point(side: f64, rng: &mut Lcg) -> Point2 {
    Point2::new(rng.next_f64(0.0, side), rng.next_f64(0.0, side))
}

fn shape(contents: Contents, side: f64, rng: &mut Lcg) -> Geometry {
    match contents {
        Contents::Lines => Geometry::Line(line(side, rng)),
        Contents::Mixed if rng.below(10) == 0 => annotation(side, rng),
        _ => curve_or_line(side, rng),
    }
}

fn line(side: f64, rng: &mut Lcg) -> Line {
    let a = point(side, rng);
    let length = if rng.below(200) == 0 {
        rng.next_f64(0.0, side)
    } else {
        rng.next_f64(2.0, 150.0)
    };
    let angle = if rng.below(5) == 0 {
        rng.next_f64(0.0, std::f64::consts::TAU)
    } else {
        f64::from(rng.below(4)) * std::f64::consts::FRAC_PI_2
    };
    Line::new(a, a + Vec2::from_angle(angle) * length)
}

fn curve_or_line(side: f64, rng: &mut Lcg) -> Geometry {
    let at = point(side, rng);
    match rng.below(10) {
        0..=3 => Geometry::Line(line(side, rng)),
        4 => Geometry::Circle(Circle::new(at, rng.next_f64(1.0, 40.0))),
        5 | 6 => {
            let start = rng.next_f64(0.0, std::f64::consts::TAU);
            let end = start + rng.next_f64(0.3, 5.0);
            Geometry::Arc(Arc::new(at, rng.next_f64(1.0, 60.0), start, end))
        }
        7 => Geometry::Polyline(rounded(
            at,
            rng.next_f64(10.0, 80.0),
            rng.next_f64(10.0, 60.0),
        )),
        8 => {
            let to = |dx: f64, dy: f64| at + Vec2::new(dx, dy);
            let (w, h) = (rng.next_f64(5.0, 60.0), rng.next_f64(5.0, 60.0));
            let corners = vec![at, to(w, 0.0), to(w, h), to(0.0, h)];
            Geometry::Polyline(Polyline::new(corners, true))
        }
        _ => {
            let mut corner = at;
            let vertices = (0..6).map(|i| {
                corner += Vec2::new(rng.next_f64(-30.0, 40.0), rng.next_f64(-30.0, 40.0));
                let bulge = if i % 2 == 0 {
                    rng.next_f64(-0.8, 0.8)
                } else {
                    0.0
                };
                PolyVertex::new(corner, bulge)
            });
            Geometry::Polyline(Polyline::with_bulges(vertices.collect(), false))
        }
    }
}

/// 角丸の四角。
fn rounded(at: Point2, w: f64, h: f64) -> Polyline {
    Polyline::rounded_rectangle(at, at + Vec2::new(w, h), w.min(h) * 0.2).expect("丸められる")
}

fn annotation(side: f64, rng: &mut Lcg) -> Geometry {
    let at = point(side, rng);
    match rng.below(10) {
        0..=4 => {
            let words = ["部屋 1", "GL+100", "φ20 キリ", "2-M8 深さ 15"];
            let word = words[usize::try_from(rng.below(4)).expect("4 未満")];
            Geometry::Text(Text::new(at, 10.0, word))
        }
        5..=7 => {
            let b = at + Vec2::new(rng.next_f64(30.0, 150.0), 0.0);
            let shape = DimShape::Linear {
                a: at,
                b,
                angle: Some(0.0),
                line_at: at + Vec2::new(0.0, 20.0),
            };
            Geometry::Dimension(Box::new(Dimension::new(shape, DimStyle::default())))
        }
        n => {
            let ring = rounded(at, rng.next_f64(20.0, 80.0), rng.next_f64(20.0, 80.0));
            let fill = if n == 8 {
                HatchFill::Solid
            } else {
                HatchFill::Lines(vec![HatchLine::parallel(
                    Point2::ORIGIN,
                    std::f64::consts::FRAC_PI_4,
                    5.0,
                )])
            };
            Geometry::Hatch(Hatch::new(vec![ring], fill).expect("塗れる"))
        }
    }
}

/// 幅 24、文字の高さ 2.5 の寸法を 1 万個並べた図面。4 個に 1 個は、直径・角度・文字の入らない狭いもの。
pub fn ten_thousand_dimensions() -> Document {
    let entities = (0..10_000_u32).map(|i| {
        let (column, row) = (f64::from(i % 100), f64::from(i / 100));
        let a = Point2::new((column - 50.0) * 30.0, (row - 50.0) * 12.0);
        let at = |x: f64, y: f64| Point2::new(a.x + x, a.y + y);
        let linear = |width: f64| DimShape::Linear {
            a,
            b: at(width, 0.0),
            angle: Some(0.0),
            line_at: at(0.0, 5.0),
        };
        let shape = match i % 16 {
            0 => DimShape::Diameter {
                center: a,
                on: at(4.0, 2.0),
            },
            4 => DimShape::Angular {
                vertex: a,
                a: at(6.0, 0.0),
                b: at(4.0, 4.0),
                arc_at: at(6.0, 2.0),
            },
            8 | 12 => linear(2.0),
            _ => linear(24.0),
        };
        let dim = Dimension::new(shape, DimStyle::default());
        Entity::new(Geometry::Dimension(Box::new(dim)), LayerId::ZERO)
    });
    let mut doc = Document::new();
    doc.apply(Box::new(AddEntities::many("TEST", entities.collect())))
        .expect("追加できる");
    doc
}
