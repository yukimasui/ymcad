//! 図形とクリップボードの文字列の行き来（ADR-0064）。
//!
//! 選んだ図形と、それに要るものだけの小さな図面を `.ymc` のバイト列にし、1 行の文字列にしてシステムの
//! クリップボードへ置く。別のウィンドウの ymcad へも貼れる。文字列にするのは、egui が文字しか
//! 読み書きできないため。
//!
//! ```text
//! "ymcad-clip:" + base64( 版 u8 | 基点 x, y（2×f64 LE）| .ymc のバイト列 )
//! ```
//!
//! **クリップボードの中身は、外から来る信用できない入力。** 大きさ・base64・`.ymc`・図形の数の順に確かめ、
//! 1 つでもおかしければ理由を返す。図面には触れない。

use cad_core::command::paste::{expanded_weight, extract};
use cad_core::command::PasteEntities;
use cad_core::component::shown_parts;
use cad_core::geom::{Point2, Polyline, Vec2};
use cad_core::native::read::{is_about_negative_radius, read_with_warnings};
use cad_core::native::write::write_to_bytes;
use cad_core::{CadError, DefinitionId, Document, EntityId, Geometry};
use egui::text_selection::LabelSelectionState;

/// ymcad の図形だと見分ける頭。
const PREFIX: &str = "ymcad-clip:";
/// `.ymc` の前に置く部分の版。
const VERSION: u8 = 1;
/// 版と基点の長さ [バイト]。
const HEADER: usize = 1 + 2 * size_of::<f64>();
/// 文字列の長さの上限 [バイト]。
const MAX_TEXT: usize = 32 * 1024 * 1024;
/// コンポーネントを展開したときの重さ（[`expanded_weight`]）の上限。小さな文字列でも、入れ子や、頂点の多い定義の
/// 並びで、何億にもなりうる。コンポーネントの無い図面は、[`MAX_TEXT`] に収まれば、文字ばかりでない限り届かない。
const MAX_WEIGHT: usize = 2_000_000;
/// 仮の形として 1 つずつ描く重さの上限。超えたら、全体の枠だけにする。
const MAX_GHOST: usize = 20_000;

const NOTHING: &str =
    "貼り付けられる図形がありません。先に図形を選んで Ctrl+C でコピーしてください";
const BROKEN: &str =
    "クリップボードの図形が壊れていて、貼り付けられません。もう一度コピーしてください";
const TOO_BIG: &str = "図形が多すぎて、クリップボードでは写せません。何回かに分けるか、\
                       同じ図面の中なら複写（COPY）で写してください";
/// 1 つだけ選んでいるときの [`TOO_BIG`]。分けられない。
const ONE_IS_TOO_BIG: &str =
    "中身が多すぎて、クリップボードでは写せません。同じ図面の中なら、複写（COPY）で写せます";

/// クリップボードから読んだ図形。
#[derive(Debug)]
pub struct Clip {
    doc: Document,
    ids: Vec<EntityId>,
    base: Point2,
    /// 仮の形。コンポーネントは中身に開いてある（貼り先に、まだその定義が無い）。
    ghost: Vec<Geometry>,
}

/// `text` が、ymcad の図形か。中身が正しいかは見ない。
#[must_use]
pub fn is_clip(text: &str) -> bool {
    text.trim_start().starts_with(PREFIX)
}

/// `doc` の図形 `ids` を、クリップボードへ置く文字列にする。`base` を省くと、図形ぜんたいの左下。
///
/// # Errors
///
/// 写せない場合、その理由（人に見せる文）。
pub fn encode(doc: &Document, ids: &[EntityId], base: Option<Point2>) -> Result<String, String> {
    let clip = extract(doc, ids).map_err(|e| e.to_string())?;
    let too_big = if ids.len() == 1 {
        ONE_IS_TOO_BIG
    } else {
        TOO_BIG
    };
    if expanded_weight(&clip, MAX_WEIGHT).is_none() {
        return Err(too_big.to_owned());
    }
    let base = base.unwrap_or_else(|| lower_left(&clip));
    let drawing = write_to_bytes(&clip);
    if text_len(HEADER + drawing.len()) > MAX_TEXT {
        return Err(too_big.to_owned());
    }
    let mut bytes = vec![VERSION];
    bytes.extend(base.x.to_le_bytes());
    bytes.extend(base.y.to_le_bytes());
    bytes.extend(drawing);
    let mut text = String::with_capacity(text_len(bytes.len()));
    text.push_str(PREFIX);
    base64::encode(&bytes, &mut text);
    Ok(text)
}

/// クリップボードの文字列を読む。
///
/// # Errors
///
/// 図形でない・大きすぎる・壊れている場合、その理由（人に見せる文）。
pub fn decode(text: &str) -> Result<Clip, String> {
    let text = text.trim();
    let Some(body) = text.strip_prefix(PREFIX) else {
        return Err(NOTHING.to_owned());
    };
    if text.len() > MAX_TEXT {
        return Err(TOO_BIG.to_owned());
    }
    let broken = || BROKEN.to_owned();
    let bytes = base64::decode(body).ok_or_else(broken)?;
    let (header, drawing) = bytes.split_at_checked(HEADER).ok_or_else(broken)?;
    let (version, point) = header.split_first().ok_or_else(broken)?;
    if *version > VERSION {
        return Err("新しい版の ymcad でコピーした図形なので、貼り付けられません".to_owned());
    }
    let number = |bytes: &[u8]| bytes.try_into().map(f64::from_le_bytes).ok();
    let (x, y) = point.split_at(size_of::<f64>());
    let (Some(x), Some(y)) = (number(x), number(y)) else {
        return Err(broken());
    };
    // 直して開けた図面も使わない。自分で書いたものには、負の半径のほかに直す所が無い。
    let (doc, warnings) = read_with_warnings(drawing).map_err(|e| match e {
        // 「新しいバージョンの ymcad」など、壊れているのとは違う理由もある。
        CadError::Format { message, .. } if message.starts_with("新しい") => message,
        _ => broken(),
    })?;
    // 範囲を求めるのも中身を開くので、数を先に確かめる。
    let weight = expanded_weight(&doc, MAX_WEIGHT).ok_or_else(|| TOO_BIG.to_owned())?;
    let is_repaired = warnings.iter().any(|w| !is_about_negative_radius(w));
    if !is_near(Point2::new(x, y)) || is_repaired || !has_usable_numbers(&doc) {
        return Err(broken());
    }
    if doc.entities().is_empty() {
        return Err(NOTHING.to_owned());
    }
    Ok(Clip {
        ids: doc.entities().ids().collect(),
        base: Point2::new(x, y),
        ghost: ghost(&doc, weight),
        doc,
    })
}

impl Clip {
    /// 図形の数。コンポーネントは 1 つと数える。
    #[must_use]
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// カーソルに付ける点。
    #[must_use]
    pub fn base(&self) -> Point2 {
        self.base
    }

    /// `delta` だけずらした、仮の形。
    #[must_use]
    pub fn ghost(&self, delta: Vec2) -> Vec<Geometry> {
        self.ghost.iter().map(|g| g.translated(delta)).collect()
    }

    /// `delta` だけずらして貼るコマンド。`editing` は、編集中のコンポーネント。
    ///
    /// # Errors
    ///
    /// 貼れない場合、その理由（人に見せる文）。
    pub fn command(
        &self,
        name: &'static str,
        delta: Vec2,
        editing: Option<DefinitionId>,
    ) -> Result<PasteEntities, String> {
        PasteEntities::new(name, &self.doc, &self.ids, delta)
            .map(|paste| paste.inside(editing))
            .map_err(|e| e.to_string())
    }

    /// `doc` へ貼れない理由。貼れるなら `None`。
    #[must_use]
    pub fn refusal(&self, doc: &Document, editing: Option<DefinitionId>) -> Option<String> {
        let paste = match self.command("PASTECLIP", Vec2::ZERO, editing) {
            Ok(paste) => paste,
            Err(why) => return Some(why),
        };
        paste.renames(doc).err().map(|e| match e {
            CadError::DefinitionCycle { outer, inner } if outer == inner => {
                format!("「{outer}」は編集中のコンポーネントなので、この中には貼り付けられません")
            }
            CadError::DefinitionCycle { outer, inner } => format!(
                "「{inner}」は編集中の「{outer}」を含んでいるので、この中には貼り付けられません"
            ),
            e => e.to_string(),
        })
    }
}

/// 画面の文字（履歴など）を選んでいるか。選んでいれば、`Ctrl+C` はその文字のコピー。
#[must_use]
pub fn is_text_selected(ctx: &egui::Context) -> bool {
    ctx.plugin_opt::<LabelSelectionState>()
        .is_some_and(|labels| labels.lock().has_selection())
}

/// 見えている図形の範囲の左下。作図線だけなら、その通過点。
fn lower_left(doc: &Document) -> Point2 {
    let shown = doc.shown_bbox();
    let bbox = if shown.is_empty() { doc.bbox() } else { shown };
    let on_xline = || {
        doc.entities().iter().find_map(|(_, e)| match &e.geom {
            Geometry::Xline(x) => Some(x.origin),
            _ => None,
        })
    };
    let corner = (!bbox.is_empty()).then_some(bbox.min).or_else(on_xline);
    corner
        .filter(|p| p.x.is_finite() && p.y.is_finite())
        .unwrap_or(Point2::ORIGIN)
}

/// 仮の形。`weight` は、コンポーネントを中身に開いたときの重さ（[`expanded_weight`]）。
fn ghost(doc: &Document, weight: usize) -> Vec<Geometry> {
    if weight > MAX_GHOST {
        let b = doc.shown_bbox();
        if !b.is_empty() {
            return vec![Geometry::Polyline(Polyline::rectangle(b.min, b.max))];
        }
    }
    let (defs, layers, limit) = (doc.definitions(), doc.layers(), doc.frame_limit());
    let entities = doc.entities().iter().take(MAX_GHOST);
    let parts = entities.flat_map(|(_, e)| shown_parts(e, defs, layers, &limit));
    parts
        .take(MAX_GHOST)
        .map(|part| part.geom.into_owned())
        .collect()
}

/// 数として使える座標か。端に近い数も、ずらすと無限大になるので使わない。
fn is_near(p: Point2) -> bool {
    let limit = f64::MAX / 4.0;
    p.x.abs() < limit && p.y.abs() < limit
}

/// 図形の数が全部使えるか。`.ymc` の読み手は、線や円の座標が有限かを確かめない。
fn has_usable_numbers(doc: &Document) -> bool {
    let on_drawing = doc.entities().iter().map(|(_, e)| e);
    let in_parts = doc.definitions().iter().flat_map(|(_, d)| &d.entities);
    let numbers = |geom: &Geometry| match geom {
        Geometry::Line(l) => is_near(l.a) && is_near(l.b),
        Geometry::Circle(c) => is_near(c.center) && c.radius.is_finite(),
        Geometry::Arc(a) => {
            let numbers = [a.radius, a.start_angle, a.end_angle];
            is_near(a.center) && numbers.iter().all(|v| v.is_finite())
        }
        Geometry::Polyline(p) => p.points().all(is_near),
        Geometry::Xline(x) => is_near(x.origin),
        // 読み手が確かめている。大きすぎないかは、下の範囲で見る。
        Geometry::Text(_) | Geometry::Dimension(_) | Geometry::Hatch(_) | Geometry::Instance(_) => {
            true
        }
    };
    let bbox = doc.bbox();
    on_drawing.chain(in_parts).all(|e| numbers(&e.geom))
        && (bbox.is_empty() || is_near(bbox.min) && is_near(bbox.max))
}

/// `bytes` バイトを載せた文字列の長さ。
fn text_len(bytes: usize) -> usize {
    PREFIX.len() + bytes.div_ceil(3) * 4
}

/// base64（RFC 4648。`+` と `/`、詰め物つき）。
mod base64 {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    /// 詰め物。
    const PAD: u8 = b'=';

    /// 値の下 6 ビットを文字にする。
    fn digit(value: u32) -> char {
        char::from(DIGITS[(value & 63) as usize])
    }

    pub fn encode(bytes: &[u8], out: &mut String) {
        for chunk in bytes.chunks(3) {
            let at = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
            let bits = at(0) << 16 | at(1) << 8 | at(2);
            out.push(digit(bits >> 18));
            out.push(digit(bits >> 12));
            out.push(if chunk.len() > 1 {
                digit(bits >> 6)
            } else {
                '='
            });
            out.push(if chunk.len() > 2 { digit(bits) } else { '=' });
        }
    }

    /// 1 文字でもおかしければ `None`。
    pub fn decode(text: &str) -> Option<Vec<u8>> {
        /// 文字 → 値。使わない文字は [`NONE`]。
        const VALUES: [u8; 256] = {
            let mut values = [NONE; 256];
            let mut i = 0;
            while i < DIGITS.len() {
                #[allow(clippy::cast_possible_truncation, reason = "64 未満")]
                {
                    values[DIGITS[i] as usize] = i as u8;
                }
                i += 1;
            }
            values
        };
        const NONE: u8 = u8::MAX;

        let text = text.as_bytes();
        if !text.len().is_multiple_of(4) {
            return None;
        }
        let pads = text.iter().rev().take(2).take_while(|c| **c == PAD).count();
        let digits = &text[..text.len() - pads];
        let mut out = Vec::with_capacity(text.len() / 4 * 3);
        for chunk in digits.chunks(4) {
            let mut bits = 0u32;
            for i in 0..4 {
                let value = match chunk.get(i) {
                    Some(c) => VALUES[usize::from(*c)],
                    None => 0,
                };
                if value == NONE {
                    return None;
                }
                bits = bits << 6 | u32::from(value);
            }
            let [_, bytes @ ..] = bits.to_be_bytes();
            out.extend(&bytes[..chunk.len() - 1]);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests;
