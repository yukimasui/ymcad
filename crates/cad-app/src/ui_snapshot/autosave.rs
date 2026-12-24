//! 急に終わった図面を開き直す窓（Issue #124）の見た目。

use std::path::{Path, PathBuf};

use cad_core::Document;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::Harness;

use super::{harness, shot, STEPS};
use crate::app::{CadApp, Storage};
use crate::autosave::{Autosave, FakeProc};
use crate::baseline::{modified, Baseline};
use crate::storage::Places;
use crate::test_util::TempDir;

/// 落ちた ymcad が残したものがあるパソコン。
struct Pc {
    dir: TempDir,
    proc: FakeProc,
}

impl Pc {
    fn new() -> Self {
        Self {
            dir: TempDir::new("autosave_shot"),
            proc: FakeProc::new(),
        }
    }

    fn place(&self) -> PathBuf {
        self.dir.join("autosave")
    }

    /// `name` を開いて描いている途中で落ちた。
    fn crash(&self, pid: u32, name: Option<&str>) -> Option<PathBuf> {
        let source = name.map(|name| self.dir.join(name));
        if let Some(source) = &source {
            std::fs::create_dir_all(source.parent().expect("ある")).expect("作れる");
            std::fs::write(source, "元のファイル").expect("書ける");
        }
        let mut doc = drawing();
        doc.mark_unsaved(source.clone());
        let launch = Ok(self.proc.start(pid, 7));
        let (mut autosave, _, _) = Autosave::open(Some(self.place()), launch);
        let baseline = Baseline {
            modified: source.as_deref().and_then(modified),
            ..Baseline::default()
        };
        assert_eq!(autosave.finish(&doc, &baseline, None, false), None);
        self.proc.stop(pid);
        source
    }

    fn start(&self, h: &mut Harness<'_, CadApp>) {
        let places = Places {
            settings: None,
            recent: None,
            autosave: Some(self.place()),
        };
        h.state_mut()
            .use_storage(Storage::open_as(places, Ok(self.proc.start(1, 1))));
        h.run_steps(STEPS);
    }
}

/// 見本の図面（リポジトリの `write_sample` と同じ種類の図形）。
fn drawing() -> Document {
    use cad_core::command::AddEntities;
    use cad_core::geom::{Circle, Line, Point2};
    use cad_core::{Entity, Geometry, LayerId};
    let mut doc = Document::new();
    let shapes = (0..12).map(|i| {
        let x = f64::from(i) * 20.0;
        let geom = if i % 3 == 0 {
            Geometry::Circle(Circle::new(Point2::new(x, 40.0), 12.0))
        } else {
            Geometry::Line(Line::new(Point2::new(x, 0.0), Point2::new(x + 15.0, 80.0)))
        };
        Entity::new(geom, LayerId::ZERO)
    });
    doc.apply(Box::new(AddEntities::many("SAMPLE", shapes.collect())))
        .expect("追加できる");
    doc
}

fn change(path: &Path) {
    std::fs::write(path, "あとで変わった").expect("書ける");
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(earlier))
        .expect("変えられる");
}

/// 1 つだけのとき（いちばん多い）、捨てるか確かめているとき、開いた後。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_autosave_recovery() {
    let pc = Pc::new();
    pc.crash(100, Some("図面/1階 間取り.ymc"));
    let mut h = harness();
    pc.start(&mut h);
    shot(&mut h, "autosave_recovery");
    h.get_by_label("捨てる").click();
    h.run_steps(STEPS);
    shot(&mut h, "autosave_recovery_asking");
    h.get_by_label("捨てない").click();
    h.run_steps(STEPS);
    h.get_by_label("開く").click();
    h.run_steps(STEPS);
    shot(&mut h, "autosave_reopened");
}

/// いくつも残っていて、注意のあるもの・読めないものが混ざっている。いちばん小さいウィンドウでも読める。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_autosave_recovery_many() {
    let pc = Pc::new();
    pc.crash(100, None);
    let changed = pc.crash(200, Some("図面/立面図.dxf")).expect("ある");
    change(&changed);
    let long = "図面/とても長い名前の案件（改修工事その2・東棟・設備更新）/実施設計/平面図";
    let missing = pc.crash(300, Some(&format!("{long}/1階平面図_最終版_修正3.ymc")));
    std::fs::remove_file(missing.expect("ある")).expect("消せる");
    pc.crash(400, Some("図面/詳細.ymc"));
    std::fs::write(pc.place().join("400-7-1.ymc"), "壊れた").expect("書ける");
    let mut h = harness();
    pc.start(&mut h);
    h.state_mut().open_path(&pc.dir.join("図面/平面図.ymc"));
    h.run_steps(STEPS);
    shot(&mut h, "autosave_recovery_many");
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    shot(&mut h, "autosave_recovery_many_small");
}

/// 元のファイルが見つからないものを、捨てるか確かめているとき。文がいちばん長い。
#[test]
#[ignore = "GPU(またはソフトウェア Vulkan)が必要。--ignored で明示実行する"]
fn ui_snapshot_autosave_recovery_discarding_the_last_copy() {
    let pc = Pc::new();
    let source = pc.crash(100, Some("図面/1階 間取り.ymc"));
    std::fs::remove_file(source.expect("ある")).expect("消せる");
    let mut h = harness();
    pc.start(&mut h);
    h.get_by_label("捨てる").click();
    h.run_steps(STEPS);
    shot(&mut h, "autosave_recovery_last_copy");
    h.set_size(egui::vec2(640.0, 480.0));
    h.run_steps(STEPS);
    shot(&mut h, "autosave_recovery_last_copy_small");
}
