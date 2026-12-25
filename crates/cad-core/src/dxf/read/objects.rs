//! `OBJECTS` セクション。図形ではないが、図面の見え方やまとまりを決めるもの（ADR-0078）。
//!
//! 読むのは、読み込みで無くなることを知らせるため。まとまりも切り抜きも、図面には再現しない。

use std::collections::{HashMap, HashSet};

use super::{Reader, Record};
use crate::error::Result;

/// ファイルの中で、図形や物を区別する番号（16 進数で書く）。0 は、番号が無いという印。
pub(super) type Handle = u64;

/// 番号を読む。読めなければ 0。
pub(super) fn handle(value: &str) -> Handle {
    Handle::from_str_radix(value, 16).unwrap_or(0)
}

/// 図形を番号で指しているもの。
#[derive(Default)]
pub(super) struct Objects {
    /// グループごとの、図形の番号。
    pub groups: Vec<Vec<Handle>>,
    /// 切り抜いて表示する（`XCLIP`）ブロック参照の番号。
    pub clipped: HashSet<Handle>,
}

/// 物の持ち主の番号。
fn owner(record: &Record<'_>) -> Handle {
    let mut is_reactor = false;
    for p in &record.attrs {
        match (p.code, p.value) {
            // `{ACAD_REACTORS` から `}` までは、変わったことを知らせる相手で、持ち主ではない。
            (102, value) => is_reactor = value.starts_with('{'),
            (330, value) if !is_reactor => return handle(value),
            _ => {}
        }
    }
    0
}

/// `OBJECTS` セクションを読む。
pub(super) fn parse(reader: &mut Reader<'_>, out: &mut Objects) -> Result<()> {
    // 辞書の番号 → 持ち主。
    let mut dictionaries = HashMap::new();
    let mut filters = Vec::new();
    let mut record = Record::default();
    while let Some(p) = reader.next_record()? {
        if !matches!(p.value, "DICTIONARY" | "GROUP" | "SPATIAL_FILTER") {
            continue;
        }
        record.read(reader, p.value)?;
        let own = || record.find(5).map_or(0, |p| handle(p.value));
        match record.kind {
            "DICTIONARY" => {
                dictionaries.insert(own(), owner(&record));
            }
            "GROUP" => {
                let members = record.attrs.iter().filter(|p| p.code == 340);
                out.groups.push(members.map(|p| handle(p.value)).collect());
            }
            // 71 が 0 なら、切り抜きを切ってある。
            _ if record.find(71).is_some_and(|p| p.value == "0") => {}
            _ => filters.push(owner(&record)),
        }
    }
    // 切り抜きは、ブロック参照の辞書の中の、`ACAD_FILTER` という辞書の中にある。
    for filter in filters {
        let outer = dictionaries.get(&filter);
        out.clipped
            .extend(outer.and_then(|dict| dictionaries.get(dict)));
    }
    out.clipped.remove(&0);
    Ok(())
}
