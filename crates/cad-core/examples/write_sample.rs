//! 検証用のサンプル図面を書き出す。
//!
//! `tools/validate_ymc.py` と `tools/validate_dxf_r12.py` に食わせるための
//! ファイルを作る。**Rust 側のラウンドトリップテストとは別のロジック**で
//! 検査させるのが目的なので、書き出しは本番と同じ経路を通す。
//!
//! ```sh
//! cargo run -p cad-core --example write_sample -- out.ymc
//! python3 tools/validate_ymc.py out.ymc --expect arc=1,xline=1,polyline=1,polyline_arcs=1,text=10,dimension=7,hatch=2
//! ```
//!
//! 拡張子が `.dxf` なら DXF R12、`.pdf` / `.svg` なら A3 横の紙に合わせた PDF / SVG として書き出す。

use std::f64::consts::FRAC_PI_2;
use std::path::PathBuf;
use std::process::ExitCode;

use cad_core::command::{
    AddEntities, AddLayer, CreateGroup, DefineComponent, InsertInstance, SetBinding,
    SetDefinitionParams, SetDrawingSettings, SetInstanceOverride, SetLayerProperties,
};
use cad_core::component::{Binding, ParamDecl, Placement, Slot};
use cad_core::dimension::{ArrowShape, DimShape, DimStyle, Dimension, TextPlace};
use cad_core::expr::{parse, ParamType, Value};
use cad_core::geom::{
    Arc, Circle, Hatch, HatchFill, HatchLine, Line, Point2, PolyVertex, Polyline, Vec2, Xline,
};
use cad_core::layer::LineType;
use cad_core::pdf::{self, Ink, Paper, Pen, Placed, Sheet, SvgSize, Zoom};
use cad_core::settings::DrawingSettings;
use cad_core::text::{HAlign, TextAlign, VAlign};
use cad_core::{
    AciColor, ColorSpec, Document, Entity, EntityId, Geometry, Instance, LayerId, Text,
};

fn main() -> ExitCode {
    let Some(arg) = std::env::args().nth(1) else {
        eprintln!("使い方: write_sample <出力パス（.ymc / .dxf / .pdf / .svg）>");
        return ExitCode::FAILURE;
    };
    let path = PathBuf::from(arg);

    let doc = match build() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("図面を組み立てられませんでした: {e}");
            return ExitCode::FAILURE;
        }
    };

    let is = |extension: &str| {
        path.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    };

    let result = if is("pdf") {
        on_paper(&doc, &path, |sheet| pdf::write(sheet, "見本"))
    } else if is("svg") {
        on_paper(&doc, &path, |sheet| {
            pdf::write_svg(sheet, "見本", SvgSize::Paper, true).into_bytes()
        })
    } else if is("dxf") {
        cad_core::dxf::write::write_to_file(&doc, &path).map(|warnings| {
            for w in warnings {
                eprintln!("警告: {w}");
            }
        })
    } else {
        cad_core::native::write::write_to_file(&doc, &path)
    };

    match result {
        Ok(()) => {
            println!("書き出しました: {}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("書き出しに失敗しました: {e}");
            ExitCode::FAILURE
        }
    }
}

/// A3 横の紙に合わせて、`write` の形で書く。
fn on_paper(
    doc: &Document,
    path: &std::path::Path,
    write: impl Fn(&Sheet) -> Vec<u8>,
) -> cad_core::Result<()> {
    let area = doc.shown_bbox();
    let paper = Paper::new(420.0, 297.0);
    let placed = Placed::new(area, paper, 10.0, Zoom::Fit, true)
        .map_err(|e| cad_core::CadError::Io(e.to_string()))?;
    let pen = Pen {
        width: 0.18,
        ink: Ink::Color,
    };
    let sheet = Sheet::new(doc, placed, pen, false);
    std::fs::write(path, write(&sheet)).map_err(|e| cad_core::CadError::Io(e.to_string()))
}

/// 全変種・全属性・グループ・日本語名を含む図面。
fn build() -> cad_core::Result<Document> {
    let mut doc = Document::new();

    doc.apply(Box::new(
        SetLayerProperties::new(LayerId::ZERO).linetype(LineType::Center),
    ))?;

    doc.apply(Box::new(AddLayer::new("壁 outer".to_owned(), AciColor(1))))?;
    let walls = doc
        .layers()
        .by_name("壁 outer")
        .ok_or(cad_core::CadError::LayerNotFound)?;

    doc.apply(Box::new(AddLayer::new("補助線".to_owned(), AciColor(5))))?;
    let helper = doc
        .layers()
        .by_name("補助線")
        .ok_or(cad_core::CadError::LayerNotFound)?;
    doc.apply(Box::new(
        SetLayerProperties::new(helper)
            .visible(false)
            .locked(true)
            .linetype(LineType::Hidden),
    ))?;

    let xline = Xline::new(Point2::new(1.0, 2.0), Vec2::new(3.0, 4.0))
        .ok_or(cad_core::CadError::DegenerateGeometry("作図線"))?;

    let mut circle = Entity::new(
        Geometry::Circle(Circle::new(Point2::new(5.0, 5.0), 2.5)),
        walls,
    );
    circle.color = ColorSpec::Aci(AciColor(4));

    doc.apply(Box::new(AddEntities::many(
        "SAMPLE",
        vec![
            Entity::new(
                Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(10.0, 0.0))),
                LayerId::ZERO,
            ),
            circle,
            Entity::new(
                Geometry::Arc(Arc::new(Point2::new(1.0, 1.0), 3.0, 0.25, 2.75)),
                walls,
            ),
            Entity::new(Geometry::Xline(xline), helper),
            Entity::new(
                Geometry::Polyline(Polyline::new(
                    vec![
                        Point2::new(0.0, 0.0),
                        Point2::new(1.0, 2.0),
                        Point2::new(3.0, 1.0),
                    ],
                    true,
                )),
                LayerId::ZERO,
            ),
            // 円弧の区間つき（形式 v4 以降）。右端が外へ出る半円、上の辺がへこむ弧、
            // 閉じる区間も円弧。正負と、割り切れない値を混ぜる。
            Entity::new(
                Geometry::Polyline(Polyline::with_bulges(
                    vec![
                        PolyVertex::new(Point2::new(20.0, 0.0), 0.0),
                        PolyVertex::new(Point2::new(26.0, 0.0), 1.0),
                        PolyVertex::new(Point2::new(26.0, 4.0), -0.25),
                        PolyVertex::new(Point2::new(20.0, 4.0), 1.0 / 3.0),
                    ],
                    true,
                )),
                LayerId::ZERO,
            ),
        ],
    )))?;

    // 先頭 2 つをグループにする。
    let ids: Vec<EntityId> = doc.entities().ids().take(2).collect();
    doc.apply(Box::new(CreateGroup::new("GROUP", "外周 ring", ids)))?;

    // ---- コンポーネント（形式 v2 以降） ----
    //
    // 入れ子・反転・回転・倍率を混ぜて、検証スクリプトに一通り通させる。
    let inner_contents = vec![
        Entity::new(
            Geometry::Line(Line::new(Point2::new(0.0, 0.0), Point2::new(4.0, 0.0))),
            walls,
        ),
        Entity::new(
            Geometry::Circle(Circle::new(Point2::new(2.0, 0.0), 1.0)),
            LayerId::ZERO,
        ),
    ];
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "内部品",
        Point2::new(1.0, 0.0),
        inner_contents,
    )))?;
    let inner = doc
        .definitions()
        .by_name("内部品")
        .ok_or(cad_core::CadError::DefinitionNotFound)?;

    // ---- パラメータと束縛（形式 v3 以降） ----
    let params = vec![
        ParamDecl::number("幅", 4.0).with_range(1.0, 100.0),
        ParamDecl::boolean("反転", false),
        ParamDecl::choice("種別", vec!["引違い".to_owned(), "開き".to_owned()])
            .ok_or(cad_core::CadError::DegenerateGeometry("選択肢"))?,
        ParamDecl {
            name: "半幅".to_owned(),
            ty: ParamType::Number,
            default: parse("幅 / 2").map_err(|_| cad_core::CadError::DegenerateGeometry("式"))?,
            range: None,
        },
    ];
    doc.apply(Box::new(SetDefinitionParams::new("PARAM", inner, params)))?;
    for (entity, slot, src) in [
        (0usize, Slot::LineBx, "if 反転 then 半幅 else 幅"),
        (1usize, Slot::CircleR, "max(幅 / 4, 0.5)"),
    ] {
        let expr = parse(src).map_err(|_| cad_core::CadError::DegenerateGeometry("式"))?;
        doc.apply(Box::new(SetBinding::new(
            "BIND",
            inner,
            Binding::new(entity, slot, expr),
        )))?;
    }

    // 入れ子。中の 1 つは値を変えてある。
    let turned = Placement::new(Point2::new(8.0, 0.0), 0.5, 2.0, true)
        .map_err(|_| cad_core::CadError::DegenerateGeometry("配置"))?;
    let mut wide = Instance::new(inner, Placement::at(Point2::new(0.0, 5.0)));
    wide.overrides.insert("幅".to_owned(), Value::Number(8.0));
    let nested = [Instance::new(inner, turned), wide];
    let nested = nested.map(|i| Entity::new(Geometry::Instance(i), LayerId::ZERO));
    doc.apply(Box::new(DefineComponent::new(
        "COMPONENT",
        "外 assembly",
        Point2::ORIGIN,
        nested.to_vec(),
    )))?;
    let outer = doc
        .definitions()
        .by_name("外 assembly")
        .ok_or(cad_core::CadError::DefinitionNotFound)?;

    // 値を変えて置いたもの。同じ値を 2 つと、違う値を 1 つ（DXF では、形ごとに 1 つの BLOCK になる）。
    for (y, width) in [(0.0, 8.0), (10.0, 8.0), (20.0, 12.5)] {
        doc.apply(Box::new(InsertInstance::new(
            "INSERT",
            inner,
            Placement::at(Point2::new(30.0, y)),
            walls,
        )))?;
        // 直前に置いたインスタンスへ上書きを付ける。
        if let Some(last) = doc.entities().ids().last() {
            doc.apply(Box::new(SetInstanceOverride::set(
                "PARAM",
                last,
                "幅",
                Value::Number(width),
            )))?;
        }
    }
    doc.apply(Box::new(InsertInstance::new(
        "INSERT",
        outer,
        Placement::new(Point2::new(50.0, 10.0), 1.25, 0.5, true)
            .map_err(|_| cad_core::CadError::DegenerateGeometry("配置"))?,
        LayerId::ZERO,
    )))?;

    // ---- 文字（形式 v5 以降） ----
    doc.apply(Box::new(AddEntities::many("TEXT", texts(walls))))?;

    // ---- 寸法（形式 v6 以降） ----
    doc.apply(Box::new(AddEntities::many("DIM", dimensions(walls))))?;

    // ---- 塗り（形式 v7 以降） ----
    doc.apply(Box::new(AddEntities::many("HATCH", hatches(walls)?)))?;

    // ---- 図面の設定（形式 v6 以降） ----
    doc.set_current_layer(walls)?;
    let dim_style = DimStyle {
        scale: 50.0,
        ..DimStyle::default()
    };
    doc.apply(Box::new(SetDrawingSettings::new(
        "DIM",
        DrawingSettings {
            dim_style: Some(dim_style),
        },
    )))?;

    Ok(doc)
}

/// 丸い穴のある塗りつぶしと、れんが積みの模様（実線の横目地と、1 段ごとにずれる縦目地）。
fn hatches(layer: LayerId) -> cad_core::Result<Vec<Entity>> {
    let p = Point2::new;
    let hole = |x| PolyVertex::new(p(x, -45.0), 1.0);
    let solid = Hatch::new(
        vec![
            Polyline::rectangle(p(0.0, -50.0), p(20.0, -40.0)),
            Polyline::with_bulges(vec![hole(13.0), hole(7.0)], true),
        ],
        HatchFill::Solid,
    )?;
    let joints = HatchLine {
        angle: FRAC_PI_2,
        base: p(30.0, -50.0),
        offset: Vec2::new(-2.0, 1.0),
        dashes: vec![1.0, -1.0],
    };
    let bricks = Hatch::new(
        vec![Polyline::rectangle(p(30.0, -50.0), p(50.0, -40.0))],
        HatchFill::Lines(vec![HatchLine::parallel(p(30.0, -50.0), 0.0, 1.0), joints]),
    )?;
    let geoms = [solid, bricks].map(|h| Entity::new(Geometry::Hatch(h), layer));
    Ok(geoms.to_vec())
}

/// 全種類の寸法。狭いもの・縦・斜め・桁区切り・ひな形・動かした文字・線の間の文字を混ぜる。
fn dimensions(layer: LayerId) -> Vec<Entity> {
    let p = Point2::new;
    let linear = |a, b, angle, line_at| DimShape::Linear {
        a,
        b,
        angle,
        line_at,
    };
    let (center, on) = (p(20.0, -20.0), p(26.0, -12.0));
    let shapes = [
        linear(p(0.0, 0.0), p(12.5, 0.0), None, p(0.0, -8.0)),
        linear(p(12.5, 0.0), p(14.0, 0.0), Some(0.0), p(0.0, -8.0)),
        linear(p(0.0, 0.0), p(3.0, 25.0), Some(FRAC_PI_2), p(-8.0, 0.0)),
        linear(p(30.0, 0.0), p(50.0, 10.0), None, p(30.0, -8.0)),
        DimShape::Radius { center, on },
        DimShape::Diameter { center, on },
        DimShape::Angular {
            vertex: p(40.0, -30.0),
            a: p(60.0, -30.0),
            b: p(55.0, -15.0),
            arc_at: p(65.0, -28.0),
        },
    ];
    let mut dims = shapes.map(|shape| Dimension::new(shape, DimStyle::default()));
    dims[0].text = Some("4-<> 穴あけ".to_owned());
    dims[2].text_at = Some(p(-8.0, 30.0));
    dims[3].style = DimStyle {
        arrow: ArrowShape::Dot,
        measure_factor: 1000.0,
        thousands: true,
        trim_zeros: false,
        text_place: TextPlace::Between,
        ..DimStyle::default()
    };
    // 形式 v8 以降。
    dims[6].style.text_place = TextPlace::Level;
    dims[5] = dims[5].with_text_at(p(35.0, -5.0));
    dims.map(|d| Entity::new(Geometry::Dimension(Box::new(d)), layer))
        .to_vec()
}

/// 9 通りの揃えと、何行もあって回した文字。DXF で書き方の変わる記号も混ぜる。
fn texts(layer: LayerId) -> Vec<Entity> {
    let mut texts = Vec::new();
    for (x, h) in [
        (0.0, HAlign::Left),
        (15.0, HAlign::Center),
        (30.0, HAlign::Right),
    ] {
        for (y, v) in [
            (30.0, VAlign::Top),
            (35.0, VAlign::Middle),
            (40.0, VAlign::Baseline),
        ] {
            texts.push(Text {
                align: TextAlign::new(h, v),
                ..Text::new(Point2::new(x, y), 1.5, "玄関 R45°")
            });
        }
    }
    texts.push(Text {
        rotation: 0.5,
        align: TextAlign::new(HAlign::Center, VAlign::Middle),
        width_factor: 0.8,
        line_spacing: 1.25,
        wrap_width: Some(12.0),
        ..Text::new(
            Point2::new(45.0, 35.0),
            2.0,
            "仕上げ: ビニルクロス\n\nφ30 ±0.5 100%",
        )
    });
    let entity = |text| Entity::new(Geometry::Text(text), layer);
    texts.into_iter().map(entity).collect()
}
