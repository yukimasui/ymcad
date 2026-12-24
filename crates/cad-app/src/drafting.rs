//! 直交モード（F8）と極トラッキング（F10）。Issue #29、ADR-0038。
//!
//! どちらも「基準点からの向き」でカーソル点を拘束する作図補助。
//! 拘束はカーソル点を 1 か所で決める経路（`CadApp::canvas` のラバーバンドと
//! `CadApp::place_point` のクリック）に載せ、両方が [`track_cursor`] を通す。
//! 経路ごとに計算を書くと、見えている線の先とクリックで入る点がずれる（ADR-0036 決定 4 と同じ）。
//!
//! # 優先順位（ADR-0038）
//!
//! 寸法入力の固定 > スナップ吸着 > 直交 > 極。
//!
//! - **寸法入力の固定**は直交・極の後段（`Session::constrain` / `rubber_band`）でかかる。
//!   角度を固定しているときは向きが決まっているので、直交・極はかけない
//! - **スナップに吸着している**ときは吸着点をそのまま使う（AutoCAD と同じ）。
//!   交点や端点に吸い付かないと、直交を入れたまま既存の図形へつなげなくなる
//! - **直交と極は排他にしない。** 両方オンなら直交が勝ち、極の補助線は出さない
//!
//! 状態（オン/オフ）は `cad-app` 側の UI 状態なので `Document` には入れず、保存もしない。
//!
//! 前半は egui に依存しない純粋関数（単体テストで固定）、後半がキーとステータスバー。

use cad_core::geom::Point2;

use crate::cmdline::dimension;
use crate::render::ON_COLOR;
use crate::session::Session;
use crate::shortcuts;
use crate::viewport::Viewport;

/// 極トラッキングの角度の刻み [度]。AutoCAD の既定の 1 つ。今回は設定で変えない（ADR-0038）。
pub const POLAR_STEP_DEG: f64 = 15.0;

/// 極トラッキングが吸い付く距離 [px]。カーソルから刻み角度の半直線までの画面上の距離。
///
/// スナップの吸着半径（`snap.rs` の `ACQUIRE_RADIUS_PX`）と揃える。
/// 角度の差（度）で決めると、基準点から遠いほど画面上で大きく吸い寄せられて、
/// 狙った位置から指が離れたように感じる。
pub const POLAR_SNAP_PX: f32 = 10.0;

/// 極トラッキングが吸い付く角度の差の上限 [度]。[`POLAR_SNAP_PX`] と両方を満たすときだけ吸い付く。
///
/// 画面上の距離だけで決めると、基準点の近く（15° 刻み・10px なら約 76px 以内）では
/// どの向きを指しても吸い付き、補助線と角度の表示が 15° ごとにくるくる変わる。
/// 短い線を自由な角度で引けなくなるので、角度の差にも上限を設ける（PR #35 のレビュー、ADR-0038）。
pub const POLAR_MAX_DIFF_DEG: f64 = 3.0;

/// 作図補助の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// 直交モード（F8）。
    Ortho,
    /// 極トラッキング（F10）。
    Polar,
}

impl Mode {
    /// 両方。ステータスバーとキーの処理はこの順。
    pub const ALL: [Self; 2] = [Self::Ortho, Self::Polar];

    /// 切り替えのキー（AutoCAD と同じ）。
    #[must_use]
    pub fn key(self) -> egui::KeyboardShortcut {
        match self {
            Self::Ortho => shortcuts::ORTHO,
            Self::Polar => shortcuts::POLAR,
        }
    }

    /// ステータスバーの表示（オンのとき）。オフは小文字にする（`OSNAP` / `DYN` と同じ）。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Ortho => "ORTHO",
            Self::Polar => "POLAR",
        }
    }

    /// 履歴に出す名前。
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ortho => "直交モード",
            Self::Polar => "極トラッキング",
        }
    }
}

/// 直交モードと極トラッキングのオン/オフ。
///
/// 2 つは**独立したトグル**。片方を切り替えても他方は変えない
/// （AutoCAD の「F8 で F10 が勝手に切れる」を採らない。ADR-0038）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drafting {
    ortho: bool,
    polar: bool,
}

impl Drafting {
    /// 初期状態（どちらもオフ）。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 指定の補助がオンか。
    #[must_use]
    pub fn is_on(self, mode: Mode) -> bool {
        match mode {
            Mode::Ortho => self.ortho,
            Mode::Polar => self.polar,
        }
    }

    /// 指定の補助のオン/オフを決める（起動時に前の状態へ戻す）。
    pub fn set(&mut self, mode: Mode, on: bool) {
        match mode {
            Mode::Ortho => self.ortho = on,
            Mode::Polar => self.polar = on,
        }
    }

    /// 極トラッキングがオンでも、直交が優先されて効いていないか。
    #[must_use]
    pub fn polar_overridden(self) -> bool {
        self.ortho && self.polar
    }

    /// 直交の効き方だけを反転した状態（Shift を押している間の一時オーバーライド。Issue #36、ADR-0049）。
    ///
    /// 設定（`self`）は書き換えず、反転した写しを返す。極はそのままなので、優先順位
    /// （両方オンなら直交）は [`Self::track`] のまま決まる:
    ///
    /// | 設定 | 反転した写し | 効くもの |
    /// |---|---|---|
    /// | 両方オフ | 直交 | 直交 |
    /// | 直交だけ | なし | 自由 |
    /// | 極だけ | 両方 | 直交（直交が優先） |
    /// | 両方 | 極だけ | 極 |
    #[must_use]
    pub fn with_ortho_flipped(self) -> Self {
        Self {
            ortho: !self.ortho,
            ..self
        }
    }

    /// 指定の補助だけを切り替え、履歴に出す文を返す。
    pub fn toggle(&mut self, mode: Mode) -> String {
        let flag = match mode {
            Mode::Ortho => &mut self.ortho,
            Mode::Polar => &mut self.polar,
        };
        *flag = !*flag;
        let state = if *flag { "ON" } else { "OFF" };
        let note = if self.polar_overridden() {
            "（両方オンの間は直交が優先されます）"
        } else if mode == Mode::Ortho && self.polar {
            // 直交を切ると、それまで負けていた極が効き始める。ON のときの案内と対にする。
            "（極トラッキングが効きます）"
        } else {
            ""
        };
        format!("{}: {state}{note}", mode.name())
    }

    /// カーソル点を拘束する。egui に依存しない拘束の本体。
    ///
    /// - `base` … 基準点（[`Session::tracking_base`]）。無ければ拘束しない
    /// - `snapped` … スナップに吸着しているか。していれば拘束しない（スナップが優先）
    /// - `angle_locked` … 寸法入力で角度を固定しているか。していれば拘束しない（固定が優先）
    /// - `polar_tolerance` … 極が吸い付く距離（モデル座標）
    #[must_use]
    pub fn track(self, input: TrackInput) -> Tracked {
        let free = Tracked {
            point: input.cursor,
            polar: None,
        };
        let Some(base) = input.base else {
            return free;
        };
        if input.snapped || input.angle_locked {
            return free;
        }
        if self.ortho {
            return Tracked {
                point: ortho(base, input.cursor),
                polar: None,
            };
        }
        if self.polar {
            if let Some(hit) = polar(
                base,
                input.cursor,
                POLAR_STEP_DEG,
                POLAR_MAX_DIFF_DEG,
                input.polar_tolerance,
            ) {
                return Tracked {
                    point: hit.point,
                    polar: Some(hit),
                };
            }
        }
        free
    }
}

/// [`Drafting::track`] の入力。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackInput {
    /// 基準点。
    pub base: Option<Point2>,
    /// カーソル（スナップ後。吸着していればその点）。
    pub cursor: Point2,
    /// スナップに吸着しているか。
    pub snapped: bool,
    /// 寸法入力で角度を固定しているか。
    pub angle_locked: bool,
    /// 極が吸い付く距離（モデル座標）。
    pub polar_tolerance: f64,
}

/// 拘束の結果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tracked {
    /// 拘束後の点。
    pub point: Point2,
    /// 極トラッキングで吸い付いたときだけ、その角度（補助線と角度の表示に使う）。
    pub polar: Option<PolarHit>,
}

/// 極トラッキングで刻み角度に吸い付いた結果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PolarHit {
    /// 基準点（補助線の起点）。
    pub base: Point2,
    /// 吸い付いた点（カーソルを半直線へ正射影した点）。
    pub point: Point2,
    /// 半直線の角度 [度]。+X から反時計回り、0 以上 360 未満。
    pub angle_deg: f64,
}

impl PolarHit {
    /// カーソル近くに出す角度の表示（`45°`）。
    #[must_use]
    pub fn label(self) -> String {
        format!("{:.0}°", self.angle_deg)
    }
}

/// 直交の射影。基準点を通る水平線と垂直線のうち、カーソルに近い方へ射影する。
///
/// 水平・垂直の差がちょうど同じ（45° の方向）なら**水平**にする。
/// 境目で毎フレーム入れ替わらないよう、どちらかに決め打ちしておく。
/// カーソルが基準点と同じなら基準点を返す（向きが無いが、点としては決まる）。
#[must_use]
pub fn ortho(base: Point2, cursor: Point2) -> Point2 {
    let d = cursor - base;
    if d.x.abs() >= d.y.abs() {
        Point2::new(cursor.x, base.y)
    } else {
        Point2::new(base.x, cursor.y)
    }
}

/// 角度 [度] を 0 以上 360 未満にそろえる。`-0.0` は `0.0` にする（表示が `-0°` にならないように）。
#[must_use]
pub fn normalize_deg(angle_deg: f64) -> f64 {
    let a = angle_deg.rem_euclid(360.0) + 0.0;
    // rem_euclid は -0.0 付近で 360.0 を返しうる。
    if a >= 360.0 {
        0.0
    } else {
        a
    }
}

/// 極トラッキング。カーソルの向きに最も近い `step_deg` の倍数の半直線を選び、
/// 角度の差が `max_diff_deg` 以内で、かつカーソルからその半直線までの距離が `tolerance` 以内なら、
/// カーソルを半直線へ正射影した点を返す。
///
/// どちらかを外れれば `None`（カーソルのまま）。カーソルが基準点と同じで向きが無いときも `None`。
/// 刻みは 0 より大きく 180 未満を想定する（最も近い倍数との差が 90° 未満になり、
/// 射影が基準点の反対側へ出ない）。
#[must_use]
pub fn polar(
    base: Point2,
    cursor: Point2,
    step_deg: f64,
    max_diff_deg: f64,
    tolerance: f64,
) -> Option<PolarHit> {
    let d = cursor - base;
    let dir = d.normalized()?;
    let angle = dir.angle().to_degrees();
    let snapped = (angle / step_deg).round() * step_deg;
    let diff_deg = angle - snapped;
    if diff_deg.abs() > max_diff_deg {
        return None;
    }
    let diff = diff_deg.to_radians();
    let len = d.len();
    // 半直線までの距離と、半直線に沿った長さ。
    let off = len * diff.sin().abs();
    if off > tolerance {
        return None;
    }
    let angle_deg = normalize_deg(snapped);
    // 90° の倍数はちょうどの単位ベクトルで作る（寸法入力と同じ `point_at`）。
    let point = dimension::point_at(base, len * diff.cos(), angle_deg).ok()?;
    Some(PolarHit {
        base,
        point,
        angle_deg,
    })
}

/// キャンバスのカーソル（スナップ前のモデル座標）から、ラバーバンドとクリックに使う点を決める。
///
/// `snapped` はスナップの吸着点。吸着していればそれを返す。
/// ラバーバンド（`canvas`）とクリック（`place_point`）の両方がここを通る。
/// この後に寸法入力の固定（`Session::rubber_band` / `constrain`）がかかる。
#[must_use]
pub fn track_cursor(
    drafting: Drafting,
    session: &Session,
    viewport: &Viewport,
    snapped: Option<Point2>,
    raw: Point2,
) -> Tracked {
    let angle_locked = session.dimension_base().is_some()
        && session
            .cmdline
            .dimension_locks()
            .is_some_and(|l| l.angle_deg.is_some());
    drafting.track(TrackInput {
        base: session.tracking_base(),
        cursor: snapped.unwrap_or(raw),
        snapped: snapped.is_some(),
        angle_locked,
        polar_tolerance: viewport.px_to_model_len(POLAR_SNAP_PX),
    })
}

// ---- キーとステータスバー（egui） ------------------------------------------

/// IME の変換中かを、IME のイベント 1 つで更新する。
///
/// 空でない Preedit で変換中、空の Preedit（取り消し）と Commit（確定）で終わり。
/// コマンドラインの `track_ime` と同じ解釈。
#[must_use]
pub fn composing_after(composing: bool, ev: &egui::ImeEvent) -> bool {
    match ev {
        egui::ImeEvent::Preedit { text, .. } => !text.is_empty(),
        egui::ImeEvent::Commit(_) => false,
        _ => composing,
    }
}

/// どの入力欄でも、IME の変換中かを追う（[`take_key_toggles`] が使う）。
///
/// コマンドラインの変換中フラグはコマンドラインがキーの持ち主のときしか立たない（ADR-0035）。
/// パネルの欄（レイヤ名など）での変換も見たいので、フォーカスの持ち主を問わずに追う。
/// フォーカスが移ったら変換は終わったとみなす（確定・取り消しは移った先へ届くため）。
#[derive(Clone, Copy, Debug, Default)]
struct ImeWatch {
    composing: bool,
    focus: Option<egui::Id>,
}

/// このフレームで押された切り替えキー（F8 / F10）を取る。
///
/// F3 / F12 と同じく `TextEdit` はファンクションキーを消費しないので、キャンバスで拾ってよい。
///
/// **いずれかの入力欄が IME で変換中のフレームでは何も取らない。** 日本語 IME では
/// F8 が半角カナ、F10 が半角英数への変換キーで、名前を打つとき（ADR-0032）によく使う。
/// 変換のつもりで押したキーで作図補助が切り替わると、気づかないまま作図が変わる（ADR-0002）。
/// 状態はアプリに持たせず egui の一時データに置く（このモジュールに閉じるため）。
pub fn take_key_toggles(ui: &egui::Ui) -> Vec<Mode> {
    let ctx = ui.ctx();
    let id = egui::Id::new("drafting::ime_watch");
    let focus = ctx.memory(|m| m.focused());
    let mut watch: ImeWatch = ctx.data(|d| d.get_temp(id)).unwrap_or_default();
    if watch.focus != focus {
        watch = ImeWatch {
            composing: false,
            focus,
        };
    }
    // フレームの途中で確定した場合も、そのフレームは変換中として扱う（確定と同じ打鍵の可能性）。
    let mut composed = watch.composing;
    ctx.input(|i| {
        for ev in &i.events {
            if let egui::Event::Ime(ime) = ev {
                watch.composing = composing_after(watch.composing, ime);
                composed |= watch.composing;
            }
        }
    });
    ctx.data_mut(|d| d.insert_temp(id, watch));
    if composed {
        return Vec::new();
    }
    Mode::ALL
        .into_iter()
        .filter(|m| ui.input_mut(|i| i.consume_shortcut(&m.key())))
        .collect()
}

/// オンだが直交に負けて効いていない極の色。オンとオフの中間に見せる。
const OVERRIDDEN_COLOR: egui::Color32 = egui::Color32::from_rgb(0x8a, 0x9a, 0x5b);

/// Shift の一時反転中に、反転で見え方が変わった部品の下に敷く帯の色（Issue #36）。
///
/// 文字の色は「実際に効いている状態」をそのまま表すので、帯は文字と競わない控えめな色にする。
/// 待機中の部品（OSNAP / DYN）にも、ホバーの色にも使っていない色。
/// 暗くしてあるのは、帯の上に載る弱い色の文字（オフの `ortho`、直交に負けた POLAR）を読めるようにするため。
const TEMPORARY_BAND: egui::Color32 =
    egui::Color32::from_rgba_premultiplied(0x22, 0x32, 0x4d, 0xc0);

/// Shift の一時反転中に足すツールチップ。
pub const TEMPORARY_NOTE: &str =
    "Shift を押している間だけ直交を一時的に反転しています（F8 の設定は変わりません）";

/// ステータスバーに `ORTHO` / `POLAR` を描く（`OSNAP` / `DYN` と同じ見せ方）。
/// クリックされた補助を返す。区切り線は各項目の後ろに描く。
///
/// - `setting` … F8 / F10 の設定
/// - `temporary` … Shift の一時反転（Issue #36、ADR-0049）が効いているか。効いている間は、
///   **いま実際に効いている状態**（[`Drafting::with_ortho_flipped`]）で文字を出し、
///   設定と見え方が違う部品の下に帯を敷く。文字の長さは大文字・小文字で同じ等幅なので、
///   部品の幅と位置は変わらない（押す位置が逃げない。ADR-0038 の追記）
pub fn status_toggles(ui: &mut egui::Ui, setting: Drafting, temporary: bool) -> Option<Mode> {
    let drafting = if temporary {
        setting.with_ortho_flipped()
    } else {
        setting
    };
    let mut clicked = None;
    for mode in Mode::ALL {
        let on = drafting.is_on(mode);
        let overridden = mode == Mode::Polar && drafting.polar_overridden();
        // 反転で見え方が変わるのは ORTHO（常に）と、オンの POLAR（直交に負ける・勝つが入れ替わる）。
        let banded = temporary
            && (mode == Mode::Ortho || setting.polar_overridden() != drafting.polar_overridden());
        let text = if on {
            let color = if overridden {
                OVERRIDDEN_COLOR
            } else {
                ON_COLOR
            };
            egui::RichText::new(mode.label()).monospace().color(color)
        } else {
            egui::RichText::new(mode.label().to_lowercase())
                .monospace()
                .color(ui.visuals().weak_text_color())
        };
        let key = shortcuts::label(&mode.key());
        let mut tooltip = match mode {
            Mode::Ortho => format!(
                "直交モード（水平・垂直に拘束）の ON/OFF  {key}\n点の指定中は Shift を押している間だけ反転"
            ),
            Mode::Polar => {
                format!("極トラッキング（{POLAR_STEP_DEG:.0}° 刻みに吸い付く）の ON/OFF  {key}")
            }
        };
        if overridden {
            tooltip.push_str("\n直交モードがオンの間は直交が優先されます");
        }
        if banded {
            tooltip.push('\n');
            tooltip.push_str(TEMPORARY_NOTE);
        }
        // 帯は文字の下に敷く。文字を描いた後に塗ると文字に重なるので、先に場所だけ取っておく。
        let band = ui.painter().add(egui::Shape::Noop);
        // クリックで切り替える部品なので、選択を切って指のカーソルにする。
        let response = ui
            .add(
                egui::Label::new(text)
                    .selectable(false)
                    .sense(egui::Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tooltip);
        if banded {
            ui.painter().set(
                band,
                egui::Shape::rect_filled(response.rect.expand(1.0), 2.0, TEMPORARY_BAND),
            );
        }
        if response.clicked() {
            clicked = Some(mode);
        }
        ui.separator();
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::geom::tolerance::eq_len;

    fn assert_point(actual: Point2, expected: Point2) {
        assert!(
            eq_len(actual.x, expected.x) && eq_len(actual.y, expected.y),
            "{actual:?} != {expected:?}"
        );
    }

    fn at_deg(base: Point2, deg: f64, len: f64) -> Point2 {
        base + cad_core::geom::Vec2::from_angle(deg.to_radians()) * len
    }

    const BASE: Point2 = Point2 { x: 10.0, y: 20.0 };

    // ---- 直交 ----

    /// 4 象限とも、水平・垂直のうちカーソルに近い方へ射影する。
    #[test]
    fn ortho_projects_to_the_nearer_axis_in_all_quadrants() {
        for (dx, dy, expected) in [
            (30.0, 10.0, Point2::new(40.0, 20.0)),   // 第 1 象限・水平寄り
            (10.0, 30.0, Point2::new(10.0, 50.0)),   // 第 1 象限・垂直寄り
            (-30.0, 10.0, Point2::new(-20.0, 20.0)), // 第 2 象限・水平寄り
            (-10.0, 30.0, Point2::new(10.0, 50.0)),  // 第 2 象限・垂直寄り
            (-30.0, -10.0, Point2::new(-20.0, 20.0)),
            (-10.0, -30.0, Point2::new(10.0, -10.0)),
            (30.0, -10.0, Point2::new(40.0, 20.0)),
            (10.0, -30.0, Point2::new(10.0, -10.0)),
        ] {
            let c = Point2::new(BASE.x + dx, BASE.y + dy);
            assert_eq!(ortho(BASE, c), expected, "({dx}, {dy})");
        }
    }

    /// ちょうど 45° の方向（水平・垂直の差が同じ）は水平に決める。4 象限とも。
    #[test]
    fn ortho_at_exactly_45_degrees_picks_horizontal() {
        for (dx, dy) in [(25.0, 25.0), (-25.0, 25.0), (-25.0, -25.0), (25.0, -25.0)] {
            let c = Point2::new(BASE.x + dx, BASE.y + dy);
            assert_eq!(ortho(BASE, c), Point2::new(c.x, BASE.y), "({dx}, {dy})");
        }
    }

    /// カーソルが基準点と同じなら基準点。NaN にならない。
    #[test]
    fn ortho_at_the_base_returns_the_base() {
        assert_eq!(ortho(BASE, BASE), BASE);
    }

    // ---- 極 ----

    /// 刻みの倍数から少しずれた向きは、その倍数の半直線へ射影される。
    #[test]
    fn polar_snaps_to_the_nearest_multiple_within_the_tolerance() {
        // 100 離れた 44° の点は 45° の半直線から 100·sin1° ≈ 1.75 の距離。
        let c = at_deg(BASE, 44.0, 100.0);
        let hit = polar(BASE, c, 15.0, 3.0, 2.0).expect("吸い付く");
        assert_eq!(hit.angle_deg, 45.0);
        assert_eq!(hit.base, BASE);
        assert_point(
            hit.point,
            at_deg(BASE, 45.0, 100.0 * 1.0_f64.to_radians().cos()),
        );
        assert_eq!(hit.label(), "45°");
    }

    /// 距離の閾値の内外。わずかに内側なら吸い付き、わずかに外側なら吸い付かない。
    #[test]
    fn polar_respects_the_tolerance_boundary() {
        let c = at_deg(BASE, 44.0, 100.0); // 45° から 1°。半直線までの距離 ≈ 1.745
        let off = 100.0 * 1.0_f64.to_radians().sin();
        assert!(
            polar(BASE, c, 15.0, 3.0, off * 1.001).is_some(),
            "閾値のすぐ内側"
        );
        assert!(
            polar(BASE, c, 15.0, 3.0, off * 0.999).is_none(),
            "閾値のすぐ外側"
        );
        assert!(
            polar(BASE, c, 15.0, 3.0, 1.0).is_none(),
            "遠いとカーソルのまま"
        );
    }

    /// 角度の差の上限（±3°）の内外。距離の閾値が十分大きくても、差が大きければ吸い付かない。
    #[test]
    fn polar_respects_the_angle_limit() {
        for (deg, snaps) in [
            (42.1, true),
            (41.9, false),
            (47.9, true),
            (48.1, false),
            (-2.9, true),
            (-3.1, false),
        ] {
            let c = at_deg(BASE, deg, 100.0);
            assert_eq!(polar(BASE, c, 15.0, 3.0, 1.0e3).is_some(), snaps, "{deg}°");
        }
    }

    /// 基準点のすぐ近くでは、画面上の距離はどの向きでも閾値の内側になる。
    /// それでも角度の差が上限を超えていれば吸い付かない（補助線がくるくる変わらない）。
    #[test]
    fn polar_near_the_base_needs_the_angle_to_be_close() {
        for deg in [5.0, 22.0, 37.0, 52.0, 100.0] {
            let c = at_deg(BASE, deg, 1.0);
            assert_eq!(polar(BASE, c, 15.0, 3.0, 10.0), None, "{deg}°");
        }
        let c = at_deg(BASE, 46.0, 1.0);
        assert!(
            polar(BASE, c, 15.0, 3.0, 10.0).is_some(),
            "差が小さければ近くでも吸い付く"
        );
    }

    /// 刻みのちょうど中間（7.5° ずれ）でも閾値が大きければどちらかに決まり、点は半直線上。
    #[test]
    fn polar_point_lies_on_the_ray() {
        for deg in [3.0, 17.0, 88.0, 101.0, 179.0, 200.0, 271.0, 359.0] {
            let c = at_deg(BASE, deg, 50.0);
            let hit = polar(BASE, c, 15.0, 7.5, 100.0).expect("閾値が大きいので必ず吸い付く");
            let v = hit.point - BASE;
            let ray = cad_core::geom::Vec2::from_angle(hit.angle_deg.to_radians());
            assert!(eq_len(v.cross(ray), 0.0), "{deg}°: 半直線上");
            assert!(v.dot(ray) > 0.0, "{deg}°: 基準点の反対側へ出ない");
            assert!(
                (hit.angle_deg / 15.0).fract() == 0.0,
                "{deg}°: 刻みの倍数 {}",
                hit.angle_deg
            );
        }
    }

    /// 負の角度（+X より下）は 0 以上 360 未満で表す。-45° は 315°。
    #[test]
    fn polar_negative_angles_are_normalized() {
        let c = at_deg(BASE, -44.0, 100.0);
        let hit = polar(BASE, c, 15.0, 3.0, 5.0).expect("吸い付く");
        assert_eq!(hit.angle_deg, 315.0);
        assert_eq!(hit.label(), "315°");
    }

    /// 360° 付近（359° と 1°）は 0° に吸い付き、`360°` や `-0°` にならない。
    #[test]
    fn polar_near_360_wraps_to_zero() {
        for deg in [359.0, 1.0, -0.5] {
            let c = at_deg(BASE, deg, 100.0);
            let hit = polar(BASE, c, 15.0, 3.0, 5.0).expect("吸い付く");
            assert_eq!(hit.angle_deg, 0.0, "{deg}°");
            assert_eq!(hit.label(), "0°", "{deg}°");
            // 0° はちょうど水平（寸法入力の `point_at` と同じく 90° の倍数はちょうど）。
            assert_eq!(hit.point.y, BASE.y, "{deg}°");
        }
    }

    /// カーソルが基準点と同じなら向きが無いので吸い付かない。
    #[test]
    fn polar_at_the_base_does_nothing() {
        assert_eq!(polar(BASE, BASE, 15.0, 3.0, 100.0), None);
    }

    #[test]
    fn normalize_deg_maps_into_0_to_360() {
        assert_eq!(normalize_deg(-45.0), 315.0);
        assert_eq!(normalize_deg(360.0), 0.0);
        assert_eq!(normalize_deg(720.0 + 15.0), 15.0);
        assert!(normalize_deg(-0.0).is_sign_positive(), "-0.0 を返さない");
    }

    // ---- 優先順位と状態 ----

    fn input(cursor: Point2) -> TrackInput {
        TrackInput {
            base: Some(BASE),
            cursor,
            snapped: false,
            angle_locked: false,
            polar_tolerance: 20.0,
        }
    }

    fn with(ortho: bool, polar: bool) -> Drafting {
        Drafting { ortho, polar }
    }

    /// 両方オンなら直交が勝ち、極の補助線（`polar`）は出さない。
    #[test]
    fn ortho_wins_over_polar() {
        let c = at_deg(BASE, 43.0, 100.0);
        let t = with(true, true).track(input(c));
        assert_eq!(t.point, ortho(BASE, c));
        assert_eq!(t.polar, None);

        let t = with(false, true).track(input(c));
        assert_eq!(
            t.polar.map(|h| h.angle_deg),
            Some(45.0),
            "極だけなら吸い付く"
        );
    }

    /// Shift の一時反転（Issue #36）は直交だけを反転し、極の設定はそのまま。
    /// 4 通りの設定で、効くものが表（ADR-0049）のとおりになる。設定そのものは変えない。
    #[test]
    fn flipping_ortho_follows_the_table() {
        // 43° は直交なら水平、極なら 45° に吸い付く向き。
        let c = at_deg(BASE, 43.0, 100.0);
        let horizontal = ortho(BASE, c);
        for (setting, expected_point, expected_polar) in [
            (with(false, false), horizontal, None),
            (with(true, false), c, None),
            (with(false, true), horizontal, None),
            (
                with(true, true),
                at_deg(BASE, 45.0, 100.0 * 2.0_f64.to_radians().cos()),
                Some(45.0),
            ),
        ] {
            let flipped = setting.with_ortho_flipped();
            assert_eq!(
                flipped.is_on(Mode::Ortho),
                !setting.is_on(Mode::Ortho),
                "{setting:?}"
            );
            assert_eq!(
                flipped.is_on(Mode::Polar),
                setting.is_on(Mode::Polar),
                "{setting:?}"
            );
            let t = flipped.track(input(c));
            assert_point(t.point, expected_point);
            assert_eq!(t.polar.map(|h| h.angle_deg), expected_polar, "{setting:?}");
            assert_eq!(
                flipped.with_ortho_flipped(),
                setting,
                "2 回反転すると元に戻る"
            );
        }
    }

    /// 反転しても、スナップの吸着と寸法入力の角度固定が優先される（ADR-0038 の優先順位のまま）。
    #[test]
    fn snap_and_angle_lock_win_over_the_flip() {
        let c = at_deg(BASE, 43.0, 100.0);
        let free = Tracked {
            point: c,
            polar: None,
        };
        for setting in [with(false, false), with(false, true), with(true, true)] {
            let flipped = setting.with_ortho_flipped();
            let snapped = TrackInput {
                snapped: true,
                ..input(c)
            };
            assert_eq!(flipped.track(snapped), free, "{setting:?}");
            let locked = TrackInput {
                angle_locked: true,
                ..input(c)
            };
            assert_eq!(flipped.track(locked), free, "{setting:?}");
        }
    }

    /// スナップに吸着しているとき・角度を固定しているときは拘束しない。
    #[test]
    fn snap_and_angle_lock_win_over_ortho_and_polar() {
        let c = at_deg(BASE, 43.0, 100.0);
        for d in [with(true, false), with(false, true), with(true, true)] {
            let snapped = TrackInput {
                snapped: true,
                ..input(c)
            };
            assert_eq!(
                d.track(snapped),
                Tracked {
                    point: c,
                    polar: None
                },
                "{d:?}"
            );
            let locked = TrackInput {
                angle_locked: true,
                ..input(c)
            };
            assert_eq!(
                d.track(locked),
                Tracked {
                    point: c,
                    polar: None
                },
                "{d:?}"
            );
        }
    }

    /// 基準点が無ければ（LINE の 1 点目など）拘束しない。
    #[test]
    fn nothing_happens_without_a_base() {
        let c = at_deg(BASE, 43.0, 100.0);
        let t = with(true, true).track(TrackInput {
            base: None,
            ..input(c)
        });
        assert_eq!(
            t,
            Tracked {
                point: c,
                polar: None
            }
        );
    }

    /// 片方を切り替えても他方は変わらない（排他にしない）。
    #[test]
    fn toggles_are_independent() {
        let mut d = Drafting::new();
        assert_eq!(d, with(false, false), "起動時はどちらもオフ");
        assert_eq!(d.toggle(Mode::Polar), "極トラッキング: ON");
        let msg = d.toggle(Mode::Ortho);
        assert!(msg.starts_with("直交モード: ON"), "{msg}");
        assert!(
            msg.contains("直交が優先"),
            "両方オンになったら案内する: {msg}"
        );
        assert!(d.polar_overridden());
        assert_eq!(
            d.toggle(Mode::Ortho),
            "直交モード: OFF（極トラッキングが効きます）",
            "直交を切ると極が効き始めることを案内する"
        );
        assert!(d.is_on(Mode::Polar), "F8 を切っても POLAR は残る");
        d.toggle(Mode::Ortho);
        d.toggle(Mode::Polar);
        assert!(d.is_on(Mode::Ortho), "F10 を切っても ORTHO は残る");
        assert!(!d.is_on(Mode::Polar));
        assert_eq!(
            d.toggle(Mode::Ortho),
            "直交モード: OFF",
            "極がオフなら案内は付けない"
        );
    }

    /// IME のイベントによる変換中の判定。
    #[test]
    fn composing_follows_preedit_and_commit() {
        let preedit = |t: &str| egui::ImeEvent::Preedit {
            text: t.to_owned(),
            active_range_chars: None,
        };
        assert!(composing_after(false, &preedit("せん")));
        assert!(
            !composing_after(true, &preedit("")),
            "空の Preedit は取り消し"
        );
        assert!(!composing_after(
            true,
            &egui::ImeEvent::Commit("線".to_owned())
        ));
    }

    // ---- 基準点（Session::tracking_base） ----

    /// 直前の点を持つが、図形の指定を待つこともあるツール（いまは該当するツールが無いので試験用）。
    #[derive(Debug, Clone)]
    struct PickTool {
        wants_entity: bool,
    }

    impl crate::tools::Tool for PickTool {
        fn name(&self) -> &'static str {
            "PICKTEST"
        }
        fn prompt(&self) -> String {
            String::new()
        }
        fn last_point(&self) -> Option<Point2> {
            Some(BASE)
        }
        fn wants_entity(&self) -> bool {
            self.wants_entity
        }
        fn step(
            &mut self,
            _input: crate::tools::StepInput,
            _ctx: &crate::tools::ToolCtx<'_>,
        ) -> crate::tools::StepOutcome {
            crate::tools::StepOutcome::Continue
        }
    }

    /// 図形の指定を待っている間は、直前の点があっても拘束しない（ピックを邪魔しない）。
    #[test]
    fn no_tracking_while_a_tool_wants_an_entity() {
        let mut doc = cad_core::Document::new();
        for (wants_entity, expected) in [(false, Some(BASE)), (true, None)] {
            let mut session = Session::new();
            session.start_tool_directly(Box::new(PickTool { wants_entity }), &mut doc);
            assert_eq!(
                session.tracking_base(),
                expected,
                "wants_entity {wants_entity}"
            );
        }
    }
}
