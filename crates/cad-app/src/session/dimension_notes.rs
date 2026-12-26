//! 図形を変えた後に、寸法がどうなったかを知らせる（ADR-0069 決定 5）。
//!
//! 値は図面のどこかで黙って変わるので、変えた本人が気づけるように言う。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use cad_core::command::{dimensions_on, reshaped_by, FollowDimensions};
use cad_core::{Command, Document, EntityId, Geometry};

/// 図形を変えた後の、寸法についての知らせ。
#[derive(Debug, Default)]
pub struct Notes {
    /// 値の変わった寸法の数。
    pub changed: Option<String>,
    /// 付いてこなかった寸法の数（警告）。
    pub left: Option<String>,
}

/// `cmd` を図面へ適用する。`follows` なら、寸法も同じ 1 手で付いてくる。
///
/// # Errors
///
/// `cmd` が断られたとき。図面は変わらない。
pub fn apply(doc: &mut Document, cmd: Box<dyn Command>, follows: bool) -> cad_core::Result<Notes> {
    if !follows {
        return doc.apply(cmd).map(|()| Notes::default());
    }
    let mut before = Before::new(doc, cmd.as_ref());
    let cmd = FollowDimensions::new(cmd);
    before.lost = cmd.left();
    doc.apply(Box::new(cmd))?;
    Ok(Notes {
        changed: before.changed(doc),
        left: before.left_behind(),
    })
}

/// 図形を変える前の控え。
#[derive(Debug)]
struct Before {
    /// 寸法と、書いてある文字。形を変えないコマンドでは空。
    labels: Vec<(EntityId, String)>,
    /// 回転などで置いていかれる寸法の数。
    left: usize,
    /// 図形に付いていこうとして、行き先が決まらなかった寸法の数。
    lost: Arc<AtomicUsize>,
}

fn label(doc: &Document, id: EntityId) -> Option<String> {
    match &doc.entities().get(id)?.geom {
        Geometry::Dimension(d) => Some(d.label()),
        _ => None,
    }
}

impl Before {
    fn new(doc: &Document, cmd: &dyn Command) -> Self {
        let targets = reshaped_by(doc, cmd);
        // 寸法だけを直したときは、値が変わるのを見ながら直している。
        let has_shapes = targets.iter().any(|id| label(doc, *id).is_none());
        let ids = has_shapes.then(|| doc.entities().iter().map(|(id, _)| id));
        let labels = ids.into_iter().flatten();
        Self {
            labels: labels
                .filter_map(|id| Some((id, label(doc, id)?)))
                .collect(),
            left: dimensions_on(doc, &cmd.turns()).len(),
            lost: Arc::default(),
        }
    }

    /// 値の変わった寸法があれば、その数。
    fn changed(&self, doc: &Document) -> Option<String> {
        let is_changed =
            |(id, old): &&(EntityId, String)| label(doc, *id).is_some_and(|new| new != *old);
        let n = self.labels.iter().filter(is_changed).count();
        (n > 0).then(|| format!("寸法 {n} つの値が変わりました"))
    }

    /// 図形に付いてこなかった寸法があれば、その数。
    fn left_behind(&self) -> Option<String> {
        let lost = self.lost.load(Ordering::Relaxed);
        let how = if lost == 0 {
            "（一緒に選ぶと動きます）"
        } else {
            ""
        };
        let n = self.left + lost;
        (n > 0).then(|| format!("寸法 {n} つは付いてきていません{how}"))
    }
}
