//! 図形を変えた後に、寸法がどうなったかを知らせる（ADR-0069 決定 5）。
//!
//! 値は図面のどこかで黙って変わるので、変えた本人が気づけるように言う。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use cad_core::command::{dimensions_on, FollowDimensions};
use cad_core::{Command, Document, EntityId, Geometry};

/// 図形を変える前の控え。
#[derive(Debug)]
pub struct Before {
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
    pub fn new(doc: &Document, cmd: &dyn Command) -> Self {
        let targets = cmd.reshapes();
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

    /// `cmd` が動かせなかった寸法も数える。
    pub fn watch(&mut self, cmd: &FollowDimensions) {
        self.lost = cmd.left();
    }

    /// 値の変わった寸法があれば、その数。
    pub fn changed(&self, doc: &Document) -> Option<String> {
        let is_changed =
            |(id, old): &&(EntityId, String)| label(doc, *id).is_some_and(|new| new != *old);
        let n = self.labels.iter().filter(is_changed).count();
        (n > 0).then(|| format!("寸法 {n} つの値が変わりました"))
    }

    /// 図形に付いてこなかった寸法があれば、その数。
    pub fn left_behind(&self) -> Option<String> {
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
