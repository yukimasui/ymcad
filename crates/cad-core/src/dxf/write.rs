//! DXF R12 の書き出し。
//!
//! # 座標の小数桁数について
//!
//! すべての座標・半径・角度は `format!("{v:.12}")`（小数点以下 12 桁固定）で書き出す。
//! 指示書の受け入れ基準は「1e-9 の精度で往復すること」だが、12 桁なら
//! 絶対誤差は高々 5e-13 程度に収まり、`tolerance::EPS_LEN`（1e-9）はもちろん
//! 要求される 1e-9 にも十分な余裕を持って収まる（実測は `dxf_roundtrip.rs` の
//! 大小の座標往復テストを参照）。固定桁数なので実装も単純で、`{}` のような
//! 可変桁数のフォーマットで「桁数が足りない場合がある」ことを心配する必要もない。

mod blocks;
mod dimension;
mod hatch;
mod linetypes;
mod names;
mod text;

pub(super) use text::is_split;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use super::encoding::CodePage;
use super::{rad_to_deg, ACAD_VERSION};
use crate::command::paste::expanded_weight;
use crate::component::{bbox_without_expanding, MAX_CONTENTS};
use crate::document::Document;
use crate::entity::{Entity, Geometry};
use crate::error::Result;
use crate::geom::{Aabb, HatchFill, Point2, Polyline};
use crate::layer::{ColorSpec, LineType};
use blocks::{Blocks, Placed};
use dimension::Dimensions;
use names::Names;

/// 書き出しの結果。
///
/// `warnings` には、DXF R12 で表現できずに近似したものの説明が入る。
/// 呼び出し側はこれをユーザーへ見せること。黙って情報を落とさないための仕組み。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WriteReport {
    /// DXF 本文。**ファイルに書くのは [`Self::bytes`]**（文字コードが違う）。
    pub text: String,
    /// 近似・欠落の警告。
    pub warnings: Vec<String>,
    /// 本文が名乗っている文字コード。ASCII だけなら `None`。
    code_page: Option<CodePage>,
}

impl WriteReport {
    /// ファイルに書くバイト列。
    #[must_use]
    pub fn bytes(&self) -> Cow<'_, [u8]> {
        match self.code_page {
            Some(page) => Cow::Owned(page.encode(&self.text)),
            None => Cow::Borrowed(self.text.as_bytes()),
        }
    }
}

/// 座標・半径・角度を書き出すときの小数桁数。モジュールドキュメント参照。
const COORD_DECIMALS: usize = 12;

/// ポリラインのふくらみを書き出すときの小数桁数。
///
/// ふくらみは弦長の半分がかかって弧の高さになる。座標と同じ 12 桁では、弦長 4000 を超えると
/// 弧の高さの誤差が座標の約束（1e-9）を上回るので、`f64` の桁を落とさないところまで書く。
const BULGE_DECIMALS: usize = 17;

/// グループコード行・値行のペアを積み上げていく単純なバッファ。
#[derive(Default)]
struct Writer {
    buf: String,
}

impl Writer {
    fn new() -> Self {
        Self::default()
    }

    /// グループコードと文字列値の 1 ペアを書く。
    fn pair(&mut self, code: i32, value: impl std::fmt::Display) {
        let _ = write!(self.buf, "{code}\n{value}\n");
    }

    /// グループコードと数値（整数）の 1 ペアを書く。
    fn pair_i32(&mut self, code: i32, value: i32) {
        self.pair(code, value);
    }

    /// グループコードと `f64` 値の 1 ペアを書く。
    fn pair_f64(&mut self, code: i32, value: f64) {
        self.pair(code, format_args!("{value:.COORD_DECIMALS$}"));
    }

    fn finish(self) -> String {
        self.buf
    }
}

/// エンティティの色（`ByLayer` なら省略、明示指定なら group 62）を書く。
fn write_entity_color(w: &mut Writer, color: ColorSpec) {
    if let ColorSpec::Aci(c) = color {
        w.pair_i32(62, i32::from(c.0));
    }
}

/// ヘッダに書くもの。
struct Header<'a> {
    /// 現在レイヤの名前。
    current_layer: &'a str,
    /// 図面の範囲。
    bbox: Aabb,
    /// 名前も文字の中身も ASCII だけなら `None`（名乗らない）。
    code_page: Option<CodePage>,
    /// 線種の刻みの倍率。実線だけなら `None`。
    linetype_scale: Option<f64>,
    /// これから先は使っていない番号。
    free_handle: u64,
}

fn write_header(w: &mut Writer, header: &Header<'_>) {
    w.pair(0, "SECTION");
    w.pair(2, "HEADER");

    w.pair(9, "$ACADVER");
    w.pair(1, ACAD_VERSION);

    if let Some(page) = header.code_page {
        w.pair(9, "$DWGCODEPAGE");
        w.pair(3, page.name());
    }

    w.pair(9, "$INSBASE");
    w.pair_f64(10, 0.0);
    w.pair_f64(20, 0.0);
    w.pair_f64(30, 0.0);

    let (min, max) = if header.bbox.is_empty() {
        (Point2::ORIGIN, Point2::ORIGIN)
    } else {
        (header.bbox.min, header.bbox.max)
    };

    w.pair(9, "$EXTMIN");
    w.pair_f64(10, min.x);
    w.pair_f64(20, min.y);
    w.pair_f64(30, 0.0);

    w.pair(9, "$EXTMAX");
    w.pair_f64(10, max.x);
    w.pair_f64(20, max.y);
    w.pair_f64(30, 0.0);

    w.pair(9, "$CLAYER");
    w.pair(8, header.current_layer);

    if let Some(scale) = header.linetype_scale {
        w.pair(9, "$LTSCALE");
        w.pair_f64(40, scale);
    }

    // 読む側が、番号の付いていない物（レイヤ・ポリラインの頂点）に番号を振るのに使う。
    // 無いと 1 から振って、図形の番号と重なるソフトがある（ezdxf）。
    w.pair(9, "$HANDSEED");
    w.pair(5, format_args!("{:X}", header.free_handle));

    w.pair(0, "ENDSEC");
}

fn write_tables(
    w: &mut Writer,
    doc: &Document,
    names: &Names,
    linetypes: &[LineType],
    dimensions: &Dimensions,
) {
    w.pair(0, "SECTION");
    w.pair(2, "TABLES");

    if !linetypes.is_empty() {
        linetypes::write_table(w, linetypes);
    }

    w.pair(0, "TABLE");
    w.pair(2, "LAYER");
    w.pair_i32(70, i32::try_from(doc.layers().len()).unwrap_or(i32::MAX));

    for (id, layer) in doc.layers().iter() {
        w.pair(0, "LAYER");
        w.pair(2, names.layer(id));
        // bit 4（値 4）= ロック中。凍結（bit 1 / 値 1）は本プロトタイプでは扱わない。
        let flags = if layer.locked { 4 } else { 0 };
        w.pair_i32(70, flags);
        // R12 の慣習: 色を負値にすると「レイヤ非表示」を表す。
        let color = i32::from(layer.color.0);
        w.pair_i32(62, if layer.visible { color } else { -color });
        w.pair(6, layer.linetype.dxf_name());
    }

    w.pair(0, "ENDTAB");

    if text::texts(doc).next().is_some() {
        text::write_style_table(w);
    }
    dimension::write_style_table(w, dimensions);
    w.pair(0, "ENDSEC");
}

/// 作図線を書き出すときの線分の長さを、図面範囲の何倍にするか。
///
/// 読み手が「実質的に無限の直線」と受け取れる程度に長く、かつ座標が
/// 桁あふれしない程度に抑える。
const XLINE_SPAN_FACTOR: f64 = 10.0;

/// 図面が空のときに使う作図線の長さ。
const XLINE_FALLBACK_SPAN: f64 = 1000.0;

/// 作図線を有限の線分へ落とすときの長さ（片側）。
///
/// 定数ではなく図面範囲から導く。極端に大きい定数を使うと、
/// 読み込んだ側で図面範囲が壊れてしまうため。
fn xline_span(bbox: Aabb) -> f64 {
    if bbox.is_empty() {
        return XLINE_FALLBACK_SPAN;
    }
    let diagonal = bbox.size().len();
    if diagonal > 0.0 {
        diagonal * XLINE_SPAN_FACTOR
    } else {
        XLINE_FALLBACK_SPAN
    }
}

/// 図形を書くのに要るもの。
struct Context<'a> {
    blocks: Blocks<'a>,
    names: Names,
    xline_span: f64,
}

/// 図面の図形の ID から作った番号に続く、まだ使っていない番号と、図形を書くあいだに増える寸法の絵。
struct Handles {
    free: u64,
    dimensions: Dimensions,
    /// 塗りの中身のブロックと、その数。
    hatch_blocks: Writer,
    hatches: usize,
    /// そのうち、輪だけを書いたものの数。
    outlined_hatches: usize,
}

/// 塗りを先にした、書く順。後に書いた図形ほど上に描かれるので、画面と同じく線の下にする。塗りの中では、
/// 塗りつぶしを模様の線より先にする（透けないので、後に書くと模様が隠れる）。
fn hatches_first<T>(
    entities: impl Iterator<Item = T>,
    entity: impl Fn(&T) -> &Entity,
) -> impl Iterator<Item = T> {
    let mut all: Vec<T> = entities.collect();
    all.sort_by_key(|e| match &entity(e).geom {
        Geometry::Hatch(h) if h.fill == HatchFill::Solid => 0,
        Geometry::Hatch(_) => 1,
        _ => 2,
    });
    all.into_iter()
}

impl Handles {
    /// 次の番号（16 進）。
    fn next(&mut self) -> String {
        let handle = format!("{:X}", self.free);
        self.free += 1;
        handle
    }
}

/// エンティティ 1 件を書く。`handle` はファイルの中で重ならない番号（16 進）。2 つ以上の図形に分けて
/// 書くものは、2 つ目からの番号を `handles` から取る。`outer` は、図形が入っているブロックの置かれ方
/// （[`blocks::Block::placed`]）。
fn write_entity(
    w: &mut Writer,
    handles: &mut Handles,
    handle: &str,
    entity: &Entity,
    cx: &Context<'_>,
    outer: Placed,
) {
    let layer_name = cx.names.layer(entity.layer);
    match &entity.geom {
        Geometry::Line(l) => {
            w.pair(0, "LINE");
            w.pair(5, handle);
            w.pair(8, layer_name);
            write_entity_color(w, entity.color);
            w.pair_f64(10, l.a.x);
            w.pair_f64(20, l.a.y);
            w.pair_f64(11, l.b.x);
            w.pair_f64(21, l.b.y);
        }
        // R12 に XLINE は存在しない（R13 以降）。十分長い LINE として書き出す（警告は `losses`）。
        Geometry::Xline(x) => {
            let a = x.point_at(-cx.xline_span);
            let b = x.point_at(cx.xline_span);
            w.pair(0, "LINE");
            w.pair(5, handle);
            w.pair(8, layer_name);
            write_entity_color(w, entity.color);
            w.pair_f64(10, a.x);
            w.pair_f64(20, a.y);
            w.pair_f64(11, b.x);
            w.pair_f64(21, b.y);
        }
        Geometry::Circle(c) => {
            w.pair(0, "CIRCLE");
            w.pair(5, handle);
            w.pair(8, layer_name);
            write_entity_color(w, entity.color);
            w.pair_f64(10, c.center.x);
            w.pair_f64(20, c.center.y);
            w.pair_f64(40, c.radius);
        }
        Geometry::Arc(a) => {
            w.pair(0, "ARC");
            w.pair(5, handle);
            w.pair(8, layer_name);
            write_entity_color(w, entity.color);
            w.pair_f64(10, a.center.x);
            w.pair_f64(20, a.center.y);
            w.pair_f64(40, a.radius);
            // 角度の変換は rad_to_deg の 1 箇所だけを通す。
            w.pair_f64(50, rad_to_deg(a.start_angle));
            w.pair_f64(51, rad_to_deg(a.end_angle));
        }
        Geometry::Polyline(p) => {
            // R12 に LWPOLYLINE は無いので POLYLINE + VERTEX* + SEQEND で書く。
            w.pair(0, "POLYLINE");
            w.pair(5, handle);
            w.pair(8, layer_name);
            write_entity_color(w, entity.color);
            write_vertices(w, layer_name, p);
        }
        Geometry::Text(t) => text::write_text(w, handles, handle, entity, t, cx),
        Geometry::Dimension(d) => {
            dimension::write_dimension(w, handles, handle, entity, d, cx, outer);
        }
        Geometry::Hatch(h) => hatch::write_hatch(w, handles, handle, entity, h, cx),
        // R12 には BLOCK / INSERT があるので、そのまま対応づけられる。
        // パラメータの置き場所は無いので、値を当てはめた形の BLOCK を指す（`Blocks`）。
        Geometry::Instance(i) => {
            let Some(block) = cx.blocks.index_of(i, outer) else {
                // 定義が見つからないインスタンスは書けない。
                // `Document` の不変条件では起こらないが、黙って壊れた DXF を
                // 吐くより何も書かないほうがよい。
                return;
            };
            w.pair(0, "INSERT");
            w.pair(5, handle);
            w.pair(8, layer_name);
            write_entity_color(w, entity.color);
            w.pair(2, cx.names.block(block));
            w.pair_f64(10, i.placement.origin.x);
            w.pair_f64(20, i.placement.origin.y);
            // 一様倍率なので 3 軸に同じ値を入れる。
            // **反転は Y の符号で表す**（AutoCAD の慣習）。R12 に反転フラグは無い。
            let sy = if i.placement.flipped {
                -i.placement.scale
            } else {
                i.placement.scale
            };
            w.pair_f64(41, i.placement.scale);
            w.pair_f64(42, sy);
            w.pair_f64(43, i.placement.scale);
            // 角度の変換は rad_to_deg の 1 箇所だけを通す。
            w.pair_f64(50, rad_to_deg(i.placement.rotation));
        }
    }
}

/// `POLYLINE` の、共通の項目より後ろ。
fn write_vertices(w: &mut Writer, layer_name: &str, p: &Polyline) {
    w.pair(66, "1"); // 後続に VERTEX が続くことを示すフラグ。
    w.pair_i32(70, if p.closed { 1 } else { 0 });
    for v in &p.vertices {
        w.pair(0, "VERTEX");
        w.pair(8, layer_name);
        w.pair_f64(10, v.point.x);
        w.pair_f64(20, v.point.y);
        // 省略時の既定が 0（直線）なので、円弧の区間だけに書く。
        if v.bulge != 0.0 {
            w.pair(42, format_args!("{:.BULGE_DECIMALS$}", v.bulge));
        }
    }
    w.pair(0, "SEQEND");
}

/// `BLOCKS` セクションの、コンポーネントの分。`ENTITIES` より**前**に置かなければならない。
///
/// R12 のリーダは順に読むので、`INSERT` が参照するブロックが後ろにあると解決できない。
///
/// 中身の番号は `handles` から順に振る。寸法の絵のブロックは、`handles` に溜まる。
fn write_blocks(w: &mut Writer, handles: &mut Handles, cx: &Context<'_>) {
    for (index, block) in cx.blocks.iter().enumerate() {
        let name = cx.names.block(index);
        w.pair(0, "BLOCK");
        w.pair(8, "0");
        w.pair(2, name);
        w.pair_i32(70, 0);
        // 基点。INSERT の挿入点にこの点が来る。
        w.pair_f64(10, block.definition.origin.x);
        w.pair_f64(20, block.definition.origin.y);
        w.pair_f64(30, 0.0);
        w.pair(3, name);

        for entity in hatches_first(block.entities.iter(), |e| e) {
            let handle = handles.next();
            write_entity(w, handles, &handle, entity, cx, block.placed);
        }

        w.pair(0, "ENDBLK");
        w.pair(8, "0");
    }
}

fn write_entities(w: &mut Writer, handles: &mut Handles, doc: &Document, cx: &Context<'_>) {
    w.pair(0, "SECTION");
    w.pair(2, "ENTITIES");

    for (id, entity) in hatches_first(doc.entities().iter(), |(_, e)| e) {
        write_entity(w, handles, &id.to_dxf_handle(), entity, cx, Placed::PLAIN);
    }

    w.pair(0, "ENDSEC");
}

/// DXF R12 で表せずに、変わるもの・失われるもの。いくつあっても、種類ごとに 1 行。
fn losses(doc: &Document, names: &Names, handles: &Handles) -> Vec<String> {
    let entities = || doc.entities().iter().map(|(_, e)| e);
    let definitions = || doc.definitions().iter().map(|(_, d)| d);
    let mut warnings = Vec::new();

    let everywhere = entities().chain(definitions().flat_map(|d| &d.entities));
    let xlines = everywhere
        .filter(|e| matches!(e.geom, Geometry::Xline(_)))
        .count();
    if xlines > 0 {
        warnings.push(format!(
            "作図線 {xlines} 本は DXF R12 に無いため、十分長い線分として書き出しました（読み戻すと線分になります）"
        ));
    }
    warnings.extend(text::losses(doc, names));
    warnings.extend(hatch::losses(handles));
    let groups: HashSet<_> = entities().filter_map(|e| e.group).collect();
    if !groups.is_empty() {
        warnings.push(format!(
            "まとまり（グループ）{} 個は、DXF に保存できません。次に開くと 1 つずつの図形になります",
            groups.len()
        ));
    }
    // コンポーネントは BLOCK / INSERT として書ける。失われるのはパラメータと式だけ。
    let parametric = definitions().filter(|d| !d.params.is_empty()).count();
    if parametric > 0 {
        warnings.push(format!(
            "コンポーネント {parametric} 件のパラメータは DXF R12 に無いため失われます\
             （形はそのまま残ります）"
        ));
    }
    warnings
}

/// 図面を DXF R12（AC1009）として書き出す。
#[must_use]
pub fn write_to_string(doc: &Document) -> WriteReport {
    // 図面の範囲（`$EXTMIN`・`$EXTMAX`）・線種の刻み（`$LTSCALE`）・作図線の長さに使う。重い図面では、部品の中身を
    // 展開せずに求める。1 つずつ開くと、100 万個ごとに 1 秒かかる。
    let bbox = match expanded_weight(doc, MAX_CONTENTS) {
        Some(_) => doc.bbox(),
        None => bbox_without_expanding(doc.entities().iter().map(|(_, e)| e), doc.definitions()),
    };
    let blocks = Blocks::new(doc);
    let names = Names::new(doc, &blocks);
    let cx = Context {
        blocks,
        names,
        xline_span: xline_span(bbox),
    };

    // 番号（グループコード 5）がファイルの中で重なると、番号で図形を引くソフトが取り違える。
    // 図面の図形は ID から作った番号のままにし、`EntityId` の無いブロックの中身は、その後ろを使う。
    let last = doc.entities().ids().map(|id| u64::from(id.index())).max();
    let mut handles = Handles {
        free: last.map_or(1, |index| index + 2),
        dimensions: Dimensions::default(),
        hatch_blocks: Writer::new(),
        hatches: 0,
        outlined_hatches: 0,
    };

    // ヘッダに空いている番号を書くので、図形を先に書いておく。
    let (mut blocks, mut entities) = (Writer::new(), Writer::new());
    write_blocks(&mut blocks, &mut handles, &cx);
    write_entities(&mut entities, &mut handles, doc, &cx);

    let mut warnings = losses(doc, &cx.names, &handles);
    warnings.extend(cx.blocks.losses());
    let linetypes = linetypes::to_define(doc);
    let code_page = cx.names.code_page;
    let header = Header {
        current_layer: cx.names.layer(doc.layers().current()),
        bbox,
        code_page,
        linetype_scale: (!linetypes.is_empty()).then(|| linetypes::scale(bbox)),
        free_handle: handles.free,
    };

    let mut w = Writer::new();
    if let Some(note) = code_page.and_then(CodePage::note) {
        w.pair(999, note);
    }
    write_header(&mut w, &header);
    write_tables(&mut w, doc, &cx.names, &linetypes, &handles.dimensions);
    // BLOCKS は ENTITIES より前。R12 のリーダは順に読むので、
    // INSERT が参照するブロックが後ろにあると解決できない。寸法の絵も、指すものより前に置く。
    w.pair(0, "SECTION");
    w.pair(2, "BLOCKS");
    w.buf.push_str(&handles.dimensions.blocks.finish());
    w.buf.push_str(&handles.hatch_blocks.finish());
    w.buf.push_str(&blocks.finish());
    w.pair(0, "ENDSEC");
    w.buf.push_str(&entities.finish());
    w.pair(0, "EOF");

    WriteReport {
        text: w.finish(),
        warnings,
        code_page,
    }
}

/// 図面を DXF R12 としてファイルへ書き出す。
///
/// 書き込みは**アトミック**。失敗しても `path` は元の内容のまま残る
/// （[`crate::atomic_write`] を参照）。
///
/// # Errors
///
/// 書いても開けないファイルになる図面の場合 [`CadError::Unsavable`]（書く前に断る）。
/// ファイルの書き込みに失敗した場合 [`CadError::Io`]。
///
/// [`CadError::Unsavable`]: crate::CadError::Unsavable
/// [`CadError::Io`]: crate::CadError::Io
pub fn write_to_file(doc: &Document, path: &Path) -> Result<Vec<String>> {
    crate::integrity::check_document(doc)?;
    let report = write_to_string(doc);
    crate::atomic_write::write_atomic(path, &report.bytes())?;
    Ok(report.warnings)
}
