//! 前の表示（`ZOOM` の `P`）のための、見ていた所の控え（Issue #119、ADR-0083）。
//!
//! ホイールとパンは何十回にも分かれて届くので、**止まらずに動かした分をまとめて 1 つ**と数える。
//! `Undo` とは別。視点は図面の中身ではないので、図面の取り消しでは動かない。

use cad_core::geom::Point2;

use crate::viewport::Viewport;

/// 戻れる数。
const CAPACITY: usize = 20;
/// 最後に動かしてから、これより間が空いたら、次の動きは別の 1 つと数える [秒]。
const SETTLE_SECONDS: f64 = 0.5;

/// 見ていた所。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    center: Point2,
    scale: f64,
}

impl View {
    /// いま見ている所。
    #[must_use]
    pub fn of(vp: &Viewport) -> Self {
        Self {
            center: vp.center(),
            scale: vp.scale(),
        }
    }

    /// `vp` を、この見え方にする。
    pub fn show_in(self, vp: &mut Viewport) {
        vp.look_at(self.center, self.scale);
    }
}

/// 前の表示の控え（古い順）。
#[derive(Debug, Default)]
pub struct ViewHistory {
    past: Vec<View>,
    /// いまの時刻。
    now: f64,
    /// 続けて動かしている間の、最後に動かした時刻。
    moved_at: Option<f64>,
}

impl ViewHistory {
    /// いまの時刻を伝える。毎フレーム呼ぶ。
    pub fn set_time(&mut self, now: f64) {
        self.now = now;
    }

    /// ホイールやドラッグで `now` から動く前に呼ぶ。続けて動かしている間は、始める前の 1 つだけを覚える。
    pub fn before_moving(&mut self, now: View) {
        let goes_on = self
            .moved_at
            .is_some_and(|last| self.now - last <= SETTLE_SECONDS);
        if !goes_on {
            self.push(now);
        }
        self.moved_at = Some(self.now);
    }

    /// 1 回で決まる変え方（窓・全体表示・図面を開いた）で `now` から動く前に呼ぶ。
    pub fn before_jump(&mut self, now: View) {
        self.moved_at = None;
        self.push(now);
    }

    /// `now` の前に見ていた所を取り出す。もう無ければ `None`。
    ///
    /// いま見ている所と同じものは飛ばす。全体表示を続けて 2 回押した後に、1 回目が空振りしないように。
    pub fn back(&mut self, now: View) -> Option<View> {
        self.moved_at = None;
        while let Some(view) = self.past.pop() {
            if view != now {
                return Some(view);
            }
        }
        None
    }

    fn push(&mut self, view: View) {
        if self.past.last() == Some(&view) {
            return;
        }
        if self.past.len() == CAPACITY {
            self.past.remove(0);
        }
        self.past.push(view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(x: f64) -> View {
        View {
            center: Point2::new(x, 0.0),
            scale: 1.0,
        }
    }

    /// 止まらずに動かした分は 1 つ。0.5 秒より間が空いたら別の 1 つ。
    #[test]
    fn one_continuous_move_is_one_step() {
        let mut h = ViewHistory::default();
        for (now, x) in [
            (10.0, 0.0),
            (10.4, 1.0),
            (10.8, 2.0),
            (11.4, 3.0),
            (11.5, 4.0),
        ] {
            h.set_time(now);
            h.before_moving(view(x));
        }
        assert_eq!(h.back(view(5.0)), Some(view(3.0)));
        assert_eq!(h.back(view(3.0)), Some(view(0.0)));
        assert_eq!(h.back(view(0.0)), None);
    }

    /// 窓で寄った直後のホイールは、窓とは別の 1 つ。戻ると、窓で寄った所。
    #[test]
    fn moving_right_after_a_jump_is_its_own_step() {
        let mut h = ViewHistory::default();
        h.set_time(1.0);
        h.before_moving(view(0.0));
        h.before_jump(view(1.0));
        h.before_moving(view(2.0));
        assert_eq!(h.back(view(3.0)), Some(view(2.0)));
        assert_eq!(h.back(view(2.0)), Some(view(1.0)));
        // 戻った直後に動かしても、戻った所へまた戻れる。
        h.before_moving(view(1.0));
        assert_eq!(h.back(view(9.0)), Some(view(1.0)));
        assert_eq!(h.back(view(1.0)), Some(view(0.0)));
    }

    /// 覚えるのは新しいほうから 20 個。同じ見え方は 2 つ覚えず、戻るときも飛ばす。
    #[test]
    fn twenty_steps_back_without_repeats() {
        let mut h = ViewHistory::default();
        for i in 0..30 {
            h.before_jump(view(f64::from(i)));
            h.before_jump(view(f64::from(i)));
        }
        let mut now = view(29.0);
        let mut seen = 0;
        while let Some(v) = h.back(now) {
            now = v;
            seen += 1;
        }
        assert_eq!((seen, now), (CAPACITY - 1, view(10.0)));
    }
}
