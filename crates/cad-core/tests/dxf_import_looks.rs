//! DXF のレイヤと図形の見た目（表示・色・線種・線の太さ）の読み込み（ADR-0070）。

use cad_core::dxf::read::{self, ReadReport};
use cad_core::Layer;

/// グループコード 1 組。
fn g(code: i32, v: impl std::fmt::Display) -> String {
    format!("{code}\n{v}\n")
}

/// `LAYER` テーブルの 1 レコード。`extra` に 62・70 などを足す。
fn layer(name: &str, extra: &str) -> String {
    g(0, "LAYER") + &g(2, name) + extra
}

fn dxf(tables: &str, entities: &str) -> String {
    let section = |name, body: &str| g(0, "SECTION") + &g(2, name) + body + &g(0, "ENDSEC");
    section("TABLES", tables) + &section("ENTITIES", entities) + &g(0, "EOF")
}

fn read_ok(text: &str) -> ReadReport {
    read::read_from_str(text).expect("読めるはず")
}

fn layer_of<'a>(report: &'a ReadReport, name: &str) -> &'a Layer {
    let layers = report.document.layers();
    let id = layers.by_name(name).expect("レイヤがあるはず");
    layers.get(id).expect("ID から引けるはず")
}

/// 凍結したレイヤ（70 の 1）は、消したレイヤ（62 が負）と同じ非表示にする。レイヤ 0 も。
#[test]
fn frozen_layers_are_hidden() {
    let frozen = [
        ("0", 1, 7, false),
        ("FROZEN", 1, 3, false),
        ("OFF", 0, -3, false),
        ("BOTH", 1, -3, false),
        // 2 は、これから作るビューポートで凍結するという印。いまは見えている。
        ("LATER", 2, 3, true),
        ("LOCKED", 4, 3, true),
        ("LOCKED_AND_FROZEN", 5, 3, false),
        ("SHOWN", 0, 3, true),
    ];
    let tables: String = frozen
        .iter()
        .map(|(name, flags, color, _)| layer(name, &(g(70, flags) + &g(62, color))))
        .collect();
    let report = read_ok(&dxf(&tables, ""));
    for (name, flags, _, visible) in frozen {
        let layer = layer_of(&report, name);
        assert_eq!(layer.visible, visible, "{name}");
        assert_eq!(layer.locked, flags & 4 != 0, "{name}");
    }
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}
