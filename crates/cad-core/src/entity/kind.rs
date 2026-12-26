//! 図形要素の定義。

use crate::component::{self, DefinitionTable, Instance};
use crate::dimension::Dimension;
use crate::geom::{Aabb, Arc, Circle, Hatch, Line, Point2, Polyline, Vec2, Xline};
use crate::group::GroupId;
use crate::layer::{ColorSpec, LayerId};
use crate::text::Text;

/// 図形の実体。
#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    /// 線分。
    Line(Line),
    /// 円。
    Circle(Circle),
    /// 円弧。
    Arc(Arc),
    /// 無限に伸びる作図線。
    Xline(Xline),
    /// ポリライン（線分と円弧の区間をつないだ列）。
    Polyline(Polyline),
    /// 文字。
    Text(Text),
    /// 寸法。大きいので箱に入れる（数の多い線分の `Entity` まで太らせない）。
    Dimension(Box<Dimension>),
    /// 塗り（ハッチング）。
    Hatch(Hatch),
    /// 配置されたコンポーネント（[`crate::component`] を参照）。
    ///
    /// 中身は自分では持たず、定義を ID で参照する。
    /// そのため **[`Self::bbox`] などは [`DefinitionTable`] を必要とする**。
    Instance(Instance),
}

impl Geometry {
    /// 境界ボックス。
    ///
    /// # 定義テーブルを引数で受け取る理由
    ///
    /// [`Self::Instance`] は中身を持たないので、定義を引かないと範囲が分からない。
    /// ここで `Aabb::EMPTY` を返して逃げると **XLINE のときと同じ罠**を踏む
    /// （`EMPTY` だと `render` のカリングと矩形選択から落ちて、
    /// 「描画されない・選択できない」図形になる）。
    ///
    /// 引数で受け取れば、依存が隠れずコンパイラが全呼び出し元を見つける。
    #[must_use]
    pub fn bbox(&self, defs: &DefinitionTable) -> Aabb {
        match self {
            Self::Line(l) => l.bbox(),
            Self::Circle(c) => c.bbox(),
            Self::Arc(a) => a.bbox(),
            // 無限に伸びるので全平面を返す。図面範囲（ZOOM EXTENTS）からは
            // `EntityStore::bbox` が `is_bounded` を見て除外する。
            Self::Xline(_) => Aabb::UNBOUNDED,
            Self::Polyline(p) => p.bbox(),
            Self::Text(t) => t.bbox(),
            Self::Dimension(d) => d.bbox(),
            Self::Hatch(h) => h.bbox(),
            Self::Instance(i) => component::instance_bbox(i, defs),
        }
    }

    /// 点との最短距離。ピックやスナップの判定に使う。
    ///
    /// `defs` が必要な理由は [`Self::bbox`] と同じ。
    #[must_use]
    pub fn dist_to(&self, defs: &DefinitionTable, p: Point2) -> f64 {
        match self {
            Self::Line(l) => l.dist_to(p),
            Self::Circle(c) => c.dist_to(p),
            Self::Arc(a) => a.dist_to(p),
            Self::Xline(x) => x.dist_to(p),
            Self::Polyline(pl) => pl.dist_to(p),
            Self::Text(t) => t.dist_to(p),
            Self::Dimension(d) => d.dist_to(p),
            // 塗った所の中では 0。ほかの図形と重なるときにどちらを拾うかは、選ぶ側が決める。
            Self::Hatch(h) => h.dist_to(p),
            Self::Instance(i) => component::instance_dist_to(i, defs, p),
        }
    }

    /// 有界な図形か。作図線と、作図線を含むインスタンスが `false`。
    ///
    /// 図面範囲（ZOOM EXTENTS）の計算から無限図形を外すために使う。
    /// AutoCAD も作図線を図面範囲に含めない。
    #[must_use]
    pub fn is_bounded(&self, defs: &DefinitionTable) -> bool {
        match self {
            Self::Xline(_) => false,
            Self::Instance(i) => component::instance_is_bounded(i, defs),
            _ => true,
        }
    }

    /// コマンド名などに使う種別名。
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Line(_) => "LINE",
            Self::Circle(_) => "CIRCLE",
            Self::Arc(_) => "ARC",
            Self::Xline(_) => "XLINE",
            // DXF R12 での LWPOLYLINE 相当の名前（Phase 6 の DXF 出力で使う）。
            Self::Polyline(_) => "LWPOLYLINE",
            Self::Text(_) => "TEXT",
            Self::Dimension(_) => "DIMENSION",
            Self::Hatch(_) => "HATCH",
            // DXF R12 の INSERT 相当。
            Self::Instance(_) => "INSERT",
        }
    }

    /// 図形として成立しているかを確かめる。
    ///
    /// 既存の図形を書き換える経路（[`crate::command::ReplaceGeometries`]）が、
    /// **図面へ入れる前に**不正な形を止めるために使う。`NaN` や無限大が座標へ流れると
    /// 図形が消えて原因が追えなくなる（設計原則 6）ので、ここで `Err` にする。
    ///
    /// 判定はすべて [`crate::geom::tolerance`] を経由する（既存の `is_degenerate` を再利用）。
    ///
    /// | 種類 | 不正とみなすもの |
    /// |---|---|
    /// | 線分 | 端点が非有限、長さがトレランス内でゼロ |
    /// | 円 | 中心・半径が非有限、半径が 0 以下またはトレランス内でゼロ |
    /// | 円弧 | 円の条件に加えて、開始角・終了角が非有限 |
    /// | 作図線 | 通過点が非有限、方向が単位ベクトルでない（[`Xline::new`] で作ること） |
    /// | ポリライン | 頂点・ふくらみが非有限、頂点が 2 未満、閉じた形にできない頂点数（[`Polyline::can_close`]。直線だけなら 3 要る）、開いているのに最後の頂点にふくらみがある、全頂点が同一点、円弧の区間が大きすぎて範囲を f64 で表せない |
    /// | 文字 | [`Text::validate`] に通らない（数が非有限、高さ・倍率・折り返しの幅が 0 以下、見える文字が無い、改行のほかの制御文字がある） |
    /// | 寸法 | [`Dimension::validate`] に通らない（数が非有限、測る長さや角度が 0、大きさ・尺度が 0 以下、出す文字が使えない） |
    /// | 塗り | [`Hatch::validate`] に通らない（数が非有限、開いた輪、面積の無い輪、線の間隔が 0 の模様） |
    /// | インスタンス | 配置が [`crate::component::Placement::new`] の検証に通らない（基点・回転が非有限、倍率が 0 以下） |
    ///
    /// 開始角と終了角がトレランス内で一致する円弧は**拒まない**。[`Arc::sweep`] の約束どおり
    /// 1 周の円弧として扱う（DXF から読んだ 0°→360° の円弧がこの形になる。ADR-0040）。
    ///
    /// インスタンスの**定義が存在するか**はここでは見ない（定義テーブルを引かない）。
    /// それは書き換えるコマンドの側で、元の図形と同じ定義かどうかと一緒に確かめる。
    ///
    /// # Errors
    ///
    /// 上の表に当たる場合 [`crate::error::CadError::DegenerateGeometry`]。
    pub fn validate(&self) -> crate::error::Result<()> {
        use crate::error::CadError::DegenerateGeometry;
        use crate::geom::tolerance::eq_len;

        match self {
            Self::Line(l) => {
                if !is_finite_point(l.a) || !is_finite_point(l.b) {
                    return Err(DegenerateGeometry("線分の端点が有限ではありません"));
                }
                if l.is_degenerate() {
                    return Err(DegenerateGeometry("線分の長さが 0 です"));
                }
            }
            Self::Circle(c) => validate_center_radius(c.center, c.radius)?,
            Self::Arc(a) => {
                validate_center_radius(a.center, a.radius)?;
                if !a.start_angle.is_finite() || !a.end_angle.is_finite() {
                    return Err(DegenerateGeometry("円弧の角度が有限ではありません"));
                }
            }
            Self::Xline(x) => {
                if !is_finite_point(x.origin) {
                    return Err(DegenerateGeometry("作図線の通過点が有限ではありません"));
                }
                let d = x.direction;
                if !d.x.is_finite() || !d.y.is_finite() || !eq_len(d.len(), 1.0) {
                    return Err(DegenerateGeometry(
                        "作図線の方向が単位ベクトルではありません",
                    ));
                }
            }
            Self::Polyline(p) => {
                if !p.points().all(is_finite_point) {
                    return Err(DegenerateGeometry("ポリラインの頂点が有限ではありません"));
                }
                if !p.vertices.iter().all(|v| v.bulge.is_finite()) {
                    return Err(DegenerateGeometry(
                        "ポリラインのふくらみが有限ではありません",
                    ));
                }
                if p.vertices.len() < 2 || (p.closed && !p.can_close()) {
                    return Err(DegenerateGeometry("ポリラインの頂点が足りません"));
                }
                // `Polyline` は開いた線の最後のふくらみを 0 にそろえて持つ約束。
                if !p.closed && p.vertices.last().is_some_and(|v| v.bulge != 0.0) {
                    return Err(DegenerateGeometry(
                        "開いたポリラインの最後の頂点にふくらみがあります",
                    ));
                }
                let b = p.bbox();
                if !are_arcs_finite(p) || !is_finite_point(b.min) || !is_finite_point(b.max) {
                    return Err(DegenerateGeometry("ポリラインの円弧の区間が大きすぎます"));
                }
                if p.is_degenerate() {
                    return Err(DegenerateGeometry("ポリラインの長さが 0 です"));
                }
            }
            Self::Text(t) => t.validate()?,
            Self::Dimension(d) => d.validate()?,
            Self::Hatch(h) => h.validate()?,
            Self::Instance(i) => {
                let pl = i.placement;
                component::Placement::new(pl.origin, pl.rotation, pl.scale, pl.flipped)?;
            }
        }
        Ok(())
    }

    /// 座標がどれも有限か。**大きな値から作った形は、図面に入れる前に確かめる。**
    ///
    /// 打った値が有限でも、足し引きや掛け算をした座標は無限大や非数になりうる。形として成り立つか
    /// （[`Self::validate`]）は見ない。長さ 0 の線分は通す。
    #[must_use]
    pub fn is_in_range(&self, defs: &DefinitionTable) -> bool {
        // 円や円弧の範囲の端。
        let round = |c: Point2, r: f64| {
            let r = Vec2::new(r, r);
            is_finite_point(c - r) && is_finite_point(c + r)
        };
        match self {
            Self::Line(l) => is_finite_point(l.a) && is_finite_point(l.b),
            Self::Circle(c) => round(c.center, c.radius),
            Self::Arc(a) => {
                round(a.center, a.radius) && a.start_angle.is_finite() && a.end_angle.is_finite()
            }
            Self::Xline(x) => {
                is_finite_point(x.origin) && x.direction.x.is_finite() && x.direction.y.is_finite()
            }
            Self::Polyline(p) => is_finite_outline(p),
            Self::Text(t) => round(t.position, t.height) && t.rotation.is_finite(),
            Self::Dimension(d) => {
                d.points().into_iter().all(is_finite_point) && d.style.scale.is_finite()
            }
            Self::Hatch(h) => {
                let area = |l: &Polyline| {
                    let size = l.bbox().max - l.bbox().min;
                    size.x * size.y
                };
                let is_sound = |l: &Polyline| is_finite_outline(l) && area(l).is_finite();
                h.loops.iter().all(is_sound) && h.fill.is_finite()
            }
            Self::Instance(i) => {
                let place = i.placement;
                let size = place.scale.abs();
                is_finite_point(place.origin) && place.rotation.is_finite() && size.is_finite()
                    // 中身を求めるのは重いので、あふれるおそれのある大きさのときだけ。
                    && (size.max(place.origin.x.abs()).max(place.origin.y.abs()) < 1e100
                        || component::resolve(i, defs).iter().all(|g| g.is_in_range(defs)))
            }
        }
    }

    /// 平行移動した複製を作る。
    #[must_use]
    pub fn translated(&self, v: Vec2) -> Self {
        match self {
            Self::Line(l) => Self::Line(l.translated(v)),
            Self::Circle(c) => Self::Circle(c.translated(v)),
            Self::Arc(a) => Self::Arc(a.translated(v)),
            Self::Xline(x) => Self::Xline(x.translated(v)),
            Self::Polyline(p) => Self::Polyline(p.translated(v)),
            Self::Text(t) => Self::Text(t.translated(v)),
            Self::Dimension(d) => Self::Dimension(Box::new(d.translated(v))),
            Self::Hatch(h) => Self::Hatch(h.translated(v)),
            // 中身は触らず、配置の基点だけを動かす。
            Self::Instance(i) => {
                let mut p = i.placement;
                p.origin += v;
                Self::Instance(i.with_placement(p))
            }
        }
    }

    /// `regions` のいずれかに入っている定義点だけを `delta` ぶん動かす。
    ///
    /// `regions` が空のときは図形全体を平行移動する（MOVE と同じ）。
    /// AutoCAD は交差窓を複数回重ねられるので、範囲は 1 つではなくスライスで受ける。
    #[must_use]
    pub fn stretched(&self, regions: &[Aabb], delta: Vec2) -> Self {
        if regions.is_empty() {
            return self.translated(delta);
        }
        let inside = |p: Point2| regions.iter().any(|r| r.contains(p));
        let move_if_inside = |p: Point2| if inside(p) { p + delta } else { p };
        match self {
            Self::Line(l) => Self::Line(Line::new(move_if_inside(l.a), move_if_inside(l.b))),
            // 中心が範囲内のときだけ図形全体を動かす。半径・角度は不変。
            Self::Circle(c) => {
                if inside(c.center) {
                    Self::Circle(c.translated(delta))
                } else {
                    Self::Circle(*c)
                }
            }
            Self::Arc(a) => {
                if inside(a.center) {
                    Self::Arc(a.translated(delta))
                } else {
                    Self::Arc(*a)
                }
            }
            // 無限直線に「範囲内の定義点」という概念が無いので、円や円弧と同じく
            // 通過点が範囲に入っているときだけ全体を動かす。
            Self::Xline(x) => {
                if inside(x.origin) {
                    Self::Xline(x.translated(delta))
                } else {
                    Self::Xline(*x)
                }
            }
            // 動くのは範囲内の頂点だけ。円弧の区間はふくらみ（中心角）を保つので、
            // 片端だけが動くと同じ中心角のまま伸び縮みする。
            Self::Polyline(p) => Self::Polyline(p.map_points(move_if_inside)),
            // 円と同じ。字の大きさや折り返しの幅は変わらない。
            Self::Text(t) => {
                if inside(t.position) {
                    Self::Text(t.translated(delta))
                } else {
                    Self::Text(t.clone())
                }
            }
            // 動くのは範囲内の測る点だけ。値も変わる。
            Self::Dimension(d) => Self::Dimension(Box::new(d.stretched(regions, delta))),
            // ポリラインと同じ。模様は、全部の頂点が動くときだけ一緒に動く。
            Self::Hatch(h) => Self::Hatch(h.stretched(inside, delta)),
            // インスタンスは変形できない。AutoCAD と同じく、基点が範囲に入っていれば
            // 全体を平行移動し、そうでなければ動かさない。
            Self::Instance(i) => {
                if inside(i.placement.origin) {
                    let mut p = i.placement;
                    p.origin += delta;
                    Self::Instance(i.with_placement(p))
                } else {
                    Self::Instance(i.clone())
                }
            }
        }
    }

    /// `center` を中心に `angle`（ラジアン、反時計回り）だけ回転する。
    #[must_use]
    pub fn rotated(&self, center: Point2, angle: f64) -> Self {
        let rot = |p: Point2| center + (p - center).rotated(angle);
        match self {
            Self::Line(l) => Self::Line(Line::new(rot(l.a), rot(l.b))),
            // 中心のみ回転する。半径は不変。
            Self::Circle(c) => Self::Circle(Circle::new(rot(c.center), c.radius)),
            // 中心を回転し、開始角・終了角の両方に angle を加える。
            Self::Arc(a) => Self::Arc(Arc::new(
                rot(a.center),
                a.radius,
                a.start_angle + angle,
                a.end_angle + angle,
            )),
            Self::Xline(x) => Self::Xline(x.rotated(center, angle)),
            Self::Polyline(p) => Self::Polyline(p.map_points(rot)),
            Self::Text(t) => Self::Text(t.rotated(center, angle)),
            Self::Dimension(d) => Self::Dimension(Box::new(d.rotated(center, angle))),
            Self::Hatch(h) => Self::Hatch(h.rotated(center, angle)),
            // 基点を回し、配置の回転角に加える。中身は触らない。
            Self::Instance(i) => {
                let mut pl = i.placement;
                pl.origin = rot(pl.origin);
                pl.rotation += angle;
                Self::Instance(i.with_placement(pl))
            }
        }
    }

    /// `center` を中心に `factor` 倍に拡大縮小する。
    ///
    /// `factor` が `0` または有限値でない（NaN・無限大）場合は安全策として `self` を
    /// そのまま返す。`factor` の妥当性検証は呼び出し側の責務であり、ここでは
    /// 縮退したジオメトリ（半径 0 の円など）を作らないための最終防衛線に過ぎない。
    #[must_use]
    pub fn scaled(&self, center: Point2, factor: f64) -> Self {
        if !factor.is_finite() || factor == 0.0 {
            return self.clone();
        }
        let scale = |p: Point2| center + (p - center) * factor;
        match self {
            Self::Line(l) => Self::Line(Line::new(scale(l.a), scale(l.b))),
            // 中心が動き、半径も factor 倍になる。
            Self::Circle(c) => Self::Circle(Circle::new(scale(c.center), c.radius * factor)),
            // 中心が動き、半径も factor 倍になる。角度は不変。
            Self::Arc(a) => Self::Arc(Arc::new(
                scale(a.center),
                a.radius * factor,
                a.start_angle,
                a.end_angle,
            )),
            Self::Xline(x) => Self::Xline(x.scaled(center, factor)),
            // 負の倍率は 180 度の回転なので回る向きは変わらない。ふくらみもそのまま。
            Self::Polyline(p) => Self::Polyline(p.map_points(scale)),
            Self::Text(t) => Self::Text(t.scaled(center, factor)),
            // 値は factor 倍になる。文字と矢印の大きさは変わらない。
            Self::Dimension(d) => Self::Dimension(Box::new(d.scaled(center, factor))),
            // 模様の間隔も factor 倍になる。
            Self::Hatch(h) => Self::Hatch(h.scaled(center, factor)),
            // 基点を移し、配置の倍率にかける。
            //
            // `Placement` の不変条件は「倍率は正」なので、負の factor は絶対値へ回す。
            // **2 次元では負の一様倍率は反射ではなく 180 度回転**（行列式が +1）なので、
            // 反転フラグではなく回転角へ足す。反転フラグを立てると別の図形になる。
            Self::Instance(i) => {
                let mut pl = i.placement;
                pl.origin = scale(pl.origin);
                pl.scale *= factor.abs();
                if factor < 0.0 {
                    pl.rotation += std::f64::consts::PI;
                }
                Self::Instance(i.with_placement(pl))
            }
        }
    }

    /// `axis` を鏡像軸として反転する。
    ///
    /// `axis` が退化している（長さ 0）場合は反転先が定まらないため `self` を
    /// そのまま返す（NaN を作らない）。
    ///
    /// `Arc` は反射によって掃引の向き（CCW）が逆転するため、単に端点を反射する
    /// だけでは足りない。`start_angle` と `end_angle` を入れ替えたうえで反射する
    /// ことで、「`start_angle` から `end_angle` へ CCW」という不変条件を保つ
    /// （入れ替えを忘れると、鏡像の弧ではなく円の残り部分＝補角の弧になる）。
    #[must_use]
    pub fn mirrored(&self, axis: &Line) -> Self {
        if axis.is_degenerate() {
            return self.clone();
        }
        match self {
            Self::Line(l) => Self::Line(Line::new(
                reflect_point(axis, l.a),
                reflect_point(axis, l.b),
            )),
            // 中心のみ反射する。半径は不変。
            Self::Circle(c) => Self::Circle(Circle::new(reflect_point(axis, c.center), c.radius)),
            Self::Arc(a) => {
                // 非退化なので axis.dir() は必ず Some。
                let axis_angle = axis.dir().expect("非退化な axis のはず").angle();
                let new_center = reflect_point(axis, a.center);
                // 反射で向きが逆転するため start/end を入れ替えて反射する。
                let new_start = 2.0 * axis_angle - a.end_angle;
                let new_end = 2.0 * axis_angle - a.start_angle;
                Self::Arc(Arc::new(new_center, a.radius, new_start, new_end))
            }
            Self::Xline(x) => Self::Xline(x.mirrored(axis)),
            // 円弧の区間も `Arc` と同じく回る向きが逆になる（ふくらみの符号が変わる）。
            Self::Polyline(p) => Self::Polyline(p.reflected(|v| reflect_point(axis, v))),
            // 字は裏返さない（枠だけが鏡像の位置に来る）。
            Self::Text(t) => Self::Text(t.mirrored(axis)),
            Self::Dimension(d) => Self::Dimension(Box::new(d.mirrored(axis))),
            Self::Hatch(h) => {
                // 非退化なので axis.dir() は必ず Some。
                let axis_angle = axis.dir().expect("非退化な axis のはず").angle();
                Self::Hatch(h.mirrored(|v| reflect_point(axis, v), axis_angle))
            }
            // 中身は触らず、配置だけを鏡像にする。
            //
            // インスタンスの変換を複素数で書くと `z → s·e^{iφ}·z + t`（非反転）または
            // `z → s·e^{iφ}·z̄ + t`（反転）。軸（角度 θ、点 a を通る）での鏡像
            // `M(z) = e^{2iθ}·(z̄ - ā) + a` を合成すると、どちらの場合も
            //
            //   倍率  : そのまま
            //   回転  : 2θ − φ
            //   反転  : 反転する
            //   基点  : 軸で反射した点
            //
            // になる。**`Arc` の `2·axis_angle − angle` と同じ形**で、
            // これは偶然ではなく「反射が向きを逆転させる」同じ事情（ADR-0020）。
            Self::Instance(i) => {
                // 非退化なので axis.dir() は必ず Some。
                let axis_angle = axis.dir().expect("非退化な axis のはず").angle();
                let mut pl = i.placement;
                pl.origin = reflect_point(axis, pl.origin);
                pl.rotation = 2.0 * axis_angle - pl.rotation;
                pl.flipped = !pl.flipped;
                Self::Instance(i.with_placement(pl))
            }
        }
    }

    /// 利用者が鏡像にした結果（MIRROR）。[`Self::mirrored`] と違い、上下逆さまに読める向きになった文字は、
    /// 同じ場所のまま読める向きに直す。
    #[must_use]
    pub fn mirrored_readable(&self, axis: &Line) -> Self {
        match self.mirrored(axis) {
            Self::Text(t) => Self::Text(t.upright()),
            other => other,
        }
    }
}

/// 座標が両方とも有限か。
fn is_finite_point(p: Point2) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

/// 頂点とふくらみが有限で、円弧の区間も弧として扱えるか。
fn is_finite_outline(p: &Polyline) -> bool {
    p.points().all(is_finite_point)
        && p.vertices.iter().all(|v| v.bulge.is_finite())
        && are_arcs_finite(p)
}

/// 円弧の区間の大きさ（弦長 × ふくらみ）が f64 に収まるか。頂点もふくらみも有限でも、収まらないことがある。
/// [`crate::geom::Segment::new`] はそれを直線として扱うので、断らないと黙って別の形になる。
fn are_arcs_finite(p: &Polyline) -> bool {
    let count = p.vertices.len();
    p.vertices.iter().enumerate().all(|(i, v)| {
        let next = p.vertices[(i + 1) % count];
        v.bulge == 0.0 || (v.point.dist(next.point) * v.bulge).is_finite()
    })
}

/// 円・円弧に共通する「中心と半径」の検証。
fn validate_center_radius(center: Point2, radius: f64) -> crate::error::Result<()> {
    use crate::error::CadError::DegenerateGeometry;
    if !is_finite_point(center) {
        return Err(DegenerateGeometry("中心が有限ではありません"));
    }
    // `is_zero_len` だけでは負の半径を弾けないので `<= 0.0` も見る。NaN は `is_finite` で弾く。
    if !radius.is_finite() || radius <= 0.0 || crate::geom::tolerance::is_zero_len(radius) {
        return Err(DegenerateGeometry(
            "半径は 0 より大きい有限の値でなければなりません",
        ));
    }
    Ok(())
}

/// 点 `p` を `axis`（非退化前提）に関して反射する。
///
/// `axis.closest_param` は無限直線への射影なので、線分の外側でも正しく使える。
fn reflect_point(axis: &Line, p: Point2) -> Point2 {
    let foot = axis.point_at(axis.closest_param(p));
    foot + (foot - p)
}

/// 図面を構成する 1 要素。
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    /// 図形。
    pub geom: Geometry,
    /// 所属レイヤ。
    pub layer: LayerId,
    /// 色。既定はレイヤの色に従う。
    pub color: ColorSpec,
    /// 所属グループ。属していなければ `None`。
    ///
    /// 所属は **エンティティ側だけが持つ**。グループ側にメンバー一覧を持たせると
    /// 削除や Undo のたびに両方を更新する必要があり、片方だけ直し損ねる事故が起きる。
    pub group: Option<GroupId>,
}

impl Entity {
    /// レイヤの色に従う要素を作る。
    #[must_use]
    pub fn new(geom: Geometry, layer: LayerId) -> Self {
        Self {
            geom,
            layer,
            color: ColorSpec::ByLayer,
            group: None,
        }
    }

    /// 境界ボックス。
    ///
    /// `defs` が必要な理由は [`Geometry::bbox`] を参照。
    #[must_use]
    pub fn bbox(&self, defs: &DefinitionTable) -> Aabb {
        self.geom.bbox(defs)
    }

    /// 平行移動した複製を作る（レイヤ・色は変わらない）。
    #[must_use]
    pub fn translated(&self, v: Vec2) -> Self {
        Self {
            geom: self.geom.translated(v),
            layer: self.layer,
            color: self.color,
            group: self.group,
        }
    }

    /// `regions` に入っている定義点だけを動かした複製を作る（レイヤ・色は変わらない）。
    #[must_use]
    pub fn stretched(&self, regions: &[Aabb], delta: Vec2) -> Self {
        Self {
            geom: self.geom.stretched(regions, delta),
            layer: self.layer,
            color: self.color,
            group: self.group,
        }
    }

    /// `center` を中心に回転した複製を作る（レイヤ・色は変わらない）。
    #[must_use]
    pub fn rotated(&self, center: Point2, angle: f64) -> Self {
        Self {
            geom: self.geom.rotated(center, angle),
            layer: self.layer,
            color: self.color,
            group: self.group,
        }
    }

    /// `center` を中心に拡大縮小した複製を作る（レイヤ・色は変わらない）。
    #[must_use]
    pub fn scaled(&self, center: Point2, factor: f64) -> Self {
        Self {
            geom: self.geom.scaled(center, factor),
            layer: self.layer,
            color: self.color,
            group: self.group,
        }
    }

    /// `axis` を鏡像軸として反転した複製を作る（レイヤ・色は変わらない）。文字は読める向きにする
    /// （[`Geometry::mirrored_readable`]）。
    #[must_use]
    pub fn mirrored_readable(&self, axis: &Line) -> Self {
        Self {
            geom: self.geom.mirrored_readable(axis),
            layer: self.layer,
            color: self.color,
            group: self.group,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::DefinitionTable;

    /// テスト用の空の定義テーブル。
    ///
    /// インスタンスを含まない図形の `bbox` / `dist_to` は定義を引かないので、
    /// 空でよい。インスタンスを扱うテストは `component` 側にある。
    fn defs() -> DefinitionTable {
        DefinitionTable::new()
    }
    use crate::geom::tolerance::{eq_angle, eq_len};
    use crate::geom::{Point2 as P, Vec2 as V};
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

    fn line_geom(a: (f64, f64), b: (f64, f64)) -> Geometry {
        Geometry::Line(Line::new(P::new(a.0, a.1), P::new(b.0, b.1)))
    }

    fn line_at(g: &Geometry) -> Line {
        match g {
            Geometry::Line(l) => *l,
            other => panic!("Line のはず: {other:?}"),
        }
    }

    fn circle_at(g: &Geometry) -> Circle {
        match g {
            Geometry::Circle(c) => *c,
            other => panic!("Circle のはず: {other:?}"),
        }
    }

    fn arc_at(g: &Geometry) -> Arc {
        match g {
            Geometry::Arc(a) => *a,
            other => panic!("Arc のはず: {other:?}"),
        }
    }

    fn polyline_at(g: &Geometry) -> &Polyline {
        match g {
            Geometry::Polyline(p) => p,
            other => panic!("Polyline のはず: {other:?}"),
        }
    }

    #[test]
    fn geometry_bbox_dispatches_to_polyline() {
        let g = Geometry::Polyline(Polyline::rectangle(P::new(0.0, 0.0), P::new(2.0, 3.0)));
        let b = g.bbox(&defs());
        assert_eq!(b.min, P::new(0.0, 0.0));
        assert_eq!(b.max, P::new(2.0, 3.0));
    }

    #[test]
    fn geometry_dist_to_dispatches_to_polyline() {
        let g = Geometry::Polyline(Polyline::new(
            vec![P::new(0.0, 0.0), P::new(10.0, 0.0)],
            false,
        ));
        assert!(eq_len(g.dist_to(&defs(), P::new(5.0, 3.0)), 3.0));
    }

    #[test]
    fn geometry_type_name_polyline_is_lwpolyline() {
        let g = Geometry::Polyline(Polyline::new(vec![], false));
        assert_eq!(g.type_name(), "LWPOLYLINE");
    }

    #[test]
    fn geometry_type_name_other_variants() {
        assert_eq!(line_geom((0.0, 0.0), (1.0, 1.0)).type_name(), "LINE");
        assert_eq!(
            Geometry::Circle(Circle::new(P::ORIGIN, 1.0)).type_name(),
            "CIRCLE"
        );
        assert_eq!(
            Geometry::Arc(Arc::new(P::ORIGIN, 1.0, 0.0, 1.0)).type_name(),
            "ARC"
        );
    }

    #[test]
    fn geometry_translated_line() {
        let g = line_geom((0.0, 0.0), (1.0, 1.0));
        let moved = g.translated(V::new(5.0, 5.0));
        assert_eq!(moved, line_geom((5.0, 5.0), (6.0, 6.0)));
    }

    #[test]
    fn entity_translated_keeps_layer_and_color() {
        let e = Entity::new(line_geom((0.0, 0.0), (1.0, 0.0)), LayerId::ZERO);
        let moved = e.translated(V::new(3.0, 4.0));
        assert_eq!(moved.layer, e.layer);
        assert_eq!(moved.color, e.color);
        assert_eq!(moved.geom, line_geom((3.0, 4.0), (4.0, 4.0)));
    }

    // ---- stretched --------------------------------------------------------

    /// `(0,0)-(10,10)` の範囲。
    fn region() -> Aabb {
        Aabb::new(P::new(0.0, 0.0), P::new(10.0, 10.0))
    }

    /// `region()` とは重ならない範囲。
    fn other_region() -> Aabb {
        Aabb::new(P::new(100.0, 100.0), P::new(110.0, 110.0))
    }

    #[test]
    fn geometry_stretched_empty_regions_equals_translated_line() {
        let g = line_geom((1.0, 1.0), (2.0, 2.0));
        let delta = V::new(5.0, -3.0);
        assert_eq!(g.stretched(&[], delta), g.translated(delta));
    }

    #[test]
    fn geometry_stretched_empty_regions_equals_translated_circle() {
        let g = Geometry::Circle(Circle::new(P::new(1.0, 1.0), 3.0));
        let delta = V::new(5.0, -3.0);
        assert_eq!(g.stretched(&[], delta), g.translated(delta));
    }

    #[test]
    fn geometry_stretched_empty_regions_equals_translated_arc() {
        let g = Geometry::Arc(Arc::new(P::new(1.0, 1.0), 3.0, 0.0, 1.0));
        let delta = V::new(5.0, -3.0);
        assert_eq!(g.stretched(&[], delta), g.translated(delta));
    }

    #[test]
    fn geometry_stretched_empty_regions_equals_translated_polyline() {
        let g = Geometry::Polyline(Polyline::rectangle(P::new(0.0, 0.0), P::new(2.0, 3.0)));
        let delta = V::new(5.0, -3.0);
        assert_eq!(g.stretched(&[], delta), g.translated(delta));
    }

    #[test]
    fn geometry_stretched_line_only_a_inside_moves_a_only() {
        // a は region の内側、b はその外側。
        let g = line_geom((1.0, 1.0), (50.0, 50.0));
        let moved = g.stretched(&[region()], V::new(5.0, 5.0));
        assert_eq!(moved, line_geom((6.0, 6.0), (50.0, 50.0)));
    }

    #[test]
    fn geometry_stretched_line_only_b_inside_moves_b_only() {
        let g = line_geom((50.0, 50.0), (1.0, 1.0));
        let moved = g.stretched(&[region()], V::new(5.0, 5.0));
        assert_eq!(moved, line_geom((50.0, 50.0), (6.0, 6.0)));
    }

    #[test]
    fn geometry_stretched_line_both_inside_equals_translated() {
        let g = line_geom((1.0, 1.0), (2.0, 2.0));
        let delta = V::new(5.0, 5.0);
        assert_eq!(g.stretched(&[region()], delta), g.translated(delta));
    }

    #[test]
    fn geometry_stretched_line_neither_inside_is_unchanged() {
        let g = line_geom((50.0, 50.0), (60.0, 60.0));
        let moved = g.stretched(&[region()], V::new(5.0, 5.0));
        assert_eq!(moved, g);
    }

    #[test]
    fn geometry_stretched_polyline_moves_only_vertices_inside_region() {
        // 4 頂点のうち先頭 2 つだけが region の内側。
        let g = Geometry::Polyline(Polyline::new(
            vec![
                P::new(1.0, 1.0),
                P::new(2.0, 2.0),
                P::new(50.0, 50.0),
                P::new(60.0, 60.0),
            ],
            false,
        ));
        let moved = g.stretched(&[region()], V::new(3.0, 3.0));
        let expected = Geometry::Polyline(Polyline::new(
            vec![
                P::new(4.0, 4.0),
                P::new(5.0, 5.0),
                P::new(50.0, 50.0),
                P::new(60.0, 60.0),
            ],
            false,
        ));
        assert_eq!(moved, expected);
    }

    #[test]
    fn geometry_stretched_polyline_preserves_closed_flag_and_vertex_count() {
        let g = Geometry::Polyline(Polyline::rectangle(P::new(0.0, 0.0), P::new(2.0, 3.0)));
        let moved = g.stretched(&[region()], V::new(1.0, 1.0));
        match (&g, &moved) {
            (Geometry::Polyline(orig), Geometry::Polyline(m)) => {
                assert_eq!(m.closed, orig.closed);
                assert_eq!(m.vertex_count(), orig.vertex_count());
            }
            _ => panic!("Polyline のはず"),
        }
    }

    #[test]
    fn geometry_stretched_circle_center_inside_moves_whole_circle_radius_unchanged() {
        let g = Geometry::Circle(Circle::new(P::new(5.0, 5.0), 3.0));
        let moved = g.stretched(&[region()], V::new(2.0, 2.0));
        assert_eq!(moved, Geometry::Circle(Circle::new(P::new(7.0, 7.0), 3.0)));
    }

    #[test]
    fn geometry_stretched_circle_center_outside_is_unchanged_even_when_circumference_crosses_region(
    ) {
        // 中心は region の外だが、半径が大きいため円周は region と交差する。
        let g = Geometry::Circle(Circle::new(P::new(15.0, 5.0), 8.0));
        let moved = g.stretched(&[region()], V::new(2.0, 2.0));
        assert_eq!(moved, g);
    }

    #[test]
    fn geometry_stretched_arc_center_inside_moves_radius_and_angles_unchanged() {
        let g = Geometry::Arc(Arc::new(P::new(5.0, 5.0), 3.0, 0.1, 1.5));
        let moved = g.stretched(&[region()], V::new(2.0, 2.0));
        assert_eq!(
            moved,
            Geometry::Arc(Arc::new(P::new(7.0, 7.0), 3.0, 0.1, 1.5))
        );
    }

    #[test]
    fn geometry_stretched_arc_center_outside_is_unchanged() {
        let g = Geometry::Arc(Arc::new(P::new(50.0, 50.0), 3.0, 0.1, 1.5));
        let moved = g.stretched(&[region()], V::new(2.0, 2.0));
        assert_eq!(moved, g);
    }

    #[test]
    fn geometry_stretched_multiple_regions_point_in_either_moves() {
        // a は region() の内側、b は other_region() の内側。両方とも動くはず。
        let g = line_geom((1.0, 1.0), (105.0, 105.0));
        let moved = g.stretched(&[region(), other_region()], V::new(1.0, 1.0));
        assert_eq!(moved, line_geom((2.0, 2.0), (106.0, 106.0)));
    }

    #[test]
    fn geometry_stretched_multiple_overlapping_regions_moves_point_exactly_once() {
        // 2 つの重なり合う範囲の両方に入る点でも、delta が 2 重にはかからない。
        let overlap_a = Aabb::new(P::new(0.0, 0.0), P::new(10.0, 10.0));
        let overlap_b = Aabb::new(P::new(5.0, 5.0), P::new(15.0, 15.0));
        let g = line_geom((7.0, 7.0), (100.0, 100.0));
        let moved = g.stretched(&[overlap_a, overlap_b], V::new(3.0, 3.0));
        assert_eq!(moved, line_geom((10.0, 10.0), (100.0, 100.0)));
    }

    #[test]
    fn geometry_stretched_large_coordinates() {
        let big_region = Aabb::new(P::new(0.0, 0.0), P::new(2.0e6, 2.0e6));
        let g = line_geom((1.0e6, 1.0e6), (5.0e6, 5.0e6));
        let moved = g.stretched(&[big_region], V::new(1.0e6, 0.0));
        assert_eq!(moved, line_geom((2.0e6, 1.0e6), (5.0e6, 5.0e6)));
    }

    #[test]
    fn entity_stretched_keeps_layer_and_color() {
        let e = Entity::new(line_geom((1.0, 1.0), (50.0, 50.0)), LayerId::ZERO);
        let moved = e.stretched(&[region()], V::new(2.0, 2.0));
        assert_eq!(moved.layer, e.layer);
        assert_eq!(moved.color, e.color);
        assert_eq!(moved.geom, line_geom((3.0, 3.0), (50.0, 50.0)));
    }

    // ---- rotated ------------------------------------------------------------

    #[test]
    fn geometry_rotated_line_quarter_turn() {
        let g = line_geom((1.0, 0.0), (1.0, 1.0));
        let rotated = g.rotated(P::ORIGIN, FRAC_PI_2);
        let l = line_at(&rotated);
        assert!(l.a.eq_tol(P::new(0.0, 1.0)));
        assert!(l.b.eq_tol(P::new(-1.0, 1.0)));
    }

    #[test]
    fn geometry_rotated_by_zero_is_identity() {
        let g = line_geom((2.0, 3.0), (5.0, 7.0));
        let rotated = g.rotated(P::new(1.0, 1.0), 0.0);
        let l = line_at(&rotated);
        assert!(l.a.eq_tol(P::new(2.0, 3.0)));
        assert!(l.b.eq_tol(P::new(5.0, 7.0)));
    }

    #[test]
    fn geometry_rotated_by_tau_is_identity() {
        let g = line_geom((2.0, 3.0), (5.0, 7.0));
        let rotated = g.rotated(P::new(1.0, 1.0), TAU);
        let l = line_at(&rotated);
        assert!(l.a.eq_tol(P::new(2.0, 3.0)));
        assert!(l.b.eq_tol(P::new(5.0, 7.0)));
    }

    #[test]
    fn geometry_rotated_circle_center_moves_radius_unchanged() {
        let g = Geometry::Circle(Circle::new(P::new(1.0, 0.0), 5.0));
        let rotated = g.rotated(P::ORIGIN, FRAC_PI_2);
        let c = circle_at(&rotated);
        assert!(c.center.eq_tol(P::new(0.0, 1.0)));
        assert!(eq_len(c.radius, 5.0));
    }

    #[test]
    fn geometry_rotated_arc_shifts_both_angles() {
        let g = Geometry::Arc(Arc::new(P::new(1.0, 0.0), 2.0, 0.2, 1.0));
        let rotated = g.rotated(P::ORIGIN, FRAC_PI_4);
        let a = arc_at(&rotated);
        let expected_center = P::ORIGIN + V::new(1.0, 0.0).rotated(FRAC_PI_4);
        assert!(a.center.eq_tol(expected_center));
        assert!(eq_len(a.radius, 2.0));
        assert!(eq_angle(a.start_angle, 0.2 + FRAC_PI_4));
        assert!(eq_angle(a.end_angle, 1.0 + FRAC_PI_4));
    }

    #[test]
    fn geometry_rotated_polyline_preserves_closed_and_vertex_count() {
        let g = Geometry::Polyline(Polyline::rectangle(P::new(0.0, 0.0), P::new(2.0, 3.0)));
        let rotated = g.rotated(P::new(1.0, 1.0), FRAC_PI_2);
        let p = polyline_at(&rotated);
        assert!(p.closed);
        assert_eq!(p.vertex_count(), 4);
    }

    // ---- scaled ---------------------------------------------------------------

    #[test]
    fn geometry_scaled_line() {
        let g = line_geom((2.0, 0.0), (2.0, 1.0));
        let scaled = g.scaled(P::ORIGIN, 3.0);
        let l = line_at(&scaled);
        assert!(l.a.eq_tol(P::new(6.0, 0.0)));
        assert!(l.b.eq_tol(P::new(6.0, 3.0)));
    }

    #[test]
    fn geometry_scaled_by_one_is_identity() {
        let g = line_geom((2.0, 3.0), (5.0, 7.0));
        let scaled = g.scaled(P::new(1.0, 1.0), 1.0);
        let l = line_at(&scaled);
        assert!(l.a.eq_tol(P::new(2.0, 3.0)));
        assert!(l.b.eq_tol(P::new(5.0, 7.0)));
    }

    #[test]
    fn geometry_scaled_zero_factor_returns_self() {
        let g = line_geom((2.0, 3.0), (5.0, 7.0));
        assert_eq!(g.scaled(P::new(5.0, 5.0), 0.0), g);
    }

    #[test]
    fn geometry_scaled_nan_factor_returns_self() {
        let g = line_geom((2.0, 3.0), (5.0, 7.0));
        assert_eq!(g.scaled(P::new(5.0, 5.0), f64::NAN), g);
    }

    #[test]
    fn geometry_scaled_infinite_factor_returns_self() {
        let g = line_geom((2.0, 3.0), (5.0, 7.0));
        assert_eq!(g.scaled(P::new(5.0, 5.0), f64::INFINITY), g);
    }

    #[test]
    fn geometry_scaled_circle_radius_scales() {
        let g = Geometry::Circle(Circle::new(P::new(2.0, 0.0), 4.0));
        let scaled = g.scaled(P::ORIGIN, 2.0);
        let c = circle_at(&scaled);
        assert!(c.center.eq_tol(P::new(4.0, 0.0)));
        assert!(eq_len(c.radius, 8.0));
    }

    #[test]
    fn geometry_scaled_arc_radius_scales_angles_unchanged() {
        let g = Geometry::Arc(Arc::new(P::new(2.0, 0.0), 4.0, 0.3, 1.2));
        let scaled = g.scaled(P::ORIGIN, 2.0);
        let a = arc_at(&scaled);
        assert!(a.center.eq_tol(P::new(4.0, 0.0)));
        assert!(eq_len(a.radius, 8.0));
        assert!(eq_angle(a.start_angle, 0.3));
        assert!(eq_angle(a.end_angle, 1.2));
    }

    #[test]
    fn geometry_scaled_polyline_preserves_closed_and_vertex_count() {
        let g = Geometry::Polyline(Polyline::rectangle(P::new(0.0, 0.0), P::new(2.0, 3.0)));
        let scaled = g.scaled(P::new(1.0, 1.0), 2.0);
        let p = polyline_at(&scaled);
        assert!(p.closed);
        assert_eq!(p.vertex_count(), 4);
    }

    // ---- mirrored ---------------------------------------------------------------

    fn x_axis() -> Line {
        Line::new(P::ORIGIN, P::new(1.0, 0.0))
    }

    #[test]
    fn geometry_mirrored_line_across_x_axis() {
        let g = line_geom((2.0, 3.0), (5.0, -1.0));
        let mirrored = g.mirrored(&x_axis());
        let l = line_at(&mirrored);
        assert!(l.a.eq_tol(P::new(2.0, -3.0)));
        assert!(l.b.eq_tol(P::new(5.0, 1.0)));
    }

    #[test]
    fn geometry_mirrored_twice_is_identity() {
        let axis = Line::new(P::new(0.0, 1.0), P::new(1.0, 1.0));
        let g = line_geom((2.0, 3.0), (5.0, -1.0));
        let twice = g.mirrored(&axis).mirrored(&axis);
        let l = line_at(&twice);
        assert!(l.a.eq_tol(P::new(2.0, 3.0)));
        assert!(l.b.eq_tol(P::new(5.0, -1.0)));
    }

    #[test]
    fn geometry_mirrored_degenerate_axis_returns_self() {
        let axis = Line::new(P::new(3.0, 3.0), P::new(3.0, 3.0));
        let g = line_geom((2.0, 3.0), (5.0, -1.0));
        assert_eq!(g.mirrored(&axis), g);
    }

    #[test]
    fn geometry_mirrored_circle_center_only_radius_unchanged() {
        let g = Geometry::Circle(Circle::new(P::new(2.0, 3.0), 5.0));
        let mirrored = g.mirrored(&x_axis());
        let c = circle_at(&mirrored);
        assert!(c.center.eq_tol(P::new(2.0, -3.0)));
        assert!(eq_len(c.radius, 5.0));
    }

    /// 鏡像で掃引方向が反転する落とし穴を明示的な角度でピン留めするテスト。
    ///
    /// 第一象限の四半円（0 〜 π/2, CCW）を X 軸で反転すると、
    /// 第四象限の四半円（-π/2 〜 0, CCW）になるはず。
    /// start/end を入れ替えずに単純に反射しただけだと、円の残り 3/4
    /// （補角の弧）になってしまう。
    #[test]
    fn geometry_mirrored_arc_swaps_start_and_end() {
        let g = Geometry::Arc(Arc::new(P::ORIGIN, 1.0, 0.0, FRAC_PI_2));
        let mirrored = g.mirrored(&x_axis());
        let a = arc_at(&mirrored);
        assert!(a.center.eq_tol(P::ORIGIN));
        assert!(eq_len(a.radius, 1.0));
        assert!(eq_angle(a.start_angle, -FRAC_PI_2));
        assert!(eq_angle(a.end_angle, 0.0));
    }

    #[test]
    fn geometry_mirrored_arc_twice_is_identity() {
        let axis = Line::new(P::new(0.0, 2.0), P::new(3.0, 2.0));
        let g = Geometry::Arc(Arc::new(P::new(1.0, 1.0), 3.0, 0.4, 2.1));
        let twice = g.mirrored(&axis).mirrored(&axis);
        let a = arc_at(&twice);
        assert!(a.center.eq_tol(P::new(1.0, 1.0)));
        assert!(eq_len(a.radius, 3.0));
        assert!(eq_angle(a.start_angle, 0.4));
        assert!(eq_angle(a.end_angle, 2.1));
    }

    #[test]
    fn geometry_mirrored_polyline_preserves_closed_and_vertex_count() {
        let g = Geometry::Polyline(Polyline::rectangle(P::new(0.0, 0.0), P::new(2.0, 3.0)));
        let mirrored = g.mirrored(&x_axis());
        let p = polyline_at(&mirrored);
        assert!(p.closed);
        assert_eq!(p.vertex_count(), 4);
    }

    // ---- Entity: rotated / scaled / mirrored -----------------------------------

    #[test]
    fn entity_rotated_keeps_layer_and_color() {
        let e = Entity::new(line_geom((1.0, 0.0), (1.0, 1.0)), LayerId::ZERO);
        let rotated = e.rotated(P::ORIGIN, FRAC_PI_2);
        assert_eq!(rotated.layer, e.layer);
        assert_eq!(rotated.color, e.color);
        let l = line_at(&rotated.geom);
        assert!(l.a.eq_tol(P::new(0.0, 1.0)));
    }

    #[test]
    fn entity_scaled_keeps_layer_and_color() {
        let e = Entity::new(line_geom((2.0, 0.0), (2.0, 1.0)), LayerId::ZERO);
        let scaled = e.scaled(P::ORIGIN, 3.0);
        assert_eq!(scaled.layer, e.layer);
        assert_eq!(scaled.color, e.color);
        let l = line_at(&scaled.geom);
        assert!(l.a.eq_tol(P::new(6.0, 0.0)));
    }

    #[test]
    fn entity_mirrored_keeps_layer_and_color() {
        let e = Entity::new(line_geom((2.0, 3.0), (5.0, -1.0)), LayerId::ZERO);
        let mirrored = e.mirrored_readable(&x_axis());
        assert_eq!(mirrored.layer, e.layer);
        assert_eq!(mirrored.color, e.color);
        let l = line_at(&mirrored.geom);
        assert!(l.a.eq_tol(P::new(2.0, -3.0)));
    }

    // ---- ポリラインの円弧の区間 ---------------------------------------------------

    use crate::geom::test_util::{folded, random_polyline};
    use crate::geom::PolyVertex;
    use crate::snap::test_util::Lcg;

    /// 円弧の区間つきの形を変形しても、折れ線に割ってから変形したものと同じになる。
    ///
    /// 割った側は点を写すだけなので、ふくらみの符号や大きさの扱いを間違えると食い違う。
    #[test]
    fn transforming_arcs_matches_transforming_the_folded_line() {
        /// 変形の名前と中身。
        type Change<'a> = (&'a str, &'a dyn Fn(&Geometry) -> Geometry);

        let mut rng = Lcg::new(12031);
        for i in 0..100 {
            let poly = random_polyline(&mut rng, i % 2 == 0);
            let mut point = || P::new(rng.next_f64(-50.0, 50.0), rng.next_f64(-50.0, 50.0));
            let (center, a, b) = (point(), point(), point());
            let axis = Line::new(a, b);
            let angle = rng.next_f64(-7.0, 7.0);
            let factor = rng.next_f64(0.2, 4.0);
            let changes: [Change; 6] = [
                ("移動", &|g| g.translated(b - a)),
                ("回転", &|g| g.rotated(center, angle)),
                ("尺度", &|g| g.scaled(center, factor)),
                ("負の尺度（半回転）", &|g| {
                    g.scaled(center, -factor)
                }),
                ("鏡像", &|g| g.mirrored(&axis)),
                ("鏡像してから回転", &|g| {
                    g.mirrored(&axis).rotated(center, angle)
                }),
            ];
            let bent = Geometry::Polyline(poly.clone());
            let chords = Geometry::Polyline(folded(&poly, 5));
            for (what, change) in changes {
                let moved = change(&bent);
                assert!(moved.validate().is_ok(), "{what}: {moved:?}");
                let actual = folded(polyline_at(&moved), 5);
                let expected = change(&chords);
                let expected = polyline_at(&expected);
                assert_eq!(actual.vertex_count(), expected.vertex_count(), "{what}");
                for (x, y) in actual.points().zip(expected.points()) {
                    assert!(x.eq_tol(y), "{i} 回目 {what}: {x:?} と {y:?}（{poly:?}）");
                }
            }
        }
    }

    /// STRETCH は範囲に入った頂点だけを動かし、ふくらみは保つ。
    #[test]
    fn stretching_keeps_the_bulges() {
        // 右側が半円の「かまぼこ」形。
        let g = Geometry::Polyline(Polyline::with_bulges(
            vec![
                PolyVertex::new(P::new(0.0, 0.0), 0.0),
                PolyVertex::new(P::new(10.0, 0.0), 1.0),
                PolyVertex::new(P::new(10.0, 4.0), 0.0),
                PolyVertex::new(P::new(0.0, 4.0), -0.5),
            ],
            true,
        ));
        // 右の 2 頂点を右へ。半円は大きさを変えずに動く。
        let right = [Aabb::new(P::new(9.0, -1.0), P::new(11.0, 5.0))];
        let wide = g.stretched(&right, V::new(5.0, 0.0));
        assert_eq!(
            polyline_at(&wide).vertices,
            vec![
                PolyVertex::new(P::new(0.0, 0.0), 0.0),
                PolyVertex::new(P::new(15.0, 0.0), 1.0),
                PolyVertex::new(P::new(15.0, 4.0), 0.0),
                PolyVertex::new(P::new(0.0, 4.0), -0.5),
            ]
        );
        assert!(eq_len(wide.bbox(&defs()).max.x, 17.0));
        // 上の 2 頂点を上へ。半円は半円のまま大きくなる（直径 4 → 10）。
        let top = [Aabb::new(P::new(-1.0, 3.0), P::new(11.0, 5.0))];
        let tall = g.stretched(&top, V::new(0.0, 6.0));
        assert!(eq_len(tall.bbox(&defs()).max.x, 15.0), "半径 5 の半円");
        // 範囲の外なら何も動かない。
        let nothing = [Aabb::new(P::new(50.0, 50.0), P::new(60.0, 60.0))];
        assert_eq!(g.stretched(&nothing, V::new(1.0, 1.0)), g);
    }

    /// 境界ボックスと距離は、頂点ではなく弧の形で決まる。
    #[test]
    fn bbox_and_distance_follow_the_arc() {
        let g = Geometry::Polyline(Polyline::with_bulges(
            vec![
                PolyVertex::new(P::new(-5.0, 0.0), 1.0),
                PolyVertex::new(P::new(5.0, 0.0), 0.0),
            ],
            false,
        ));
        assert!(eq_len(g.bbox(&defs()).min.y, -5.0));
        assert!(eq_len(g.dist_to(&defs(), P::new(0.0, -7.0)), 2.0));
        assert!(
            eq_len(g.dist_to(&defs(), P::ORIGIN), 5.0),
            "弦の上は弧から遠い"
        );
    }

    /// 形として成り立つもの・成り立たないもの。
    #[test]
    fn polylines_with_bulges_are_validated() {
        let poly = |vertices: &[(f64, f64, f64)], closed: bool| {
            // 約束を破った形も作れるように、そろえる作り方を通さない。
            Geometry::Polyline(Polyline {
                vertices: vertices
                    .iter()
                    .map(|&(x, y, bulge)| PolyVertex {
                        point: P::new(x, y),
                        bulge,
                    })
                    .collect(),
                closed,
            })
        };
        let ok = |g: Geometry| assert!(g.validate().is_ok(), "{g:?}: {:?}", g.validate());
        let bad = |g: Geometry| assert!(g.validate().is_err(), "{g:?} が通った");

        ok(poly(&[(0.0, 0.0, 1.0), (1.0, 0.0, 1.0)], true));
        ok(poly(&[(0.0, 0.0, 1.0), (1.0, 0.0, 0.0)], true));
        ok(poly(&[(0.0, 0.0, -9.0), (1.0, 0.0, 0.0)], false));
        // 直線だけで閉じるには 3 頂点要る（今までどおり）。
        bad(poly(&[(0.0, 0.0, 0.0), (1.0, 0.0, 0.0)], true));
        bad(poly(&[(0.0, 0.0, 1.0)], true));
        for bulge in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for g in [
                poly(&[(0.0, 0.0, bulge), (1.0, 0.0, 0.0)], false),
                poly(&[(0.0, 0.0, 0.0), (1.0, 0.0, bulge)], true),
            ] {
                // 「弧が大きすぎる」でなく、壊れているのが値そのものだと分かる理由で断る。
                let reason = g.validate().unwrap_err().to_string();
                assert!(reason.contains("有限"), "{g:?}: {reason}");
            }
        }
        // 開いた線の最後のふくらみは使わないので、0 にそろっていないものは断る。
        bad(poly(&[(0.0, 0.0, 0.0), (1.0, 0.0, 0.5)], false));
        // 頂点が同じ点なら、ふくらみがあっても広がりが無い。
        bad(poly(&[(2.0, 2.0, 1.0), (2.0, 2.0, 1.0)], true));
        // 頂点もふくらみも有限なのに、弧が f64 に収まらない。
        bad(poly(&[(0.0, 0.0, 1.0e300), (1.0e10, 0.0, 0.0)], false));
    }
}
