//! 円・円弧と、円弧の区間があるポリラインの描画。折れ線で近似し、**つながった 1 本の線**として描く。
//!
//! 弦を 1 本ずつ別の線分にして描くと、いくら細かく分けても滑らかに見えない。
//!
//! - 線の両端には縁のぼかしが付くので、つなぎ目ごとに薄い節ができる
//! - ちょうど水平・垂直な線分だけは egui が画素の境界へ寄せるので、隣の弦と段差になる
//! - 破線の模様を弦ごとに最初から始めると、弦が模様の 1 周期より短いとき実線に見える

use super::ink::Ink;
use super::MAX_DASHES_PER_SEGMENT;
use crate::viewport::{px_to_f32, Viewport};
use cad_core::geom::{Aabb, Arc, Circle, Line, Point2, Polyline, Segment};
use cad_core::layer::LineType;
use std::f64::consts::TAU;

/// 円・円弧を折れ線で近似するときの許容誤差 [px]。
///
/// モデル空間ではなく **画面上の** 誤差で指定するのが肝。
/// `Viewport::px_to_model_len` でモデル空間へ換算するので、
/// ズームしても見た目の滑らかさが一定になり、分割数も過剰にならない。
///
/// 0.3 では半径 120 px の円が 45 角形になり、頂点ごとの 8 度の折れが目で分かった。
/// 0.1 なら 77 角形（4.7 度）で折れが読めない。分割数は誤差の平方根に反比例するので、
/// 細かくしても 1.7 倍で済み、半径 5 px の小さな円は 16 角形にとどまる。
pub(super) const TESSELLATION_SAGITTA_PX: f32 = 0.1;

/// いまの拡大率で、折れ線近似に許す誤差（モデル空間の長さ）。
fn max_sagitta(vp: &Viewport) -> f64 {
    vp.px_to_model_len(TESSELLATION_SAGITTA_PX)
}

/// 円を描く。
pub(super) fn draw_circle(
    painter: &impl Ink,
    vp: &Viewport,
    circle: &Circle,
    stroke: egui::Stroke,
    linetype: LineType,
) {
    let mut points = circle.tessellate(max_sagitta(vp));
    // 円の点列は始点を繰り返さない。一周して始点へ戻るところまでたどる。
    points.extend(points.first().copied());
    let mut trace = Trace::new(vp, stroke);
    trace.follow(&points, TAU * circle.radius);
    trace.draw(painter, true, stroke, linetype);
}

/// 円弧を描く。
pub(super) fn draw_arc(
    painter: &impl Ink,
    vp: &Viewport,
    arc: &Arc,
    stroke: egui::Stroke,
    linetype: LineType,
) {
    let mut trace = Trace::new(vp, stroke);
    trace.follow(&arc.tessellate(max_sagitta(vp)), arc.length());
    trace.draw(painter, false, stroke, linetype);
}

/// 円弧の区間があるポリラインを描く。
///
/// 見えている弧だけを細かく割る。弧が数千個ある線を拡大すると、画面にはほとんど入らないのに
/// 全部の弧が大きくなって、割った点が何十万にもなる。
pub(super) fn draw_polyline(
    painter: &impl Ink,
    vp: &Viewport,
    polyline: &Polyline,
    stroke: egui::Stroke,
    linetype: LineType,
) {
    let mut trace = Trace::new(vp, stroke);
    for segment in polyline.segments() {
        match segment {
            Segment::Line(l) => trace.follow(&[l.a, l.b], l.length()),
            Segment::Arc(a) if trace.view.intersects(&a.bbox()) => {
                trace.follow(&a.tessellate(max_sagitta(vp)), a.length());
            }
            Segment::Arc(a) => trace.skip(a.length()),
        }
    }
    trace.draw(painter, polyline.closed, stroke, linetype);
}

/// たくさんの折れ線を、それぞれつながった実線で描く。
pub(super) struct SolidLines<'a> {
    vp: &'a Viewport,
    stroke: egui::Stroke,
    /// 見えている範囲（モデル空間）。線幅ぶん広げてある。
    view: Aabb,
    shapes: Vec<egui::Shape>,
}

impl<'a> SolidLines<'a> {
    pub fn new(vp: &'a Viewport, stroke: egui::Stroke) -> Self {
        Self {
            vp,
            stroke,
            view: Trace::new(vp, stroke).view,
            shapes: Vec::new(),
        }
    }

    pub fn add(&mut self, points: &[Point2]) {
        if points.iter().all(|p| self.view.contains(*p)) {
            let screen = points.iter().map(|p| self.vp.model_to_screen(*p));
            add_open(&mut self.shapes, screen.collect(), self.stroke);
            return;
        }
        let mut trace = Trace::new(self.vp, self.stroke);
        trace.follow(points, 0.0);
        for run in trace.runs {
            add_open(&mut self.shapes, run.points, self.stroke);
        }
    }

    pub fn draw(self, painter: &impl Ink) {
        painter.extend(self.shapes);
    }
}

/// 曲線を始点から順にたどって、見えている部分をひと続きごとに集めたもの。
///
/// 見えている範囲の外は切り落とす（極端にズームしたとき巨大なスクリーン座標を渡さないため）。
/// 画面の端をまたぐ曲線は、見えている部分ごとに 1 本になる。
struct Trace<'a> {
    vp: &'a Viewport,
    /// 見えている範囲（モデル空間）。線幅ぶん広げてある。
    view: Aabb,
    runs: Vec<VisibleRun>,
    /// 曲線の始点からここまでの、曲線に沿った長さ（モデル空間）。
    travelled: f64,
    /// ここが見えている = 次の弦は、最後のひと続きの続き。
    connected: bool,
}

/// 曲線のうち、見えている範囲に入っているひと続きの部分。
struct VisibleRun {
    /// 画面座標の折れ線。
    points: Vec<egui::Pos2>,
    /// 曲線の始点からここまでの、曲線に沿った長さ [px]。破線の模様を続きから始めるのに使う。
    offset_px: f64,
}

impl<'a> Trace<'a> {
    fn new(vp: &'a Viewport, stroke: egui::Stroke) -> Self {
        let margin = vp.px_to_model_len(stroke.width);
        Self {
            vp,
            view: vp.visible_model_rect().expanded(margin),
            runs: Vec::new(),
            travelled: 0.0,
            connected: false,
        }
    }

    /// 長さ `length` の区間を、折れ線に割った点列（両端を含む）に沿って進む。
    fn follow(&mut self, points: &[Point2], length: f64) {
        let end = self.travelled + length;
        // 全体が見えている区間（ほとんどがこれ）は、弦を 1 本ずつ切らずにまとめて足す。
        if points.iter().all(|p| self.view.contains(*p)) {
            self.show(points, self.travelled);
            self.connected = !points.is_empty();
        } else {
            for pair in points.windows(2) {
                let chord = Line::new(pair[0], pair[1]);
                let seen = chord.clip_to(self.view);
                if let Some(seen) = seen {
                    self.show(&[seen.a, seen.b], self.travelled + chord.a.dist(seen.a));
                }
                self.connected = seen.is_some() && self.view.contains(chord.b);
                self.travelled += chord.length();
            }
        }
        // 弦の長さの和は弧よりわずかに短い。弧の長さに合わせておくと、この区間が見えていても
        // いなくても、次の区間の破線の模様が同じ所から始まる。
        self.travelled = end;
    }

    /// 画面に掛からない区間を、折れ線に割らずに通り過ぎる。
    fn skip(&mut self, length: f64) {
        self.travelled += length;
        self.connected = false;
    }

    /// 見えている点列をつなぐ。`from` は、曲線の始点から `points` の先頭までの長さ。
    fn show(&mut self, points: &[Point2], from: f64) {
        let vp = self.vp;
        let screen = points.iter().map(|p| vp.model_to_screen(*p));
        match self.runs.last_mut() {
            // 先頭の点は、前の弦の終わりと同じ点。
            Some(run) if self.connected => run.points.extend(screen.skip(1)),
            _ => self.runs.push(VisibleRun {
                points: screen.collect(),
                offset_px: from * vp.scale(),
            }),
        }
    }

    /// 集めた部分を描く。`closed` なら、たどり終わった所は始点と同じ点。
    fn draw(self, painter: &impl Ink, closed: bool, stroke: egui::Stroke, linetype: LineType) {
        let mut runs = self.runs;
        let mut shapes = Vec::new();
        let pattern = linetype.dash_pattern_px();
        if !pattern.is_empty() {
            for run in &runs {
                add_dashes(&mut shapes, run, stroke, pattern);
            }
            painter.extend(shapes);
            return;
        }
        // 閉じた曲線の始点が見えていると、そこが前後の端になっている。つないで端を消す。
        let starts_in_view = runs.first().is_some_and(|r| r.offset_px <= 0.0);
        if closed && starts_in_view && self.connected {
            let first = runs.remove(0).points;
            match runs.last_mut() {
                Some(last) => last.points.extend(first.into_iter().skip(1)),
                None => add_loop(&mut shapes, first, stroke),
            }
        }
        for run in runs {
            add_open(&mut shapes, run.points, stroke);
        }
        painter.extend(shapes);
    }
}

/// 端のある線を足す。**来た道をちょうど折り返す点では、2 本に分ける**（[`turns_back`]）。
///
/// 同じ画素座標に重なった点は 1 つにする。先頭に 3 つ以上重なっていると、egui が線の向きを
/// 決められず、壊れた頂点（NaN）を作る。
///
/// 桁のあふれた点（打っている途中の文字に、とても大きな高さを入れたとき）は描かない。
fn add_open(shapes: &mut Vec<egui::Shape>, mut points: Vec<egui::Pos2>, stroke: egui::Stroke) {
    points.retain(|p| p.is_finite());
    points.dedup();
    let mut from = 0;
    for i in 1..points.len().saturating_sub(1) {
        if turns_back(points[i] - points[i - 1], points[i + 1] - points[i]) {
            shapes.push(egui::Shape::line(points[from..=i].to_vec(), stroke));
            from = i;
        }
    }
    points.drain(..from);
    shapes.push(egui::Shape::line(points, stroke));
}

/// 一周して始点へ戻る線を足す。`points` の最後は、最初と同じ点。
///
/// ふつうは閉じた線にする。始点にも端ができず、一周どこにも切れ目が出ない。
///
/// ただし egui は、閉じた線の鋭い角を切り落とさない。角の先へ線が長く伸び出し、折り返しに近いと
/// 数百 px に、ちょうど折り返すと（画面では点に見える小さな円も）壊れた頂点（NaN）になる。
/// 開いた線なら切り落とすので、鋭い角があるときは、その角から始めて同じ角で終わる開いた線にする。
///
/// 桁のあふれた点は描かない（[`add_open`] と同じ）。egui は、非数の点を比べると止まる。
fn add_loop(shapes: &mut Vec<egui::Shape>, mut points: Vec<egui::Pos2>, stroke: egui::Stroke) {
    points.retain(|p| p.is_finite());
    points.dedup();
    if points.len() > 1 {
        points.pop();
    }
    let n = points.len();
    let sharp = (0..n).find(|&i| {
        let (before, after) = (points[(i + n - 1) % n], points[(i + 1) % n]);
        is_sharp(points[i] - before, after - points[i])
    });
    let Some(corner) = sharp else {
        shapes.push(egui::Shape::closed_line(points, stroke));
        return;
    };
    points.rotate_left(corner);
    points.push(points[0]);
    add_open(shapes, points, stroke);
}

/// `before` の向きに来て `after` の向きへ出る角が、直角より鋭いか。
///
/// 直角ちょうどの角は閉じた線のままでよい（伸び出しは線の半分の太さの 1.4 倍で済む）。
/// 画素座標の丸めで鋭い側へ出たり入ったりしないように、1 度あまり余裕を見る。
pub(super) fn is_sharp(before: egui::Vec2, after: egui::Vec2) -> bool {
    let dot = before.dot(after);
    // 弧の中の折れはみな鈍い。円の多い図面では毎フレーム何十万回も通るので、長さは要るときだけ求める。
    dot < 0.0 && dot < -0.02 * before.length() * after.length()
}

/// `before` の向きに来て、`after` で来た道をちょうど折り返すか（開きが 0.001 ラジアン未満）。
///
/// egui は折れる点の線幅の向きを、前後の線の横向きの和で決める。折り返しでは和がほとんど 0 になり、
/// 画素座標の丸めだけで向きが決まるので、拡大率や位置によって先端が太くなったり、長く伸びたり、
/// 薄く消えたりする。45 度の線では壊れた頂点（NaN）にもなる。
pub(super) fn turns_back(before: egui::Vec2, after: egui::Vec2) -> bool {
    let dot = before.dot(after);
    let cross = before.rot90().dot(after);
    dot < 0.0 && cross.abs() < 0.001 * before.length() * after.length()
}

/// 曲線の見えている部分に沿って破線を足す。
///
/// 模様は**曲線の始点から測った長さ**で決める。弦のつなぎ目をまたいで続くので、
/// 弦の細かさ（ズームと許容誤差で変わる）によらず見た目が同じになり、
/// 画面の端で切れても模様が動かない。
fn add_dashes(
    shapes: &mut Vec<egui::Shape>,
    run: &VisibleRun,
    stroke: egui::Stroke,
    pattern: &[f64],
) {
    // 長さ 0 の線や隙間があると、模様が進まず終わらない。
    if pattern.iter().any(|len| *len <= 0.0) {
        return;
    }
    let Some(&start) = run.points.first() else {
        return;
    };

    // 模様の何番目の、どこから始まるか。偶数番目が線、奇数番目が隙間。
    let period: f64 = pattern.iter().sum();
    let mut index = 0;
    let mut into = run.offset_px.rem_euclid(period);
    while index + 1 < pattern.len() && into >= pattern[index] {
        into -= pattern[index];
        index += 1;
    }
    let mut left = px_to_f32(pattern[index] - into);

    // 上限は弦の数に比例させる。曲線 1 本に決まった数だと、画面を何度も往復する長い線が途中で消える。
    let most = shapes.len() + MAX_DASHES_PER_SEGMENT.saturating_mul(run.points.len());
    let mut dash = vec![start];
    for pair in run.points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = (b - a).length();
        if length <= 0.0 {
            continue;
        }
        let dir = (b - a) / length;
        let mut pos = 0.0_f32;
        while length - pos > left {
            pos += left;
            let at = a + dir * pos;
            if index % 2 == 0 {
                dash.push(at);
                add_open(shapes, dash.clone(), stroke);
                if shapes.len() >= most {
                    return;
                }
            }
            dash.clear();
            dash.push(at);
            index = (index + 1) % pattern.len();
            left = px_to_f32(pattern[index]);
        }
        left -= length - pos;
        if index % 2 == 0 {
            dash.push(b);
        }
    }
    if index % 2 == 0 && dash.len() > 1 {
        add_open(shapes, dash, stroke);
    }
}

#[cfg(test)]
mod shape_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// 画面の中央がモデルの原点。拡大率 1（モデルの長さ 1 = 1 px）。
    fn viewport(width: f32, height: f32) -> Viewport {
        let mut vp = Viewport::default();
        vp.set_rect(egui::Rect::from_center_size(
            egui::pos2(500.0, 500.0),
            egui::vec2(width, height),
        ));
        vp
    }

    /// 円を描き、積まれた線を（点列、閉じているか）で返す。
    ///
    /// 曲線は必ず `Shape::Path` で描く。線分（`Shape::LineSegment`）が混ざったら、
    /// 水平・垂直な弦だけ画素へ寄せられる描き方に戻っている。
    fn drawn(vp: &Viewport, circle: Circle, linetype: LineType) -> Vec<(Vec<egui::Pos2>, bool)> {
        let ctx = egui::Context::default();
        ctx.begin_pass(egui::RawInput::default());
        let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("test"));
        let painter = egui::Painter::new(ctx.clone(), layer, vp.rect());
        let stroke = egui::Stroke::new(1.0, egui::Color32::WHITE);
        draw_circle(&painter, vp, &circle, stroke, linetype);
        let mut output = ctx.end_pass();
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .map(|clipped| match clipped.shape {
                egui::Shape::Path(path) => (path.points, path.closed),
                other => panic!("曲線が Path 以外で描かれた: {other:?}"),
            })
            .collect()
    }

    fn length(points: &[egui::Pos2]) -> f32 {
        points.windows(2).map(|p| (p[1] - p[0]).length()).sum()
    }

    /// 全体が見えている実線の円は、切れ目の無い 1 本の閉じた線になる。
    /// 頂点ごとの折れは 5 度より小さい（0.3 px のときは 8 度あり、目で分かった）。
    #[test]
    fn a_circle_in_view_is_one_closed_smooth_line() {
        let vp = viewport(800.0, 600.0);
        let circle = Circle::new(Point2::ORIGIN, 120.0);
        let lines = drawn(&vp, circle, LineType::Continuous);
        assert_eq!(lines.len(), 1, "1 本の線で描く");
        let (points, closed) = &lines[0];
        assert!(closed, "閉じた線で描く（始点に端を作らない）");
        assert!(points.len() >= 72, "{} 角形では折れが見える", points.len());
        assert!(points.len() <= 100, "{} 角形は細かすぎる", points.len());
    }

    /// 小さな円は、細かさの目安を厳しくしても点が増えすぎない。
    #[test]
    fn a_small_circle_stays_cheap() {
        let vp = viewport(800.0, 600.0);
        for (radius, most) in [(5.0, 16), (2.0, 10), (0.5, 5)] {
            let circle = Circle::new(Point2::ORIGIN, radius);
            let lines = drawn(&vp, circle, LineType::Continuous);
            assert_eq!(lines.len(), 1);
            let n = lines[0].0.len();
            assert!(n <= most, "半径 {radius} px の円が {n} 角形（{most} まで）");
        }
    }

    /// 許容誤差は画面上の px で決まるので、拡大しても折れが目立ってこない。
    #[test]
    fn the_error_on_screen_does_not_grow_with_zoom() {
        let mut vp = viewport(800.0, 600.0);
        for _ in 0..6 {
            vp.zoom_about(vp.rect().center(), 2.0);
            // 画面の中央をかすめる円。中心は画面の外へ出ていく。
            let circle = Circle::new(Point2::new(100.0, 0.0), 100.0);
            let center = vp.model_to_screen(circle.center);
            let radius = vp.model_len_to_px(circle.radius);
            let mut chords = 0;
            for (points, _) in drawn(&vp, circle, LineType::Continuous) {
                for p in points.windows(2) {
                    let mid = p[0] + (p[1] - p[0]) * 0.5;
                    let error = radius - (mid - center).length();
                    // f32 のスクリーン座標の丸めぶん（1/100 px）だけ余裕を見る。
                    assert!(error <= TESSELLATION_SAGITTA_PX + 0.01, "誤差 {error} px");
                    chords += 1;
                }
            }
            assert!(chords > 0, "見えているはず");
        }
    }

    /// 破線の模様は弦のつなぎ目をまたいで続く。
    ///
    /// 弦ごとに模様を始めると、半径 50 px の円（弦 6 px 前後）では線 6 px・隙間 0.3 px になり、
    /// 実線と見分けがつかない。
    #[test]
    fn dashes_continue_across_the_joints() {
        let vp = viewport(800.0, 600.0);
        for radius in [4.0, 20.0, 50.0, 120.0] {
            let circle = Circle::new(Point2::ORIGIN, radius);
            let lines = drawn(&vp, circle, LineType::Dashed);
            assert!(lines.len() > 1, "半径 {radius}: 破線になっていない");
            for (i, (points, closed)) in lines.iter().enumerate() {
                assert!(!closed);
                let is_last = i + 1 == lines.len();
                let dash = length(points);
                assert!(
                    (dash - 6.0).abs() < 0.01 || (is_last && dash < 6.0),
                    "半径 {radius}: {i} 本目の長さが {dash} px（6 px のはず）"
                );
                if !is_last {
                    // 隙間は弦に沿って 4 px。直線距離は、折れ曲がるぶんだけ短くなる。
                    let gap = (lines[i + 1].0[0] - points[points.len() - 1]).length();
                    assert!(
                        (3.5..4.01).contains(&gap),
                        "半径 {radius}: 隙間が {gap} px（4 px のはず）"
                    );
                }
            }
        }
    }

    /// 画面の端で切れた円は、見えている区間だけを描く。始点が見えていても 2 本に分けない。
    #[test]
    fn a_circle_cut_by_the_edge_is_drawn_only_where_visible() {
        // 半径 100 の円に対して、右半分だけが入る画面。円の始点（角度 0）は右端で見えている。
        let vp = viewport(150.0, 400.0);
        let circle = Circle::new(Point2::new(-20.0, 0.0), 80.0);
        let lines = drawn(&vp, circle, LineType::Continuous);
        assert_eq!(lines.len(), 1, "見えているのはひと続き");
        let (points, closed) = &lines[0];
        assert!(!closed, "左側は切り落とされる");
        let view = vp.rect().expand(1.1);
        assert!(
            points.iter().all(|p| view.contains(*p)),
            "画面の外へ出ている"
        );
        // 見えている弧の長さ（中心角 = 2π − 2·acos(55/80)）と合う。
        let expected = 80.0 * (std::f64::consts::TAU - 2.0 * (55.0_f64 / 80.0).acos());
        let drawn_length = f64::from(length(points));
        assert!(
            (drawn_length - expected).abs() < 3.0,
            "描いた長さ {drawn_length}、見えている弧 {expected}"
        );
    }

    /// 円の内側に画面がすっぽり入るときは、何も描かない。
    #[test]
    fn a_circle_around_the_view_draws_nothing() {
        let vp = viewport(200.0, 100.0);
        let circle = Circle::new(Point2::ORIGIN, 500.0);
        assert!(drawn(&vp, circle, LineType::Continuous).is_empty());
        assert!(drawn(&vp, circle, LineType::Dashed).is_empty());
    }

    /// 画面の端で切れても、破線の位置は動かない（画面を動かしても模様が流れない）。
    #[test]
    fn dashes_stay_put_when_the_circle_is_cut() {
        let circle = Circle::new(Point2::ORIGIN, 80.0);
        let whole = drawn(&viewport(400.0, 400.0), circle, LineType::Dashed);
        let cut = drawn(&viewport(130.0, 100.0), circle, LineType::Dashed);
        assert!(cut.len() > 4, "四隅のあたりが見えているはず");
        let mut same = 0;
        for (points, _) in &cut {
            // 端で切れた線は短い。切れていない線は、全体を描いたときのどれかと重なる。
            if length(points) < 5.99 {
                continue;
            }
            same += 1;
            assert!(
                whole
                    .iter()
                    .any(|(w, _)| (w[0] - points[0]).length() < 0.05),
                "切れた円の破線が {:?} から始まる（全体を描いたときと違う）",
                points[0]
            );
        }
        assert!(same > 0, "切れていない線が 1 本はあるはず");
    }

    /// 円 1 万個の図面で、描画の組み立て（図形 → egui の `Shape`。ステータスバーの描画時間と
    /// 同じ範囲）と、その後の egui の三角形化にかかる時間を測る。
    ///
    /// 数字は機械とビルドで変わるので普段は流さない。細かさ（[`TESSELLATION_SAGITTA_PX`]）を
    /// 変えるときに、前後で流して比べるためのもの。
    #[test]
    #[ignore = "時間の計測。cargo test -p cad-app --release -- --ignored --nocapture measure_"]
    fn measure_ten_thousand_circles() {
        use cad_core::command::{AddEntities, SetLayerProperties};
        use cad_core::{Document, Entity, Geometry, LayerId};
        use std::time::{Duration, Instant};

        const COLUMNS: u32 = 125;
        const ROWS: u32 = 80;
        const FRAMES: usize = 15;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));

        let median = |mut v: Vec<Duration>| {
            v.sort_unstable();
            v[v.len() / 2]
        };

        // 画面上の半径 [px]（拡大率 1 なのでモデルの長さと同じ）。
        for radius in [4.0, 20.0, 60.0, 120.0] {
            for linetype in [LineType::Continuous, LineType::Dashed] {
                let mut doc = Document::new();
                doc.apply(Box::new(
                    SetLayerProperties::new(LayerId::ZERO).linetype(linetype),
                ))
                .expect("線種を変えられるはず");
                let circles = (0..COLUMNS * ROWS)
                    .map(|i| {
                        let center = Point2::new(
                            -635.0 + 10.24 * f64::from(i % COLUMNS),
                            -395.0 + 10.0 * f64::from(i / COLUMNS),
                        );
                        Entity::new(Geometry::Circle(Circle::new(center, radius)), LayerId::ZERO)
                    })
                    .collect();
                doc.apply(Box::new(AddEntities::many("TEST", circles)))
                    .expect("置けるはず");

                let ctx = egui::Context::default();
                let mut vp = Viewport::default();
                vp.set_rect(screen);
                let selection = crate::selection::Selection::new();
                let mut resolved = crate::resolved::ResolvedInstances::new();
                let (mut build, mut mesh) = (Vec::new(), Vec::new());
                let (mut shapes, mut vertices) = (0, 0);
                for _ in 0..FRAMES {
                    ctx.begin_pass(egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    });
                    let layer = egui::LayerId::new(egui::Order::Background, egui::Id::new("t"));
                    let painter = egui::Painter::new(ctx.clone(), layer, screen);
                    let start = Instant::now();
                    super::super::draw_entities_directly(
                        &painter,
                        &doc,
                        &vp,
                        &selection,
                        &mut resolved,
                        None,
                        egui::Color32::BLACK,
                    );
                    build.push(start.elapsed());
                    let mut output = ctx.end_pass();
                    output.textures_delta.clear();
                    shapes = output.shapes.len();
                    let start = Instant::now();
                    let meshes = ctx.tessellate(output.shapes, 1.0);
                    mesh.push(start.elapsed());
                    vertices = meshes
                        .iter()
                        .map(|m| match &m.primitive {
                            egui::epaint::Primitive::Mesh(m) => m.vertices.len(),
                            egui::epaint::Primitive::Callback(_) => 0,
                        })
                        .sum();
                }
                println!(
                    "半径 {radius:>5} px {linetype:?}: 組み立て {:?}、三角形化 {:?}（Shape {shapes} 個、頂点 {vertices} 個）",
                    median(build),
                    median(mesh),
                );
            }
        }
    }
}
