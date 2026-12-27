//! コンポーネントパネルの、定義の一覧。
//!
//! DXF を開くと、置いていない部品や、CAD が自動で作った匿名のブロックまで定義になる。作った順に並べると、
//! 図面で使っている部品が下に埋もれるので、置いてあるものを先に、匿名のものは末尾にたたんで出す（Issue #112）。

use std::collections::{BTreeMap, BTreeSet};

use cad_core::component::{referenced_definitions, Definition, DefinitionId, ShapeCounter};
use cad_core::{Document, Geometry};

use super::PanelRequest;
use crate::editing::EditSession;
use crate::tools::component::insert_refusal;
use crate::unseen;

/// 縮めた名前に残す幅 [px]。パネルがとても狭いときも、名前の頭は読めるようにする。
const MIN_NAME_WIDTH: f32 = 40.0;

/// 並べ直した一覧。図面が変わるまで使い回す（配置を数えるには、図形を全部見る）。
#[derive(Debug)]
pub(super) struct DefinitionList {
    /// 数えたときの図面の版。
    revision: u64,
    /// 名前のある定義。
    named: Vec<Row>,
    /// 名前が `*` で始まる、匿名の定義。
    anonymous: Vec<Row>,
}

/// 一覧の 1 行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    id: DefinitionId,
    /// 図面に置いてある数。
    placed: usize,
    /// ほかの定義の中で使っているか。
    is_nested: bool,
    /// 中に図形が無いか（DXF から来る）。置いても見えず、クリックでも選べないので、置かせない。
    is_empty: bool,
}

impl DefinitionList {
    /// `doc` の一覧。`kept` が同じ版のものなら、数え直さない。
    pub(super) fn of<'a>(kept: &'a mut Option<Self>, doc: &Document) -> &'a Self {
        if kept.as_ref().is_some_and(|l| l.revision != doc.revision()) {
            *kept = None;
        }
        kept.get_or_insert_with(|| Self::new(doc))
    }

    fn new(doc: &Document) -> Self {
        let mut placed: BTreeMap<DefinitionId, usize> = BTreeMap::new();
        for (_, entity) in doc.entities().iter() {
            if let Geometry::Instance(inst) = &entity.geom {
                *placed.entry(inst.definition).or_default() += 1;
            }
        }
        let defs = doc.definitions();
        let nested: BTreeSet<DefinitionId> = defs
            .iter()
            .flat_map(|(_, def)| referenced_definitions(def))
            .collect();
        let mut counter = ShapeCounter::new(defs, doc.layers());
        let rows = defs.iter().map(|(id, def)| {
            let row = Row {
                id,
                placed: placed.get(&id).copied().unwrap_or(0),
                is_nested: nested.contains(&id),
                is_empty: def.entities.iter().all(|e| counter.count(e).total == 0),
            };
            (def.name.starts_with('*'), row)
        });
        let (mut anonymous, mut named) = (Vec::new(), Vec::new());
        for (is_anonymous, row) in rows {
            if is_anonymous {
                anonymous.push(row);
            } else {
                named.push(row);
            }
        }
        for rows in [&mut anonymous, &mut named] {
            // 同じ仲間の中は、作った順のまま。
            rows.sort_by_key(|row| (row.placed == 0, !row.is_nested));
        }
        Self {
            revision: doc.revision(),
            named,
            anonymous,
        }
    }

    /// 一覧を描く。**名前を打たずに配置できる**ようにする。
    ///
    /// 編集中のコンポーネントの中に置けないものと、中身の無いものは押せなくし、理由をホバーで出す。
    pub(super) fn show(
        &self,
        ui: &mut egui::Ui,
        doc: &Document,
        editing: Option<&EditSession>,
        request: &mut Option<PanelRequest>,
    ) {
        let show_all = |ui: &mut egui::Ui, rows: &[Row], request: &mut Option<PanelRequest>| {
            for row in rows {
                if let Some(def) = doc.definitions().get(row.id) {
                    row.show(ui, def, doc, editing, request);
                }
            }
        };
        show_all(ui, &self.named, request);
        if !self.anonymous.is_empty() {
            let title = format!("DXF の匿名ブロック（{}）", self.anonymous.len());
            egui::CollapsingHeader::new(title)
                // 数が変わっても、開いたままにする。
                .id_salt("anonymous_definitions")
                .show(ui, |ui| show_all(ui, &self.anonymous, request))
                .header_response
                .on_hover_text("元の CAD が、寸法や塗りなどのために自動で作ったものです");
        }
    }
}

impl Row {
    fn show(
        self,
        ui: &mut egui::Ui,
        def: &Definition,
        doc: &Document,
        editing: Option<&EditSession>,
        request: &mut Option<PanelRequest>,
    ) {
        ui.horizontal(|ui| {
            let refusal = insert_refusal(doc.definitions(), editing, self.id)
                .or_else(|| self.is_empty.then(|| unseen::nothing_inside(&def.name)));
            let place = ui.add_enabled(refusal.is_none(), egui::Button::new("配置"));
            if place.clicked() {
                *request = Some(PanelRequest::Insert(self.id));
            }
            if let Some(reason) = refusal {
                place.on_disabled_hover_text(reason);
            }
            // 長い名前は縮めて、右の数を残す。全文はホバーで出る。
            let details = self.details(def);
            let font = egui::TextStyle::Body.resolve(ui.style());
            let color = ui.visuals().weak_text_color();
            let details = ui.painter().layout_no_wrap(details, font, color);
            let room = ui.available_width() - details.size().x - ui.spacing().item_spacing.x;
            ui.scope(|ui| {
                ui.set_max_width(room.max(MIN_NAME_WIDTH));
                ui.add(egui::Label::new(&def.name).truncate());
            });
            ui.label(details);
        });
    }

    /// 名前の後ろに薄く出す説明。
    fn details(self, def: &Definition) -> String {
        let placed = match self.placed {
            0 if self.is_nested => "ほかの部品の中".to_owned(),
            0 => "未配置".to_owned(),
            n => format!("配置 {n}"),
        };
        let params = match def.params.len() {
            0 => String::new(),
            n => format!(" / パラメータ {n}"),
        };
        let contents = if self.is_empty {
            "中身なし".to_owned()
        } else {
            format!("要素 {}", def.entities.len())
        };
        format!("（{placed} / {contents}{params}）")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_core::command::{AddEntities, DefineComponent};
    use cad_core::component::{Instance, Placement};
    use cad_core::geom::{Line, Point2};
    use cad_core::{Entity, LayerId};

    fn put(id: DefinitionId) -> Entity {
        let inst = Instance::new(id, Placement::at(Point2::ORIGIN));
        Entity::new(Geometry::Instance(inst), LayerId::ZERO)
    }

    fn define(doc: &mut Document, name: &str, contents: Vec<Entity>) -> DefinitionId {
        let define = DefineComponent::new("TEST", name, Point2::ORIGIN, contents);
        doc.apply(Box::new(define)).expect("定義");
        doc.definitions().by_name(name).expect("作った定義")
    }

    fn add(doc: &mut Document, entities: Vec<Entity>) {
        doc.apply(Box::new(AddEntities::many("TEST", entities)))
            .expect("置ける");
    }

    /// 長い名前は縮めて、置いた数と要素の数はパネルの中に残す。
    #[test]
    fn a_long_name_does_not_push_the_counts_out() {
        use egui_kittest::kittest::Queryable as _;

        let mut doc = Document::new();
        let line = Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0));
        let line = Entity::new(Geometry::Line(line), LayerId::ZERO);
        let name = "xref-Bishop-Overland-08-とても長い名前";
        define(&mut doc, name, vec![line.clone()]);
        define(&mut doc, "扉", vec![line]);
        let list = DefinitionList::new(&doc);
        let size = egui::vec2(260.0, 120.0);
        let h = egui_kittest::Harness::builder()
            .with_size(size)
            .build_ui(|ui| list.show(ui, &doc, None, &mut None));
        let long = h.get_by_label(name).rect();
        let counts: Vec<_> = h.get_all_by_label("（未配置 / 要素 1）").collect();
        assert_eq!(counts.len(), 2);
        for count in counts {
            assert!(count.rect().right() <= size.x, "{:?}", count.rect());
        }
        assert!(long.width() < 150.0, "縮める: {long:?}");
    }

    /// 中身の無い部品は、置いても見えないので、「配置」を押せない。理由はホバーで出る。
    #[test]
    fn an_empty_part_cannot_be_placed() {
        use egui_kittest::kittest::{NodeT as _, Queryable as _};

        let mut doc = Document::new();
        define(&mut doc, "空", Vec::new());
        let list = DefinitionList::new(&doc);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(300.0, 120.0))
            .build_ui_state(
                |ui, request| list.show(ui, &doc, None, request),
                None::<PanelRequest>,
            );
        let place = h.get_by_label("配置");
        assert!(place.accesskit_node().is_disabled());
        place.hover();
        // ツールチップは、ポインタが止まってから出る。
        for _ in 0..60 {
            h.step();
        }
        assert!(h
            .query_by_label("「空」は、中に図形が無いので、置いても見えません")
            .is_some());
    }

    /// 置いてあるものが先、次に入れ子で使っているもの、使っていないものの順。匿名のものは別にまとめる。
    #[test]
    fn placed_parts_come_first_and_anonymous_ones_last() {
        let mut doc = Document::new();
        let line = Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0));
        let line = || vec![Entity::new(Geometry::Line(line), LayerId::ZERO)];
        define(&mut doc, "_ArchTick", line());
        let blank = define(&mut doc, "空", Vec::new());
        define(&mut doc, "空の入れ物", vec![put(blank)]);
        let unnamed = define(&mut doc, "*U15", line());
        let handle = define(&mut doc, "取っ手", line());
        let door = define(&mut doc, "扉", vec![put(handle), put(handle)]);
        let desk = define(&mut doc, "机", line());
        add(
            &mut doc,
            vec![put(desk), put(door), put(desk), put(unnamed)],
        );

        let mut kept = None;
        let list = DefinitionList::of(&mut kept, &doc);
        let shown = |rows: &[Row]| -> Vec<String> {
            let row = |row: &Row| {
                let def = doc.definitions().get(row.id).expect("ある");
                format!("{}{}", def.name, row.details(def))
            };
            rows.iter().map(row).collect()
        };
        assert_eq!(
            shown(&list.named),
            [
                "扉（配置 1 / 要素 2）",
                "机（配置 2 / 要素 1）",
                "空（ほかの部品の中 / 中身なし）",
                "取っ手（ほかの部品の中 / 要素 1）",
                "_ArchTick（未配置 / 要素 1）",
                "空の入れ物（未配置 / 中身なし）",
            ]
        );
        assert_eq!(shown(&list.anonymous), ["*U15（配置 1 / 要素 1）"]);

        // 図面が変わるまでは数え直さず、変わったら数え直す。
        let before = std::ptr::from_ref(&list.named[0]);
        let again = DefinitionList::of(&mut kept, &doc);
        assert!(std::ptr::eq(before, &raw const again.named[0]));
        add(&mut doc, vec![put(handle)]);
        let after = DefinitionList::of(&mut kept, &doc);
        assert_eq!(after.named[0].id, handle);
        assert_eq!(after.named[0].placed, 1);
    }
}
