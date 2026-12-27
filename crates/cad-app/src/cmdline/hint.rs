//! 動的入力のそばに出すヒント（Issue #27）の中身・出すかどうか・置き場所。
//!
//! **egui に依存しない純粋関数だけを置く**（`cmdline/dynamic.rs` と同じ方針）。
//! 描画は `cmdline/mod.rs` の `CommandLine::show_hint`。設計判断は ADR-0048。
//!
//! # 入力欄を動かさない
//!
//! ヒントは入力欄と同じ `Area` に入れず、入力欄の枠（カーソル横の `Area`）の外側に
//! 寄り添う**別の `Area`** に出す。同じ枠に入れると、枠の大きさが変わって画面端で
//! `constrain_to` が入力欄を押し戻し、入力欄に付いて出る IME の候補ウィンドウが跳ねる
//! （ADR-0034 の追記と同じ形）。ここで決めるのはヒントの `Area` の位置だけで、
//! 入力欄の枠の位置には一切触らない。
//!
//! 扱う値はすべて画面上の論理 px。

use super::command_help;
use super::dynamic::{cursor_zone, far_sides, fit_into, Bounds, Point, Size, GAP_PX};

/// ヒントの中身。
///
/// 候補のコマンドの説明（段階 1）と、実行中に今できること（段階 2）。
/// 大きさは描画側が毎フレーム、見えない別の `Area` で測ってから置く（ADR-0048 決定 3）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    /// 候補で `Enter` に実行されるコマンドの説明。
    Command {
        /// コマンドの正式名。説明の左に出すアイコン（リボンと同じ絵）の名前も兼ねる。
        name: &'static str,
        /// 説明（`cmdline/command_help.rs`）。
        description: &'static str,
    },
    /// コマンドの実行中に、今の段階でできること（段階 2。`cmdline/actions.rs`）。
    Actions(super::actions::Actions),
}

/// コマンドの説明のヒント。説明の無いコマンド名なら `None`（全コマンドにあることはテストで検査）。
#[must_use]
pub fn for_command(name: &'static str) -> Option<Hint> {
    command_help::description(name).map(|description| Hint::Command { name, description })
}

/// ヒントを出してよい状況か。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Situation {
    /// ステータスバーの `HINT` がオン。
    pub enabled: bool,
    /// このフレームで動的入力（カーソル横の入力欄）がオン。
    pub dynamic: bool,
    /// カーソル横の枠が見えている（何もしていないときは見えない）。
    pub box_visible: bool,
    /// 何もしていなくても、案内がいる（2 回のクリックで囲む途中）。
    pub needs_guide: bool,
    /// IME で変換中。
    pub composing: bool,
    /// モーダル（未保存確認・ファイルダイアログ待ち）が出ている。
    pub modal_open: bool,
}

/// ヒントを出してよいか。
///
/// - `HINT` がオフ・動的入力がオフなら出さない（動的入力のそばに出すものなので）
/// - 枠が見えていない（何もしていない）なら出さない。囲みの途中だけは、枠の無いまま出す
/// - **変換中は出さない。** 変換候補のウィンドウと重なりうるうえ、変換中は
///   入力欄の中身を解釈しない（ADR-0002）ので、候補もヒントも止まった状態になる
/// - モーダルの間は枠ごと隠れているので出さない
#[must_use]
pub fn allowed(s: Situation) -> bool {
    let is_wanted = s.box_visible || s.needs_guide;
    s.enabled && s.dynamic && is_wanted && !s.composing && !s.modal_open
}

/// カーソルの上へ回すときに、カーソルの周りのさらに上へ空ける高さ [px]。角度などの値とスナップの名前が、
/// カーソルのそばの上に出る（`render::draw_readout`）。
const LABEL_ROOM_PX: f32 = 28.0;

/// 先の置き方へ戻るのに要る余裕 [px]。ヒントの 1 行より大きくする。境目でカーソルが揺れても、線を指して
/// 案内が 1 行増減しても、行ったり来たりしない。
const RETURN_MARGIN_PX: f32 = 24.0;

/// ヒントを置く側。上にあるものほど先に試す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum HintSide {
    /// 縦で、カーソルから遠い側。
    FarVertical,
    /// 横で、カーソルから遠い側。
    FarHorizontal,
    /// カーソルを挟んだ反対側（横）。
    OppositeHorizontal,
    /// カーソルを挟んだ反対側（縦）。描いている線や値の字に重なりやすいので、最後にする。
    OppositeVertical,
}

/// ヒントを置く側と、左上の位置を決める。どこにも入らなければ `None`（出さない）。
///
/// - `input_box` … 入力欄の枠（カーソル横の `Area`）の、このフレームの矩形
/// - `attached` … 枠に付属する表示（コマンド候補とエラー）の、このフレームの矩形。無ければ `None`
/// - `label` … カーソルのそばに描いた値（`回転角 45°`）の、このフレームの矩形。無ければ `None`
/// - `cursor` … 枠の基準にしたカーソル位置
/// - `size` … ヒントの大きさ
/// - `bounds` … 収める領域（キャンバス）
/// - `last` … 前のフレームで置いた側。出していなければ `None`
///
/// 置き方（「枠」は、付属の表示が出ていれば**それと合わせた矩形**。Issue #93）:
///
/// 1. **縦方向で、カーソルから遠い側。** 枠がカーソルの下にあれば枠の下、上にあれば枠の上。
///    左端は枠にそろえ、領域からはみ出すぶんだけ横へ寄せる
/// 2. 1 が入らなければ、**横方向でカーソルから遠い側。** 枠がカーソルの右にあれば枠の右、
///    左にあれば枠の左。上端は枠にそろえ、はみ出すぶんだけ縦へ寄せる
/// 3. 2 も入らなければ、**横方向で、枠とカーソルの反対側。** 枠がカーソルの右にあれば、カーソルの左
/// 4. 3 も入らなければ、**縦方向で、枠とカーソルの反対側。** 値の字の分だけ離す
/// 5. どこにも入らなければ出さない
///
/// カーソルのどちら側にあるかは、合わせた矩形でなく入力欄の枠だけで決める（[`far_sides`]）。
/// どの置き方でも、**領域の内側**にあり、**入力欄の枠・付属の表示・値・カーソルの周り**
/// （[`cursor_zone`]）**のどれにも重ならない**ときだけ採る。`last` にまだ置けるなら、先の置き方に
/// [`RETURN_MARGIN_PX`] だけ余裕ができるまで、そこに残す。
#[must_use]
pub fn place_hint(
    input_box: Bounds,
    attached: Option<Bounds>,
    label: Option<Bounds>,
    cursor: Point,
    size: Size,
    bounds: Bounds,
    last: Option<HintSide>,
) -> Option<(HintSide, Point)> {
    let block = attached.map_or(input_box, |a| input_box.union(a));
    let zone = cursor_zone(cursor);
    let sides = |size: Size| {
        let [far_vertical, far_horizontal] = far_sides(block, input_box, cursor, size, bounds);
        let around = block.union(zone);
        let (below, right) = super::dynamic::behind_cursor(input_box, cursor);
        let opposite_horizontal = Point {
            x: if right {
                around.left - GAP_PX - size.w
            } else {
                around.right + GAP_PX
            },
            y: fit_into(input_box.top, size.h, bounds.top, bounds.bottom),
        };
        let opposite_vertical = Point {
            x: fit_into(input_box.left, size.w, bounds.left, bounds.right),
            y: if below {
                // 仮の形を避けて、値がもっと上に出ていることもある。
                let label_top = label.map_or(zone.top, |l| l.top);
                around.top.min(zone.top - LABEL_ROOM_PX).min(label_top) - GAP_PX - size.h
            } else {
                around.bottom + GAP_PX
            },
        };
        [
            (HintSide::FarVertical, far_vertical),
            (HintSide::FarHorizontal, far_horizontal),
            (HintSide::OppositeHorizontal, opposite_horizontal),
            (HintSide::OppositeVertical, opposite_vertical),
        ]
    };
    let fits = |p: Point, size: Size| {
        let r = Bounds::at(p, size);
        bounds.contains(r)
            && !r.overlaps(input_box)
            && !attached.is_some_and(|a| r.overlaps(a))
            && !label.is_some_and(|l| r.overlaps(l))
            && !r.overlaps(zone)
    };
    let roomy = Size {
        w: size.w + RETURN_MARGIN_PX,
        h: size.h + RETURN_MARGIN_PX,
    };
    let fitting = |size: Size| {
        let all = sides(size).into_iter();
        all.filter(move |(_, p)| fits(*p, size))
    };
    let first = fitting(size).next()?;
    let held = fitting(size).find(|(side, _)| Some(*side) == last && first.0 < *side);
    let is_roomy = || fitting(roomy).any(|(side, _)| side == first.0);
    Some(held.filter(|_| !is_roomy()).unwrap_or(first))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmdline::dynamic::{self, CURSOR_OFFSET_PX, GAP_PX};

    const CANVAS: Bounds = Bounds {
        left: 0.0,
        top: 30.0,
        right: 1000.0,
        bottom: 700.0,
    };
    /// 入力欄の枠の大きさ（長いプロンプトが折り返しているくらい）。
    const BOX: Size = Size { w: 300.0, h: 120.0 };
    /// ヒントの大きさ。
    const HINT: Size = Size { w: 280.0, h: 50.0 };

    fn pt(x: f32, y: f32) -> Point {
        Point { x, y }
    }

    /// 動的入力と同じ置き方で枠を置き、その矩形を返す。
    fn box_at(cursor: Point, size: Size) -> Bounds {
        Bounds::at(dynamic::place(cursor, size, CANVAS), size)
    }

    fn assert_clear(hint: Bounds, input_box: Bounds, cursor: Point, what: &str) {
        assert!(CANVAS.contains(hint), "{what}: キャンバスの内側 {hint:?}");
        assert!(!hint.overlaps(input_box), "{what}: 枠に重ならない");
        assert!(
            !hint.overlaps(cursor_zone(cursor)),
            "{what}: カーソルの周りに重ならない"
        );
    }

    /// ふだん（枠がカーソルの右下）は枠の下に、左端をそろえて出す。
    #[test]
    fn below_the_box_normally() {
        let cursor = pt(300.0, 200.0);
        let b = box_at(cursor, BOX);
        let p = place_hint(b, None, None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p, pt(b.left, b.bottom + GAP_PX));
    }

    /// 下端寄りで枠がカーソルの上へ回り込んだら、ヒントは枠の上（カーソルから遠い側）。
    #[test]
    fn above_the_box_when_the_box_wrapped_upward() {
        let cursor = pt(300.0, 650.0);
        let b = box_at(cursor, BOX);
        assert!(b.bottom < cursor.y, "前提: 枠はカーソルの上");
        let p = place_hint(b, None, None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p, pt(b.left, b.top - GAP_PX - HINT.h));
    }

    /// 枠はカーソルの下に入るがヒントまでは入らない高さでは、枠の右へ回す。
    #[test]
    fn beside_the_box_when_below_does_not_fit() {
        // 枠の下端が 700 - 20 くらいになる位置。
        let cursor = pt(300.0, 700.0 - BOX.h - CURSOR_OFFSET_PX - 10.0);
        let b = box_at(cursor, BOX);
        assert!(b.top > cursor.y, "前提: 枠はカーソルの下");
        let p = place_hint(b, None, None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p.x, b.right + GAP_PX, "枠の右");
        assert_eq!(p.y, b.top, "上端は枠にそろえる");
    }

    /// 右端寄りで枠がカーソルの左へ回り込み、下にも入らないなら、枠の左へ回す。
    #[test]
    fn left_of_the_box_when_the_box_wrapped_left() {
        let cursor = pt(950.0, 700.0 - BOX.h - CURSOR_OFFSET_PX - 10.0);
        let b = box_at(cursor, BOX);
        assert!(b.right < cursor.x, "前提: 枠はカーソルの左");
        let p = place_hint(b, None, None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p.x, b.left - GAP_PX - HINT.w, "枠の左");
    }

    /// 枠の下にも右にも入らなければ、カーソルを挟んだ反対側。右下の隅の手前（LINE の始点など）で消えない。
    #[test]
    fn across_the_cursor_when_the_far_sides_are_full() {
        let narrow = Bounds {
            left: 230.0,
            top: 160.0,
            right: 1050.0,
            bottom: 691.0,
        };
        let cursor = pt(697.0, 588.0);
        let size = Size { w: 317.0, h: 51.0 };
        let b = Bounds::at(dynamic::place(cursor, size, narrow), size);
        assert!(b.left > cursor.x && b.top > cursor.y, "前提: 枠は右下");
        let hint = Size { w: 380.0, h: 66.0 };
        let (side, p) = place_hint(b, None, None, cursor, hint, narrow, None).expect("入る");
        assert_eq!(side, HintSide::OppositeHorizontal);
        let left = cursor.x - CURSOR_OFFSET_PX - GAP_PX - hint.w;
        assert_eq!(p, pt(left, b.top));
    }

    /// 入る側の境目でカーソルが揺れても、案内が 1 行増減しても、置く側は変わらない。離れれば戻る。
    #[test]
    fn it_does_not_flip_back_at_once() {
        let small = Size { w: 300.0, h: 50.0 };
        let taller = Size {
            h: HINT.h + 17.0,
            ..HINT
        };
        let at = |y: f32, size, last| {
            let cursor = pt(300.0, y);
            place_hint(
                box_at(cursor, small),
                None,
                None,
                cursor,
                size,
                CANVAS,
                last,
            )
            .expect("入る")
            .0
        };
        // ちょうど枠の下に入る、いちばん下の高さ。
        let edge = CANVAS.bottom - HINT.h - GAP_PX - small.h - CURSOR_OFFSET_PX;
        assert_eq!(at(edge, HINT, None), HintSide::FarVertical);
        let mut last = Some(HintSide::FarVertical);
        let mut flips = 0;
        for (y, size) in [
            (edge + 1.0, HINT),
            (edge - 1.0, HINT),
            (edge + 1.0, HINT),
            (edge - 5.0, taller),
            (edge - 5.0, HINT),
        ] {
            let side = Some(at(y, size, last));
            flips += usize::from(side != last);
            last = side;
        }
        assert_eq!((flips, last), (1, Some(HintSide::FarHorizontal)));
        assert_eq!(at(edge - 30.0, HINT, last), HintSide::FarVertical, "戻る");
    }

    /// 枠の下に置くとき、右へはみ出すぶんは左へ寄せる（カーソルからは縦に離れている）。
    #[test]
    fn shifted_left_to_stay_inside_below_the_box() {
        let wide = Size { w: 600.0, h: 50.0 };
        let cursor = pt(500.0, 200.0);
        let b = box_at(cursor, BOX);
        let p = place_hint(b, None, None, cursor, wide, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p.x + wide.w, CANVAS.right, "右端に寄せる");
        assert_eq!(p.y, b.bottom + GAP_PX);
    }

    /// ちょうど入る位置は入るとみなす（境界の扱い）。
    #[test]
    fn exactly_fitting_below_is_accepted() {
        let b = Bounds {
            left: 100.0,
            top: 200.0,
            right: 400.0,
            bottom: CANVAS.bottom - GAP_PX - HINT.h,
        };
        let p = place_hint(b, None, None, pt(80.0, 180.0), HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p.y + HINT.h, CANVAS.bottom);
    }

    /// どこにも入らなければ出さない（領域より大きい・隅で両方ふさがる）。
    #[test]
    fn nothing_when_it_fits_nowhere() {
        let huge = Size {
            w: 2000.0,
            h: 2000.0,
        };
        let cursor = pt(500.0, 300.0);
        assert_eq!(
            place_hint(box_at(cursor, BOX), None, None, cursor, huge, CANVAS, None),
            None
        );

        // キャンバスいっぱいに近い枠。上下にも左右にも余地が無い。
        let big_box = Bounds {
            left: 10.0,
            top: 40.0,
            right: 990.0,
            bottom: 690.0,
        };
        assert_eq!(
            place_hint(big_box, None, None, pt(5.0, 35.0), HINT, CANVAS, None),
            None
        );
    }

    /// キャンバスのどこにカーソルがあっても、出すなら必ず内側で、枠にもカーソルにも重ならない。
    /// 枠・ヒントの大きさも何通りか変える。
    #[test]
    fn never_overlaps_the_box_or_the_cursor_anywhere() {
        let boxes = [BOX, Size { w: 260.0, h: 40.0 }, Size { w: 480.0, h: 260.0 }];
        let hints = [HINT, Size { w: 420.0, h: 80.0 }, Size { w: 120.0, h: 30.0 }];
        let mut shown = 0;
        let mut y = CANVAS.top;
        while y <= CANVAS.bottom {
            let mut x = CANVAS.left;
            while x <= CANVAS.right {
                let cursor = pt(x, y);
                for bs in boxes {
                    let b = box_at(cursor, bs);
                    for hs in hints {
                        if let Some((_, p)) = place_hint(b, None, None, cursor, hs, CANVAS, None) {
                            shown += 1;
                            assert_clear(Bounds::at(p, hs), b, cursor, &format!("{x},{y}"));
                        }
                    }
                }
                x += 20.0;
            }
            y += 20.0;
        }
        assert!(shown > 0, "前提: どこかでは出ている");
    }

    /// 付属の表示（候補の一覧）が枠の下に出ていれば、ヒントはさらにその下。
    /// 上へ回り込んでいれば、枠の上の一覧のさらに上。
    #[test]
    fn beyond_the_attached_list_on_the_far_side() {
        let list = Size { w: 420.0, h: 120.0 };
        let small_box = Size { w: 300.0, h: 50.0 };

        let cursor = pt(300.0, 200.0);
        let b = box_at(cursor, small_box);
        let a = Bounds::at(pt(b.left, b.bottom + GAP_PX), list);
        let p = place_hint(b, Some(a), None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p, pt(b.left, a.bottom + GAP_PX), "一覧の下");

        let cursor = pt(300.0, 650.0);
        let b = box_at(cursor, small_box);
        assert!(b.bottom < cursor.y, "前提: 枠はカーソルの上");
        let a = Bounds::at(pt(b.left, b.top - GAP_PX - list.h), list);
        let p = place_hint(b, Some(a), None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p, pt(b.left, a.top - GAP_PX - HINT.h), "一覧の上");
    }

    /// 付属の表示がカーソルを挟んだ反対側（カーソルの上）にあっても、ヒントは枠の下。
    /// 枠と一覧を合わせた矩形の中央はカーソルより上に来るので、それで側を決めると、
    /// カーソルの上（一覧のさらに上）へ回ってしまう。
    #[test]
    fn the_side_is_decided_by_the_input_box_not_by_the_union() {
        let cursor = pt(300.0, 400.0);
        let b = box_at(cursor, Size { w: 300.0, h: 50.0 });
        let list = Size { w: 420.0, h: 200.0 };
        let a = Bounds::at(pt(b.left, cursor.y - CURSOR_OFFSET_PX - list.h), list);
        assert!(b.union(a).center().y < cursor.y, "前提: 合わせた中央は上");
        let p = place_hint(b, Some(a), None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p, pt(b.left, b.bottom + GAP_PX));
    }

    /// 付属の表示が枠の右にあって下にも入らなければ、一覧のさらに右。そこにも入らず、左も狭ければ、
    /// 値の字を空けてカーソルの上。
    #[test]
    fn beside_the_attached_list_or_above_the_cursor() {
        let cursor = pt(100.0, 700.0 - 50.0 - CURSOR_OFFSET_PX - 10.0);
        let b = box_at(cursor, Size { w: 300.0, h: 50.0 });
        assert!(b.top > cursor.y, "前提: 枠はカーソルの下");
        let list = |w| {
            let size = Size { w, h: 120.0 };
            Bounds::at(pt(b.right + GAP_PX, CANVAS.bottom - size.h), size)
        };

        let a = list(200.0);
        let p = place_hint(b, Some(a), None, cursor, HINT, CANVAS, None)
            .expect("入る")
            .1;
        assert_eq!(p, pt(a.right + GAP_PX, a.top), "一覧の右");

        let a = list(420.0);
        let (side, p) = place_hint(b, Some(a), None, cursor, HINT, CANVAS, None).expect("入る");
        assert_eq!(side, HintSide::OppositeVertical, "左にも右にも余地が無い");
        let r = Bounds::at(p, HINT);
        assert!(r.bottom <= a.top - GAP_PX && r.bottom <= cursor.y - 40.0);
    }

    /// 枠・付属の表示・ヒントを実際と同じ順（枠 → 付属の表示 → ヒント）で置くと、キャンバスの
    /// どこにカーソルがあっても、出したヒントは 3 つ（枠・付属の表示・カーソル）のどれにも重ならない。
    #[test]
    fn never_overlaps_the_attached_list_anywhere() {
        let boxes = [Size { w: 301.0, h: 52.0 }, Size { w: 480.0, h: 90.0 }];
        let lists = [
            Size { w: 500.0, h: 121.0 },
            Size { w: 420.0, h: 60.0 },
            Size { w: 200.0, h: 25.0 },
        ];
        let hints = [HINT, Size { w: 380.0, h: 80.0 }];
        let (mut shown, mut opposite) = (0, 0);
        let mut y = CANVAS.top;
        while y <= CANVAS.bottom {
            let mut x = CANVAS.left;
            while x <= CANVAS.right {
                let cursor = pt(x, y);
                for bs in boxes {
                    let b = box_at(cursor, bs);
                    for ls in lists {
                        let a = Bounds::at(dynamic::place_attached(b, cursor, ls, CANVAS), ls);
                        for hs in hints {
                            let at = place_hint(b, Some(a), None, cursor, hs, CANVAS, None);
                            let what = format!("{x},{y} 一覧 {a:?}");
                            let (side, p) = at.unwrap_or_else(|| panic!("{what}: 出ない"));
                            opposite += usize::from(side >= HintSide::OppositeHorizontal);
                            shown += 1;
                            let r = Bounds::at(p, hs);
                            assert_clear(r, b, cursor, &what);
                            assert!(!r.overlaps(a), "{what}: 付属の表示に重ならない {r:?}");
                        }
                    }
                }
                x += 20.0;
            }
            y += 20.0;
        }
        assert!(
            shown > opposite && opposite > 0,
            "前提: 反対側に出る所もある"
        );
    }

    #[test]
    fn hidden_unless_everything_allows_it() {
        let ok = Situation {
            enabled: true,
            dynamic: true,
            box_visible: true,
            needs_guide: false,
            composing: false,
            modal_open: false,
        };
        assert!(allowed(ok));
        assert!(allowed(Situation {
            box_visible: false,
            needs_guide: true,
            ..ok
        }));
        for (s, what) in [
            (
                Situation {
                    enabled: false,
                    ..ok
                },
                "HINT オフ",
            ),
            (
                Situation {
                    dynamic: false,
                    ..ok
                },
                "動的入力オフ",
            ),
            (
                Situation {
                    box_visible: false,
                    ..ok
                },
                "何もしていない",
            ),
            (
                Situation {
                    composing: true,
                    ..ok
                },
                "変換中",
            ),
            (
                Situation {
                    modal_open: true,
                    ..ok
                },
                "モーダル",
            ),
        ] {
            assert!(!allowed(s), "{what}");
        }
    }

    #[test]
    fn command_hint_carries_the_name_and_description() {
        assert_eq!(
            for_command("LINE"),
            Some(Hint::Command {
                name: "LINE",
                description: command_help::description("LINE").unwrap_or_default(),
            })
        );
        assert_eq!(for_command("NOSUCH"), None);
    }
}
