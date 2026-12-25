//! 図面の設定を変えるコマンド。

use super::{Command, EditCtx};
use crate::error::Result;
use crate::settings::DrawingSettings;

/// 図面の設定を入れ替える。
#[derive(Debug)]
pub struct SetDrawingSettings {
    name: &'static str,
    /// 入れる設定。取り消した後は、やり直しで入れる設定。
    settings: DrawingSettings,
    /// 取り消しで戻す設定。
    previous: Option<DrawingSettings>,
}

impl SetDrawingSettings {
    /// 入れる設定から作る。
    #[must_use]
    pub fn new(name: &'static str, settings: DrawingSettings) -> Self {
        Self {
            name,
            settings,
            previous: None,
        }
    }
}

impl Command for SetDrawingSettings {
    fn execute(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if let Some(style) = &self.settings.dim_style {
            style.validate()?;
        }
        self.previous = Some(ctx.replace_settings(self.settings));
        Ok(())
    }

    fn undo(&mut self, ctx: &mut EditCtx<'_>) -> Result<()> {
        if let Some(previous) = self.previous.take() {
            ctx.replace_settings(previous);
        }
        Ok(())
    }

    fn name(&self) -> &'static str {
        self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dimension::DimStyle;
    use crate::Document;

    fn scaled(scale: f64) -> DrawingSettings {
        DrawingSettings {
            dim_style: Some(DimStyle {
                scale,
                ..DimStyle::default()
            }),
        }
    }

    #[test]
    fn undo_and_redo_put_the_settings_back() {
        let mut doc = Document::new();
        for scale in [100.0, 50.0] {
            doc.apply(Box::new(SetDrawingSettings::new("DIM", scaled(scale))))
                .expect("決められる");
        }
        doc.undo().expect("戻せる");
        assert_eq!(*doc.settings(), scaled(100.0));
        doc.undo().expect("戻せる");
        assert_eq!(*doc.settings(), DrawingSettings::default());
        doc.redo().expect("やり直せる");
        doc.redo().expect("やり直せる");
        assert_eq!(*doc.settings(), scaled(50.0));
    }

    /// 描けない見た目は断り、設定も履歴も変えない。
    #[test]
    fn a_style_that_cannot_be_drawn_is_refused() {
        let mut doc = Document::new();
        assert!(doc
            .apply(Box::new(SetDrawingSettings::new("DIM", scaled(0.0))))
            .is_err());
        assert_eq!(*doc.settings(), DrawingSettings::default());
        assert!(!doc.history().can_undo());
    }
}
