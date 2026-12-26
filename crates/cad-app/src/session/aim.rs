//! 次の 1 点の決め方。1 回だけのスナップと、2 点の中点（Issue #117、ADR-0055）。
//!
//! どちらも、点を聞かれている間（[`Session::wants_snap`]）だけ使え、その 1 点が決まれば消える。
//! 図面もツールの段階も変えないので、「1 手戻る」の控え（`steps.rs`）には入れない。

use cad_core::geom::{Line, Point2};
use cad_core::snap::SnapKind;
use cad_core::{Document, Geometry};

use super::{LineKind, Session, StepInput, Sum};
use crate::cmdline::coord;
use crate::snap::SnapOnce;
use crate::tools;

/// 次の 1 点に対して選べること。打つ言葉と、`Shift`+右クリックのメニューの項目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AimChoice {
    /// スナップの種類を絞る。
    Once(SnapOnce),
    /// 2 点の中点。
    Between,
}

impl AimChoice {
    /// メニューに出す順。まとまりで分ける。
    pub const GROUPS: [&'static [Self]; 3] = {
        use SnapKind::{
            Center, Centroid, Endpoint, Insertion, Intersection, Midpoint, Nearest, Perpendicular,
            Quadrant, Tangent,
        };
        const fn only(kind: SnapKind) -> AimChoice {
            AimChoice::Once(SnapOnce::Only(kind))
        }
        [
            &[
                only(Endpoint),
                only(Midpoint),
                only(Center),
                only(Centroid),
                only(Quadrant),
                only(Intersection),
                only(Insertion),
            ],
            &[only(Perpendicular), only(Tangent), only(Nearest)],
            &[AimChoice::Between, AimChoice::Once(SnapOnce::Off)],
        ]
    };

    /// 打つ言葉。
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Once(SnapOnce::Only(kind)) => match kind {
                SnapKind::Endpoint => "END",
                SnapKind::Midpoint => "MID",
                SnapKind::Center => "CEN",
                SnapKind::Centroid => "GCE",
                SnapKind::Quadrant => "QUA",
                SnapKind::Intersection => "INT",
                SnapKind::Insertion => "INS",
                SnapKind::Perpendicular => "PER",
                SnapKind::Tangent => "TAN",
                SnapKind::Nearest => "NEA",
            },
            Self::Once(SnapOnce::Off) => "NON",
            Self::Between => "M2P",
        }
    }

    /// 名前。
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Once(SnapOnce::Only(kind)) => kind.label(),
            Self::Once(SnapOnce::Off) => "スナップなし",
            Self::Between => "2 点の中点",
        }
    }

    /// 一覧に付ける、作図領域に出るのと同じ印。スナップなしには無い。
    #[must_use]
    pub fn mark(self) -> Option<SnapKind> {
        match self {
            Self::Once(SnapOnce::Only(kind)) => Some(kind),
            Self::Once(SnapOnce::Off) => None,
            Self::Between => Some(SnapKind::Midpoint),
        }
    }

    /// 直前の点が無いと使えないか。
    #[must_use]
    pub fn needs_base(self) -> bool {
        matches!(self, Self::Once(SnapOnce::Only(kind)) if kind.needs_base())
    }

    /// `text` が、次の 1 点の決め方の言葉か。
    #[must_use]
    pub fn is_word(text: &str) -> bool {
        Self::parse(text).is_some()
    }

    /// 何も実行していないときに言葉を打たれたときの断り。言葉でなければ `None`。
    pub(super) fn refusal_as_command(text: &str) -> Option<String> {
        let choice = Self::parse(text)?;
        let word = choice.word();
        let command = tools::suggestions(word)
            .first()
            .map(|c| format!("。コマンドなら {}", c.name))
            .unwrap_or_default();
        Some(format!(
            "{word}（{}）は、点を聞かれている間に使います{command}",
            choice.label()
        ))
    }

    /// 打った言葉から。大文字・小文字と全角は区別しない。
    fn parse(text: &str) -> Option<Self> {
        let word = coord::normalize_ascii(text).trim().to_uppercase();
        if word == "MTP" {
            return Some(Self::Between);
        }
        let mut all = Self::GROUPS.into_iter().flatten().copied();
        all.find(|choice| choice.word() == word)
    }
}

/// 次の 1 点の決め方。既定は、ふつうのスナップで 1 点を指す。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Aim {
    /// スナップの絞り込み。
    once: Option<SnapOnce>,
    /// 2 点の中点を取っている間の状態。
    between: Option<Between>,
}

/// 2 点の中点の途中。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Between {
    /// 1 つ目の点。
    first: Option<Point2>,
}

impl Aim {
    /// 決まった点を受け取り、ツールへ渡す点を返す。2 点の中点の 1 つ目なら、覚えて `None`。
    pub(super) fn take_point(&mut self, p: Point2) -> Option<Point2> {
        match &mut self.between {
            None => Some(p),
            Some(Between { first: Some(first) }) => Some(first.lerp(p, 0.5)),
            Some(Between { first }) => {
                *first = Some(p);
                self.once = None;
                None
            }
        }
    }

    /// 2 点の中点の、1 つ目の点。
    pub(super) fn first(&self) -> Option<Point2> {
        self.between?.first
    }

    /// 2 点の中点の途中か。
    pub(super) fn is_between(&self) -> bool {
        self.between.is_some()
    }

    /// 2 点の中点の途中なら、1 つ戻して `true`。
    pub(super) fn step_back(&mut self) -> bool {
        match &mut self.between {
            None => false,
            Some(Between {
                first: first @ Some(_),
            }) => {
                *first = None;
                self.once = None;
                true
            }
            Some(_) => {
                *self = Self::default();
                true
            }
        }
    }

    /// 後から選んだほうを 1 つやめて `true`（`Esc`）。やめるものが無ければ `false`。
    fn drop_one(&mut self) -> bool {
        self.once.take().is_some() || self.between.take().is_some()
    }

    /// プロンプト。2 点の中点の途中でなければ `None`。
    pub(super) fn prompt(&self) -> Option<&'static str> {
        Some(match self.between? {
            Between { first: None } => "2 点の中点: 1 つ目の点を指定:",
            Between { first: Some(_) } => "2 点の中点: 2 つ目の点を指定:",
        })
    }
}

/// 接点が決まらない段階（CIRCLE の直径）で接点に絞ろうとしたときの断り。
const NO_TANGENT: &str = "直径を決める間は、接点を使えません（U で半径に戻ると使えます）";

/// 2 点の中点の途中で、点でないものが来たときの案内。
const NEEDS_POINT: &str = "2 点の中点: 点をクリックするか、座標を入力してください（Esc でやめる）";

/// クリックで側だけを決める段階で、点の決め方を選ばれたときの案内。
const SIDE_ONLY: &str =
    "距離が決まっているので、スナップは使いません。側はカーソルの位置で決まります（点を通すなら T）";

impl Session {
    /// 次の 1 点のスナップの絞り込み。無ければ `None`。
    #[must_use]
    pub fn snap_once(&self) -> Option<SnapOnce> {
        self.aim.once.filter(|_| self.wants_snap())
    }

    /// 入力欄のそばに出す、絞り込みの知らせ。
    #[must_use]
    pub fn aim_note(&self) -> Option<String> {
        Some(match self.snap_once()? {
            SnapOnce::Only(kind) => format!("次の 1 点: {}だけ", kind.label()),
            SnapOnce::Off => "次の 1 点: スナップなし".to_owned(),
        })
    }

    /// `Esc` がやめるもの。絞り込みも 2 点の中点も無ければ `None`（コマンドの中断）。
    pub(super) fn aim_escape(&self) -> Option<&'static str> {
        if self.snap_once().is_some() {
            Some("絞り込みをやめる")
        } else {
            self.aim.is_between().then_some("2 点の中点をやめる")
        }
    }

    /// `Esc`。絞り込み、2 点の中点の順に 1 つだけやめて `true`。
    pub(super) fn drop_aim(&mut self) -> bool {
        self.wants_snap() && {
            self.cmdline.dismiss_error();
            self.aim.drop_one()
        }
    }

    /// メニューから選んだ。**言葉を打つのと同じ扱い**で、履歴にも同じ行を残す。打ちかけの文字は残す。
    pub fn aim_from_ui(&mut self, choice: AimChoice) {
        // メニューを開いている間に、点を聞く段階が終わっていることがある。
        if self.wants_snap() {
            self.cmdline
                .push_line(LineKind::Input, format!("> {}", choice.word()));
            self.take_aim(choice);
        }
    }

    /// 側だけを決める段階で、点の決め方のメニューを開こうとした。理由を言って断ったら `true`。
    pub fn refuse_aim_menu(&mut self) -> bool {
        let refuses = self.takes_side();
        if refuses {
            self.cmdline.error(SIDE_ONLY);
        }
        refuses
    }

    fn take_aim(&mut self, choice: AimChoice) {
        self.cmdline.dismiss_error();
        if choice.needs_base() && self.last_point().is_none() {
            self.cmdline.error(format!(
                "{}は、直前の点から決まるので、1 点目には使えません",
                choice.label()
            ));
            return;
        }
        if choice == AimChoice::Once(SnapOnce::Only(SnapKind::Tangent)) && self.lacks_tangent() {
            self.cmdline.error(NO_TANGENT);
            return;
        }
        match choice {
            AimChoice::Once(once) => self.aim.once = Some(once),
            // 途中でもう一度選んだら、1 つ目からやり直す。
            AimChoice::Between => {
                self.aim = Aim {
                    once: None,
                    between: Some(Between::default()),
                };
                // 長さ・角度の固定は、ツールの基点から測るもの。
                self.cmdline.reset_dimension();
            }
        }
    }

    /// 点を聞かれている間に打たれた言葉を、次の 1 点の決め方として扱えたら `true`。
    ///
    /// 名前や式を打つ段階では、名前の一部なので扱わない（[`Session::wants_snap`] が偽）。
    pub(super) fn handle_aim_text(&mut self, text: &str, doc: &mut Document) -> bool {
        if self.takes_side() && AimChoice::parse(text).is_some() {
            self.cmdline.error(SIDE_ONLY);
            return true;
        }
        if !self.wants_snap() {
            return false;
        }
        if let Some(choice) = AimChoice::parse(text) {
            self.take_aim(choice);
            return true;
        }
        if !self.aim.is_between() {
            return false;
        }
        // ここからは、2 点の中点の途中。ツールのオプションや長さは、ツールが見ている点と違う点を
        // 指しているので受け付けない。
        if matches!(coord::normalize_ascii(text).trim(), "U" | "u") {
            self.step_back(doc);
        } else if self.handle_step_word(text, doc) {
            // `UNDO` と `REDO`。
        } else if self.settle_sum(text, None) == Sum::Refused {
            // 理由は出した。
        } else if let Some(p) = self
            .typed_coord(text)
            .and_then(|c| c.resolve(self.last_point()))
        {
            self.feed_tool(StepInput::Point(p), doc);
        } else {
            self.cmdline.error(NEEDS_POINT);
        }
        true
    }

    /// 2 点の中点の途中の、空の `Enter`・右クリック。コマンドを終わらせずに断って `true`。
    pub(super) fn refuse_enter_between(&mut self) -> bool {
        let refuses = self.aim.is_between();
        if refuses {
            self.cmdline.error(NEEDS_POINT);
        }
        refuses
    }

    /// 直前の点はあるのに、接点が決まらない段階か。
    fn lacks_tangent(&self) -> bool {
        self.snap_base().is_some_and(|base| base.tangent.is_none())
    }

    /// 種類を絞っているのに吸い付いていない所をクリックしたときの断り。断らなくてよければ `None`。
    ///
    /// 絞ったのは「その点でなければ困る」ときなので、クリックした位置を黙って使わない。`on_shape` は、
    /// 図形の線を指しているか。図形を指しているのに「図形がありません」と言うと、なぜ断られたのか
    /// 分からないので、理由を分ける。
    #[must_use]
    pub fn unsnapped_refusal(&self, on_shape: impl FnOnce() -> bool) -> Option<String> {
        let Some(SnapOnce::Only(kind)) = self.snap_once() else {
            return None;
        };
        // 打ちかけの数値を確定するクリックは、位置を使わない。
        let confirms = self.cmdline.has_input()
            && !self.aim.is_between()
            && self
                .tool
                .as_deref()
                .is_some_and(|t| t.click_confirms_typed());
        if confirms {
            return None;
        }
        if kind == SnapKind::Tangent && self.lacks_tangent() {
            return Some(NO_TANGENT.to_owned());
        }
        let label = kind.label();
        let why = if on_shape() {
            match kind {
                // 遠くに交点があっても届かせない（ADR-0055）。
                SnapKind::Intersection => format!("近くに{label}がありません"),
                // 足が線の延長の上に落ちるか、直前の点が線の上にある。
                SnapKind::Perpendicular => "この線には垂線の足がありません".to_owned(),
                _ => format!("この図形には{label}がありません"),
            }
        } else {
            format!("ここには{label}の取れる図形がありません")
        };
        Some(format!("{why}（Esc で絞り込みをやめる）"))
    }

    /// カーソルの位置を、クリックしたらツールへ渡る点に直す。
    pub(super) fn aimed(&self, cursor: Point2) -> Point2 {
        self.aim
            .first()
            .map_or(cursor, |first| first.lerp(cursor, 0.5))
    }

    /// 2 点の中点の 2 つ目を待っている間の、中点の位置。
    #[must_use]
    pub fn middle(&self, cursor: Option<Point2>) -> Option<Point2> {
        self.aim.first().and(cursor.map(|c| self.aimed(c)))
    }

    /// 2 点の中点の、1 つ目の点からカーソルへの線。
    pub(super) fn aim_preview(&self, cursor: Point2) -> Option<Geometry> {
        let first = self.aim.first()?;
        Some(Geometry::Line(Line::new(first, cursor)))
    }
}
