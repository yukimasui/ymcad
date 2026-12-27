//! カーソル横の動的入力（Issue #20 段階 A）の配置と表示判定。
//!
//! 入力欄の枠（[`place`]）と、そのそばに別の `Area` で出す付属の表示（コマンド候補とエラー。
//! [`place_attached`]、Issue #93）の置き場所を決める。ヒントの置き場所は `cmdline/hint.rs`。
//!
//! **egui に依存しない純粋関数だけを置く。** 画面に出さずに挙動を単体テストで
//! 固定するため。egui の型との変換は呼び出し側（`cmdline/mod.rs`）で行う。
//!
//! 扱う値はすべて画面上の論理 px。図面の座標（`f64`）はここに来ない。

/// カーソルから入力欄までのずらし量 [px]（縦横とも）。
///
/// スナップの解放半径 16px とマーカーの半辺 4.5px を足しても 20.5px で、
/// 斜めに 20px ずらせば角までの距離は約 28px になる。
/// **スナップマーカーとカーソル十字を覆わない**ための値。
pub const CURSOR_OFFSET_PX: f32 = 20.0;

/// 入力欄の枠と、そのそばに出すもの（付属の表示・ヒント）の間のすき間 [px]。
pub const GAP_PX: f32 = 6.0;

/// エラーをカーソル横に出しておく時間 [秒]。履歴には期限なく残る。
pub const ERROR_DISPLAY_SECS: f64 = 3.0;

/// 画面上の点 [px]。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// 大きさ [px]。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

/// 収めたい領域 [px]。y は下向き（egui の画面座標と同じ）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Bounds {
    /// 左上の位置と大きさから作る。
    #[must_use]
    pub fn at(p: Point, size: Size) -> Self {
        Self {
            left: p.x,
            top: p.y,
            right: p.x + size.w,
            bottom: p.y + size.h,
        }
    }

    /// 中央の点。基準点がまだ一度も決まっていないときに使う。
    #[must_use]
    pub fn center(self) -> Point {
        Point {
            x: (self.left + self.right) / 2.0,
            y: (self.top + self.bottom) / 2.0,
        }
    }

    /// `inner` が内側にあるか（辺が重なるのは内側に数える）。
    #[must_use]
    pub fn contains(self, inner: Self) -> bool {
        inner.left >= self.left
            && inner.top >= self.top
            && inner.right <= self.right
            && inner.bottom <= self.bottom
    }

    /// `other` と重なっている部分の面積 [px²]。辺が接するだけなら 0。
    #[must_use]
    pub fn overlap_area(self, other: Self) -> f32 {
        let w = self.right.min(other.right) - self.left.max(other.left);
        let h = self.bottom.min(other.bottom) - self.top.max(other.top);
        w.max(0.0) * h.max(0.0)
    }

    /// `other` と重なるか（辺が接するだけなら重ならない）。
    #[must_use]
    pub fn overlaps(self, other: Self) -> bool {
        self.overlap_area(other) > 0.0
    }

    /// 両方を含むいちばん小さい矩形。
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// カーソルの周り（スナップマーカーと十字の範囲）。入力欄のそばに出すものは、ここを覆わない。
#[must_use]
pub fn cursor_zone(cursor: Point) -> Bounds {
    Bounds {
        left: cursor.x - CURSOR_OFFSET_PX,
        top: cursor.y - CURSOR_OFFSET_PX,
        right: cursor.x + CURSOR_OFFSET_PX,
        bottom: cursor.y + CURSOR_OFFSET_PX,
    }
}

/// 入力欄の左上の位置を決める。
///
/// - 通常はカーソルの右下（[`CURSOR_OFFSET_PX`] だけずらす）
/// - 右へはみ出すならカーソルの左側へ、下へはみ出すなら上側へ回り込む
/// - 回り込んでも収まらなければ領域の内側へ寄せる。
///   **領域より大きくても左上より外には出さない**（読み始めの位置が見えるように）
#[must_use]
pub fn place(anchor: Point, size: Size, bounds: Bounds) -> Point {
    Point {
        x: place_axis(anchor.x, size.w, bounds.left, bounds.right),
        y: place_axis(anchor.y, size.h, bounds.top, bounds.bottom),
    }
}

/// 1 軸ぶんの配置。`lo..hi` が領域、`extent` が入力欄の長さ。
fn place_axis(anchor: f32, extent: f32, lo: f32, hi: f32) -> f32 {
    let after = anchor + CURSOR_OFFSET_PX;
    let start = if after + extent <= hi {
        after
    } else {
        anchor - CURSOR_OFFSET_PX - extent
    };
    fit_into(start, extent, lo, hi)
}

/// `start` から長さ `extent` の区間を `lo..hi` に収まるよう寄せる（入らなければ `lo` 側）。
pub(super) fn fit_into(start: f32, extent: f32, lo: f32, hi: f32) -> f32 {
    // 順番が大事。先に右下端で抑え、最後に左上端で抑えると、
    // 領域より大きいときに左上が優先される。
    start.min(hi - extent).max(lo)
}

/// 枠が、縦・横それぞれカーソルの後ろ側（下・右）にあるか。
///
/// ふだんは両方とも真。下端・右端で回り込むと偽になる（[`place`]）。
pub(super) fn behind_cursor(input_box: Bounds, cursor: Point) -> (bool, bool) {
    let c = input_box.center();
    (c.y >= cursor.y, c.x >= cursor.x)
}

/// `block` の外側で、**カーソルから遠い側**の置き方を、縦・横の順に返す。
///
/// - 縦 … `block` の下（枠がカーソルの上へ回り込んでいれば上）。左端を `block` にそろえる
/// - 横 … `block` の右（左へ回り込んでいれば左）。上端を `block` にそろえる
///
/// そろえた結果 `bounds` からはみ出すぶんは、そろえた向きにだけ寄せる。枠から離れる向きに
/// 入りきらないかどうかは、呼び出し側が判定する。
///
/// - `block` … 避けて外側に置く矩形。入力欄の枠か、枠と付属の表示を合わせたもの
/// - `input_box` … 入力欄の枠。カーソルのどちら側にあるかはこれで決める（`block` は
///   カーソルを挟んで両側に広がることがあるので使わない）
#[must_use]
pub fn far_sides(
    block: Bounds,
    input_box: Bounds,
    cursor: Point,
    size: Size,
    bounds: Bounds,
) -> [Point; 2] {
    let (below, right) = behind_cursor(input_box, cursor);
    [
        Point {
            x: fit_into(block.left, size.w, bounds.left, bounds.right),
            y: if below {
                block.bottom + GAP_PX
            } else {
                block.top - GAP_PX - size.h
            },
        },
        Point {
            x: if right {
                block.right + GAP_PX
            } else {
                block.left - GAP_PX - size.w
            },
            y: fit_into(block.top, size.h, bounds.top, bounds.bottom),
        },
    ]
}

/// 入力欄の枠に付属するもの（コマンド候補とエラーの行）の左上の位置を決める（Issue #93）。
///
/// `Enter` で何が実行されるかを見せるものなので、**必ずどこかに置く**（ヒントの
/// [`place_hint`](super::hint::place_hint) は、入らなければ出さない）。
///
/// - `input_box` … 入力欄の枠（カーソル横の `Area`）の、このフレームの矩形
/// - `cursor` … 枠の基準にしたカーソル位置
/// - `size` … 付属の表示の大きさ
/// - `bounds` … 収める領域（作図領域）
///
/// 次の順に見て、入力欄の枠にもカーソルの周り（[`cursor_zone`]）にも重ならない最初の
/// 置き方を採る。領域からはみ出すぶんは内側へ寄せてから見るので、足りないのがすき間
/// （[`GAP_PX`]）のぶんまでなら、すき間を詰めて同じ側に残る。
///
/// 1. 縦でカーソルから遠い側（枠の下。上へ回り込んでいれば枠の上）
/// 2. 横でカーソルから遠い側（枠の右。左へ回り込んでいれば枠の左）
/// 3. カーソルを挟んだ反対側（縦。カーソルの上か下）
/// 4. カーソルを挟んだ反対側（横。カーソルの左か右）
///
/// どれも重なるほど領域が小さければ、**枠との重なりがいちばん小さいもの**（打っている文字を
/// なるべく隠さない）、同じならカーソルの周りとの重なりが小さいものにする。領域より大きくても
/// 左上より外には出さない（[`place`] と同じ。読み始めが見えるように）。
#[must_use]
pub fn place_attached(input_box: Bounds, cursor: Point, size: Size, bounds: Bounds) -> Point {
    let (below, right) = behind_cursor(input_box, cursor);
    let [far_vertical, far_horizontal] = far_sides(input_box, input_box, cursor, size, bounds);
    let opposite_vertical = Point {
        x: input_box.left,
        y: if below {
            cursor.y - CURSOR_OFFSET_PX - size.h
        } else {
            cursor.y + CURSOR_OFFSET_PX
        },
    };
    let opposite_horizontal = Point {
        x: if right {
            cursor.x - CURSOR_OFFSET_PX - size.w
        } else {
            cursor.x + CURSOR_OFFSET_PX
        },
        y: input_box.top,
    };

    let fitted = |p: Point| Point {
        x: fit_into(p.x, size.w, bounds.left, bounds.right),
        y: fit_into(p.y, size.h, bounds.top, bounds.bottom),
    };
    let zone = cursor_zone(cursor);
    // 重ならなければ (0, 0)。同じ値なら先の置き方を残すので、重ならない最初のものが選ばれる。
    let overlap = |p: Point| {
        let r = Bounds::at(p, size);
        (r.overlap_area(input_box), r.overlap_area(zone))
    };
    let mut best = fitted(far_vertical);
    for next in [far_horizontal, opposite_vertical, opposite_horizontal].map(fitted) {
        if overlap(next) < overlap(best) {
            best = next;
        }
    }
    best
}

/// 変換中は位置を固定する。
///
/// 変換が始まったフレームで直前の位置（`previous`）を覚え、変換の間はそこに留める。
/// 確定・取り消しで固定を外し、計算した位置（`computed`）へ戻す。
///
/// 毎フレーム追従させると、入力欄に付いて出る IME の候補ウィンドウが
/// マウスの動きに合わせて跳ねる（Issue #20 の試作で確認する項目）。
pub fn resolve_position(
    composing: bool,
    frozen: &mut Option<Point>,
    previous: Option<Point>,
    computed: Point,
) -> Point {
    if !composing {
        *frozen = None;
        return computed;
    }
    *frozen.get_or_insert(previous.unwrap_or(computed))
}

/// カーソル横を見せるかどうかの判断材料。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    /// コマンドを実行中（選択待ちを含む）。
    pub tool_active: bool,
    /// 入力欄に文字がある。
    pub has_input: bool,
    /// IME で変換中。
    pub composing: bool,
    /// エラーの表示期間内。
    pub error_shown: bool,
}

/// カーソル横に何かを見せるか。
///
/// **何もしていないときは出さない**（慣れた人にはうるさい、という不満への対策）。
/// どれか 1 つでも当てはまれば出す。
#[must_use]
pub fn is_visible(a: Activity) -> bool {
    a.tool_active || a.has_input || a.composing || a.error_shown
}

/// エラーを出した時刻 `shown_at` から見て、`now` でまだ表示期間内なら残り秒数を返す。
///
/// 残り時間は「期限が来たら消すための再描画」を予約するのに使う。
/// 何も操作しないと egui は再描画しないので、予約しないとエラーが出たまま残る。
#[must_use]
pub fn error_remaining(shown_at: f64, now: f64) -> Option<f64> {
    let remaining = ERROR_DISPLAY_SECS - (now - shown_at);
    (remaining > 0.0).then_some(remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: Bounds = Bounds {
        left: 0.0,
        top: 30.0,
        right: 1000.0,
        bottom: 700.0,
    };
    const BOX: Size = Size { w: 200.0, h: 80.0 };

    fn pt(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    #[test]
    fn placed_below_right_of_the_cursor_normally() {
        let p = place(pt(300.0, 300.0), BOX, CANVAS);
        assert_eq!(p, pt(300.0 + CURSOR_OFFSET_PX, 300.0 + CURSOR_OFFSET_PX));
    }

    #[test]
    fn wraps_to_the_left_near_the_right_edge() {
        let p = place(pt(900.0, 300.0), BOX, CANVAS);
        assert_eq!(p.x, 900.0 - CURSOR_OFFSET_PX - BOX.w, "左側へ回り込む");
        assert_eq!(p.y, 300.0 + CURSOR_OFFSET_PX, "縦はそのまま");
        assert!(p.x + BOX.w < 900.0, "カーソルに被らない");
    }

    #[test]
    fn wraps_upward_near_the_bottom_edge() {
        let p = place(pt(300.0, 650.0), BOX, CANVAS);
        assert_eq!(p.x, 300.0 + CURSOR_OFFSET_PX, "横はそのまま");
        assert_eq!(p.y, 650.0 - CURSOR_OFFSET_PX - BOX.h, "上側へ回り込む");
        assert!(p.y + BOX.h < 650.0, "カーソルに被らない");
    }

    #[test]
    fn wraps_both_ways_in_the_bottom_right_corner() {
        let p = place(pt(990.0, 690.0), BOX, CANVAS);
        assert_eq!(
            p,
            pt(
                990.0 - CURSOR_OFFSET_PX - BOX.w,
                690.0 - CURSOR_OFFSET_PX - BOX.h
            )
        );
    }

    /// ちょうど収まる位置では回り込まない（境界の扱い）。
    #[test]
    fn exactly_fitting_does_not_wrap() {
        let x = CANVAS.right - BOX.w - CURSOR_OFFSET_PX;
        let p = place(pt(x, 300.0), BOX, CANVAS);
        assert_eq!(p.x, x + CURSOR_OFFSET_PX);
        assert_eq!(p.x + BOX.w, CANVAS.right);
    }

    /// どこに置いても領域からはみ出さないこと。
    #[test]
    fn always_stays_inside_the_canvas() {
        let mut y = CANVAS.top;
        while y <= CANVAS.bottom {
            let mut x = CANVAS.left;
            while x <= CANVAS.right {
                let p = place(pt(x, y), BOX, CANVAS);
                assert!(p.x >= CANVAS.left && p.x + BOX.w <= CANVAS.right, "{x},{y}");
                assert!(p.y >= CANVAS.top && p.y + BOX.h <= CANVAS.bottom, "{x},{y}");
                x += 25.0;
            }
            y += 25.0;
        }
    }

    /// 回り込むと上・左へはみ出す位置（キャンバスの左上寄り + 大きな入力欄）でも収める。
    #[test]
    fn clamped_when_wrapping_would_overflow_the_other_side() {
        let tall = Size { w: 200.0, h: 600.0 };
        // 下には入らず、上へ回り込むと top を越える。
        let p = place(pt(300.0, 200.0), tall, CANVAS);
        assert_eq!(p.y, CANVAS.top, "上端に寄せる");
        assert_eq!(p.y + tall.h, 630.0);
    }

    /// キャンバスより大きくても左上より外へは出ない。
    #[test]
    fn larger_than_canvas_never_goes_past_the_top_left() {
        let huge = Size {
            w: 5000.0,
            h: 5000.0,
        };
        for anchor in [pt(0.0, 30.0), pt(500.0, 400.0), pt(1000.0, 700.0)] {
            let p = place(anchor, huge, CANVAS);
            assert_eq!(p, pt(CANVAS.left, CANVAS.top), "{anchor:?}");
        }
    }

    #[test]
    fn bounds_center_is_the_midpoint() {
        assert_eq!(CANVAS.center(), pt(500.0, 365.0));
    }

    #[test]
    fn overlap_counts_the_area_but_not_a_shared_edge() {
        let a = Bounds::at(pt(0.0, 0.0), Size { w: 10.0, h: 10.0 });
        let at = |x, y| Bounds::at(pt(x, y), Size { w: 10.0, h: 10.0 });
        assert_eq!(a.overlap_area(at(4.0, 7.0)), 18.0);
        assert!(!a.overlaps(at(10.0, 0.0)), "辺が接するだけ");
        assert!(!a.overlaps(at(4.0, 20.0)), "片方の軸だけ重なる");
        assert!(a.contains(a), "辺が重なるのは内側");
        assert!(!a.contains(at(1.0, 0.0)));
    }

    // ---- 付属の表示（候補とエラー）の置き場所 --------------------------------

    /// 入力欄の枠の実寸に近い大きさ。
    const INPUT_BOX: Size = Size { w: 301.0, h: 52.0 };
    /// 候補の一覧（5 行）の実寸に近い大きさ。
    const LIST: Size = Size { w: 500.0, h: 124.0 };

    /// 動的入力と同じ置き方で枠を置き、その矩形を返す。
    fn box_at(cursor: Point, bounds: Bounds) -> Bounds {
        Bounds::at(place(cursor, INPUT_BOX, bounds), INPUT_BOX)
    }

    /// 枠にもカーソルの周りにも重ならず、`bounds` の内側にあること。
    fn assert_clear(r: Bounds, input_box: Bounds, cursor: Point, bounds: Bounds, what: &str) {
        assert!(bounds.contains(r), "{what}: 領域の内側 {r:?}");
        assert!(!r.overlaps(input_box), "{what}: 枠に重ならない {r:?}");
        assert!(
            !r.overlaps(cursor_zone(cursor)),
            "{what}: カーソルの周りに重ならない {r:?}"
        );
    }

    /// ふだん（枠がカーソルの右下）は枠の下に、左端をそろえて出す。
    #[test]
    fn attached_below_the_box_normally() {
        let cursor = pt(300.0, 200.0);
        let b = box_at(cursor, CANVAS);
        let p = place_attached(b, cursor, LIST, CANVAS);
        assert_eq!(p, pt(b.left, b.bottom + GAP_PX));
    }

    /// 下端寄りで枠がカーソルの上へ回り込んだら、枠の上（カーソルから遠い側）。
    #[test]
    fn attached_above_the_box_when_the_box_wrapped_upward() {
        let cursor = pt(300.0, 690.0);
        let b = box_at(cursor, CANVAS);
        assert!(b.bottom < cursor.y, "前提: 枠はカーソルの上");
        let p = place_attached(b, cursor, LIST, CANVAS);
        assert_eq!(p, pt(b.left, b.top - GAP_PX - LIST.h));
    }

    /// 枠の下に置くとき、右へはみ出すぶんは左へ寄せる（カーソルからは縦に離れている）。
    #[test]
    fn attached_is_shifted_left_to_stay_inside() {
        let cursor = pt(980.0, 200.0);
        let b = box_at(cursor, CANVAS);
        assert!(b.right < cursor.x, "前提: 枠はカーソルの左");
        let p = place_attached(b, cursor, LIST, CANVAS);
        assert_eq!(p, pt(CANVAS.right - LIST.w, b.bottom + GAP_PX));
    }

    /// ちょうど入る高さでは枠の下。足りないのがすき間のぶんまでなら、すき間を詰めて枠の下に残し、
    /// それを越えたら別の側へ回す（境界の扱い）。
    #[test]
    fn attached_exactly_fitting_below_is_accepted() {
        let fits = CANVAS.bottom - LIST.h - GAP_PX - INPUT_BOX.h - CURSOR_OFFSET_PX;
        let placed = |lower: f32| {
            let cursor = pt(100.0, fits + lower);
            let b = box_at(cursor, CANVAS);
            (b, place_attached(b, cursor, LIST, CANVAS))
        };

        let (b, p) = placed(0.0);
        assert_eq!(p, pt(b.left, b.bottom + GAP_PX));
        assert_eq!(p.y + LIST.h, CANVAS.bottom, "下端にちょうど接する");

        let (b, p) = placed(GAP_PX);
        assert_eq!(p, pt(b.left, b.bottom), "すき間が無くなるまでは枠の下");

        let (b, p) = placed(GAP_PX + 1.0);
        assert_eq!(p.x, b.right + GAP_PX, "枠に重なるなら右へ回す");
    }

    /// 枠はカーソルの下に入るが一覧までは入らない高さでは、枠の横（カーソルから遠い側）。
    /// 上端は枠にそろえ、下へはみ出すぶんは上へ寄せる。
    #[test]
    fn attached_beside_the_box_when_below_does_not_fit() {
        let cursor = pt(100.0, 620.0);
        let b = box_at(cursor, CANVAS);
        assert!(b.top > cursor.y && b.left > cursor.x, "前提: 枠は右下");
        let p = place_attached(b, cursor, LIST, CANVAS);
        assert_eq!(p, pt(b.right + GAP_PX, CANVAS.bottom - LIST.h), "枠の右");

        let cursor = pt(980.0, 620.0);
        let b = box_at(cursor, CANVAS);
        assert!(b.top > cursor.y && b.right < cursor.x, "前提: 枠は左下");
        let p = place_attached(b, cursor, LIST, CANVAS);
        assert_eq!(
            p,
            pt(b.left - GAP_PX - LIST.w, CANVAS.bottom - LIST.h),
            "枠の左"
        );
    }

    /// 枠の下にも横にも入らなければ、カーソルを挟んだ反対側（カーソルの上）。
    /// 枠に重ねるのでも、カーソルに重ねるのでもない。
    #[test]
    fn attached_across_the_cursor_when_no_far_side_fits() {
        let cursor = pt(450.0, 620.0);
        let b = box_at(cursor, CANVAS);
        assert!(b.top > cursor.y && b.left > cursor.x, "前提: 枠は右下");
        let p = place_attached(b, cursor, LIST, CANVAS);
        assert_eq!(p, pt(b.left, cursor.y - CURSOR_OFFSET_PX - LIST.h));
        assert_clear(Bounds::at(p, LIST), b, cursor, CANVAS, "カーソルの上");
    }

    /// 上下のどちらにも入らない低い領域では、カーソルの横。
    #[test]
    fn attached_beside_the_cursor_in_a_low_canvas() {
        let low = Bounds {
            bottom: CANVAS.top + 180.0,
            ..CANVAS
        };
        // 枠はカーソルの右下。右に一覧の余地は無く、カーソルの左にはある。
        let cursor = pt(560.0, low.top + 90.0);
        let b = box_at(cursor, low);
        assert!(b.top > cursor.y && b.left > cursor.x, "前提: 枠は右下");
        let p = place_attached(b, cursor, LIST, low);
        assert_eq!(p.x, cursor.x - CURSOR_OFFSET_PX - LIST.w, "カーソルの左");
        assert_clear(Bounds::at(p, LIST), b, cursor, low, "カーソルの左");
    }

    /// どこに置いても重なるほど狭ければ、領域の内側で、入力欄の枠に重ならないほうを選ぶ
    /// （カーソルの周りに重なるのは、打っている文字が隠れるよりまし）。
    #[test]
    fn attached_keeps_off_the_box_first_when_everything_overlaps() {
        let tiny = Bounds {
            left: 0.0,
            top: 0.0,
            right: 320.0,
            bottom: 240.0,
        };
        let list = Size { w: 310.0, h: 150.0 };
        let cursor = pt(5.0, 120.0);
        let b = box_at(cursor, tiny);
        let r = Bounds::at(place_attached(b, cursor, list, tiny), list);
        assert!(tiny.contains(r), "領域の内側 {r:?}");
        assert!(
            r.overlaps(cursor_zone(cursor)),
            "前提: どこに置いても何かに重なる"
        );
        let below = Bounds::at(pt(b.left, tiny.bottom - list.h), list);
        assert!(
            r.overlap_area(b) < below.overlap_area(b),
            "枠との重なりが、枠の下から寄せただけの置き方より小さい {r:?}"
        );
    }

    /// 領域より大きくても、左上より外へは出さない（読み始めの ⏎ とコマンド名が見えるように）。
    #[test]
    fn attached_larger_than_the_canvas_never_goes_past_the_top_left() {
        let huge = Size {
            w: 5000.0,
            h: 5000.0,
        };
        for cursor in [pt(0.0, 30.0), pt(500.0, 400.0), pt(1000.0, 700.0)] {
            let p = place_attached(box_at(cursor, CANVAS), cursor, huge, CANVAS);
            assert_eq!(p, pt(CANVAS.left, CANVAS.top), "{cursor:?}");
        }
    }

    /// カーソルがキャンバスのどこにあっても、内側にあり、枠にもカーソルの周りにも重ならない。
    /// 候補の行数（1〜8 行）とエラー 1 行ぶんの大きさ、枠が縦に伸びた場合で確かめる。
    #[test]
    fn attached_is_clear_anywhere_on_the_canvas() {
        let lists = [
            Size { w: 150.0, h: 27.0 },
            Size { w: 430.0, h: 48.0 },
            LIST,
            Size { w: 500.0, h: 190.0 },
            // 日本語フォントがあるときの実寸（`S` の 5 行と `E` の 6 行）。
            Size { w: 640.0, h: 124.0 },
            Size { w: 545.0, h: 143.0 },
        ];
        let boxes = [INPUT_BOX, Size { w: 480.0, h: 70.0 }];
        let mut y = CANVAS.top;
        while y <= CANVAS.bottom {
            let mut x = CANVAS.left;
            while x <= CANVAS.right {
                let cursor = pt(x, y);
                for bs in boxes {
                    let b = Bounds::at(place(cursor, bs, CANVAS), bs);
                    for list in lists {
                        let r = Bounds::at(place_attached(b, cursor, list, CANVAS), list);
                        assert_clear(r, b, cursor, CANVAS, &format!("{x},{y} {list:?}"));
                    }
                }
                x += 10.0;
            }
            y += 5.0;
        }
    }

    #[test]
    fn hidden_when_nothing_is_going_on() {
        assert!(!is_visible(Activity::default()));
    }

    #[test]
    fn shown_for_each_kind_of_activity() {
        let cases = [
            Activity {
                tool_active: true,
                ..Activity::default()
            },
            Activity {
                has_input: true,
                ..Activity::default()
            },
            Activity {
                composing: true,
                ..Activity::default()
            },
            Activity {
                error_shown: true,
                ..Activity::default()
            },
        ];
        for a in cases {
            assert!(is_visible(a), "{a:?}");
        }
    }

    #[test]
    fn error_is_shown_within_the_period() {
        assert_eq!(error_remaining(10.0, 10.0), Some(ERROR_DISPLAY_SECS));
        assert_eq!(error_remaining(10.0, 11.0), Some(ERROR_DISPLAY_SECS - 1.0));
    }

    #[test]
    fn error_is_hidden_after_the_period() {
        assert_eq!(error_remaining(10.0, 10.0 + ERROR_DISPLAY_SECS), None);
        assert_eq!(error_remaining(10.0, 100.0), None);
    }

    #[test]
    fn follows_the_cursor_while_not_composing() {
        let mut frozen = None;
        let p = resolve_position(false, &mut frozen, Some(pt(1.0, 1.0)), pt(50.0, 60.0));
        assert_eq!(p, pt(50.0, 60.0));
        assert_eq!(frozen, None);
    }

    /// 変換が始まった時点の位置に留まり、確定で追従に戻ること。
    #[test]
    fn frozen_while_composing_and_released_on_commit() {
        let mut frozen = None;
        let start = pt(10.0, 20.0);

        // 変換開始: 直前の位置で固定する。
        let p = resolve_position(true, &mut frozen, Some(start), pt(50.0, 60.0));
        assert_eq!(p, start);

        // 変換中にマウスが動いても動かない。
        let p = resolve_position(true, &mut frozen, Some(start), pt(300.0, 400.0));
        assert_eq!(p, start);

        // 確定で追従を再開する。
        let p = resolve_position(false, &mut frozen, Some(start), pt(300.0, 400.0));
        assert_eq!(p, pt(300.0, 400.0));
        assert_eq!(frozen, None);
    }

    /// 直前の位置が無い（初回）なら、計算した位置で固定する。
    #[test]
    fn freezes_at_the_computed_position_when_there_is_no_previous() {
        let mut frozen = None;
        let p = resolve_position(true, &mut frozen, None, pt(50.0, 60.0));
        assert_eq!(p, pt(50.0, 60.0));
        assert_eq!(frozen, Some(pt(50.0, 60.0)));
    }
}
