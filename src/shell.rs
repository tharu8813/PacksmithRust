//! Application shell: header, navigation, tabs, library views, welcome screen
//! and dialogs. Editing logic stays in the feature modules; this file only
//! arranges it and owns the shared look and motion.
use crate::{
    catalog::{self, Category},
    core::{self, Project},
    groups, job,
    ui_kit::{self, Action, Card, ACCENT, BORDER, CANVAS, DANGER, FAINT, HOVER, MUTED, PANEL, RAISED, SOFT, TEXT, VIOLET, WARN},
    App, Content, Doc, NewProject, Outcome, PAGE,
};
use anyhow::{bail, Context as _, Result};
use eframe::egui::{self, emath::easing, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::{io::Cursor, path::PathBuf, sync::atomic::Ordering};

fn category_icon(c: Category) -> &'static str {
    match c {
        Category::All => "📚",
        Category::Block => "⬛",
        Category::Item => "⚔",
        Category::Entity => "👤",
        Category::Gui => "🖥",
        Category::Environment => "🌲",
        Category::Model => "🔷",
        Category::Shader => "✨",
        Category::Sound => "🔊",
        Category::Language => "🌐",
        Category::Font => "🔤",
        Category::Animation => "🎞",
        Category::Pack => "📦",
        Category::Other => "📄",
        Category::Modified => "✏",
        Category::Recent => "🕘",
    }
}
fn category_hint(c: Category) -> &'static str {
    match c {
        Category::All => "프로젝트의 모든 바닐라 원본과 수정본을 탐색합니다.",
        Category::Modified => "원본과 다르게 저장된 리소스만 표시합니다.",
        Category::Recent => "이번 세션에서 연 리소스입니다.",
        Category::Pack => "pack.mcmeta 등 팩 단위 설정과 버전 비교 도구입니다.",
        Category::Gui => "HUD · 인벤토리 미리보기와 GUI 배치 도구를 함께 제공합니다.",
        Category::Model => "블록 / 아이템 모델을 3D 작업 공간에서 편집합니다.",
        Category::Shader => "GLSL 셰이더를 구문 강조와 진단으로 편집합니다.",
        Category::Sound => "OGG 사운드를 재생하고 파형을 편집합니다.",
        _ => "리소스 이름이나 ID로 검색하고 바로 편집하세요.",
    }
}
const NAV_GROUPS: [(&str, &[Category]); 3] = [
    ("라이브러리", &[Category::All, Category::Recent, Category::Modified]),
    (
        "리소스 유형",
        &[
            Category::Block,
            Category::Item,
            Category::Entity,
            Category::Gui,
            Category::Environment,
            Category::Model,
            Category::Shader,
            Category::Sound,
            Category::Language,
            Category::Font,
            Category::Animation,
            Category::Other,
        ],
    ),
    ("프로젝트", &[Category::Pack]),
];

fn in_category(app: &App, e: &catalog::Entry, c: Category) -> bool {
    match c {
        Category::All => true,
        Category::Modified => e.modified,
        Category::Recent => app.recent.contains(&e.name),
        Category::Model => e.name.contains("/models/"),
        x => e.category == x,
    }
}

impl App {
    // ─── shared actions ─────────────────────────────────────────────────

    pub(crate) fn start_new_project(&mut self, ctx: &egui::Context) {
        if !self.project_switch_ok() {
            return;
        }
        self.new = NewProject { full: self.new.full, show_snapshots: self.new.show_snapshots, ..Default::default() };
        self.prepared = None;
        self.show_new = true;
        if self.versions.is_empty() {
            self.start_versions(ctx);
        } else {
            self.new.version = self.versions.iter().find(|v| v.kind == "release").map(|v| v.id.clone()).unwrap_or_default();
        }
    }
    fn open_project_dialog(&mut self) {
        if self.project_switch_ok() {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                let r = self.open_project_path(dir);
                self.report(r);
            }
        }
    }
    fn open_recent(&mut self, path: PathBuf) {
        if self.project_switch_ok() {
            let r = self.open_project_path(path);
            self.report(r);
        }
    }
    fn import_zip(&mut self, ctx: &egui::Context, p: &Project) {
        if !self.project_switch_ok() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new().add_filter("Resource Pack", &["zip"]).pick_file() {
            let p = p.clone();
            self.pending = Some(job("ZIP 가져오기", ctx, move |_, _| {
                p.import_zip(&path)?;
                Ok(Outcome::Imported)
            }));
        }
    }
    fn export_zip(&mut self, ctx: &egui::Context, p: &Project) {
        if !self.project_switch_ok() {
            return;
        }
        if let Some(path) = rfd::FileDialog::new().set_file_name("resourcepack.zip").add_filter("Resource Pack", &["zip"]).save_file() {
            let p = p.clone();
            self.pending = Some(job("ZIP 내보내기", ctx, move |_, _| {
                p.export(&path)?;
                Ok(Outcome::Exported)
            }));
        }
    }
    fn refresh_cache(&mut self, ctx: &egui::Context, p: &Project) {
        self.new.version = p.meta.version.clone();
        if self.versions.iter().any(|v| v.id == self.new.version) {
            self.prepare(ctx, true);
        } else {
            self.start_versions(ctx);
            self.status = "목록 갱신 후 다시 캐시 갱신을 누르세요.".into();
        }
    }

    // ─── header ─────────────────────────────────────────────────────────

    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let paths = self.settings.prefs.recent_projects.clone();
        if paths.is_empty() {
            ui.weak("최근 프로젝트 없음");
        }
        let mut open = None;
        let mut remove = None;
        for path in paths {
            ui.horizontal(|ui| {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("프로젝트");
                if ui.button(format!("📁  {name}")).on_hover_text(path.display().to_string()).clicked() {
                    open = Some(path.clone());
                }
                if ui.small_button("✖").on_hover_text("최근 목록에서만 제거").clicked() {
                    remove = Some(path);
                }
            });
        }
        if let Some(path) = remove {
            self.settings.prefs.recent_projects.retain(|p| p != &path);
        }
        ui.separator();
        if ui.button("최근 목록 비우기").clicked() {
            self.settings.prefs.recent_projects.clear();
        }
        if let Some(path) = open {
            self.open_recent(path);
            ui.close_menu();
        }
    }
    fn settings_contents(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(260.0);
        ui_kit::section_label(ui, "보기");
        if ui.checkbox(&mut self.grid, "리소스 카드 보기").changed() {
            self.page = 0;
        }
        if ui.checkbox(&mut self.group_mode, "리소스 그룹 보기").changed() {
            self.page = 0;
            self.selected_group = None;
        }
        ui_kit::section_label(ui, "다운로드");
        ui.checkbox(&mut self.new.full, "외부 에셋 전체 다운로드");
        ui.checkbox(&mut self.new.show_snapshots, "스냅샷 버전 표시");
        ui_kit::section_label(ui, "업데이트");
        ui.checkbox(&mut self.settings.prefs.auto_check_updates, "실행 시 업데이트 자동 확인")
            .on_hover_text("선택한 경우 실행당 한 번 GitHub에 최신 릴리스를 요청합니다. 자동 다운로드/설치는 하지 않습니다.");
        ui.separator();
        if ui.button("보기 및 다운로드 기본값 복원").clicked() {
            let defaults = crate::user_settings::Preferences::default();
            self.grid = defaults.grid;
            self.group_mode = defaults.group_mode;
            self.new.full = defaults.full_assets;
            self.new.show_snapshots = defaults.show_snapshots;
            self.page = 0;
            self.selected_group = None;
        }
        ui.weak("설정은 이 PC에만 저장됩니다. 최근 목록 삭제는 프로젝트를 삭제하지 않습니다.");
    }

    pub(crate) fn header_ui(&mut self, ctx: &egui::Context, blocked: bool) {
        let frame = egui::Frame::new().fill(PANEL).inner_margin(egui::Margin { left: 14, right: 14, top: 8, bottom: 8 });
        let panel = egui::TopBottomPanel::top("header").frame(frame).show(ctx, |ui| {
            let compact = compact_header(ctx.screen_rect().width());
            ui.horizontal(|ui| {
                // Brand
                let (logo, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                ui.painter().rect_filled(logo.expand(2.0), CornerRadius::same(9), ACCENT.gamma_multiply(0.12));
                egui::Image::new((self.brand.id(), logo.size())).paint_at(ui, logo);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("PACKSMITH").size(15.0).strong().color(TEXT).extra_letter_spacing(1.5));
                    ui.label(RichText::new(format!("STUDIO · v{}", crate::APP_VERSION)).size(10.0).color(FAINT).extra_letter_spacing(1.0));
                });
                ui.add_space(10.0);
                if let Some(p) = &self.project {
                    egui::Frame::new().fill(RAISED).corner_radius(CornerRadius::same(255)).stroke(Stroke::new(1.0_f32, BORDER)).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui_kit::pulse_dot(ui, ACCENT, false);
                            let max_name_width = (ctx.screen_rect().width() * 0.10).clamp(80.0, 160.0);
                            project_name_label(ui, &p.meta.name, max_name_width);
                            ui.label(RichText::new(format!("MC {}", p.meta.version)).size(11.5).color(MUTED));
                        });
                    }).response.on_hover_text(p.dir.display().to_string());
                }
                ui.add_space(6.0);
                if !compact {
                    self.header_actions(ui, ctx, blocked);
                }
            });
            if compact {
                ui.add_space(2.0);
                ui.horizontal(|ui| self.header_actions(ui, ctx, blocked));
            }
        });
        if self.pending.is_some() {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::new("busy_bar")));
            ui_kit::busy_bar(ctx, &painter, panel.response.rect);
        }
    }

    fn header_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, blocked: bool) {
        ui.add_enabled_ui(!blocked, |ui| {
            ui.menu_button(RichText::new("☰  파일"), |ui| {
                ui.set_min_width(230.0);
                if ui.button("✚  새 프로젝트…").clicked() {
                    self.start_new_project(ctx);
                    ui.close_menu();
                }
                if ui.button("📂  프로젝트 열기…").clicked() {
                    ui.close_menu();
                    self.open_project_dialog();
                }
                ui.menu_button("🕘  최근 프로젝트", |ui| self.recent_menu(ui));
                if let Some(p) = self.project.clone() {
                    ui.separator();
                    if ui.add_enabled(self.active.is_some(), egui::Button::new("현재 탭 닫기    Ctrl+W")).clicked() {
                        self.apply_document_shortcut(crate::DocumentShortcut::Close);
                        ui.close_menu();
                    }
                    if ui.add_enabled(!self.docs.is_empty(), egui::Button::new("이전 탭    Ctrl+PgUp")).clicked() {
                        self.apply_document_shortcut(crate::DocumentShortcut::Previous);
                        ui.close_menu();
                    }
                    if ui.add_enabled(!self.docs.is_empty(), egui::Button::new("다음 탭    Ctrl+PgDn")).clicked() {
                        self.apply_document_shortcut(crate::DocumentShortcut::Next);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.add_enabled(self.docs.iter().any(Doc::dirty), egui::Button::new("💾  모든 탭 저장")).on_hover_text("Ctrl+Shift+S").clicked() {
                        let r = self.save_all();
                        self.report(r);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("⬇  ZIP 가져오기…").clicked() {
                        ui.close_menu();
                        self.import_zip(ctx, &p);
                    }
                    if ui.button("⬆  ZIP 내보내기…").clicked() {
                        ui.close_menu();
                        self.export_zip(ctx, &p);
                    }
                    ui.separator();
                    if ui.button("⟳  현재 버전 캐시 갱신").on_hover_text("바닐라 원본 리소스를 다시 받아 갱신합니다.").clicked() {
                        self.refresh_cache(ctx, &p);
                        ui.close_menu();
                    }
                }
            });
            ui.menu_button(RichText::new("⚙  설정"), |ui| self.settings_contents(ui));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let available = self.update_panel.available_version().map(|v| v.to_string());
                let label = available.as_ref().map(|v| format!("v{v}")).unwrap_or_else(|| "업데이트".into());
                let response = ui.add(Action::ghost(&label).icon("⬆").small()).on_hover_text("Packsmith Studio 업데이트 확인");
                if available.is_some() {
                    // Keep the update visible without driving an idle repaint loop.
                    let c = response.rect.right_top() + Vec2::new(-5.0, 5.0);
                    ui.painter().circle_filled(c, 6.0, ACCENT.gamma_multiply(0.18));
                    ui.painter().circle_filled(c, 3.0, ACCENT);
                }
                if response.clicked() {
                    self.show_updates = true;
                }
                if ui.add(Action::ghost("진단").icon("🔧").small()).on_hover_text("로컬 진단 / 오류 기록").clicked() {
                    self.show_diagnostics = true;
                }
                if let Some(p) = self.project.clone() {
                    ui.add_space(4.0);
                    if ui.add(Action::secondary("내보내기").icon("⬆").small()).on_hover_text("리소스팩 ZIP 내보내기").clicked() {
                        self.export_zip(ctx, &p);
                    }
                    let dirty = self.docs.iter().filter(|d| d.dirty()).count();
                    let label = if dirty > 0 { format!("모두 저장 ({dirty})") } else { "모두 저장".into() };
                    if ui.add_enabled(dirty > 0, Action::primary(&label).icon("💾").small()).on_hover_text("Ctrl+Shift+S · 편집 탭만 저장 (GUI 작업 공간은 별도 저장)").clicked() {
                        let r = self.save_all();
                        self.report(r);
                    }
                } else {
                    if ui.add(Action::secondary("열기").icon("📂").small()).clicked() {
                        self.open_project_dialog();
                    }
                    if ui.add(Action::primary("새 프로젝트").icon("✚").small()).clicked() {
                        self.start_new_project(ctx);
                    }
                }
            });
        });
    }

    // ─── status bar ─────────────────────────────────────────────────────

    pub(crate) fn status_ui(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(14, 5));
        egui::TopBottomPanel::bottom("status").frame(frame).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(p) = &self.pending {
                    ui.spinner();
                    let width = status_message_width(ui.available_width());
                    bounded_label(ui, &p.label, FontId::proportional(13.5), TEXT, width);
                    if !["ZIP 가져오기", "ZIP 내보내기", "GLSL 컴파일 검사"].contains(&p.label.as_str()) && ui.add(Action::ghost("취소 요청").small()).clicked() {
                        p.cancel.store(true, Ordering::Relaxed);
                    }
                } else {
                    ui_kit::pulse_dot(ui, ACCENT, false);
                    let width = status_message_width(ui.available_width());
                    bounded_label(ui, &self.status, FontId::proportional(13.5), SOFT, width);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("v{}", crate::APP_VERSION)).size(11.0).color(FAINT));
                    ui.label(RichText::new(format!("📄 {} 탭", self.docs.len())).size(11.5).color(MUTED));
                    ui.label(RichText::new(format!("◆ {} 리소스", ui_kit::compact(self.entries.len()))).size(11.5).color(MUTED));
                    let dirty = self.docs.iter().filter(|d| d.dirty()).count();
                    if dirty > 0 {
                        ui_kit::pill(ui, &format!("● 저장 안 됨 {dirty}"), WARN);
                    }
                    if let Some(w) = &self.settings.warning {
                        ui.label(RichText::new("⚠ 설정").color(WARN)).on_hover_text(format!("{w}\nsettings.json 파일을 백업 또는 이름 변경한 뒤 재시작하면 기본 설정으로 다시 저장할 수 있습니다."));
                    }
                });
            });
        });
    }

    // ─── navigation ─────────────────────────────────────────────────────

    pub(crate) fn sidebar_ui(&mut self, ctx: &egui::Context, blocked: bool) {
        let frame = egui::Frame::new().fill(PANEL).inner_margin(egui::Margin { left: 10, right: 10, top: 12, bottom: 10 });
        let width = sidebar_width(ctx.screen_rect().width());
        egui::SidePanel::left("navigation").resizable(false).exact_width(width).frame(frame).show(ctx, |ui| {
            ui.add_enabled_ui(!blocked && self.project.is_some(), |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, false]).max_height((ui.available_height() - 92.0).max(0.0)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (title, cats) in NAV_GROUPS {
                        ui_kit::section_label(ui, title);
                        for &c in cats {
                            let count = self.entries.iter().filter(|e| in_category(self, e, c)).count();
                            let selected = self.active.is_none() && self.category == c;
                            if ui_kit::nav_item(ui, category_icon(c), c.label(), self.project.is_some().then_some(count), selected).clicked() {
                                self.category = c;
                                self.active = None;
                                self.page = 0;
                                self.selected_group = None;
                            }
                        }
                        ui.add_space(6.0);
                    }
                });
            });
            // Project card pinned to the bottom of the sidebar.
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                egui::Frame::new().fill(CANVAS).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.with_layout(Layout::top_down(Align::Min), |ui| match &self.project {
                        Some(p) => {
                            let max_name_width = ui.available_width();
                            project_name_label(ui, &p.meta.name, max_name_width);
                            ui.label(RichText::new(format!("Minecraft {}", p.meta.version)).size(11.5).color(MUTED));
                            let modified = self.entries.iter().filter(|e| e.modified).count();
                            ui.horizontal(|ui| {
                                ui_kit::pill(ui, &format!("수정 {modified}"), ACCENT);
                                ui_kit::pill(ui, &format!("탭 {}", self.docs.len()), VIOLET);
                            });
                        }
                        None => {
                            ui.label(RichText::new("프로젝트 없음").strong().color(SOFT));
                            ui.label(RichText::new("새로 만들거나 기존 폴더를 여세요.").size(11.5).color(MUTED));
                        }
                    });
                });
            });
        });
    }

    // ─── central area ───────────────────────────────────────────────────

    pub(crate) fn central_ui(&mut self, ctx: &egui::Context, editor_enabled: bool) {
        let frame = egui::Frame::new().fill(CANVAS).inner_margin(egui::Margin { left: 20, right: 20, top: 10, bottom: 10 });
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            ui.add_enabled_ui(editor_enabled, |ui| {
                let reveal_id = Id::new("shell_active_tab_reveal");
                let Some(project) = &self.project else {
                    ctx.data_mut(|data| data.remove::<TabSelection>(reveal_id));
                    self.welcome_ui(ui, ctx);
                    return;
                };
                let selection = (project.dir.clone(), self.active.and_then(|i| self.docs.get(i)).map(|doc| doc.name.clone()));
                let reveal = ctx.data_mut(|data| {
                    let previous = data.get_temp::<TabSelection>(reveal_id);
                    let changed = tab_selection_changed(previous.as_ref(), &selection);
                    if changed {
                        data.insert_temp(reveal_id, selection);
                    }
                    changed
                });
                let mut active = self.active;
                let mut close_tab = None;
                egui::ScrollArea::horizontal().id_salt("tabs").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let library = ui_kit::tab(ui, "📚", "라이브러리", false, active.is_none(), false);
                        if let Some(smoke) = &mut self.native_smoke {
                            smoke.capture("library", &library.tab);
                        }
                        if reveal && active.is_none() {
                            library.tab.scroll_to_me(None);
                        }
                        if library.tab.clicked() {
                            active = None;
                        }
                        for (i, d) in self.docs.iter().enumerate() {
                            let file = d.name.rsplit('/').next().unwrap_or(&d.name);
                            let shared = self.docs.iter().filter(|o| o.name.rsplit('/').next() == Some(file)).count() > 1;
                            let folder = d.name.rsplit('/').nth(1).unwrap_or("");
                            let label = if shared { format!("{file} · {folder}") } else { file.to_owned() };
                            let name = label.as_str();
                            let t = ui.push_id(("document_tab", &d.name), |ui| {
                                ui_kit::tab(ui, ui_kit::kind_glyph(catalog::kind(&d.name)), name, d.dirty(), active == Some(i), true)
                            }).inner;
                            let tab = t.tab.on_hover_text(&d.name);
                            if d.name == "assets/smoke/lang/en_us.json" {
                                if let Some(smoke) = &mut self.native_smoke {
                                    smoke.capture("keyboard-document", &tab);
                                }
                            }
                            if reveal && self.active == Some(i) {
                                tab.scroll_to_me(None);
                            }
                            if t.close || tab.middle_clicked() {
                                close_tab = Some(i);
                            } else if tab.clicked() {
                                active = Some(i);
                            }
                        }
                    });
                });
                if self.active != active {
                    ctx.request_repaint();
                }
                self.active = active;
                let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(line, CornerRadius::ZERO, BORDER);
                ui.add_space(6.0);
                if let Some(i) = close_tab {
                    self.request_close(i);
                    ctx.request_repaint();
                }
                let key = match self.active.and_then(|i| self.docs.get(i)) {
                    Some(d) => format!("doc:{}", d.name),
                    None => format!("lib:{:?}:{:?}", self.category, self.selected_group.as_ref().map(|k| (&k.namespace, &k.id))),
                };
                let t = ui_kit::appear(ctx, Id::new(("view", key)), 0.22);
                ui.scope(|ui| {
                    ui.multiply_opacity(easing::cubic_out(t));
                    if let Some(i) = self.active {
                        self.editor_ui(ui, ctx, i);
                    } else {
                        self.catalog_ui(ui, ctx);
                    }
                });
            });
        });
    }

    fn welcome_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // All decorative motion is tied to the finite entrance transition.
        // The last recent-project tile starts at 0.85s and needs 0.45s.
        let t = ui_kit::appear(ctx, Id::new("welcome"), WELCOME_DURATION);
        let time = t * WELCOME_DURATION;
        let area = ui.available_rect_before_wrap();
        // Entrance glows settle to a stable composition.
        {
            let p = ui.painter().with_clip_rect(area);
            for (i, color) in [ACCENT, VIOLET].into_iter().enumerate() {
                let phase = time * 0.25 + i as f32 * 2.4;
                let c = area.center() + Vec2::new(phase.cos() * area.width() * 0.22, phase.sin() * area.height() * 0.12 - area.height() * 0.12);
                for k in 0..6 {
                    let r = 120.0 + k as f32 * 46.0;
                    p.circle_filled(c, r, color.gamma_multiply(0.012 * t));
                }
            }
        }
        let stage = |delay: f32| welcome_stage(t, delay);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((area.height() * 0.10).clamp(20.0, 90.0));
                // Floating logo
                let s0 = easing::back_out(stage(0.0)).max(0.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(112.0), Sense::hover());
                let bob = (time * 1.5).sin() * 4.0 * (1.0 - t);
                let c = rect.center() + Vec2::new(0.0, bob);
                let pulse = 0.5 + 0.5 * (time * 1.2).sin();
                ui.painter().circle_filled(c, 50.0 + 4.0 * pulse, ACCENT.gamma_multiply(0.06 * s0));
                ui.painter().circle_stroke(c, 44.0, Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.25 * s0)));
                let logo = Rect::from_center_size(c, Vec2::splat(72.0 * s0.max(0.01)));
                egui::Image::new((self.brand.id(), logo.size())).tint(Color32::WHITE.gamma_multiply(stage(0.0))).paint_at(ui, logo);
                ui.add_space(14.0);
                ui.scope(|ui| {
                    ui.multiply_opacity(stage(0.15));
                    ui.label(RichText::new("Packsmith Studio").size(38.0).strong().color(TEXT));
                    ui.add_space(2.0);
                    ui.label(RichText::new(format!("Minecraft Java Edition 리소스팩 워크벤치 · v{}", crate::APP_VERSION)).size(14.0).color(MUTED));
                    ui.add_space(4.0);
                    ui.label(RichText::new("버전별 바닐라 리소스를 내려받고, 원본을 보존하면서 편집하세요.").color(FAINT));
                });
                ui.add_space(28.0);
                let gap = 16.0;
                let (row_w, tile_w, stacked) = welcome_tile_layout(ui.available_width());
                let tile = Vec2::new(tile_w, 150.0);
                let mut new_clicked = false;
                let mut open_clicked = false;
                let layout = if stacked { Layout::top_down(Align::Center) } else { Layout::left_to_right(Align::Min) };
                let tiles_height = if stacked { tile.y * 2.0 + gap } else { tile.y };
                ui.allocate_ui_with_layout(Vec2::new(row_w, tiles_height), layout, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(gap);
                    new_clicked = ui_kit::hero_tile(ui, tile, "✚", "새 프로젝트", "Minecraft 버전을 고르고 바닐라 원본을 준비해 새 리소스팩을 만듭니다.", true, stage(0.3)).clicked();
                    open_clicked = ui_kit::hero_tile(ui, tile, "📂", "프로젝트 열기", "기존 Packsmith 프로젝트 폴더를 열어 이어서 작업합니다.", false, stage(0.4)).clicked();
                });
                if new_clicked {
                    self.start_new_project(ctx);
                }
                if open_clicked {
                    self.open_project_dialog();
                }
                let recent = self.settings.prefs.recent_projects.clone();
                if !recent.is_empty() {
                    ui.add_space(26.0);
                    ui.allocate_ui_with_layout(Vec2::new(row_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(row_w);
                        ui.multiply_opacity(stage(0.5));
                        ui_kit::section_label(ui, "최근 프로젝트");
                        let mut open = None;
                        for (i, path) in recent.iter().take(6).enumerate() {
                            if recent_row(ui, path, stage(0.55 + i as f32 * 0.06)).clicked() {
                                open = Some(path.clone());
                            }
                        }
                        if let Some(path) = open {
                            self.open_recent(path);
                        }
                    });
                }
                ui.add_space(26.0);
                ui.scope(|ui| {
                    ui.multiply_opacity(stage(0.7));
                    ui.allocate_ui_with_layout(Vec2::new(row_w, 26.0), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                        for (label, color) in [("3D 모델 작업 공간", ACCENT), ("픽셀 에디터 · LabPBR", ui_kit::PINK), ("GLSL 진단", ui_kit::INFO), ("사운드 파형 편집", VIOLET), ("버전 마이그레이션", WARN)] {
                            ui_kit::pill(ui, label, color);
                        }
                    });
                });
                ui.add_space(20.0);
            });
        });
    }

    // ─── library ────────────────────────────────────────────────────────

    pub(crate) fn catalog_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(category_icon(self.category)).size(22.0).color(ACCENT));
            ui.label(RichText::new(self.category.label()).size(22.0).strong().color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Action::primary("리소스").icon("✚")).on_hover_text("새 텍스처 · 모델 · 셰이더 등 생성").clicked() {
                    self.show_add = true;
                }
            });
        });
        ui.label(RichText::new(category_hint(self.category)).color(MUTED));
        ui.add_space(4.0);
        if self.category == Category::Pack {
            let mut open = None;
            if let Some(p) = &self.project {
                ui.collapsing("마인크래프트 버전 리소스 비교", |ui| {
                    open = self.version_compare.show(ui, p, &self.entries, &self.versions);
                });
            }
            if let Some(n) = open {
                self.open_resource(n, ctx);
            }
        }
        if self.category == Category::Gui {
            let mut open = None;
            if let Some(p) = &self.project {
                ui.collapsing("통합 HUD 미리보기", |ui| {
                    open = self.hud.show(ui, p, &self.entries, &self.docs);
                });
                ui.collapsing("인벤토리 / 컨테이너 미리보기", |ui| {
                    if let Some(n) = self.container.show(ui, p, &self.entries, &self.docs) {
                        open = Some(n);
                    }
                });
                ui.collapsing("GUI 배치 작업 공간", |ui| {
                    if let Some(n) = self.gui_workspace.show(ui, p, &self.entries, &self.docs) {
                        open = Some(n);
                    }
                });
                ui.collapsing("GUI 버전 호환성 검사", |ui| {
                    if let Some(n) = self.gui_compat.show(ui, p, &self.entries) {
                        open = Some(n);
                    }
                });
            }
            if let Some(n) = open {
                self.open_resource(n, ctx);
            }
        }
        // Toolbar
        let mut reset = false;
        egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("🔍  이름 / ID 검색")
                        .desired_width(260.0)
                        .margin(egui::Margin::symmetric(10, 6)),
                );
                if let Some(smoke) = &mut self.native_smoke {
                    smoke.capture("search", &response);
                }
                reset |= response.changed();
                if !self.search.is_empty() && ui.add(Action::ghost("").icon("✖").accessible_name("검색어 지우기").small()).on_hover_text("검색어 지우기").clicked() {
                    self.search.clear();
                    reset = true;
                }
                let kinds = [("ALL".to_owned(), "전체"), ("PNG".to_owned(), "PNG"), ("JSON".to_owned(), "JSON"), ("GLSL".to_owned(), "GLSL"), ("OGG".to_owned(), "OGG"), ("FILE".to_owned(), "기타")];
                reset |= ui_kit::segmented(ui, "kind_filter", &mut self.kind, &kinds);
                let ns: std::collections::BTreeSet<_> = self.entries.iter().map(|e| e.namespace.clone()).collect();
                let ns_label = if self.namespace == "ALL" { "전체 네임스페이스".to_owned() } else { self.namespace.clone() };
                egui::ComboBox::from_id_salt("namespace").selected_text(ns_label).show_ui(ui, |ui| {
                    reset |= ui.selectable_value(&mut self.namespace, "ALL".into(), "전체 네임스페이스").changed();
                    for n in ns {
                        reset |= ui.selectable_value(&mut self.namespace, n.clone(), n).changed();
                    }
                });
                if matches!(self.category, Category::Block | Category::Item) {
                    reset |= ui_kit::segmented(ui, "group_mode", &mut self.group_mode, &[(true, "◈ 블록 / 아이템 단위"), (false, "📄 개별 파일")]);
                }
                ui_kit::segmented(ui, "view_mode", &mut self.grid, &[(true, "▦ 카드"), (false, "☰ 목록")]);
            });
        });
        ui.add_space(6.0);
        if reset {
            self.page = 0;
            self.selected_group = None;
        }
        if self.group_mode && matches!(self.category, Category::Block | Category::Item) {
            self.group_ui(ui, ctx);
            return;
        }
        let q = self.search.to_lowercase();
        let found: Vec<_> = self
            .entries
            .iter()
            .filter(|e| in_category(self, e, self.category))
            .filter(|e| (self.kind == "ALL" || self.kind == e.kind) && (self.namespace == "ALL" || self.namespace == e.namespace) && (q.is_empty() || e.name.to_lowercase().contains(&q) || e.title.to_lowercase().contains(&q)))
            .cloned()
            .collect();
        let max_page = found.len().saturating_sub(1) / PAGE;
        self.page = self.page.min(max_page);
        self.pager(ui, found.len(), "개 리소스", max_page);
        let slice: Vec<_> = found.into_iter().skip(self.page * PAGE).take(PAGE).collect();
        let mut open = None;
        let t = ui_kit::appear(ctx, Id::new(("catalog_page", self.category.label(), self.page, self.grid, &self.kind, &self.namespace)), 1.0);
        let stagger = |i: usize| ((t - i as f32 * 0.012) / 0.25).clamp(0.0, 1.0);
        egui::ScrollArea::vertical().id_salt(("catalog", self.page)).auto_shrink([false, false]).show(ui, |ui| {
            if slice.is_empty() {
                empty_state(ui, "🔍", "일치하는 리소스가 없습니다.", "검색어나 필터를 바꿔 보세요.");
            }
            if self.grid {
                let (cols, size) = grid_layout(ui.available_width(), 172.0, 186.0);
                for (r, row) in slice.chunks(cols).enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for (c, e) in row.iter().enumerate() {
                            let thumb = self.thumb(ctx, e);
                            let response = ui.push_id(&e.name, |ui| {
                                ui_kit::card(ui, size, Card { thumb: thumb.as_ref(), kind: e.kind, title: display_title(e), subtitle: &e.name, modified: e.modified, footer: Some(if e.modified { "● 수정됨" } else { "원본" }), appear: stagger(r * cols + c) })
                            }).inner.on_hover_text(&e.name);
                            if e.name == "assets/smoke/shaders/core/test.fsh" {
                                if let Some(smoke) = &mut self.native_smoke {
                                    smoke.capture("shader-resource", &response);
                                }
                            }
                            if response.clicked() {
                                open = Some(e.name.clone());
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
            } else {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, e) in slice.iter().enumerate() {
                    let thumb = self.thumb(ctx, e);
                    let response = ui.push_id(&e.name, |ui| ui_kit::row(ui, thumb.as_ref(), e.kind, display_title(e), &e.name, e.modified, stagger(i))).inner;
                    if e.name == "assets/smoke/shaders/core/test.fsh" {
                        if let Some(smoke) = &mut self.native_smoke {
                            smoke.capture("shader-resource", &response);
                        }
                    }
                    if response.clicked() {
                        open = Some(e.name.clone());
                    }
                }
            }
        });
        if let Some(n) = open {
            self.open_resource(n, ctx);
        }
    }

    fn pager(&mut self, ui: &mut egui::Ui, count: usize, unit: &str, max_page: usize) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{count}{unit}")).strong().color(SOFT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(self.page < max_page, Action::secondary("").icon("›").accessible_name("다음 페이지").small()).on_hover_text("다음 페이지").clicked() {
                    self.page += 1;
                }
                ui.label(RichText::new(format!("{} / {}", self.page + 1, max_page + 1)).color(MUTED));
                if ui.add_enabled(self.page > 0, Action::secondary("").icon("‹").accessible_name("이전 페이지").small()).on_hover_text("이전 페이지").clicked() {
                    self.page -= 1;
                }
            });
        });
        ui.add_space(4.0);
    }

    fn group_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let category = self.category;
        let mut open = None;
        if let Some(key) = self.selected_group.clone() {
            if let Some(group) = self.groups.iter().find(|g| g.key == key).cloned() {
                if ui.add(Action::ghost("카탈로그로 돌아가기").icon("‹").small()).clicked() {
                    self.selected_group = None;
                    return;
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&group.title).size(20.0).strong().color(TEXT));
                    ui_kit::pill(ui, &format!("{}:{}", group.key.namespace, group.key.id), VIOLET);
                });
                ui.label(RichText::new("같은 리소스 ID의 텍스처, 모델, 정의 파일을 편집합니다.").color(MUTED));
                ui.add_space(6.0);
                let t = ui_kit::appear(ctx, Id::new(("group_detail", &group.key.namespace, &group.key.id)), 0.8);
                egui::ScrollArea::vertical().id_salt("group_detail").auto_shrink([false, false]).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, member) in group.members.iter().enumerate() {
                        let thumb = self.thumb(ctx, &member.entry);
                        let a = ((t - i as f32 * 0.04) / 0.3).clamp(0.0, 1.0);
                        let response = ui.push_id(&member.entry.name, |ui| ui_kit::row(ui, thumb.as_ref(), member.entry.kind, member.role.label(), &member.entry.name, member.entry.modified, a)).inner;
                        if response.on_hover_text("편집").clicked() {
                            open = Some(member.entry.name.clone());
                        }
                    }
                });
                if let Some(name) = open {
                    self.open_resource(name, ctx);
                }
                return;
            }
            self.selected_group = None;
        }
        let q = self.search.to_lowercase();
        let found: Vec<_> = self.groups.iter().filter(|g| g.key.category() == category && (self.namespace == "ALL" || self.namespace == g.key.namespace) && g.matches(&q, &self.kind)).collect();
        let max_page = found.len().saturating_sub(1) / PAGE;
        self.page = self.page.min(max_page);
        let count = found.len();
        let slice: Vec<_> = found.into_iter().skip(self.page * PAGE).take(PAGE).cloned().collect();
        self.pager(ui, count, "개 그룹", max_page);
        let mut selected = None;
        let t = ui_kit::appear(ctx, Id::new(("group_page", self.category.label(), self.page, self.grid, &self.kind, &self.namespace)), 1.0);
        let stagger = |i: usize| ((t - i as f32 * 0.012) / 0.25).clamp(0.0, 1.0);
        egui::ScrollArea::vertical().id_salt(("groups", self.page)).auto_shrink([false, false]).show(ui, |ui| {
            if slice.is_empty() {
                empty_state(ui, "◈", "일치하는 블록 또는 아이템이 없습니다.", "검색어나 필터를 바꿔 보세요.");
            }
            let footer = |g: &groups::Group| format!("{}개 파일 · {}개 수정", g.members.len(), g.members.iter().filter(|m| m.entry.modified).count());
            if self.grid {
                let (cols, size) = grid_layout(ui.available_width(), 180.0, 196.0);
                for (r, row) in slice.chunks(cols).enumerate() {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for (c, group) in row.iter().enumerate() {
                            let thumb = group.members.iter().find(|m| m.role == groups::Role::Texture).and_then(|m| self.thumb(ctx, &m.entry));
                            let sub = format!("{}:{}", group.key.namespace, group.key.id);
                            let foot = footer(group);
                            let modified = group.members.iter().any(|m| m.entry.modified);
                            let response = ui.push_id((&group.key.namespace, &group.key.id), |ui| {
                                ui_kit::card(ui, size, Card { thumb: thumb.as_ref(), kind: "GROUP", title: &group.title, subtitle: &sub, modified, footer: Some(&foot), appear: stagger(r * cols + c) })
                            }).inner;
                            if response.clicked() {
                                selected = Some(group.key.clone());
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
            } else {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, group) in slice.iter().enumerate() {
                    let thumb = group.members.iter().find(|m| m.role == groups::Role::Texture).and_then(|m| self.thumb(ctx, &m.entry));
                    let path = format!("{}:{} · {}", group.key.namespace, group.key.id, footer(group));
                    let modified = group.members.iter().any(|m| m.entry.modified);
                    let response = ui.push_id((&group.key.namespace, &group.key.id), |ui| ui_kit::row(ui, thumb.as_ref(), "GROUP", &group.title, &path, modified, stagger(i))).inner;
                    if response.clicked() {
                        selected = Some(group.key.clone());
                    }
                }
            }
        });
        if let Some(key) = selected {
            self.selected_group = Some(key);
        }
    }

    /// Breadcrumb, title and state badges above an open document.
    pub(crate) fn editor_header(&mut self, ui: &mut egui::Ui, i: usize) {
        let Some(d) = self.docs.get(i) else { return };
        let kind = catalog::kind(&d.name);
        let dirty = d.dirty();
        let modified = self.entries.iter().any(|e| e.name == d.name && e.modified);
        let parts: Vec<&str> = d.name.split('/').collect();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (k, part) in parts.iter().enumerate().take(parts.len().saturating_sub(1)) {
                if k > 0 {
                    ui.label(RichText::new("›").size(11.0).color(FAINT));
                }
                ui.label(RichText::new(*part).size(11.5).color(MUTED));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let accent = ui_kit::kind_color(kind);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(9), accent.gamma_multiply(0.14));
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, ui_kit::kind_glyph(kind), FontId::proportional(14.0), accent);
            ui.add(egui::Label::new(RichText::new(parts.last().copied().unwrap_or(&d.name)).size(20.0).strong().color(TEXT)).wrap()).on_hover_text(&d.name);
            ui_kit::pill(ui, kind, accent);
            if dirty {
                ui_kit::pill(ui, "● 저장 안 됨", WARN);
            } else if modified {
                ui_kit::pill(ui, "수정본", ACCENT);
            } else {
                ui_kit::pill(ui, "원본", MUTED);
            }
        });
        ui.add_space(2.0);
    }

    // ─── dialogs ────────────────────────────────────────────────────────

    pub(crate) fn new_ui(&mut self, ctx: &egui::Context) {
        if !self.show_new {
            return;
        }
        let mut open = true;
        let busy = self.pending.is_some();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        Self::modal(ctx, "new_project", |ui| {
                ui.set_width(540.0);
                if ui_kit::dialog_header(ui, "✚", ACCENT, "새 리소스팩 프로젝트", !busy) {
                    open = false;
                }
                if let Some(p) = &self.pending {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(&p.label).color(SOFT));
                    });
                    ui.add_space(4.0);
                }
                ui.add_enabled_ui(!busy, |ui| {
                    let info_done = self.new.dir.is_some() && !self.new.name.trim().is_empty();
                    step(ui, 1, "기본 정보", info_done, |ui| {
                        ui.label(RichText::new("프로젝트 이름").color(MUTED));
                        ui.add(egui::TextEdit::singleline(&mut self.new.name).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(10, 6)));
                        ui.horizontal(|ui| {
                            if ui.add(Action::secondary("빈 프로젝트 폴더 선택").icon("📁").small()).clicked() {
                                if let Some(p) = rfd::FileDialog::new().pick_folder() {
                                    self.new.dir = Some(p);
                                }
                            }
                            let text = self.new.dir.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "선택되지 않음".into());
                            ui.label(RichText::new(text).color(if self.new.dir.is_some() { SOFT } else { FAINT }));
                        });
                    });
                    step(ui, 2, "Minecraft 버전", !self.new.version.is_empty(), |ui| {
                        ui.horizontal(|ui| {
                            if ui.add(Action::secondary("공식 버전 목록 갱신").icon("⟳").small()).clicked() {
                                self.start_versions(ctx);
                            }
                            ui.checkbox(&mut self.new.show_snapshots, "스냅샷 및 이전 실험 버전 표시");
                        });
                        let old = self.new.version.clone();
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.new.version_filter).hint_text("🔍  버전 검색").desired_width(160.0));
                            egui::ComboBox::from_id_salt("versions").width(220.0).selected_text(if old.is_empty() { "버전 선택" } else { &old }).height(350.0).show_ui(ui, |ui| {
                                for v in self.versions.iter().filter(|v| (self.new.show_snapshots || v.kind == "release") && v.id.contains(&self.new.version_filter)) {
                                    ui.selectable_value(&mut self.new.version, v.id.clone(), format!("{} · {}", v.id, v.kind));
                                }
                            });
                        });
                        if old != self.new.version {
                            self.prepared = None;
                        }
                    });
                    step(ui, 3, "원본 리소스 준비", self.prepared.is_some(), |ui| {
                        ui.checkbox(&mut self.new.full, "외부 리소스도 모두 다운로드 (사운드 등)");
                        ui.weak("선택하지 않으면 필요한 외부 리소스를 열 때 다운로드합니다.");
                        if ui.add_enabled(!self.new.version.is_empty(), Action::secondary("원본 리소스 준비").icon("⬇")).clicked() {
                            self.prepare(ctx, false);
                        }
                    });
                    let mut create = false;
                    step(ui, 4, "프로젝트 생성", false, |ui| {
                        if let Some(v) = &self.prepared {
                            ui_kit::pill(ui, &format!("✔ {} · {}개 리소스", v.version, v.ready.files.len()), ACCENT);
                            if v.ready.format.is_none() {
                                ui.colored_label(WARN, "팩 형식을 자동 판별하지 못했습니다. 직접 지정하세요.");
                            }
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("팩 형식 major / minor").color(MUTED));
                                ui.add(egui::DragValue::new(&mut self.manual_format.0));
                                ui.add(egui::DragValue::new(&mut self.manual_format.1));
                            });
                        } else {
                            ui.label(RichText::new("원본 리소스를 준비하면 생성할 수 있습니다.").color(FAINT));
                        }
                        ui.add_space(4.0);
                        create = ui.add_enabled(self.prepared.is_some() && self.new.dir.is_some() && self.manual_format.0 > 0, Action::primary("프로젝트 생성").icon("✔")).clicked();
                    });
                    if create {
                        if let Some(v) = self.prepared.clone() {
                            let r = Project::create(self.new.dir.clone().unwrap(), self.new.name.clone(), v, self.manual_format).and_then(|p| self.set_project(p));
                            if r.is_ok() {
                                self.show_new = false;
                            }
                            self.report(r);
                        }
                    }
                });
            });
        if !open && !busy {
            self.show_new = false;
        }
    }

    pub(crate) fn add_ui(&mut self, ctx: &egui::Context) {
        if !self.show_add {
            return;
        }
        let mut open = true;
        let mut created = None;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            open = false;
        }
        Self::modal(ctx, "add_resource", |ui| {
                ui.set_width(460.0);
                if ui_kit::dialog_header(ui, "✚", ACCENT, "새 리소스 만들기", true) {
                    open = false;
                }
                let choices = [
                    ("🖼", "블록 텍스처", "textures/block", "png"),
                    ("🖼", "아이템 텍스처", "textures/item", "png"),
                    ("🔷", "블록 모델", "models/block", "json"),
                    ("🔷", "아이템 모델", "models/item", "json"),
                    ("⬛", "블록 상태", "blockstates", "json"),
                    ("⚔", "아이템 정의", "items", "json"),
                    ("✨", "Vertex Shader", "shaders/core", "vsh"),
                    ("✨", "Fragment Shader", "shaders/core", "fsh"),
                    ("✨", "Shader Include", "shaders/include", "glsl"),
                    ("🌐", "언어", "lang", "json"),
                    ("🔤", "폰트", "font", "json"),
                ];
                ui.label(RichText::new("유형").color(MUTED));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for (i, (icon, label, _, _)) in choices.iter().enumerate() {
                        let selected = self.add_type == i;
                        if ui.add(egui::Button::new(RichText::new(format!("{icon} {label}")).color(if selected { ACCENT } else { SOFT })).selected(selected).corner_radius(CornerRadius::same(255))).clicked() {
                            self.add_type = i;
                        }
                    }
                });
                ui.add_space(6.0);
                egui::Grid::new("add_fields").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label(RichText::new("네임스페이스").color(MUTED));
                    ui.add(egui::TextEdit::singleline(&mut self.add_namespace).desired_width(300.0));
                    ui.end_row();
                    ui.label(RichText::new("리소스 ID").color(MUTED));
                    ui.add(egui::TextEdit::singleline(&mut self.add_id).hint_text("확장자 제외 · 예: ruby_block").desired_width(300.0));
                    ui.end_row();
                });
                let (_, _, folder, ext) = choices[self.add_type];
                let name = format!("assets/{}/{}/{}.{}", self.add_namespace, folder, self.add_id, ext);
                egui::Frame::new().fill(CANVAS).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(&name).monospace().color(MUTED));
                });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!self.add_id.is_empty() && !self.add_namespace.is_empty(), Action::primary("생성").icon("✔")).clicked() {
                        let r = (|| -> Result<()> {
                            if !self.add_namespace.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b)) || !self.add_id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_./-".contains(&b)) {
                                bail!("Invalid resource ID");
                            }
                            core::safe_path(&name)?;
                            let p = self.project.as_ref().context("No project")?;
                            if self.entries.iter().any(|e| e.name == name) {
                                bail!("Resource already exists");
                            }
                            let b = match ext {
                                "png" => {
                                    let mut c = Cursor::new(vec![]);
                                    image::DynamicImage::ImageRgba8(image::RgbaImage::new(16, 16)).write_to(&mut c, image::ImageFormat::Png)?;
                                    c.into_inner()
                                }
                                "vsh" => b"#version 150\nin vec3 Position;\nvoid main() {\n    gl_Position = vec4(Position, 1.0);\n}\n".to_vec(),
                                "fsh" => b"#version 150\nout vec4 fragColor;\nvoid main() {\n    fragColor = vec4(1.0);\n}\n".to_vec(),
                                "glsl" => b"// Shared shader functions\n".to_vec(),
                                _ => b"{}\n".to_vec(),
                            };
                            p.save(&name, &b)?;
                            created = Some(name.clone());
                            Ok(())
                        })();
                        self.report(r);
                    }
                    if ui.add(Action::ghost("취소")).clicked() {
                        self.show_add = false;
                    }
                });
            });
        if let Some(n) = created {
            self.show_add = false;
            let r = self.refresh();
            self.report(r);
            self.open_resource(n, ctx);
        } else if !open {
            self.show_add = false;
        }
    }

    fn modal<R>(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::ModalResponse<R> {
        let a = easing::cubic_out(ui_kit::appear(ctx, Id::new(("modal", id)), 0.18));
        egui::Modal::new(Id::new(("modal", id)))
            .backdrop_color(Color32::from_black_alpha((150.0 * a) as u8))
            .frame(ui_kit::modal_frame())
            .show(ctx, |ui| {
                ui.multiply_opacity(a);
                add(ui)
            })
    }

    pub(crate) fn dialogs_ui(&mut self, ctx: &egui::Context) {
        if let Some(i) = self.confirm_close {
            let layered = matches!(self.docs.get(i).map(|d| &d.content), Some(Content::Pixel(p)) if p.has_editable_layers());
            let name = self.docs.get(i).map(|d| d.name.rsplit('/').next().unwrap_or(&d.name).to_owned()).unwrap_or_default();
            let response = Self::modal(ctx, "confirm_close", |ui| {
                ui.set_width(420.0);
                ui_kit::dialog_title(ui, "●", WARN, "저장하지 않은 변경 사항");
                ui.label(RichText::new(format!("‘{name}’ 파일을 저장하시겠습니까?")).color(TEXT));
                if layered {
                    ui.weak("저장하면 합성 PNG와 편집용 레이어가 함께 보존됩니다.");
                }
                ui.add_space(12.0);
                let mut choice = None;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Action::primary("저장 후 닫기").icon("💾")).clicked() {
                        choice = Some(0);
                    }
                    if ui.add(Action::danger("버리고 닫기")).clicked() {
                        choice = Some(1);
                    }
                    let response = ui.add(Action::ghost("취소"));
                    if let Some(smoke) = &mut self.native_smoke {
                        smoke.capture("cancel", &response);
                    }
                    if response.clicked() {
                        choice = Some(2);
                    }
                });
                choice
            });
            match response.inner {
                Some(0) => {
                    let r = self.save(i);
                    if r.is_ok() {
                        self.close(i);
                        self.confirm_close = None;
                    }
                    self.report(r);
                }
                Some(1) => {
                    self.close(i);
                    self.confirm_close = None;
                }
                Some(_) => self.confirm_close = None,
                None if response.should_close() && self.error.is_none() => self.confirm_close = None,
                None => {}
            }
        }
        if let Some(i) = self.confirm_revert {
            let response = Self::modal(ctx, "confirm_revert", |ui| {
                ui.set_width(440.0);
                ui_kit::dialog_title(ui, "⟲", DANGER, "수정본 삭제 확인");
                ui.label(RichText::new("저장된 수정본과 현재 편집 내용을 삭제합니다.").color(TEXT));
                ui.weak("원본 캐시는 변경하지 않습니다. PNG 버전별 레이어 백업은 프로젝트 폴더에 남습니다.");
                ui.add_space(12.0);
                let mut choice = None;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(Action::danger("삭제 / 복원").icon("⟲")).clicked() {
                        choice = Some(true);
                    }
                    if ui.add(Action::ghost("취소")).clicked() {
                        choice = Some(false);
                    }
                });
                choice
            });
            match response.inner {
                Some(true) => {
                    if let Some(p) = self.project.as_ref() {
                        let n = self.docs[i].name.clone();
                        let r = p.revert(&n);
                        if r.is_ok() {
                            self.close(i);
                            let r = self.refresh();
                            self.report(r);
                        } else {
                            self.report(r);
                        }
                    }
                    self.confirm_revert = None;
                }
                Some(false) => self.confirm_revert = None,
                None if response.should_close() && self.error.is_none() => self.confirm_revert = None,
                None => {}
            }
        }
        self.import_recovery_ui(ctx);
        if let Some(e) = self.error.clone() {
            let response = Self::modal(ctx, "error", |ui| {
                ui.set_max_width(520.0);
                ui_kit::dialog_title(ui, "!", DANGER, "오류 / 안내");
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(e).color(SOFT)).wrap());
                });
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.add(Action::primary("확인")).clicked()).inner
            });
            if response.inner || response.should_close() {
                self.error = None;
            }
        }
    }

    pub(crate) fn import_recovery_ui(&mut self, ctx: &egui::Context) {
        let Some((dir, state)) = self.import_recovery.clone() else { return };
        let mut restore = false;
        let mut cancel = false;
        Self::modal(ctx, "import_recovery", |ui| {
            ui.set_width(520.0);
            ui_kit::dialog_title(ui, "⟲", WARN, "ZIP 가져오기 복구");
            ui.label(RichText::new("이전에 중단된 ZIP 가져오기 작업의 백업이 발견되었습니다.").color(TEXT));
            egui::Frame::new().fill(CANVAS).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(dir.display().to_string()).monospace().color(MUTED));
            });
            ui.add_space(4.0);
            match state {
                core::ImportRecovery::MissingPack => {
                    ui.label("현재 pack 폴더가 없으며, 백업의 경로와 메타데이터 검사를 통과했습니다.");
                    ui.weak("복원하면 .packsmith-import-backup 폴더를 pack으로 이동합니다. 다른 프로그램에서 이 프로젝트를 사용하지 않는지 확인하고, 필요하면 별도 복사본을 만드세요.");
                }
                core::ImportRecovery::BothPresent => {
                    ui.label("pack과 백업이 모두 존재합니다. 어느 쪽도 덮어쓰거나 삭제하지 않습니다.");
                    ui.weak("Packsmith를 닫고 두 폴더를 별도 위치에 복사한 후 내용을 비교하세요. 선택한 pack이 정상인지 확인한 뒤 백업 폴더를 안전한 위치로 이동하고 다시 여세요.");
                }
            }
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if matches!(state, core::ImportRecovery::MissingPack) {
                    let response = ui.add(Action::primary("백업을 pack으로 복원 후 열기").icon("⟲"));
                    if let Some(smoke) = &mut self.native_smoke {
                        smoke.capture("import-recovery-restore", &response);
                    }
                    if response.clicked() {
                        restore = true;
                    }
                }
                let response = ui.add(Action::ghost("취소 / 닫기"));
                if let Some(smoke) = &mut self.native_smoke {
                    smoke.capture("import-recovery-cancel", &response);
                }
                if response.clicked() {
                    cancel = true;
                }
            });
        });
        if cancel {
            self.import_recovery = None;
        }
        if restore {
            self.import_recovery = None;
            if self.project_switch_ok() {
                let result = core::restore_import_backup(&dir).and_then(|()| Project::open(dir, &self.cache)).and_then(|p| self.set_project(p));
                self.report(result);
            }
        }
    }
}

// Use a document path, not its mutable tab index, for reveal decisions.
type TabSelection = (PathBuf, Option<String>);

fn tab_selection_changed(previous: Option<&TabSelection>, current: &TabSelection) -> bool {
    previous != Some(current)
}

fn compact_header(width: f32) -> bool {
    width < 1100.0
}

fn sidebar_width(width: f32) -> f32 {
    if width < 1100.0 { 200.0 } else { 224.0 }
}

fn status_message_width(width: f32) -> f32 {
    (width * 0.43).clamp(8.0, 680.0)
}

const WELCOME_DURATION: f32 = 1.35;

fn welcome_stage(progress: f32, delay: f32) -> f32 {
    ((progress.clamp(0.0, 1.0) * WELCOME_DURATION - delay) / 0.45).clamp(0.0, 1.0)
}

fn welcome_tile_layout(width: f32) -> (f32, f32, bool) {
    let row = width.clamp(0.0, 616.0);
    let stacked = row < 496.0;
    let tile = if stacked { row.min(300.0) } else { (row - 16.0) / 2.0 };
    (row, tile, stacked)
}

fn project_name_label(ui: &mut egui::Ui, name: &str, width: f32) {
    bounded_label(ui, name, FontId::proportional(13.5), TEXT, width);
}

fn bounded_label(ui: &mut egui::Ui, text: &str, font: FontId, color: Color32, width: f32) {
    let galley = ui_kit::single_line(ui, text, font, color, width);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, color);
    response.on_hover_text(text);
}

#[cfg(test)]
mod shell_navigation_tests {
    use super::*;

    #[test]
    fn compact_layout_uses_logical_width_not_physical_resolution() {
        assert!(compact_header(932.0));
        assert!(compact_header(1099.0));
        assert!(!compact_header(1100.0));
        assert_eq!(sidebar_width(960.0), 200.0);
        assert_eq!(sidebar_width(1280.0), 224.0);
        assert!(status_message_width(900.0) < 400.0);
        assert_eq!(status_message_width(4000.0), 680.0);
    }

    #[test]
    fn welcome_entrance_finishes_all_staggered_elements() {
        assert_eq!(welcome_stage(0.0, 0.0), 0.0);
        assert_eq!(welcome_stage(0.25, 0.7), 0.0);
        assert!(welcome_stage(0.5, 0.3) > 0.0);
        for i in 0..6 {
            assert_eq!(welcome_stage(1.0, 0.55 + i as f32 * 0.06), 1.0);
        }
        assert_eq!(welcome_stage(1.0, 0.7), 1.0);
        assert_eq!(welcome_stage(2.0, 0.85), 1.0);
    }

    #[test]
    fn welcome_tiles_fit_the_available_width() {
        for width in [160.0, 320.0, 495.0, 496.0, 560.0, 616.0, 900.0] {
            let (row, tile, stacked) = welcome_tile_layout(width);
            assert!(row <= width);
            assert!(tile > 0.0);
            assert!(if stacked { tile <= row } else { tile * 2.0 + 16.0 <= row });
            assert_eq!(stacked, width < 496.0);
        }
    }

    #[test]
    fn tab_reveal_follows_document_identity_not_repeated_frames() {
        let library = (PathBuf::from("project-a"), None);
        let first = (PathBuf::from("project-a"), Some("assets/a/model.json".into()));
        let second = (PathBuf::from("project-a"), Some("assets/b/model.json".into()));
        let other_project = (PathBuf::from("project-b"), first.1.clone());
        assert!(tab_selection_changed(None, &library));
        assert!(tab_selection_changed(Some(&library), &first));
        assert!(!tab_selection_changed(Some(&first), &first));
        assert!(tab_selection_changed(Some(&first), &second));
        assert!(tab_selection_changed(Some(&second), &library));
        assert!(tab_selection_changed(Some(&first), &other_project));
    }
}

fn grid_layout(width: f32, min_w: f32, height: f32) -> (usize, Vec2) {
    let gap = 12.0;
    let cols = (((width + gap) / (min_w + gap)) as usize).clamp(1, 10);
    let w = ((width - gap * (cols as f32 - 1.0)) / cols as f32 - 0.5).floor().max(min_w.min(width));
    (cols, Vec2::new(w, height))
}

fn step(ui: &mut egui::Ui, n: usize, title: &str, done: bool, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
        let d = ui_kit::ease(ui, Id::new(("step_done", n)), done);
        ui.painter().circle_filled(rect.center(), 11.0, RAISED.lerp_to_gamma(ACCENT, d));
        ui.painter().circle_stroke(rect.center(), 11.0, Stroke::new(1.0_f32, BORDER.lerp_to_gamma(ACCENT, d)));
        let glyph = if done { "✔".to_owned() } else { n.to_string() };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(11.5), MUTED.lerp_to_gamma(CANVAS, d));
        ui.label(RichText::new(title).strong().color(TEXT));
    });
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        let (line, _) = ui.allocate_exact_size(Vec2::new(1.0, 0.0), Sense::hover());
        ui.add_space(15.0);
        let r = ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
        let h = r.response.rect.height();
        ui.painter().rect_filled(Rect::from_min_size(line.min, Vec2::new(1.0, h)), CornerRadius::ZERO, BORDER);
    });
}

fn empty_state(ui: &mut egui::Ui, icon: &str, title: &str, hint: &str) {
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
        let c = rect.center();
        ui.painter().circle_filled(c, 30.0, HOVER);
        ui.painter().text(c, Align2::CENTER_CENTER, icon, FontId::proportional(24.0), MUTED);
        ui.add_space(6.0);
        ui.label(RichText::new(title).size(15.0).strong().color(SOFT));
        ui.label(RichText::new(hint).color(FAINT));
    });
}

fn recent_row(ui: &mut egui::Ui, path: &std::path::Path, appear: f32) -> egui::Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 46.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let h = ui_kit::ease(ui, response.id.with("h"), response.hovered());
        let a = easing::cubic_out(appear);
        let body = rect.translate(Vec2::new(12.0 * (1.0 - a), 0.0)).shrink2(Vec2::new(0.0, 2.0));
        let mut p = ui.painter().clone();
        p.multiply_opacity(a);
        p.rect(body, CornerRadius::same(10), ui_kit::SURFACE.lerp_to_gamma(RAISED, h), Stroke::new(1.0_f32, BORDER.lerp_to_gamma(ACCENT.gamma_multiply(0.6), h)), egui::StrokeKind::Inside);
        let icon = Rect::from_center_size(Pos2::new(body.left() + 24.0, body.center().y), Vec2::splat(28.0));
        p.rect_filled(icon, CornerRadius::same(8), ACCENT.gamma_multiply(0.12));
        p.text(icon.center(), Align2::CENTER_CENTER, "📁", FontId::proportional(14.0), ACCENT);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("프로젝트");
        let g = ui_kit::single_line(ui, name, FontId::proportional(13.5), TEXT, width * 0.35);
        let name_w = g.size().x;
        p.galley(Pos2::new(icon.right() + 12.0, body.center().y - g.size().y / 2.0), g, TEXT);
        let path_x = icon.right() + 26.0 + name_w;
        let shown = path.display().to_string();
        let shown = shown.strip_prefix(r"\\?\").unwrap_or(&shown);
        let pg = ui_kit::single_line(ui, shown, FontId::proportional(11.5), FAINT, (body.right() - 70.0 - path_x).max(10.0));
        p.galley(Pos2::new(path_x, body.center().y - pg.size().y / 2.0), pg, FAINT);
        p.text(Pos2::new(body.right() - 22.0 + 4.0 * h, body.center().y), Align2::CENTER_CENTER, "→", FontId::proportional(15.0), MUTED.lerp_to_gamma(ACCENT, h));
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), path.display().to_string()));
    ui_kit::paint_focus(ui, &response, 10);
    response.on_hover_text(path.display().to_string()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Entry title, falling back to the file name for resources without one.
fn display_title(e: &catalog::Entry) -> &str {
    if e.title.trim().is_empty() {
        e.name.rsplit('/').next().unwrap_or(&e.name)
    } else {
        &e.title
    }
}
