//! 済んだ操作の案内。履歴に出す。

/// 済んだ操作の案内。困らないことと、そのままにすると困ることを、色で分ける。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notice {
    /// 何をしたか。
    pub done: String,
    /// そのままにすると困ること。`done` の次に、警告の色で出す。
    pub warning: Option<String>,
    /// `warning` を、いまの図面で直す方法。
    pub fix: Option<String>,
}

impl Notice {
    #[must_use]
    pub fn new(done: impl Into<String>) -> Self {
        Self {
            done: done.into(),
            ..Self::default()
        }
    }

    /// `done` に 1 行足す。
    pub fn add(&mut self, line: &str) {
        self.done.push_str("\n  ");
        self.done.push_str(line);
    }

    /// そのままにすると困ることを 1 行足す。
    pub fn warn(&mut self, line: &str) {
        match &mut self.warning {
            Some(warning) => {
                warning.push_str("\n  ");
                warning.push_str(line);
            }
            None => self.warning = Some(format!("注意: {line}")),
        }
    }
}
