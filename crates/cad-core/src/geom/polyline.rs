//! ポリライン（線分と円弧の区間をつないだ列）。

use super::aabb::Aabb;
use super::line::Line;
use super::point::{Point2, Vec2};
use super::segment::{ArcSegment, Segment};
use super::tolerance::{eq_len, gt_len, is_zero_len};

/// ポリラインの頂点。
///
/// 円弧の区間は**頂点ごとのふくらみ**で持つ（DXF と同じ）。ふくらみを別の配列にする案は、
/// 頂点だけを見ている処理がコンパイルを通ってしまい見落とすので採らない（ADR-0056）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PolyVertex {
    /// 位置。
    pub point: Point2,
    /// **次の頂点まで**の区間のふくらみ（中心角の 1/4 の tan）。
    /// 正なら反時計回り、`0` なら直線（[`super::segment`]）。
    pub bulge: f64,
}

impl PolyVertex {
    /// 位置とふくらみから頂点を作る。
    #[inline]
    #[must_use]
    pub fn new(point: Point2, bulge: f64) -> Self {
        // `-0.0` を `0.0` にそろえる（`-0.0 + 0.0 == 0.0`）。符号だけの違いは形に出ないのに、
        // 保存したバイト列や DXF の数字（`-0.0`）には出てしまうため。
        Self {
            point,
            bulge: bulge + 0.0,
        }
    }
}

impl From<Point2> for PolyVertex {
    /// 次の頂点まで直線でつなぐ頂点。
    #[inline]
    fn from(point: Point2) -> Self {
        Self::new(point, 0.0)
    }
}

/// 線分と円弧の区間をつないだ列。`closed` が真なら最終頂点と先頭頂点もつなぐ。
///
/// **開いているときの最後の頂点のふくらみは使わず、必ず `0` にそろえて持つ。**
/// 使わない値を残すと、同じ形なのに `==` やバイト列が食い違い、あとで閉じたときに
/// 描いた覚えのない円弧が現れる。[`Self::with_bulges`] と [`Self::with_closed`] がそろえるので、
/// ふくらみつきで作るときと開閉を変えるときは、フィールドへ直接書かずにこの 2 つを使うこと
/// （崩れたものは [`crate::entity::Geometry::validate`] が断る）。
#[derive(Clone, Debug, PartialEq)]
pub struct Polyline {
    /// 頂点列。
    pub vertices: Vec<PolyVertex>,
    /// 閉じているか（真なら最終頂点と先頭頂点をつなぐ）。
    pub closed: bool,
}

impl Polyline {
    /// 頂点列と開閉フラグから、直線だけのポリラインを作る。
    #[inline]
    #[must_use]
    pub fn new(vertices: Vec<Point2>, closed: bool) -> Self {
        Self {
            vertices: vertices.into_iter().map(PolyVertex::from).collect(),
            closed,
        }
    }

    /// ふくらみつきの頂点列と開閉フラグからポリラインを作る。
    ///
    /// 開いているときの最後のふくらみは使わないので `0` にそろえる。
    #[must_use]
    pub fn with_bulges(vertices: Vec<PolyVertex>, closed: bool) -> Self {
        Self { vertices, closed }.with_closed(closed)
    }

    /// 開閉だけを変えたポリライン。
    ///
    /// 開くときは、なくなる区間（最後の頂点から先頭へ）のふくらみも消える。
    #[must_use]
    pub fn with_closed(mut self, closed: bool) -> Self {
        self.closed = closed;
        if !closed {
            if let Some(last) = self.vertices.last_mut() {
                last.bulge = 0.0;
            }
        }
        self
    }

    /// 対角 2 点から軸平行の矩形を作る（RECTANGLE コマンド用）。closed = true。
    #[must_use]
    pub fn rectangle(a: Point2, b: Point2) -> Self {
        let vertices = vec![a, Point2::new(b.x, a.y), b, Point2::new(a.x, b.y)];
        Self::new(vertices, true)
    }

    /// 対角 2 点の矩形の角を、半径 `radius` の円弧で丸めた形。半径 0 なら [`Self::rectangle`]。
    ///
    /// 丸めきれないとき（直径が短い辺より長い）と、半径が負・有限でないときは `None`。
    /// 直径がちょうど辺の長さなら、その辺には長さが残らないので作らず、円弧どうしをつなぐ
    /// （長さ 0 の区間を残さない）。
    #[must_use]
    pub fn rounded_rectangle(a: Point2, b: Point2, radius: f64) -> Option<Self> {
        /// 90 度の円弧のふくらみ `tan(90° / 4)`。
        const QUARTER: f64 = std::f64::consts::SQRT_2 - 1.0;

        let sharp = Self::rectangle(a, b);
        if is_zero_len(radius) {
            return Some(sharp);
        }
        let sides: Vec<Line> = sharp
            .segments()
            .map(|s| Line::new(s.start(), s.end()))
            .collect();
        // 半径が有限でも、直径は無限大になりうる。`gt_len` は無限大とは何でも等しいとみなすので、先に断る。
        let diameter = 2.0 * radius;
        let too_large = |side: &Line| gt_len(diameter, side.length());
        if !diameter.is_finite() || diameter < 0.0 || sides.iter().any(too_large) {
            return None;
        }

        let mut vertices = Vec::with_capacity(2 * sides.len());
        for (i, side) in sides.iter().enumerate() {
            let along = side.dir()?;
            let after = sides[(i + 1) % sides.len()].dir()?;
            // 辺は両端が半径ぶん短くなり、残った終わりから次の角の円弧が始まる。
            if gt_len(side.length(), diameter) {
                vertices.push(PolyVertex::from(side.a + along * radius));
            }
            let turn = QUARTER.copysign(along.cross(after));
            vertices.push(PolyVertex::new(side.b - along * radius, turn));
        }
        Some(Self::with_bulges(vertices, true))
    }

    /// 構成する区間。`closed` なら閉じる分（最終頂点→先頭頂点）も含む。
    ///
    /// 頂点が 0 または 1 のときは 1 本も返さない（`closed` でも自己ループは作らない）。
    pub fn segments(&self) -> impl DoubleEndedIterator<Item = Segment> + '_ {
        let n = self.vertices.len();
        (0..self.segment_count()).map(move |i| {
            let a = self.vertices[i];
            let b = self.vertices[(i + 1) % n];
            Segment::new(a.point, b.point, a.bulge)
        })
    }

    /// 区間の数。`closed` なら閉じる分も含む。
    #[inline]
    #[must_use]
    pub fn segment_count(&self) -> usize {
        let n = self.vertices.len();
        if n < 2 {
            0
        } else if self.closed {
            n
        } else {
            n - 1
        }
    }

    /// たどり終わりの向き（単位ベクトル）。円弧の区間で終わるなら接線の向き。
    ///
    /// 長さ 0 の区間には向きが無いので、その手前の区間で答える。どの区間にも無ければ `None`。
    #[must_use]
    pub fn end_direction(&self) -> Option<Vec2> {
        self.segments().rev().find_map(|s| s.end_direction())
    }

    /// 頂点の位置の列（ふくらみは落ちる）。
    pub fn points(&self) -> impl ExactSizeIterator<Item = Point2> + '_ {
        self.vertices.iter().map(|v| v.point)
    }

    /// 頂点数。
    #[inline]
    #[must_use]
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    /// 0 でないふくらみを 1 つでも持つか。
    ///
    /// 円弧の区間に**見えるか**ではなく、値を持っているかを答える（直線とみなすほど
    /// 平らでも真）。保存のときにふくらみを捨ててよいかの判断に使うため。
    #[must_use]
    pub fn has_bulge(&self) -> bool {
        self.vertices.iter().any(|v| v.bulge != 0.0)
    }

    /// 閉じた形にできるか。
    ///
    /// 直線だけなら面を囲むのに頂点が 3 つ要るが、ふくらみがあれば 2 つで成り立つ
    /// （半円 2 つで円になる）。
    #[must_use]
    pub fn can_close(&self) -> bool {
        self.vertices.len() >= if self.has_bulge() { 2 } else { 3 }
    }

    /// 円弧の区間を折れ線に割った点列。どの弧からも `max_sagitta` より離れない。
    ///
    /// 頂点はそのまま残る。閉じていても先頭の点は繰り返さない
    /// （[`super::circle::Circle::tessellate`] と同じ）。
    #[must_use]
    pub fn tessellate(&self, max_sagitta: f64) -> Vec<Point2> {
        self.tessellate_by(|_| max_sagitta)
    }

    /// [`Self::tessellate`] の細かさを、円弧の区間ごとに決める版。
    #[must_use]
    pub fn tessellate_by(&self, max_sagitta: impl Fn(&ArcSegment) -> f64) -> Vec<Point2> {
        let mut points = Vec::with_capacity(self.vertices.len());
        for s in self.segments() {
            match s {
                Segment::Line(l) => points.push(l.a),
                Segment::Arc(a) => {
                    points.extend(a.tessellate(max_sagitta(&a)));
                    // 終点は次の区間の始点（または先頭の頂点）として入る。
                    points.pop();
                }
            }
        }
        // 開いた線の最後の頂点は、どの区間の始点でもない（頂点が 1 つのときも同じ）。
        if points.is_empty() || !self.closed {
            points.extend(self.vertices.last().map(|v| v.point));
        }
        points
    }

    /// ポリラインを包む境界ボックス。頂点が無ければ [`Aabb::EMPTY`]。
    ///
    /// 円弧の区間は頂点より外へふくらむので、弧まで含めて求める。
    #[must_use]
    pub fn bbox(&self) -> Aabb {
        self.segments()
            .filter_map(|s| match s {
                // 直線の区間は両端の頂点だけで決まる。
                Segment::Line(_) => None,
                Segment::Arc(a) => Some(a.bbox()),
            })
            .fold(Aabb::from_points(self.points()), |b, arc| b.union(arc))
    }

    /// 点 `p` から区間の列への最短距離。
    ///
    /// 頂点が無ければ `f64::INFINITY`、頂点が 1 つだけならその頂点までの距離を返す。
    #[must_use]
    pub fn dist_to(&self, p: Point2) -> f64 {
        match self.vertices.len() {
            0 => f64::INFINITY,
            1 => p.dist(self.vertices[0].point),
            _ => self
                .segments()
                .map(|s| s.dist_to(p))
                .fold(f64::INFINITY, f64::min),
        }
    }

    /// 全長（構成する区間の長さの総和）。
    #[must_use]
    pub fn length(&self) -> f64 {
        self.segments().map(|s| s.length()).sum()
    }

    /// 囲む面積。**向きつき**で、反時計回りにたどる形が正。
    ///
    /// 頂点を結んだ多角形の面積に、円弧の区間が弦からふくらむぶんを足す。
    /// 開いているときは、最後の頂点と先頭の頂点を直線で結んだ形の面積になる。
    /// 自分と交わる形では、回る向きが逆の部分どうしが打ち消し合う。利用者に見せる面積には
    /// [`super::fill::area`]（囲んだ所を数える）を使う。
    #[must_use]
    pub fn area(&self) -> f64 {
        let Some(origin) = self.vertices.first().map(|v| v.point) else {
            return 0.0;
        };
        // 先頭の頂点を原点にして足す。図面の原点から測ると、原点から離れた小さな形で
        // 大きな値どうしの引き算になり桁落ちする。
        // 閉じる区間は先頭へ戻るので外積が 0 になり、足しても足さなくても同じ。
        self.segments()
            .map(|s| 0.5 * (s.start() - origin).cross(s.end() - origin) + s.area_beyond_chord())
            .sum()
    }

    /// 囲む面積の重心（図心）。開いているものと、面積が 0 に近いもの（1 本の線に潰れた形・向きが逆の
    /// 部分どうしが打ち消し合う 8 の字）には無い。
    ///
    /// 自分と交わる形では [`Self::area`] と同じく逆回りの部分を引くので、重心が形の外へ飛び出すことが
    /// ある。図形の範囲の外なら、意味のある点ではないので `None`。
    #[must_use]
    pub fn centroid(&self) -> Option<Point2> {
        let origin = self.vertices.first()?.point;
        if !self.closed {
            return None;
        }
        let mut area = 0.0;
        let mut moment = Vec2::ZERO;
        for s in self.segments() {
            let (a, b) = (s.start() - origin, s.end() - origin);
            let triangle = 0.5 * a.cross(b);
            let beyond = s.area_beyond_chord();
            area += triangle + beyond;
            moment = moment
                + (a + b) * (triangle / 3.0)
                + (a + b) * (0.5 * beyond)
                + s.moment_beyond_chord();
        }
        let bounds = self.bbox();
        let extent = bounds.width().max(bounds.height());
        // 面積を、同じ長さの帯の幅に直して比べる。
        let is_flat = is_zero_len(extent) || eq_len(extent + area.abs() / extent, extent);
        if is_flat {
            return None;
        }
        Some(origin + moment / area).filter(|c| bounds.contains(*c))
    }

    /// 広がりを持たない（頂点 0 or 1、または全頂点が同一点）か。
    #[must_use]
    pub fn is_degenerate(&self) -> bool {
        // 頂点が 0 or 1 なら segments() は空になり、空イテレータの all() は true。
        // 全頂点が同一点なら、生成される区間がすべて退化線分になる
        // （弦長 0 の円弧の区間も退化線分になる。[`Segment::new`]）。
        self.segments().all(|s| s.is_degenerate())
    }

    /// 頂点の位置だけを `f` で写したポリライン。ふくらみは変えない。
    ///
    /// 平行移動・回転・一様な倍率（負も含む）のように**向きを変えない相似変換**と、
    /// 頂点を個別に動かす操作に使う。鏡像は回る向きが逆になるので [`Self::reflected`]。
    #[must_use]
    pub fn map_points(&self, mut f: impl FnMut(Point2) -> Point2) -> Self {
        Self {
            vertices: self
                .vertices
                .iter()
                .map(|v| PolyVertex::new(f(v.point), v.bulge))
                .collect(),
            closed: self.closed,
        }
    }

    /// 頂点を鏡映 `reflect` で写したポリライン。
    ///
    /// 鏡映は回る向きを逆にするので、ふくらみの符号も反転する。忘れると弧が反対側へふくらむ
    /// （円弧の図形で開始角と終了角を入れ替えるのと同じ事情。ADR-0020）。
    #[must_use]
    pub fn reflected(&self, mut reflect: impl FnMut(Point2) -> Point2) -> Self {
        Self {
            vertices: self
                .vertices
                .iter()
                .map(|v| PolyVertex::new(reflect(v.point), -v.bulge))
                .collect(),
            closed: self.closed,
        }
    }

    /// たどる向きを逆にしたポリライン。形は変わらない。
    ///
    /// ふくらみは「次の頂点まで」の値なので、頂点を逆順にすると**1 つずれる**。
    /// 向きも逆になるので符号も反転する。
    #[must_use]
    pub fn reversed(&self) -> Self {
        let n = self.vertices.len();
        let vertices = (0..n)
            .map(|i| {
                // 逆順の i 番目は元の n-1-i 番目。その次へ向かう区間は、
                // 元の n-2-i 番目から始まっていた区間（先頭より前なら閉じる区間）。
                let before = (2 * n - 2 - i) % n;
                PolyVertex::new(self.vertices[n - 1 - i].point, -self.vertices[before].bulge)
            })
            .collect();
        Self::with_bulges(vertices, self.closed)
    }

    /// 平行移動した複製を作る。
    #[must_use]
    pub fn translated(&self, v: Vec2) -> Self {
        self.map_points(|p| p + v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::test_util::{fold_error, folded, random_polyline, FOLD_DEPTH};
    use crate::geom::tolerance::{eq_len, EPS_LEN};
    use crate::snap::test_util::Lcg;
    use std::f64::consts::PI;

    /// 直線の区間だけのはずの列を、線分として取り出す。
    fn lines(p: &Polyline) -> Vec<Line> {
        p.segments()
            .map(|s| match s {
                Segment::Line(l) => l,
                Segment::Arc(a) => panic!("直線だけのはず: {a:?}"),
            })
            .collect()
    }

    fn v(x: f64, y: f64, bulge: f64) -> PolyVertex {
        PolyVertex::new(Point2::new(x, y), bulge)
    }

    #[test]
    fn rectangle_has_4_corners_and_is_closed() {
        let r = Polyline::rectangle(Point2::new(0.0, 0.0), Point2::new(10.0, 5.0));
        assert_eq!(r.vertex_count(), 4);
        assert!(r.closed);
        assert_eq!(r.vertices[0], v(0.0, 0.0, 0.0));
        assert_eq!(r.vertices[1], v(10.0, 0.0, 0.0));
        assert_eq!(r.vertices[2], v(10.0, 5.0, 0.0));
        assert_eq!(r.vertices[3], v(0.0, 5.0, 0.0));
    }

    #[test]
    fn rectangle_yields_4_segments() {
        let r = Polyline::rectangle(Point2::new(0.0, 0.0), Point2::new(10.0, 5.0));
        let segs = lines(&r);
        assert_eq!(segs.len(), 4);
        // 最後の線分が最終頂点から先頭頂点へ戻ること。
        assert_eq!(segs[3].a, Point2::new(0.0, 5.0));
        assert_eq!(segs[3].b, Point2::new(0.0, 0.0));
    }

    #[test]
    fn rectangle_normalizes_diagonal_direction() {
        // 対角の指定順が逆でも同じ矩形になること。
        let r = Polyline::rectangle(Point2::new(10.0, 5.0), Point2::new(0.0, 0.0));
        assert_eq!(r.bbox().min, Point2::new(0.0, 0.0));
        assert_eq!(r.bbox().max, Point2::new(10.0, 5.0));
    }

    /// 角丸の矩形。面積・周の長さ・範囲・角の円弧を手で分かる値と比べる。
    #[test]
    fn rounded_rectangle_replaces_corners_with_quarter_arcs() {
        let (w, h, r) = (10.0, 6.0, 2.0);
        // 対角の 2 点をどの向きに指しても同じ形（回る向きだけが変わる）。
        for (a, b, turn) in [
            ((0.0, 0.0), (w, h), 1.0),
            ((w, h), (0.0, 0.0), 1.0),
            ((w, 0.0), (0.0, h), -1.0),
            ((0.0, h), (w, 0.0), -1.0),
        ] {
            let what = format!("{a:?} から {b:?}");
            let (a, b) = (Point2::new(a.0, a.1), Point2::new(b.0, b.1));
            let p = Polyline::rounded_rectangle(a, b, r).expect("丸められる");
            assert!(p.closed, "{what}");
            assert_eq!(p.vertex_count(), 8, "{what}");
            assert!(p.bbox().min.eq_tol(Point2::new(0.0, 0.0)), "{what}");
            assert!(p.bbox().max.eq_tol(Point2::new(w, h)), "{what}");
            assert!(
                eq_len(p.area(), turn * (w * h - (4.0 - PI) * r * r)),
                "{what}: 面積 {}",
                p.area()
            );
            assert!(
                eq_len(p.length(), 2.0 * (w + h) - 8.0 * r + 2.0 * PI * r),
                "{what}: 周 {}",
                p.length()
            );
            let arcs: Vec<ArcSegment> = p
                .segments()
                .filter_map(|s| match s {
                    Segment::Arc(a) => Some(a),
                    Segment::Line(_) => None,
                })
                .collect();
            assert_eq!(arcs.len(), 4, "{what}");
            for (x, y) in [(r, r), (w - r, r), (w - r, h - r), (r, h - r)] {
                let center = Point2::new(x, y);
                assert!(
                    arcs.iter()
                        .any(|s| s.center().eq_tol(center) && eq_len(s.radius(), r)),
                    "{what}: 中心 {center:?} の角が無い"
                );
            }
            assert_smooth(&p, &what);
        }
    }

    /// 折れ目なくつながっている（どの区間も、前の区間の終わりの向きに出る）。長さ 0 の区間も無い。
    fn assert_smooth(p: &Polyline, what: &str) {
        let forward: Vec<Segment> = p.segments().collect();
        for (i, s) in forward.iter().enumerate() {
            assert!(!s.is_degenerate(), "{what}: {i} 番目の区間に長さが無い");
            let before = forward[(i + forward.len() - 1) % forward.len()];
            // 逆にたどった区間の終わりの向きは、始まりの向きの反対。
            let start =
                Polyline::with_bulges(vec![p.vertices[i], PolyVertex::from(s.end())], false)
                    .reversed()
                    .end_direction()
                    .expect("長さがある");
            let end = before.end_direction().expect("長さがある");
            assert!(
                (start + end).is_zero(),
                "{what}: {i} 番目の手前で折れている"
            );
        }
    }

    /// 直径が短い辺と同じなら半円どうし、正方形なら円になる。長さ 0 の辺は残さない。
    #[test]
    fn rounded_rectangle_up_to_half_of_the_short_side() {
        let o = Point2::ORIGIN;
        let slot = Polyline::rounded_rectangle(o, Point2::new(10.0, 4.0), 2.0).expect("ちょうど");
        assert_eq!(slot.vertex_count(), 6, "短い辺は残らない");
        assert!(eq_len(slot.area(), 24.0 + PI * 4.0));
        assert_smooth(&slot, "長穴");

        let circle = Polyline::rounded_rectangle(o, Point2::new(4.0, -4.0), 2.0).expect("ちょうど");
        assert_eq!(circle.vertex_count(), 4);
        assert!(eq_len(circle.area(), -PI * 4.0));
        assert_smooth(&circle, "円");

        // 0.1 刻みの座標では、辺の長さが丸めで直径よりわずかに長くも短くもなる。
        // どちらへずれても、断らず、長さの無い区間も作らずに、同じ形にする。
        for (top, r) in [(0.7, 0.3), (0.3, 0.1)] {
            let (a, b) = (Point2::new(0.1, 0.1), Point2::new(1.0, top));
            let slot = Polyline::rounded_rectangle(a, b, r).expect("丸めの差で断らない");
            assert_eq!(slot.vertex_count(), 6, "半径 {r}");
            assert_smooth(&slot, "丸めの差");
        }
    }

    #[test]
    fn rounded_rectangle_refuses_a_radius_that_does_not_fit() {
        let (a, b) = (Point2::new(0.0, 0.0), Point2::new(10.0, 4.0));
        for r in [2.001, 100.0, 9e307, f64::MAX, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Polyline::rounded_rectangle(a, b, r), None, "半径 {r}");
        }
        let flat = Point2::new(10.0, 0.0);
        assert_eq!(
            Polyline::rounded_rectangle(a, flat, 1.0),
            None,
            "高さが無い"
        );
        // 半径 0 は、頂点の並びまで今までの矩形と同じ。
        assert_eq!(
            Polyline::rounded_rectangle(a, b, 0.0),
            Some(Polyline::rectangle(a, b))
        );
    }

    /// たどり終わりの向き。円弧で終われば接線、長さ 0 の区間は飛ばして手前の区間で答える。
    #[test]
    fn end_direction_looks_back_past_empty_segments() {
        let line = Polyline::with_bulges(vec![v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0)], false);
        assert_eq!(line.end_direction(), Some(Vec2::X));
        // 右へ進んでから左回りの半円。最後は左を向く。
        let mut turn = vec![v(0.0, 0.0, 0.0), v(10.0, 0.0, 1.0), v(10.0, 6.0, 0.0)];
        let back = |p: &[PolyVertex]| Polyline::with_bulges(p.to_vec(), false).end_direction();
        assert!(back(&turn).expect("向きがある").eq_tol(-Vec2::X));
        turn.push(v(10.0, 6.0, 0.0));
        assert!(back(&turn).expect("向きがある").eq_tol(-Vec2::X));
        for empty in [vec![], vec![v(1.0, 1.0, 0.0)], vec![v(1.0, 1.0, 0.0); 3]] {
            assert_eq!(back(&empty), None);
        }
    }

    #[test]
    fn segments_count_open_vs_closed() {
        let verts = vec![
            Point2::new(0.0, 0.0),
            Point2::new(1.0, 0.0),
            Point2::new(1.0, 1.0),
        ];
        let open = Polyline::new(verts.clone(), false);
        assert_eq!(open.segments().count(), 2);

        let closed = Polyline::new(verts, true);
        assert_eq!(closed.segments().count(), 3);
    }

    #[test]
    fn segments_zero_vertices_is_empty() {
        let p = Polyline::new(vec![], false);
        assert_eq!(p.segments().count(), 0);
        let p_closed = Polyline::new(vec![], true);
        assert_eq!(p_closed.segments().count(), 0);
    }

    #[test]
    fn segments_one_vertex_is_empty_even_when_closed() {
        let p = Polyline::new(vec![Point2::new(1.0, 1.0)], true);
        assert_eq!(p.segments().count(), 0);
        let p_open = Polyline::new(vec![Point2::new(1.0, 1.0)], false);
        assert_eq!(p_open.segments().count(), 0);
    }

    #[test]
    fn segments_all_identical_vertices_are_degenerate_lines() {
        let v = Point2::new(3.0, 3.0);
        let p = Polyline::new(vec![v, v, v], true);
        let segs = lines(&p);
        assert_eq!(segs.len(), 3);
        assert!(segs.iter().all(Line::is_degenerate));
    }

    #[test]
    fn dist_to_point_on_polyline() {
        let p = Polyline::new(vec![Point2::new(0.0, 0.0), Point2::new(10.0, 0.0)], false);
        assert!(is_zero_len(p.dist_to(Point2::new(5.0, 0.0))));
    }

    #[test]
    fn dist_to_point_off_to_one_side() {
        let p = Polyline::new(vec![Point2::new(0.0, 0.0), Point2::new(10.0, 0.0)], false);
        assert!(eq_len(p.dist_to(Point2::new(5.0, 3.0)), 3.0));
    }

    #[test]
    fn dist_to_near_a_vertex() {
        // 折れ曲がりの頂点付近では、頂点までの距離が最短になる。
        let p = Polyline::new(
            vec![
                Point2::new(0.0, 0.0),
                Point2::new(10.0, 0.0),
                Point2::new(10.0, 10.0),
            ],
            false,
        );
        let d = p.dist_to(Point2::new(11.0, -1.0));
        assert!(eq_len(
            d,
            Point2::new(11.0, -1.0).dist(Point2::new(10.0, 0.0))
        ));
    }

    #[test]
    fn dist_to_zero_vertices_is_infinite() {
        let p = Polyline::new(vec![], false);
        assert_eq!(p.dist_to(Point2::new(1.0, 1.0)), f64::INFINITY);
    }

    #[test]
    fn dist_to_one_vertex_is_distance_to_it() {
        let p = Polyline::new(vec![Point2::new(2.0, 3.0)], false);
        assert!(eq_len(p.dist_to(Point2::new(5.0, 7.0)), 5.0));
    }

    #[test]
    fn bbox_open_matches_extents() {
        let p = Polyline::new(
            vec![
                Point2::new(0.0, 0.0),
                Point2::new(5.0, -2.0),
                Point2::new(-1.0, 3.0),
            ],
            false,
        );
        let b = p.bbox();
        assert_eq!(b.min, Point2::new(-1.0, -2.0));
        assert_eq!(b.max, Point2::new(5.0, 3.0));
    }

    #[test]
    fn bbox_closed_same_as_open_extents() {
        let verts = vec![
            Point2::new(0.0, 0.0),
            Point2::new(5.0, -2.0),
            Point2::new(-1.0, 3.0),
        ];
        let open = Polyline::new(verts.clone(), false);
        let closed = Polyline::new(verts, true);
        assert_eq!(open.bbox(), closed.bbox());
    }

    #[test]
    fn bbox_empty_polyline_is_empty() {
        let p = Polyline::new(vec![], false);
        assert!(p.bbox().is_empty());
    }

    #[test]
    fn vertex_count_matches_len() {
        let p = Polyline::new(vec![Point2::new(0.0, 0.0), Point2::new(1.0, 1.0)], false);
        assert_eq!(p.vertex_count(), 2);
    }

    #[test]
    fn length_open_and_closed() {
        let verts = vec![
            Point2::new(0.0, 0.0),
            Point2::new(3.0, 0.0),
            Point2::new(3.0, 4.0),
        ];
        let open = Polyline::new(verts.clone(), false);
        assert!(eq_len(open.length(), 7.0));

        let closed = Polyline::new(verts, true);
        // 閉じる分（(3,4) -> (0,0) の長さ 5）が加わる。
        assert!(eq_len(closed.length(), 12.0));
    }

    #[test]
    fn is_degenerate_zero_or_one_vertex() {
        assert!(Polyline::new(vec![], false).is_degenerate());
        assert!(Polyline::new(vec![Point2::new(1.0, 1.0)], true).is_degenerate());
    }

    #[test]
    fn is_degenerate_all_identical_vertices() {
        let v = Point2::new(2.0, 2.0);
        assert!(Polyline::new(vec![v, v, v], false).is_degenerate());
        assert!(Polyline::new(vec![v, v], true).is_degenerate());
    }

    #[test]
    fn is_degenerate_false_for_real_polyline() {
        let p = Polyline::new(vec![Point2::new(0.0, 0.0), Point2::new(1.0, 0.0)], false);
        assert!(!p.is_degenerate());
    }

    #[test]
    fn translated_moves_all_vertices() {
        let p = Polyline::new(vec![Point2::new(0.0, 0.0), Point2::new(1.0, 1.0)], true);
        let moved = p.translated(Vec2::new(10.0, -5.0));
        assert_eq!(moved.vertices[0], v(10.0, -5.0, 0.0));
        assert_eq!(moved.vertices[1], v(11.0, -4.0, 0.0));
        assert!(moved.closed);
    }

    #[test]
    fn translated_by_zero_is_unchanged() {
        let p = Polyline::rectangle(Point2::new(0.0, 0.0), Point2::new(2.0, 2.0));
        let moved = p.translated(Vec2::ZERO);
        assert_eq!(moved, p);
    }

    #[test]
    fn large_coordinate_polyline_length_and_dist() {
        let p = Polyline::new(vec![Point2::new(0.0, 0.0), Point2::new(1e6, 0.0)], false);
        assert!(eq_len(p.length(), 1e6));
        assert!(is_zero_len(p.dist_to(Point2::new(5e5, 0.0))));
    }

    #[test]
    fn small_magnitude_polyline_is_not_degenerate() {
        let p = Polyline::new(
            vec![Point2::new(0.0, 0.0), Point2::new(EPS_LEN * 1000.0, 0.0)],
            false,
        );
        assert!(!p.is_degenerate());
    }

    // ---- 円弧の区間 ----

    /// 半円 2 つで円になる（閉じた 2 頂点 + ふくらみ）。円の値と一致する。
    #[test]
    fn two_semicircles_make_a_circle() {
        let circle = Polyline::with_bulges(vec![v(-5.0, 0.0, 1.0), v(5.0, 0.0, 1.0)], true);
        assert_eq!(circle.segment_count(), 2);
        assert!(circle.can_close(), "ふくらみがあれば 2 頂点で閉じられる");
        assert!(eq_len(circle.length(), 10.0 * PI));
        assert!(eq_len(circle.area(), 25.0 * PI), "反時計回りは正");
        assert!(!circle.is_degenerate());
        let b = circle.bbox();
        assert!(b.min.eq_tol(Point2::new(-5.0, -5.0)));
        assert!(b.max.eq_tol(Point2::new(5.0, 5.0)));
        assert!(eq_len(circle.dist_to(Point2::ORIGIN), 5.0));
        assert!(eq_len(circle.dist_to(Point2::new(0.0, 9.0)), 4.0));

        let clockwise = circle.reflected(|p| Point2::new(p.x, -p.y));
        assert!(eq_len(clockwise.area(), -25.0 * PI), "時計回りは負");
    }

    /// 角丸の四角形。面積と長さは手で求まる（角ごとに、正方形が四分円に変わる）。
    #[test]
    fn a_rounded_rectangle_has_the_expected_area_and_length() {
        // 幅 30・高さ 20・半径 4。反時計回り。角の弧は四分円（ふくらみ tan(π/8)）。
        let q = (PI / 8.0).tan();
        let p = Polyline::with_bulges(
            vec![
                v(4.0, 0.0, 0.0),
                v(26.0, 0.0, q),
                v(30.0, 4.0, 0.0),
                v(30.0, 16.0, q),
                v(26.0, 20.0, 0.0),
                v(4.0, 20.0, q),
                v(0.0, 16.0, 0.0),
                v(0.0, 4.0, q),
            ],
            true,
        );
        assert!(eq_len(p.area(), 30.0 * 20.0 - (4.0 - PI) * 16.0));
        assert!(eq_len(p.length(), 2.0 * (22.0 + 12.0) + 8.0 * PI));
        let b = p.bbox();
        assert!(b.min.eq_tol(Point2::ORIGIN) && b.max.eq_tol(Point2::new(30.0, 20.0)));
        // 角の外（四角形なら角の上）は、弧から √2·4 − 4 離れている。
        assert!(eq_len(
            p.dist_to(Point2::new(30.0, 20.0)),
            4.0 * 2.0_f64.sqrt() - 4.0
        ));
    }

    /// 開いた線の最後のふくらみは使わないので、作るときに 0 へそろえる。
    #[test]
    fn the_unused_bulge_of_an_open_polyline_is_cleared() {
        let vertices = vec![v(0.0, 0.0, 0.5), v(10.0, 0.0, 0.7)];
        let open = Polyline::with_bulges(vertices.clone(), false);
        assert_eq!(open.vertices, vec![v(0.0, 0.0, 0.5), v(10.0, 0.0, 0.0)]);
        // 閉じていれば、最後のふくらみは先頭へ戻る区間のもの。
        let closed = Polyline::with_bulges(vertices.clone(), true);
        assert_eq!(closed.vertices, vertices);
        // 開くと消え、閉じ直しても戻らない（描いた覚えのない弧が現れない）。
        let reopened = closed.with_closed(false);
        assert_eq!(reopened, open);
        assert_eq!(reopened.with_closed(true).vertices[1], v(10.0, 0.0, 0.0));
    }

    /// 閉じるための区間（最後の頂点 → 先頭）の円弧も、どの計算にも入る。
    #[test]
    fn the_closing_arc_is_not_forgotten() {
        // 三角形の最後の辺だけが、外へふくらむ半円。
        let p = Polyline::with_bulges(
            vec![v(0.0, 0.0, 0.0), v(10.0, 0.0, 0.0), v(0.0, 10.0, 1.0)],
            true,
        );
        // 辺 (0, 10) → (0, 0) は下向きなので、右 = 左（x の負）側へふくらむ。
        assert!(eq_len(p.bbox().min.x, -5.0));
        assert!(eq_len(p.length(), 10.0 + 200.0_f64.sqrt() + 5.0 * PI));
        assert!(eq_len(p.area(), 50.0 + 12.5 * PI));
        assert!(is_zero_len(p.dist_to(Point2::new(-5.0, 5.0))));
        // 開くと、その区間ごと無くなる。
        let open = p.with_closed(false);
        assert!(eq_len(open.bbox().min.x, 0.0));
        assert!(!open.has_bulge());
    }

    /// 閉じられるのは、直線だけなら 3 頂点から。
    #[test]
    fn closing_needs_three_vertices_or_a_bulge() {
        let line = |bulge| Polyline::with_bulges(vec![v(0.0, 0.0, bulge), v(1.0, 0.0, 0.0)], false);
        assert!(!line(0.0).can_close());
        assert!(line(0.5).can_close());
        let corner = Point2::new(1.0, 1.0);
        assert!(
            Polyline::new(vec![Point2::ORIGIN, Point2::new(1.0, 0.0), corner], false).can_close()
        );
        assert!(!Polyline::with_bulges(vec![v(0.0, 0.0, 1.0)], true).can_close());
    }

    /// 折れ線に割った点列は、頂点を全部含み、弧から決めた誤差より離れない。
    #[test]
    fn tessellation_keeps_the_vertices_and_the_tolerance() {
        let mut rng = Lcg::new(12011);
        for i in 0..100 {
            let closed = i % 2 == 0;
            let p = random_polyline(&mut rng, closed);
            for max_sagitta in [0.01, 1.0] {
                let points = p.tessellate(max_sagitta);
                assert!(p.points().all(|v| points.contains(&v)), "頂点が落ちた");
                assert!(points.windows(2).all(|w| w[0] != w[1]), "同じ点が並んだ");
                if closed {
                    assert_ne!(points.first(), points.last(), "先頭の点は繰り返さない");
                } else {
                    assert_eq!(points.last().copied(), p.points().last());
                }
                // 折れ線は弧の内側を通り、離れるのは高々 `max_sagitta`。
                let chords = Polyline::new(points, closed);
                let fine = folded(&p, FOLD_DEPTH);
                let slack = max_sagitta + fold_error(&p, FOLD_DEPTH) + EPS_LEN;
                for q in fine.points().step_by(97) {
                    let d = chords.dist_to(q);
                    assert!(d <= slack, "{d} 離れた（{max_sagitta} まで）: {p:?}");
                }
            }
        }
    }

    /// 頂点が 0・1 個でも、直線だけでも、頂点の列がそのまま返る。
    #[test]
    fn tessellation_of_straight_polylines_is_the_vertices() {
        for closed in [false, true] {
            assert!(Polyline::new(vec![], closed).tessellate(0.1).is_empty());
            let all = [Point2::new(3.0, 4.0), Point2::new(5.0, 4.0), Point2::ORIGIN];
            for n in 1..=3 {
                let points = all[..n].to_vec();
                assert_eq!(
                    Polyline::new(points.clone(), closed).tessellate(0.1),
                    points
                );
            }
        }
    }

    /// `-0.0` のふくらみは `0.0` にそろう（同じ形なのに保存や DXF の数字が変わらない）。
    #[test]
    fn a_negative_zero_bulge_is_normalized() {
        assert!(PolyVertex::new(Point2::ORIGIN, -0.0)
            .bulge
            .is_sign_positive());
        let p = Polyline::new(vec![Point2::ORIGIN, Point2::new(1.0, 0.0)], false);
        let flipped = p.reflected(|q| Point2::new(-q.x, q.y));
        assert!(flipped.vertices.iter().all(|v| v.bulge.is_sign_positive()));
    }

    /// 頂点が重なった区間は、ふくらみがあっても退化した線分になる（中心や半径を求めない）。
    #[test]
    fn a_bulge_between_identical_vertices_is_degenerate() {
        let p = Polyline::with_bulges(vec![v(3.0, 3.0, 1.0), v(3.0, 3.0, 2.0)], true);
        assert!(p.is_degenerate());
        assert!(is_zero_len(p.length()));
        assert!(eq_len(p.dist_to(Point2::new(6.0, 7.0)), 5.0));
        assert_eq!(p.bbox().min, Point2::new(3.0, 3.0));
    }

    /// 向きを逆にしても形は同じ。長さ・範囲・距離は変わらず、面積の符号だけが変わる。
    #[test]
    fn reversed_keeps_the_shape() {
        let mut rng = Lcg::new(12011);
        for i in 0..200 {
            let p = random_polyline(&mut rng, i % 2 == 0);
            let r = p.reversed();
            assert_eq!(r.reversed(), p, "2 回逆にすると元に戻る");
            // 割った折れ線の頂点が、逆順でそのまま重なる。閉じた線では、最後の頂点から
            // 先頭へ戻る区間が後ろへ回るので、最後の頂点が先頭に来るまで回してそろえる。
            let mut expected: Vec<Point2> = folded(&p, 6).points().collect();
            expected.reverse();
            let last = p.vertices[p.vertices.len() - 1].point;
            let shift = expected
                .iter()
                .position(|q| *q == last)
                .expect("頂点は残る");
            expected.rotate_left(shift);
            let actual: Vec<Point2> = folded(&r, 6).points().collect();
            assert_eq!(expected.len(), actual.len());
            for (a, b) in expected.iter().zip(&actual) {
                assert!(a.dist(*b) <= EPS_LEN, "{i} 回目: {a:?} と {b:?}");
            }
            assert!(eq_len(r.length(), p.length()));
            if p.closed {
                assert!((r.area() + p.area()).abs() <= EPS_LEN * 1.0e4);
            }
        }
    }

    /// 乱数の形について、長さ・面積・範囲・距離を、定義だけから割った折れ線と突き合わせる。
    ///
    /// 折れ線の側は直線だけなので、円弧の式を 1 つも通らない。
    #[test]
    fn random_polylines_agree_with_a_finely_folded_line() {
        let mut rng = Lcg::new(12012);
        for i in 0..60 {
            let p = random_polyline(&mut rng, i % 2 == 0);
            let fold = folded(&p, FOLD_DEPTH);
            assert!(!fold.has_bulge());
            let error = fold_error(&p, FOLD_DEPTH) + EPS_LEN;
            let length = fold.length();
            assert!(
                (p.length() - length).abs() <= length / 1.0e6,
                "{i} 回目 {p:?}: 長さ {}（折れ線 {length}）",
                p.length()
            );
            assert!(
                (p.area() - fold.area()).abs() <= error * length + EPS_LEN,
                "{i} 回目 {p:?}: 面積 {}（折れ線 {}）",
                p.area(),
                fold.area()
            );
            let (mine, theirs) = (p.bbox(), fold.bbox());
            assert!(
                mine.min.dist(theirs.min) <= 2.0 * error
                    && mine.max.dist(theirs.max) <= 2.0 * error,
                "{i} 回目 {p:?}: 範囲 {mine:?}（折れ線 {theirs:?}）"
            );
            for _ in 0..5 {
                let q = Point2::new(rng.next_f64(-250.0, 250.0), rng.next_f64(-250.0, 250.0));
                assert!(
                    (p.dist_to(q) - fold.dist_to(q)).abs() <= error,
                    "{i} 回目 {p:?}: {q:?} までの距離 {}（折れ線 {}）",
                    p.dist_to(q),
                    fold.dist_to(q)
                );
            }
        }
    }

    /// 図面の原点から遠くても、面積が桁落ちしない。
    #[test]
    fn the_area_survives_a_far_away_origin() {
        let circle = Polyline::with_bulges(vec![v(-5.0, 0.0, 1.0), v(5.0, 0.0, 1.0)], true);
        let far = circle.translated(Vec2::new(1.0e8, -1.0e8));
        assert!((far.area() - 25.0 * PI).abs() < 1.0e6 * EPS_LEN);
    }

    /// 図心を、手で分かる値と比べる。図面の原点から遠くても、回る向きが逆でも同じ所になる。
    #[test]
    fn the_centroid_is_the_center_of_mass() {
        let half_disc = 4.0 * 5.0 / (3.0 * PI);
        let cases = [
            (
                Polyline::rectangle(Point2::ORIGIN, Point2::new(10.0, 4.0)),
                (5.0, 2.0),
            ),
            (
                Polyline::with_bulges(
                    vec![v(0.0, 0.0, 0.0), v(9.0, 0.0, 0.0), v(0.0, 6.0, 0.0)],
                    true,
                ),
                (3.0, 2.0),
            ),
            // 直径を下にした半円。
            (
                Polyline::with_bulges(vec![v(-5.0, 0.0, 0.0), v(5.0, 0.0, 1.0)], true),
                (0.0, half_disc),
            ),
            (
                Polyline::with_bulges(vec![v(-5.0, 0.0, 1.0), v(5.0, 0.0, 1.0)], true),
                (0.0, 0.0),
            ),
        ];
        for (shape, (x, y)) in cases {
            for by in [Vec2::ZERO, Vec2::new(1.0e6, -1.0e6)] {
                for p in [shape.translated(by), shape.translated(by).reversed()] {
                    let want = Point2::new(x, y) + by;
                    let got = p.centroid().unwrap();
                    assert!(got.dist(want) < 1.0e3 * EPS_LEN, "{p:?}: {got:?}");
                }
            }
        }
    }

    /// ふくらみのどの大きさでも、細かい折れ線にした形の図心と一致する（級数と式の境目を含む）。
    #[test]
    fn the_centroid_of_arcs_matches_a_fine_polygon() {
        const SAGITTA: f64 = 1.0 / 1.0e6;
        for bulge in [0.001, 0.049, 0.051, 0.3, 1.0, 2.5, -0.049, -0.051, -0.2] {
            let p = Polyline::with_bulges(
                vec![v(0.0, 0.0, 0.0), v(40.0, 0.0, bulge), v(40.0, 30.0, 0.0)],
                true,
            );
            let fold = Polyline::new(p.tessellate(SAGITTA), true);
            let (got, want) = (p.centroid().unwrap(), fold.centroid().unwrap());
            assert!(
                got.dist(want) < 10.0 * SAGITTA,
                "ふくらみ {bulge}: {got:?}（折れ線 {want:?}）"
            );
        }
    }

    /// 開いた形・面積の無い形・打ち消し合う 8 の字・外へ飛び出す形には、図心が無い。
    #[test]
    fn shapes_without_a_meaningful_area_have_no_centroid() {
        let closed = |points: &[(f64, f64)]| {
            let points = points.iter().map(|(x, y)| Point2::new(*x, *y));
            Polyline::new(points.collect(), true)
        };
        let square = Polyline::rectangle(Point2::ORIGIN, Point2::new(10.0, 10.0));
        let eight = [(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.0)];
        // 8 の字の片方だけ少し大きい。差し引きの面積が小さく、重心が遠くへ飛ぶ。
        let lopsided = [(0.0, 0.0), (10.0, 10.0), (10.0, 0.0), (0.0, 10.5)];
        for p in [
            square.with_closed(false),
            closed(&[(0.0, 0.0), (10.0, 5.0), (20.0, 10.0)]),
            closed(&[(3.0, 3.0), (3.0, 3.0), (3.0, 3.0)]),
            closed(&eight),
            closed(&lopsided),
            closed(&[]),
        ] {
            assert_eq!(p.centroid(), None, "{p:?}");
        }
    }
}
