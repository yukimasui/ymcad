//! 絵のブロックがある寸法を、寸法の図形にする（ADR-0085）。

use std::collections::HashMap;

use super::{is_xref, BlockTable, Converter, Owner};
use crate::component::Placement;
use crate::dimension::DimStyle;
use crate::dxf::read::dimension::{Picture, Proposal};
use crate::dxf::read::range::{is_insert_sound, is_point_sound};
use crate::dxf::read::xform::{transform_geometry, Affine, Shape};
use crate::dxf::read::{BlockRecord, InsertRecord, RawEntity, RawShape};
use crate::entity::{Entity, Geometry};
use crate::geom::tolerance::{eq_len, is_zero_len, lt_len};
use crate::geom::{Circle, Hatch, HatchFill, Point2, Polyline, Vec2};
use crate::layer::ColorSpec;

/// 1 つのブロックの置かれ方の種類の上限。これより多い向きや倍率で置いたブロックの寸法は、絵のまま読む。
const MAX_PLACEMENTS: usize = 64;

/// ブロック（の名前の番号）→ 図面での置かれ方（倍率・向き・反転。場所は原点）。
///
/// ymcad のコンポーネントの寸法は、置いた大きさで測り直すので、どう置いてあるかで、作る寸法が変わる。
/// [`MAX_PLACEMENTS`] を超えたブロックは、空。
pub(super) type Placements = HashMap<usize, Vec<Placement>>;

/// ブロックの置かれ方を、図面から順にたどって集める。`order` は内側が先の順。
///
/// 図面に置いていないブロックは、そのままの大きさで 1 つ置いたとみなす。
pub(super) fn placements(
    table: &BlockTable<'_>,
    drawing: &[RawEntity],
    order: &[&BlockRecord],
) -> Placements {
    let has_dimension = |raw: &RawEntity| matches!(raw.shape, RawShape::Picture(_, Some(_)));
    let mut contents = order.iter().flat_map(|b| &b.contents.entities);
    if !contents.any(has_dimension) {
        return Placements::new();
    }
    let mut found: HashMap<usize, Vec<Affine>> = HashMap::new();
    let add = |found: &mut HashMap<usize, Vec<Affine>>, raws: &[RawEntity], outer: &[Affine]| {
        for raw in raws {
            let RawShape::Insert(rec) = &raw.shape else {
                continue;
            };
            if !table.blocks.contains_key(&rec.key) {
                continue;
            }
            let ways = found.entry(rec.key).or_default();
            for outer in outer {
                let total = (*outer * rec.xform(Point2::ORIGIN).matrix(Vec2::ZERO)).linear();
                if ways.len() <= MAX_PLACEMENTS && !ways.iter().any(|w| w.is_like(total)) {
                    ways.push(total);
                }
            }
        }
    };
    add(&mut found, drawing, &[Affine::IDENTITY]);
    let mut out = Placements::new();
    for block in order.iter().rev() {
        let ways = found.remove(&block.key).unwrap_or_default();
        let ways = if ways.is_empty() {
            vec![Affine::IDENTITY]
        } else {
            ways
        };
        add(&mut found, &block.contents.entities, &ways);
        // 縦横の倍率が違う置かれ方では、中身を展開するので、定義の寸法は出ない。
        let similar = ways.iter().filter_map(|w| w.placement(Point2::ORIGIN));
        let mut similar: Vec<Placement> = similar.collect();
        if ways.len() > MAX_PLACEMENTS {
            similar.clear();
        } else if similar.is_empty() {
            similar.push(Placement::at(Point2::ORIGIN));
        }
        out.insert(block.key, similar);
    }
    out
}

/// 絵の部品の、レイヤと色。
type Look = (usize, ColorSpec);

impl Converter<'_> {
    /// 寸法 1 つを、寸法の図形にする。絵と同じに見えなければ `None`（絵を線と文字にする）。
    ///
    /// `stack` は、中身を読んでいるブロックの番号。展開の外だけで呼ぶ。
    pub(super) fn dimension(
        &mut self,
        rec: &InsertRecord,
        proposal: &Proposal,
        raw: &RawEntity,
        stack: &[usize],
    ) -> Option<Entity> {
        let here = [Placement::at(Point2::ORIGIN)];
        let placements = match stack {
            [] => &here[..],
            [block, ..] => self.placements.get(block)?,
        };
        let own = self.look(raw);
        let mut picture = Picture::default();
        let mut looks = Vec::new();
        if let Some(block) = self.table.blocks.get(&rec.key).copied() {
            if stack.contains(&rec.key) || !self.can_place(block, rec) {
                return None;
            }
            let outside = self.owner.replace(Owner {
                layer: own.0,
                color: own.1,
                is_picture: true,
            });
            let m = rec.xform(block.base).matrix(Vec2::ZERO);
            let is_whole = self.gather(block, m, &mut picture, &mut looks, 0);
            self.owner = outside;
            if !is_whole {
                return None;
            }
        }
        let (dim, look) = if picture.is_empty() {
            let color = proposal.color().unwrap_or(own.1);
            (proposal.without_picture(placements)?, (own.0, color))
        } else {
            // 寸法の図形は、1 つのレイヤと 1 つの色しか持てない。
            let shown = |look: &Look| match look.1 {
                ColorSpec::ByLayer => (look.0, self.layers[look.0].1),
                ColorSpec::Aci(color) => (look.0, color),
            };
            let first = *looks.first()?;
            if looks.iter().any(|look| shown(look) != shown(&first)) {
                return None;
            }
            (proposal.with_picture(&picture, placements)?, first)
        };
        let mut entity = Entity::new(Geometry::Dimension(Box::new(dim)), self.layers[look.0].0);
        entity.color = look.1;
        Some(entity)
    }

    /// 参照先の中身を、図面の範囲に、潰れずに置けるか。
    fn can_place(&self, block: &BlockRecord, rec: &InsertRecord) -> bool {
        let contents = self.reaches.of(block.key).unwrap_or(0.0);
        !is_xref(block)
            && is_point_sound(block.base)
            && is_insert_sound(rec, contents)
            && !is_zero_len(rec.sx)
            && !is_zero_len(rec.sy)
            && rec.items() == 1
    }

    /// ブロックの中身を平らにして、絵に足す。欠けた所があるか、寸法の絵に見えなければ `false`。
    fn gather(
        &mut self,
        block: &BlockRecord,
        m: Affine,
        picture: &mut Picture,
        looks: &mut Vec<Look>,
        depth: usize,
    ) -> bool {
        /// 矢印のブロックで 1 段。自分を指すブロックも、ここで止まる。
        const MAX_DEPTH: usize = 4;
        let tally = &block.contents.tally;
        let lost = tally.broken.count() + tally.oblique.count() + tally.too_many.count();
        if lost > 0 || depth > MAX_DEPTH || matches!(m.shape(), Shape::Degenerate) {
            return false;
        }
        block.contents.entities.iter().all(|raw| {
            if !picture.visit() {
                return false;
            }
            let geoms = match &raw.shape {
                RawShape::Geom(geom) => std::slice::from_ref(geom),
                RawShape::Lines(lines) => lines,
                RawShape::Picture(..) => return false,
                RawShape::Insert(rec) => {
                    let inner = self.table.blocks.get(&rec.key).copied();
                    let Some(inner) = inner.filter(|inner| self.can_place(inner, rec)) else {
                        return false;
                    };
                    let (layer, color) = self.look(raw);
                    let outside = self.owner.replace(Owner {
                        layer,
                        color,
                        is_picture: false,
                    });
                    let m = m * rec.xform(inner.base).matrix(Vec2::ZERO);
                    let is_whole = self.gather(inner, m, picture, looks, depth + 1);
                    self.owner = outside;
                    return is_whole;
                }
            };
            let look = self.look(raw);
            geoms.iter().all(|geom| {
                looks.push(look);
                let Some(geom) = drawn(geom, raw.looks.width) else {
                    return false;
                };
                transform_geometry(&geom, m).is_some_and(|geom| picture.add(geom))
            })
        })
    }
}

/// 太さ `width` のポリラインを、見えるとおりの図形にする。中心まで届く太さの円（黒丸）は塗り、細長いもの
/// （建築の斜線）は線。
///
/// ほかの太い線は `None`。先の細い矢印を線にすると、矢印のある絵が、無い絵に見える。
fn drawn(geom: &Geometry, width: f64) -> Option<Geometry> {
    /// 線とみなす、長さに対する太さ。矢印は 1/3 ほどで、建築の斜線は 1/9 ほど。
    const MAX_ASPECT: f64 = 0.2;
    let Geometry::Polyline(line) = geom else {
        return Some(geom.clone());
    };
    if width <= 0.0 {
        return Some(geom.clone());
    }
    if let ([a, b], true) = (&line.vertices[..], line.closed) {
        let radius = 0.5 * a.point.dist(b.point);
        let is_circle = [a, b].iter().all(|v| eq_len(v.bulge.abs(), 1.0));
        if is_circle && !lt_len(0.5 * width, radius) {
            let outline = Circle::new(a.point.lerp(b.point, 0.5), radius + 0.5 * width);
            let ring = Polyline::new(outline.tessellate(0.03 * outline.radius), true);
            let hatch = Hatch::new(vec![ring], HatchFill::Solid).ok()?;
            return Some(Geometry::Hatch(hatch));
        }
    }
    let length: f64 = line.segments().map(|s| s.length()).sum();
    (width <= MAX_ASPECT * length).then(|| geom.clone())
}

/// いちばん多い見た目。同じ数なら、先にあるもの。
///
/// 値の倍率は 1 に戻す。詳細図の寸法のためのもので、次に置く寸法に掛けると、値が何倍にもなる。
pub(super) fn most_used_style(entities: &[Entity]) -> Option<DimStyle> {
    /// 数える見た目の種類の上限。寸法ごとに見た目の違うファイルで、比べる手間が膨らまないように。
    const MAX_STYLES: usize = 256;
    let mut counts: Vec<(DimStyle, usize)> = Vec::new();
    for entity in entities {
        let Geometry::Dimension(dim) = &entity.geom else {
            continue;
        };
        let shown = DimStyle {
            measure_factor: 1.0,
            ..dim.style
        };
        if let Some((_, count)) = counts.iter_mut().find(|(style, _)| *style == shown) {
            *count += 1;
        } else if counts.len() < MAX_STYLES {
            counts.push((shown, 1));
        }
    }
    let most = counts.iter().map(|(_, count)| *count).max()?;
    counts.iter().find(|(_, n)| *n == most).map(|(s, _)| *s)
}
