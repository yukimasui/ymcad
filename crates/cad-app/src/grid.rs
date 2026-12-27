//! グリッドの表示（`F7`）と、グリッドへの吸い付き（`F9`）。Issue #134、ADR-0072。
//!
//! 吸い付く間隔は、いま描いている細い線の間隔そのもの（[`render::grid_spacing`]）。寄れば細かく、引けば粗くなる。
//! 吸い付いた座標は、描いている線と同じ「番号 × 間隔」で作るので、ぴったり同じ値になる。
//!
//! 強い順に、数値の入力 > オブジェクトスナップ > 直交・極（向き）> グリッド。向きが決まっているときは、
//! その向きのまま、基準点からの**長さ**を間隔の倍数にする。円の半径のように長さだけを使う段階でも同じ。

use cad_core::geom::tolerance::eq_len;
use cad_core::geom::Point2;

use crate::app::text_width;
use crate::cmdline::dimension;
use crate::drafting::{PolarHit, Tracked};
use crate::properties::fmt_compact;
use crate::render::{self, ON_COLOR};
use crate::shortcuts;
use crate::status_toggle;
use crate::viewport::Viewport;

/// 吸い付いた点の印の、腕の長さ [px]。
const MARK_PX: f32 = 7.0;
/// 明るい画面での印の色。
const MARK_ON_LIGHT: egui::Color32 = egui::Color32::from_rgb(0x2e, 0x7d, 0x32);
/// `SNAP` の欄に見込んでおく間隔。これより短い間隔に変わっても、後ろの表示が動かない。
const USUAL_SPACING: &str = "100";

/// グリッドの設定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub is_shown: bool,
    /// 点を指すとき、グリッドに吸い付くか。
    pub snaps: bool,
}

/// 切り替えるもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    Show,
    Snap,
}

impl Switch {
    pub const ALL: [Self; 2] = [Self::Show, Self::Snap];

    /// 切り替えのキー（AutoCAD と同じ）。
    #[must_use]
    pub fn key(self) -> egui::KeyboardShortcut {
        match self {
            Self::Show => shortcuts::GRID,
            Self::Snap => shortcuts::GRID_SNAP,
        }
    }
}

impl Grid {
    /// 切り替えて、履歴に出す文を返す。`spacing` … いまの間隔。
    pub fn toggle(&mut self, switch: Switch, spacing: f64) -> String {
        let on = match switch {
            Switch::Show => &mut self.is_shown,
            Switch::Snap => &mut self.snaps,
        };
        *on = !*on;
        match (switch, *on) {
            (Switch::Show, true) => "グリッドの表示: ON".to_owned(),
            (Switch::Show, false) => "グリッドの表示: OFF".to_owned(),
            (Switch::Snap, true) => {
                let spacing = fmt_compact(spacing);
                format!("グリッドに吸い付く: ON（いまの間隔は {spacing}。拡大すると細かくなる）")
            }
            (Switch::Snap, false) => "グリッドに吸い付く: OFF".to_owned(),
        }
    }
}

/// いちばん近いグリッドの線の座標。描く側（`render::grid_coords`）と同じ掛け算で作る。
fn nearest_line(v: f64, spacing: f64) -> f64 {
    // `-0.0` にしない。
    (v / spacing).round() * spacing + 0.0
}

/// 点を指す向きの決まり方。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heading {
    Free,
    /// 直交か極で、基準点からの向きが決まっている。
    Tracked {
        base: Point2,
    },
    /// 寸法の入力で角度 [度] を固定しているか、長さだけを使う段階（円の半径など）で、カーソルの向き。
    Fixed {
        base: Point2,
        angle_deg: f64,
    },
}

/// `tracked`（直交・極をかけた後の点）をグリッドに合わせる。
#[must_use]
pub fn snap(tracked: Tracked, heading: Heading, spacing: f64) -> Tracked {
    let p = tracked.point;
    let point = match (tracked.polar, heading) {
        (Some(hit), _) => along(hit.base, hit.angle_deg, p, spacing),
        (None, Heading::Fixed { base, angle_deg }) => along(base, angle_deg, p, spacing),
        (None, Heading::Tracked { base }) => {
            let d = p - base;
            let angle_deg = match (d.x.abs() >= d.y.abs(), d.x >= 0.0, d.y >= 0.0) {
                (true, true, _) => 0.0,
                (true, false, _) => 180.0,
                (false, _, true) => 90.0,
                (false, _, false) => 270.0,
            };
            along(base, angle_deg, p, spacing)
        }
        (None, Heading::Free) => {
            Point2::new(nearest_line(p.x, spacing), nearest_line(p.y, spacing))
        }
    };
    Tracked {
        point,
        polar: tracked.polar.map(|hit| PolarHit { point, ..hit }),
    }
}

/// `base` から `angle_deg` の向きへ、長さを間隔の倍数にした点。`p` が反対側にあれば `p` のまま
/// （固定した角度の反対側は、後で寸法の入力が断る）。
fn along(base: Point2, angle_deg: f64, p: Point2, spacing: f64) -> Point2 {
    let Ok(ahead) = dimension::point_at(base, 1.0, angle_deg) else {
        return p;
    };
    let count = ((p - base).dot(ahead - base) / spacing).round();
    if count < 0.0 {
        return p;
    }
    if count < 1.0 {
        return base;
    }
    let Ok(end) = dimension::point_at(base, count * spacing, angle_deg) else {
        return p;
    };
    // 基準点がグリッドの上なら、足し算の誤差を残さず、描いている線と同じ値にする。
    let exact = |v: f64| {
        let line = nearest_line(v, spacing);
        if eq_len(v, line) {
            line
        } else {
            v
        }
    };
    Point2::new(exact(end.x), exact(end.y))
}

/// 吸い付いた点の印（小さな十字）。1 点目のように、線の先がまだ無いときも、どこに入るかが分かる。
pub fn draw_mark(painter: &egui::Painter, vp: &Viewport, at: Point2, visuals: &egui::Visuals) {
    let c = vp.model_to_screen(at);
    // 白い地に黄緑の細い線は見えない。
    let color = if visuals.dark_mode {
        ON_COLOR
    } else {
        MARK_ON_LIGHT
    };
    let stroke = egui::Stroke::new(1.5, color);
    painter.hline((c.x - MARK_PX)..=(c.x + MARK_PX), c.y, stroke);
    painter.vline(c.x, (c.y - MARK_PX)..=(c.y + MARK_PX), stroke);
}

/// ステータスバーの `GRID` と `SNAP 10`（`OSNAP` / `DYN` と同じ見せ方）。クリックされたものを返す。
pub fn status_toggles(ui: &mut egui::Ui, grid: Grid, vp: &Viewport) -> Option<Switch> {
    let spacing = fmt_compact(render::grid_spacing(vp));
    let mut clicked = None;
    let is_narrow = status_toggle::is_narrow(ui);
    for switch in Switch::ALL {
        // 狭ければ表示の切り替えは省く。見れば分かり、キーでも切り替えられる。
        if is_narrow && switch == Switch::Show {
            continue;
        }
        let key = shortcuts::label(&switch.key());
        let (on, label, tip) = match switch {
            Switch::Show => (
                grid.is_shown,
                "GRID".to_owned(),
                format!("グリッドの表示の ON/OFF  {key}"),
            ),
            Switch::Snap => (
                grid.snaps,
                format!("SNAP {spacing}"),
                format!(
                    "点を指すとき、グリッドに吸い付く ON/OFF  {key}\n\
                     いまの間隔は {spacing}。拡大すると細かく、縮小すると粗くなります\n\
                     オブジェクトスナップの点が近ければ、そちらに吸い付きます"
                ),
            ),
        };
        let text = egui::RichText::new(if on {
            label
        } else {
            match switch {
                Switch::Show => "grid".to_owned(),
                Switch::Snap => "snap".to_owned(),
            }
        })
        .monospace()
        .color(if on {
            ON_COLOR
        } else {
            ui.visuals().weak_text_color()
        });
        let left = ui.cursor().min.x;
        if status_toggle::show(ui, text).on_hover_text(tip).clicked() {
            clicked = Some(switch);
        }
        if on && switch == Switch::Snap && !is_narrow {
            // 拡大や縮小で間隔の桁が変わっても、後ろの表示を動かさない。
            let usual = text_width(ui, &format!("SNAP {USUAL_SPACING}"));
            let used = ui.cursor().min.x - ui.spacing().item_spacing.x - left;
            if used < usual {
                ui.add_space(usual - used);
            }
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    fn at(point: Point2) -> Tracked {
        Tracked { point, polar: None }
    }

    #[test]
    fn a_free_point_goes_to_the_nearest_crossing() {
        let snapped = |x, y| snap(at(p(x, y)), Heading::Free, 10.0).point;
        assert_eq!(snapped(12.0, 27.0), p(10.0, 30.0));
        assert_eq!(snapped(-14.9, -15.1), p(-10.0, -20.0));
        let zero = snapped(-1.0, -1.0);
        assert!(zero.x.is_sign_positive() && zero.y.is_sign_positive());
    }

    /// 基準点がグリッドから外れていても、直交の線の上で、長さが間隔の倍数になる。
    #[test]
    fn an_ortho_line_gets_a_length_in_whole_steps() {
        let base = p(3.0, 4.0);
        let heading = Heading::Tracked { base };
        for (cursor, end) in [
            (p(27.0, 4.0), p(23.0, 4.0)),
            (p(-20.0, 4.0), p(-17.0, 4.0)),
            (p(3.0, 58.0), p(3.0, 54.0)),
            (p(3.0, -58.0), p(3.0, -56.0)),
            (p(5.0, 4.0), base),
        ] {
            assert_eq!(snap(at(cursor), heading, 10.0).point, end, "{cursor:?}");
        }
    }

    /// 0.1 のように誤差の出る間隔でも、描いている線とぴったり同じ値になる。
    #[test]
    fn a_length_from_a_grid_point_lands_exactly_on_a_line() {
        let step = render::nice_step(0.09);
        for n in 1..200 {
            let base = p(3.0 * step, 7.0 * step);
            let cursor = p(base.x + f64::from(n) * step, base.y);
            let end = snap(at(cursor), Heading::Tracked { base }, step).point;
            assert_eq!(end, p(f64::from(3 + n) * step, 7.0 * step), "{n}");
        }
    }

    #[test]
    fn a_polar_line_keeps_its_angle_and_moves_its_guide() {
        let base = p(0.0, 0.0);
        let point = dimension::point_at(base, 52.0, 45.0).expect("作れる");
        let hit = PolarHit {
            base,
            point,
            angle_deg: 45.0,
        };
        let tracked = Tracked {
            point,
            polar: Some(hit),
        };
        let got = snap(tracked, Heading::Free, 10.0);
        assert!(eq_len(got.point.dist(base), 50.0));
        assert!(eq_len(got.point.x, got.point.y));
        assert_eq!(got.polar.map(|h| h.point), Some(got.point));
    }

    /// 角度を固定しているときも、その向きの長さで合わせる。反対側では変えない。
    #[test]
    fn a_fixed_angle_is_kept() {
        let heading = Heading::Fixed {
            base: p(0.0, 0.0),
            angle_deg: 30.0,
        };
        let got = snap(at(p(40.0, 30.0)), heading, 10.0).point;
        assert!(eq_len(got.dist(p(0.0, 0.0)), 50.0));
        assert!(eq_len((got - p(0.0, 0.0)).angle().to_degrees(), 30.0));
        let behind = p(-40.0, -30.0);
        assert_eq!(snap(at(behind), heading, 10.0).point, behind);
    }
}
