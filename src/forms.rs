//! Generic JSON property editor shown as an expandable property tree.
use crate::ui_kit::{self, Action, ACCENT, FAINT, HOVER, MUTED, TEXT};
use eframe::egui::{self, Align, CornerRadius, Layout, RichText, Ui, Vec2};
use serde_json::{json, Number, Value};

const TYPES: [&str; 7] = ["text", "integer", "decimal", "bool", "object", "array", "null"];
fn ty(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(n) => {
            if n.is_f64() {
                "decimal"
            } else {
                "integer"
            }
        }
        Value::String(_) => "text",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
fn type_label(t: &str) -> &'static str {
    match t {
        "text" => "문자열",
        "integer" => "정수",
        "decimal" => "소수",
        "bool" => "참/거짓",
        "object" => "객체",
        "array" => "배열",
        _ => "null",
    }
}
fn type_color(t: &str) -> egui::Color32 {
    match t {
        "text" => ui_kit::PINK,
        "integer" | "decimal" => ui_kit::INFO,
        "bool" => ACCENT,
        "object" => ui_kit::WARN,
        "array" => ui_kit::VIOLET,
        _ => MUTED,
    }
}
fn default_for(t: &str) -> Value {
    match t {
        "null" => Value::Null,
        "bool" => json!(false),
        "integer" => json!(0),
        "decimal" => json!(0.0),
        "array" => json!([]),
        "object" => json!({}),
        _ => json!(""),
    }
}
fn label(k: &str) -> &str {
    match k {
        "parent" => "부모 모델 (parent)",
        "textures" => "텍스처 (textures)",
        "elements" => "모델 요소 (elements)",
        "from" => "시작 좌표 (from)",
        "to" => "끝 좌표 (to)",
        "rotation" => "회전 (rotation)",
        "faces" => "면 (faces)",
        "shade" => "음영 (shade)",
        "animation" => "애니메이션 (animation)",
        "frametime" => "프레임 시간 (frametime)",
        "frames" => "프레임 (frames)",
        "description" => "설명 (description)",
        "pack_format" => "팩 형식 (pack_format)",
        "variants" => "변형 (variants)",
        "multipart" => "다중 조건 (multipart)",
        "sounds" => "사운드 (sounds)",
        _ => k,
    }
}

/// Type chip that opens a menu for switching the value type.
fn type_menu(ui: &mut Ui, v: &mut Value) {
    let t = ty(v);
    let color = type_color(t);
    ui.menu_button(RichText::new(type_label(t)).size(11.0).color(color), |ui| {
        ui.set_min_width(120.0);
        for x in TYPES {
            if ui.selectable_label(t == x, RichText::new(type_label(x)).color(type_color(x))).clicked() {
                if x != t {
                    *v = default_for(x);
                }
                ui.close_menu();
            }
        }
    })
    .response
    .on_hover_text("값 유형 변경 · 변경하면 기본값으로 초기화됩니다");
}

/// Inline editor for scalar values.
fn scalar(ui: &mut Ui, v: &mut Value, refs: &[String]) {
    match v {
        Value::Null => {
            ui.label(RichText::new("null").italics().color(FAINT));
        }
        Value::Bool(b) => {
            ui_kit::switch(ui, b);
            ui.label(RichText::new(if *b { "true" } else { "false" }).color(if *b { ACCENT } else { MUTED }));
        }
        Value::String(s) => {
            let suggest = s.contains(':') || s.starts_with('#');
            let width = (ui.available_width() - if suggest { 34.0 } else { 0.0 }).max(80.0);
            ui.add(egui::TextEdit::multiline(s).desired_rows(1).desired_width(width).margin(egui::Margin::symmetric(8, 4)));
            if suggest {
                let candidates: Vec<_> = refs.iter().filter(|x| x.starts_with(s.as_str()) && x.as_str() != s.as_str()).take(12).cloned().collect();
                if !candidates.is_empty() {
                    ui.menu_button(RichText::new("🔍").color(ACCENT), |ui| {
                        ui.label(RichText::new("리소스 참조 후보").size(11.0).color(MUTED));
                        for r in candidates {
                            if ui.selectable_label(false, &r).clicked() {
                                *s = r;
                                ui.close_menu();
                            }
                        }
                    })
                    .response
                    .on_hover_text("리소스 참조 후보");
                }
            }
        }
        Value::Number(n) => {
            if n.is_f64() {
                let mut x = n.as_f64().unwrap_or(0.0);
                if ui.add(egui::DragValue::new(&mut x).speed(0.1)).changed() {
                    if let Some(x) = Number::from_f64(x) {
                        *n = x;
                    }
                }
            } else if let Some(mut x) = n.as_i64() {
                if ui.add(egui::DragValue::new(&mut x)).changed() {
                    *n = Number::from(x);
                }
            } else if let Some(mut x) = n.as_u64() {
                if ui.add(egui::DragValue::new(&mut x)).changed() {
                    *n = Number::from(x);
                }
            }
        }
        Value::Array(_) | Value::Object(_) => {}
    }
}

#[derive(Clone)]
enum RowAction {
    Up,
    Down,
    Remove,
    Rename(String),
}

/// Hover-highlighted row background painted behind `add`.
fn hover_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let bg = ui.painter().add(egui::Shape::Noop);
    let r = ui.horizontal(add);
    let rect = r.response.rect.expand2(Vec2::new(4.0, 2.0));
    let id = r.response.id.with("row_hover");
    let h = ui_kit::ease(ui, id, ui.rect_contains_pointer(rect));
    if h > 0.01 {
        ui.painter().set(bg, egui::Shape::rect_filled(rect, CornerRadius::same(6), HOVER.gamma_multiply(0.45 * h)));
    }
    r.inner
}

fn key_label(ui: &mut Ui, text: &str, raw: Option<&str>) {
    ui.allocate_ui_with_layout(Vec2::new(176.0, 22.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(176.0);
        let r = ui.add(egui::Label::new(RichText::new(text).color(TEXT).strong()).truncate());
        if let Some(raw) = raw.filter(|raw| *raw != text) {
            r.on_hover_text(raw);
        }
    });
}

/// ⋯ menu for an object property: rename and delete.
fn property_menu(ui: &mut Ui, key: &str, taken: &dyn Fn(&str) -> bool) -> Option<RowAction> {
    let mut action = None;
    ui.menu_button(RichText::new("…").color(MUTED), |ui| {
        ui.set_min_width(220.0);
        ui.label(RichText::new("속성 이름 변경").size(11.0).color(MUTED));
        let id = ui.id().with("rename");
        let mut text = ui.ctx().data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| key.to_owned());
        let edit = ui.text_edit_singleline(&mut text);
        ui.ctx().data_mut(|d| d.insert_temp(id, text.clone()));
        let valid = !text.is_empty() && text != key && !taken(&text);
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.add_enabled(valid, Action::secondary("이름 적용").small()).clicked() || (valid && enter) {
            action = Some(RowAction::Rename(text));
            ui.close_menu();
        }
        ui.separator();
        if ui.add(Action::danger("속성 삭제").icon("✖").small()).clicked() {
            action = Some(RowAction::Remove);
            ui.close_menu();
        }
    })
    .response
    .on_hover_text("이름 변경 / 삭제");
    action
}

fn item_buttons(ui: &mut Ui, i: usize, len: usize) -> Option<RowAction> {
    let mut action = None;
    if ui.add(Action::ghost("").icon("✖").small()).on_hover_text("항목 삭제").clicked() {
        action = Some(RowAction::Remove);
    }
    if ui.add_enabled(i + 1 < len, Action::ghost("").icon("⬇").small()).on_hover_text("아래로").clicked() {
        action = Some(RowAction::Down);
    }
    if ui.add_enabled(i > 0, Action::ghost("").icon("⬆").small()).on_hover_text("위로").clicked() {
        action = Some(RowAction::Up);
    }
    action
}

fn count_text(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("{}개 항목", a.len()),
        Value::Object(o) => format!("{}개 속성", o.len()),
        _ => String::new(),
    }
}

/// One tree node: header row (key, value or count, controls) and, for
/// containers, an animated collapsible body.
fn node(ui: &mut Ui, title: &str, raw: Option<&str>, v: &mut Value, refs: &[String], depth: usize, controls: &mut dyn FnMut(&mut Ui) -> Option<RowAction>) -> Option<RowAction> {
    let mut action = None;
    if v.is_array() || v.is_object() {
        let id = ui.make_persistent_id("node");
        let state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, depth == 0);
        let header = state.show_header(ui, |ui| {
            hover_row(ui, |ui| {
                key_label(ui, title, raw);
                ui_kit::pill(ui, &count_text(v), type_color(ty(v)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    action = controls(ui);
                    type_menu(ui, v);
                });
            })
        });
        header.body(|ui| edit(ui, v, refs, depth + 1));
    } else {
        hover_row(ui, |ui| {
            ui.add_space(18.0);
            key_label(ui, title, raw);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                action = controls(ui);
                type_menu(ui, v);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| scalar(ui, v, refs));
            });
        });
    }
    action
}

pub fn edit(ui: &mut Ui, v: &mut Value, refs: &[String], depth: usize) {
    if depth > 64 {
        ui.label(RichText::new("중첩 제한 (64)").color(ui_kit::WARN));
        return;
    }
    if depth == 0 {
        ui.horizontal(|ui| {
            ui.label(RichText::new("루트").size(11.0).color(MUTED));
            type_menu(ui, v);
            if !count_text(v).is_empty() {
                ui.label(RichText::new(count_text(v)).size(11.0).color(FAINT));
            }
        });
    }
    ui.spacing_mut().item_spacing.y = 3.0;
    match v {
        Value::Array(a) => {
            let len = a.len();
            let mut action = None;
            for (i, item) in a.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    if let Some(x) = node(ui, &format!("#{}", i + 1), None, item, refs, depth, &mut |ui| item_buttons(ui, i, len)) {
                        action = Some((i, x));
                    }
                });
            }
            if let Some((i, op)) = action {
                match op {
                    RowAction::Up if i > 0 => a.swap(i, i - 1),
                    RowAction::Down if i + 1 < a.len() => a.swap(i, i + 1),
                    RowAction::Remove => {
                        a.remove(i);
                    }
                    _ => {}
                }
            }
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                if ui.add(Action::ghost("항목 추가").icon("✚").small()).clicked() {
                    a.push(a.last().map(|x| default_for(ty(x))).unwrap_or(Value::Null));
                }
            });
        }
        Value::Object(o) => {
            let keys: Vec<_> = o.keys().cloned().collect();
            let names: Vec<String> = keys.clone();
            let taken = |k: &str| names.iter().any(|n| n == k);
            let mut pending = None;
            for k in keys {
                ui.push_id(&k, |ui| {
                    if let Some(x) = o.get_mut(&k) {
                        if let Some(act) = node(ui, label(&k), Some(&k), x, refs, depth, &mut |ui| property_menu(ui, &k, &taken)) {
                            pending = Some((k.clone(), act));
                        }
                    }
                });
            }
            match pending {
                Some((k, RowAction::Remove)) => {
                    o.remove(&k);
                }
                Some((old, RowAction::Rename(new))) => {
                    if !o.contains_key(&new) {
                        if let Some(v) = o.remove(&old) {
                            o.insert(new, v);
                        }
                    }
                }
                _ => {}
            }
            let id = ui.id().with("new_key");
            let mut k = ui.ctx().data_mut(|d| d.get_temp::<String>(id)).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                let r = ui.add(egui::TextEdit::singleline(&mut k).hint_text("새 속성 이름").desired_width(176.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let valid = !k.is_empty() && !o.contains_key(&k);
                if (ui.add_enabled(valid, Action::ghost("속성 추가").icon("✚").small()).clicked() || (enter && valid)) && valid {
                    o.insert(k.clone(), Value::Null);
                    k.clear();
                }
            });
            ui.ctx().data_mut(|d| d.insert_temp(id, k));
        }
        _ => {
            ui.horizontal(|ui| scalar(ui, v, refs));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rendering_without_input_leaves_value_unchanged() {
        let ctx = egui::Context::default();
        let original = json!({"parent":"minecraft:block/cube","textures":{"all":"#side"},"elements":[{"from":[0,0,0],"to":[16,16,16],"shade":false}],"n":1.5,"z":null});
        let mut value = original.clone();
        for _ in 0..3 {
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| edit(ui, &mut value, &["minecraft:block/stone".into()], 0));
            });
        }
        assert_eq!(value, original);
    }
    #[test]
    fn deep_nesting_is_bounded() {
        let ctx = egui::Context::default();
        let mut value = json!(1);
        for _ in 0..80 {
            value = json!([value]);
        }
        let before = value.clone();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| edit(ui, &mut value, &[], 0));
        });
        assert_eq!(value, before);
    }
}
