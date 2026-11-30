//! Shared visual language for the studio shell: palette, global style and
//! small animated widgets. Animations only affect painting; interaction
//! rectangles stay fixed so pointer hit-testing (and native smoke input)
//! always targets a stable position.
use eframe::egui::{
    self, emath::easing, epaint::Shadow, text::LayoutJob, Align2, Color32, CornerRadius, FontFamily, FontId, Id,
    Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextStyle, TextureHandle, Ui, Vec2, Widget, WidgetInfo,
    WidgetType,
};
use std::{sync::Arc, time::{Duration, Instant}};

pub const CANVAS: Color32 = Color32::from_rgb(11, 14, 20);
pub const PANEL: Color32 = Color32::from_rgb(16, 20, 28);
pub const SURFACE: Color32 = Color32::from_rgb(22, 28, 38);
pub const RAISED: Color32 = Color32::from_rgb(30, 37, 50);
pub const HOVER: Color32 = Color32::from_rgb(38, 47, 63);
pub const BORDER: Color32 = Color32::from_rgb(40, 49, 65);
pub const TEXT: Color32 = Color32::from_rgb(228, 234, 242);
pub const SOFT: Color32 = Color32::from_rgb(196, 205, 218);
pub const MUTED: Color32 = Color32::from_rgb(132, 146, 166);
pub const FAINT: Color32 = Color32::from_rgb(84, 97, 116);
pub const ACCENT: Color32 = Color32::from_rgb(92, 228, 182);
pub const ACCENT_DEEP: Color32 = Color32::from_rgb(24, 74, 62);
pub const VIOLET: Color32 = Color32::from_rgb(158, 140, 255);
pub const INFO: Color32 = Color32::from_rgb(108, 172, 255);
pub const WARN: Color32 = Color32::from_rgb(246, 192, 96);
pub const DANGER: Color32 = Color32::from_rgb(244, 110, 110);
pub const PINK: Color32 = Color32::from_rgb(240, 132, 196);

const SPEED: f32 = 0.18;

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = SURFACE;
    v.extreme_bg_color = CANVAS;
    v.faint_bg_color = Color32::from_rgb(19, 24, 33);
    v.code_bg_color = CANVAS;
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARN;
    v.error_fg_color = DANGER;
    v.selection.bg_fill = Color32::from_rgb(26, 90, 74);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_shadow = Shadow { offset: [0, 14], blur: 40, spread: 0, color: Color32::from_black_alpha(160) };
    v.popup_shadow = Shadow { offset: [0, 8], blur: 22, spread: 0, color: Color32::from_black_alpha(130) };
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    v.collapsing_header_frame = true;
    v.slider_trailing_fill = true;
    v.indent_has_left_vline = true;
    let r = CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, SOFT);
    w.noninteractive.corner_radius = r;
    w.inactive.bg_fill = RAISED;
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(45, 55, 72));
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = HOVER;
    w.hovered.weak_bg_fill = HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.55));
    w.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.5;
    w.active.bg_fill = Color32::from_rgb(30, 82, 69);
    w.active.weak_bg_fill = Color32::from_rgb(30, 82, 69);
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    w.active.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
    w.active.corner_radius = r;
    w.open.bg_fill = RAISED;
    w.open.weak_bg_fill = RAISED;
    w.open.bg_stroke = Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.4));
    w.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.open.corner_radius = r;
    style.visuals = v;
    style.text_styles = [
        (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 7.0);
    style.spacing.button_padding = Vec2::new(11.0, 5.0);
    style.spacing.interact_size.y = 24.0;
    style.spacing.window_margin = egui::Margin::same(16);
    style.spacing.menu_margin = egui::Margin::same(8);
    style.spacing.indent = 16.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    style.animation_time = SPEED;
    ctx.set_style(style);
    install_fonts(ctx);
}

fn install_fonts(ctx: &egui::Context) {
    let paths = [
        r"C:\Windows\Fonts\malgun.ttf",
        "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    for p in paths {
        if let Ok(bytes) = std::fs::read(p) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert("korean".into(), egui::FontData::from_owned(bytes).into());
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push("korean".into());
            }
            ctx.set_fonts(fonts);
            break;
        }
    }
}

/// Draw a high-contrast focus indicator inside the stable interaction rect.
pub(crate) fn paint_focus(ui: &Ui, response: &Response, radius: u8) {
    if response.enabled() && response.has_focus() && ui.is_rect_visible(response.rect) {
        let rect = response.rect.shrink(1.5);
        if rect.width() > 4.0 && rect.height() > 4.0 {
            let painter = ui.painter();
            painter.rect_stroke(rect, CornerRadius::same(radius), Stroke::new(4.0, CANVAS), StrokeKind::Inside);
            painter.rect_stroke(rect, CornerRadius::same(radius), Stroke::new(2.0, Color32::WHITE), StrokeKind::Inside);
        }
    }
}

/// Eased 0..1 hover / selection transition.
pub fn ease(ui: &Ui, id: Id, on: bool) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(id, on, SPEED, easing::cubic_out)
}

/// 0..1 progress since `id` (re)appeared on screen. A view that was not drawn
/// during the previous pass restarts its entrance animation.
pub fn appear(ctx: &egui::Context, id: Id, duration: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let start = ctx.data_mut(|d| {
        let slot = d.get_temp_mut_or_insert_with(id, || (now, pass));
        if slot.1 + 2 < pass {
            slot.0 = now;
        }
        slot.1 = pass;
        slot.0
    });
    let t = (((now - start) as f32) / duration.max(0.001)).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    t
}

pub fn kind_color(kind: &str) -> Color32 {
    match kind {
        "PNG" => PINK,
        "JSON" => WARN,
        "GLSL" => INFO,
        "OGG" => ACCENT,
        "GROUP" => VIOLET,
        _ => MUTED,
    }
}
pub fn kind_glyph(kind: &str) -> &'static str {
    match kind {
        "PNG" => "🖼",
        "JSON" => "{ }",
        "GLSL" => "✨",
        "OGG" => "🔊",
        "GROUP" => "◈",
        _ => "📄",
    }
}

pub fn compact(n: usize) -> String {
    if n >= 10_000 {
        format!("{:.1}k", n as f32 / 1000.0)
    } else {
        n.to_string()
    }
}

pub fn single_line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: width.max(8.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    ui.fonts(|f| f.layout_job(job))
}

pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = single_line(ui, text, FontId::proportional(11.0), color, 260.0);
    let size = galley.size() + Vec2::new(14.0, 6.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(rect, CornerRadius::same(255), color.gamma_multiply(0.14), Stroke::new(1.0_f32, color.gamma_multiply(0.35)), StrokeKind::Inside);
        p.galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

fn paint_pill_at(ui: &Ui, right_center: Pos2, text: &str, fg: Color32, bg: Color32) {
    let galley = single_line(ui, text, FontId::proportional(10.5), fg, 120.0);
    let size = galley.size() + Vec2::new(12.0, 4.0);
    let rect = Rect::from_min_size(Pos2::new(right_center.x - size.x, right_center.y - size.y / 2.0), size);
    ui.painter().rect_filled(rect, CornerRadius::same(255), bg);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, fg);
}

pub fn section_label(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(text).size(10.5).strong().color(FAINT).extra_letter_spacing(1.2));
    ui.add_space(1.0);
}

// ─── Navigation ────────────────────────────────────────────────────────────

pub fn nav_item(ui: &mut Ui, icon: &str, label: &str, count: Option<usize>, selected: bool) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, response.enabled(), selected, label));
    if ui.is_rect_visible(rect) {
        let h = ease(ui, response.id.with("h"), response.hovered() && response.enabled());
        let s = ease(ui, response.id.with("s"), selected);
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(8), HOVER.gamma_multiply(0.7 * h * (1.0 - s)));
        p.rect_filled(rect, CornerRadius::same(8), ACCENT.gamma_multiply(0.12 * s));
        if s > 0.01 {
            let bar = Rect::from_center_size(Pos2::new(rect.left() + 1.5, rect.center().y), Vec2::new(3.0, 18.0 * s));
            p.rect_filled(bar, CornerRadius::same(2), ACCENT);
        }
        let x = rect.left() + 12.0 + 3.0 * h;
        let ic = MUTED.lerp_to_gamma(ACCENT, s);
        let tc = MUTED.lerp_to_gamma(TEXT, h.max(s));
        p.text(Pos2::new(x + 8.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(14.0), ic);
        let label_galley = single_line(ui, label, FontId::proportional(13.0), tc, width - 90.0);
        p.galley(Pos2::new(x + 24.0, rect.center().y - label_galley.size().y / 2.0), label_galley, tc);
        if let Some(count) = count {
            let fg = MUTED.lerp_to_gamma(ACCENT, s);
            let bg = RAISED.lerp_to_gamma(ACCENT_DEEP, s);
            paint_pill_at(ui, Pos2::new(rect.right() - 8.0, rect.center().y), &compact(count), fg, bg);
        }
    }
    paint_focus(ui, &response, 8);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Segmented control with a sliding highlight. Returns true when the value changed.
pub fn segmented<T: PartialEq + Clone>(ui: &mut Ui, id: impl std::hash::Hash, value: &mut T, options: &[(T, &str)]) -> bool {
    let id = Id::new(id);
    let font = FontId::proportional(12.5);
    let galleys: Vec<_> = options.iter().map(|(_, l)| ui.painter().layout_no_wrap((*l).to_owned(), font.clone(), TEXT)).collect();
    let widths: Vec<f32> = galleys.iter().map(|g| g.size().x + 22.0).collect();
    let height = 28.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(widths.iter().sum::<f32>() + 6.0, height), Sense::hover());
    let mut changed = false;
    let mut cells = Vec::with_capacity(options.len());
    let mut x = rect.left() + 3.0;
    for (i, (v, label)) in options.iter().enumerate() {
        let cell = Rect::from_min_size(Pos2::new(x, rect.top() + 3.0), Vec2::new(widths[i], height - 6.0));
        let response = ui.interact(cell, id.with(i), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, response.enabled(), *value == *v, *label));
        if response.clicked() && *value != *v {
            *value = v.clone();
            changed = true;
        }
        cells.push((cell, response));
        x += widths[i];
    }
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(rect, CornerRadius::same(9), CANVAS, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        if let Some(i) = options.iter().position(|(v, _)| *v == *value) {
            let target = cells[i].0;
            let ax = ui.ctx().animate_value_with_time(id.with("x"), target.left(), 0.22);
            let aw = ui.ctx().animate_value_with_time(id.with("w"), target.width(), 0.22);
            let hi = Rect::from_min_size(Pos2::new(ax, target.top()), Vec2::new(aw, target.height()));
            p.rect(hi, CornerRadius::same(7), RAISED, Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.45)), StrokeKind::Inside);
        }
        for (i, galley) in galleys.into_iter().enumerate() {
            let (cell, response) = &cells[i];
            let selected = options[i].0 == *value;
            let color = if selected { ACCENT } else if response.hovered() { TEXT } else { MUTED };
            p.galley(cell.center() - galley.size() / 2.0, galley, color);
            paint_focus(ui, response, 7);
        }
    }
    changed
}

// ─── Buttons ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub struct Action<'a> {
    tone: Tone,
    icon: Option<&'a str>,
    label: &'a str,
    accessible_name: Option<&'a str>,
    small: bool,
}
impl<'a> Action<'a> {
    pub fn new(tone: Tone, label: &'a str) -> Self {
        Self { tone, icon: None, label, accessible_name: None, small: false }
    }
    pub fn primary(label: &'a str) -> Self {
        Self::new(Tone::Primary, label)
    }
    pub fn secondary(label: &'a str) -> Self {
        Self::new(Tone::Secondary, label)
    }
    pub fn ghost(label: &'a str) -> Self {
        Self::new(Tone::Ghost, label)
    }
    pub fn danger(label: &'a str) -> Self {
        Self::new(Tone::Danger, label)
    }
    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn accessible_name(mut self, name: &'a str) -> Self {
        self.accessible_name = Some(name);
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
}
impl Widget for Action<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let font = FontId::proportional(if self.small { 12.0 } else { 13.5 });
        let text = match self.icon {
            Some(icon) if self.label.is_empty() => icon.to_owned(),
            Some(icon) => format!("{icon}  {}", self.label),
            None => self.label.to_owned(),
        };
        let galley = ui.painter().layout_no_wrap(text, font, TEXT);
        let pad = if self.small { Vec2::new(9.0, 3.0) } else { Vec2::new(13.0, 6.0) };
        let min_h = if self.small { 24.0 } else { 30.0 };
        let size = Vec2::new(galley.size().x + pad.x * 2.0, (galley.size().y + pad.y * 2.0).max(min_h));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let label = self.accessible_name.unwrap_or(if self.label.is_empty() { self.icon.unwrap_or("버튼") } else { self.label });
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, response.enabled(), label));
        if ui.is_rect_visible(rect) {
            let live = response.enabled();
            let h = ease(ui, response.id.with("h"), live && response.hovered());
            let pressed = live && response.is_pointer_button_down_on();
            let (fill, stroke, fg) = match self.tone {
                Tone::Primary if !live => (RAISED, BORDER, MUTED),
                Tone::Primary => (ACCENT.lerp_to_gamma(Color32::from_rgb(150, 245, 210), h * 0.6), Color32::TRANSPARENT, CANVAS),
                Tone::Secondary => (RAISED.lerp_to_gamma(HOVER, h), BORDER.lerp_to_gamma(ACCENT.gamma_multiply(0.6), h), TEXT),
                Tone::Ghost => (HOVER.gamma_multiply(h), Color32::TRANSPARENT, SOFT.lerp_to_gamma(TEXT, h)),
                Tone::Danger => (DANGER.gamma_multiply(0.10 + 0.14 * h), DANGER.gamma_multiply(0.35 + 0.4 * h), DANGER.lerp_to_gamma(Color32::WHITE, h * 0.4)),
            };
            let paint = if pressed { rect.shrink(1.0) } else { rect };
            let p = ui.painter();
            if self.tone == Tone::Primary && h > 0.01 {
                let glow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: ACCENT.gamma_multiply(0.30 * h) };
                p.add(glow.as_shape(paint, CornerRadius::same(8)));
            }
            p.rect(paint, CornerRadius::same(8), fill, Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
            p.galley(paint.center() - galley.size() / 2.0, galley, fg);
        }
        paint_focus(ui, &response, 8);
        if response.enabled() {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        }
    }
}

// ─── Tabs ──────────────────────────────────────────────────────────────────

pub struct TabResponse {
    pub tab: Response,
    pub close: bool,
}
pub fn tab(ui: &mut Ui, icon: &str, label: &str, dirty: bool, active: bool, closable: bool) -> TabResponse {
    let font = FontId::proportional(13.0);
    let galley = single_line(ui, label, font, TEXT, 220.0);
    let close_w = if closable { 20.0 } else { 0.0 };
    let size = Vec2::new(galley.size().x + 44.0 + close_w, 34.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, response.enabled(), active, label));
    let close_rect = Rect::from_center_size(Pos2::new(rect.right() - 16.0, rect.center().y), Vec2::splat(18.0));
    let close_response = closable.then(|| ui.interact(close_rect, response.id.with("close"), Sense::click()));
    let close_hover = close_response.as_ref().is_some_and(Response::hovered);
    let close_focused = close_response.as_ref().is_some_and(|r| r.enabled() && r.has_focus());
    let close = close_response.as_ref().is_some_and(Response::clicked);
    if ui.is_rect_visible(rect) {
        let h = ease(ui, response.id.with("h"), response.hovered() || close_hover);
        let a = ease(ui, response.id.with("a"), active);
        let p = ui.painter();
        let body = rect.shrink2(Vec2::new(1.0, 3.0));
        p.rect_filled(body, CornerRadius::same(8), HOVER.gamma_multiply(0.55 * h * (1.0 - a)));
        p.rect(body, CornerRadius::same(8), SURFACE.gamma_multiply(a), Stroke::new(1.0_f32, BORDER.gamma_multiply(a)), StrokeKind::Inside);
        let line_w = (body.width() - 18.0) * a;
        if line_w > 0.5 {
            let line = Rect::from_center_size(Pos2::new(body.center().x, body.bottom() - 1.5), Vec2::new(line_w, 2.0));
            p.rect_filled(line, CornerRadius::same(1), ACCENT);
        }
        let fg = MUTED.lerp_to_gamma(TEXT, a.max(h));
        p.text(Pos2::new(rect.left() + 18.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(12.5), MUTED.lerp_to_gamma(ACCENT, a));
        p.galley(Pos2::new(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0), galley, fg);
        if closable {
            let show = if dirty || close_focused { 1.0 } else { h.max(a) };
            if dirty && !close_hover && !close_focused {
                p.circle_filled(close_rect.center(), 3.5, WARN);
            } else if show > 0.01 {
                if close_hover {
                    p.rect_filled(close_rect, CornerRadius::same(5), DANGER.gamma_multiply(0.22));
                }
                let c = if close_hover { DANGER } else { MUTED.gamma_multiply(show) };
                let r = 3.8;
                let o = close_rect.center();
                p.line_segment([o + Vec2::new(-r, -r), o + Vec2::new(r, r)], Stroke::new(1.4_f32, c));
                p.line_segment([o + Vec2::new(r, -r), o + Vec2::new(-r, r)], Stroke::new(1.4_f32, c));
            }
        }
    }
    paint_focus(ui, &response, 8);
    if let Some(c) = &close_response {
        let name = if dirty { format!("{label} 닫기 (저장하지 않은 변경 사항 있음)") } else { format!("{label} 닫기") };
        c.widget_info(|| WidgetInfo::labeled(WidgetType::Button, c.enabled(), name.as_str()));
        paint_focus(ui, c, 5);
        c.clone().on_hover_text(if dirty { "닫기 · 저장하지 않은 변경 사항 있음" } else { "닫기" });
    }
    TabResponse { tab: response.on_hover_cursor(egui::CursorIcon::PointingHand), close }
}

// ─── Resource cards ────────────────────────────────────────────────────────

pub struct Card<'a> {
    pub thumb: Option<&'a TextureHandle>,
    pub kind: &'a str,
    pub title: &'a str,
    pub subtitle: &'a str,
    pub modified: bool,
    pub footer: Option<&'a str>,
    /// Entrance progress (0..1) for staggered page animations.
    pub appear: f32,
}

fn checker(ui: &Ui, rect: Rect) {
    let p = ui.painter().with_clip_rect(rect);
    p.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(20, 25, 34));
    let cell = 8.0;
    let cols = (rect.width() / cell).ceil() as i32;
    let rows = (rect.height() / cell).ceil() as i32;
    for y in 0..rows {
        for x in 0..cols {
            if (x + y) % 2 == 0 {
                let r = Rect::from_min_size(rect.min + Vec2::new(x as f32 * cell, y as f32 * cell), Vec2::splat(cell));
                p.rect_filled(r, CornerRadius::ZERO, Color32::from_rgb(26, 32, 43));
            }
        }
    }
}

fn paint_thumb(ui: &Ui, area: Rect, thumb: &TextureHandle, max: f32) {
    let size = thumb.size_vec2();
    let scale = (max / size.x.max(size.y)).max(0.01);
    let fit = Rect::from_center_size(area.center(), size * scale);
    egui::Image::new((thumb.id(), fit.size())).paint_at(ui, fit);
}

pub fn card(ui: &mut Ui, size: Vec2, c: Card<'_>) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), c.title));
    if ui.is_rect_visible(rect) {
        let live = response.enabled();
        let h = ease(ui, response.id.with("h"), live && response.hovered());
        let a = easing::cubic_out(c.appear);
        let lift = Vec2::new(0.0, -3.0 * h + 10.0 * (1.0 - a));
        let body = rect.translate(lift);
        let mut p = ui.painter().clone();
        p.multiply_opacity(a);
        let shadow = Shadow { offset: [0, (4.0 + 6.0 * h) as i8], blur: (10.0 + 16.0 * h) as u8, spread: 0, color: Color32::from_black_alpha((70.0 + 70.0 * h) as u8) };
        p.add(shadow.as_shape(body, CornerRadius::same(12)));
        let accent = kind_color(c.kind);
        p.rect(body, CornerRadius::same(12), SURFACE.lerp_to_gamma(RAISED, h), Stroke::new(1.0_f32, BORDER.lerp_to_gamma(accent.gamma_multiply(0.7), h)), StrokeKind::Inside);
        let art = Rect::from_min_max(body.min + Vec2::splat(6.0), Pos2::new(body.right() - 6.0, body.top() + size.y * 0.56));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(art));
        child.multiply_opacity(a);
        match c.thumb {
            Some(t) => {
                checker(&child, art);
                paint_thumb(&child, art, t, art.height() * (0.78 + 0.08 * h));
            }
            None => {
                p.rect_filled(art, CornerRadius::same(8), accent.gamma_multiply(0.07 + 0.05 * h));
                p.text(art.center(), Align2::CENTER_CENTER, kind_glyph(c.kind), FontId::proportional(26.0 + 3.0 * h), accent.gamma_multiply(0.85));
            }
        }
        if c.thumb.is_some() {
            p.rect_stroke(art, CornerRadius::same(8), Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);
        }
        let kind_galley = single_line(ui, if c.kind == "GROUP" { "그룹" } else { c.kind }, FontId::proportional(10.0), accent, 80.0);
        let kind_rect = Rect::from_min_size(art.min + Vec2::splat(6.0), kind_galley.size() + Vec2::new(10.0, 4.0));
        p.rect_filled(kind_rect, CornerRadius::same(255), CANVAS.gamma_multiply(0.85));
        p.galley(kind_rect.center() - kind_galley.size() / 2.0, kind_galley, accent);
        if c.modified {
            let dot = Pos2::new(art.right() - 10.0, art.top() + 10.0);
            p.circle_filled(dot, 6.5, CANVAS.gamma_multiply(0.85));
            p.circle_filled(dot, 3.5, ACCENT);
        }
        let text_w = body.width() - 24.0;
        let title = single_line(ui, c.title, FontId::proportional(13.5), TEXT, text_w);
        let mut y = art.bottom() + 10.0;
        p.galley(Pos2::new(body.left() + 12.0, y), title.clone(), TEXT);
        y += title.size().y + 3.0;
        let sub = single_line(ui, c.subtitle, FontId::proportional(11.0), MUTED, text_w);
        p.galley(Pos2::new(body.left() + 12.0, y), sub.clone(), MUTED);
        y += sub.size().y + 4.0;
        if let Some(footer) = c.footer {
            let f = single_line(ui, footer, FontId::proportional(11.0), if c.modified { ACCENT } else { FAINT }, text_w);
            p.galley(Pos2::new(body.left() + 12.0, y.min(body.bottom() - 18.0)), f, if c.modified { ACCENT } else { FAINT });
        }
    }
    paint_focus(ui, &response, 12);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn row(ui: &mut Ui, thumb: Option<&TextureHandle>, kind: &str, title: &str, path: &str, modified: bool, appear: f32) -> Response {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 42.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
    if ui.is_rect_visible(rect) {
        let h = ease(ui, response.id.with("h"), response.enabled() && response.hovered());
        let a = easing::cubic_out(appear);
        let body = rect.translate(Vec2::new(8.0 * (1.0 - a), 0.0));
        let mut p = ui.painter().clone();
        p.multiply_opacity(a);
        p.rect_filled(body, CornerRadius::same(8), HOVER.gamma_multiply(0.6 * h));
        let accent = kind_color(kind);
        let icon = Rect::from_min_size(Pos2::new(body.left() + 8.0, body.center().y - 14.0), Vec2::splat(28.0));
        match thumb {
            Some(t) => {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(icon));
                child.multiply_opacity(a);
                checker(&child, icon);
                paint_thumb(&child, icon, t, 24.0);
            }
            None => {
                p.rect_filled(icon, CornerRadius::same(6), accent.gamma_multiply(0.12));
                p.text(icon.center(), Align2::CENTER_CENTER, kind_glyph(kind), FontId::proportional(12.0), accent);
            }
        }
        let tx = icon.right() + 12.0;
        let badge_space = 150.0;
        let title_g = single_line(ui, title, FontId::proportional(13.5), TEXT, (width * 0.32).max(120.0));
        let title_w = title_g.size().x;
        p.galley(Pos2::new(tx, body.center().y - title_g.size().y / 2.0), title_g, TEXT);
        let path_x = tx + title_w + 14.0;
        let path_g = single_line(ui, path, FontId::proportional(11.5), FAINT.lerp_to_gamma(MUTED, h), (body.right() - badge_space - path_x).max(10.0));
        p.galley(Pos2::new(path_x, body.center().y - path_g.size().y / 2.0), path_g, MUTED);
        let mut right = body.right() - 10.0;
        if modified {
            paint_pill_at(ui, Pos2::new(right, body.center().y), "수정됨", ACCENT, ACCENT_DEEP);
            right -= 62.0;
        }
        paint_pill_at(ui, Pos2::new(right, body.center().y), kind, accent, accent.gamma_multiply(0.14));
        p.line_segment([Pos2::new(body.left() + 8.0, rect.bottom()), Pos2::new(body.right() - 8.0, rect.bottom())], Stroke::new(1.0_f32, BORDER.gamma_multiply(0.5)));
    }
    paint_focus(ui, &response, 8);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Large welcome-screen action tile.
pub fn hero_tile(ui: &mut Ui, size: Vec2, icon: &str, title: &str, body: &str, primary: bool, appear: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
    if ui.is_rect_visible(rect) {
        let h = ease(ui, response.id.with("h"), response.enabled() && response.hovered());
        let a = easing::cubic_out(appear);
        let body_rect = rect.translate(Vec2::new(0.0, -4.0 * h + 14.0 * (1.0 - a)));
        let mut p = ui.painter().clone();
        p.multiply_opacity(a);
        let tint = if primary { ACCENT } else { VIOLET };
        let shadow = Shadow { offset: [0, (6.0 + 8.0 * h) as i8], blur: (18.0 + 18.0 * h) as u8, spread: 0, color: tint.gamma_multiply(0.06 + 0.16 * h) };
        p.add(shadow.as_shape(body_rect, CornerRadius::same(16)));
        p.rect(body_rect, CornerRadius::same(16), SURFACE.lerp_to_gamma(RAISED, h), Stroke::new(1.0_f32, BORDER.lerp_to_gamma(tint.gamma_multiply(0.8), h)), StrokeKind::Inside);
        let badge = Rect::from_min_size(body_rect.min + Vec2::new(20.0, 20.0), Vec2::splat(44.0));
        p.rect_filled(badge, CornerRadius::same(12), tint.gamma_multiply(0.14 + 0.08 * h));
        p.text(badge.center(), Align2::CENTER_CENTER, icon, FontId::proportional(20.0), tint);
        p.text(Pos2::new(body_rect.left() + 20.0, badge.bottom() + 16.0), Align2::LEFT_TOP, title, FontId::proportional(17.0), TEXT);
        let mut job = LayoutJob::simple(body.to_owned(), FontId::proportional(12.5), MUTED, body_rect.width() - 40.0);
        job.wrap.max_rows = 2;
        job.wrap.overflow_character = Some('…');
        let g = ui.fonts(|f| f.layout_job(job));
        p.galley(Pos2::new(body_rect.left() + 20.0, badge.bottom() + 42.0), g, MUTED);
        let arrow_x = body_rect.right() - 26.0 + 4.0 * h;
        p.text(Pos2::new(arrow_x, body_rect.top() + 42.0), Align2::CENTER_CENTER, "→", FontId::proportional(18.0), MUTED.lerp_to_gamma(tint, h));
    }
    paint_focus(ui, &response, 16);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Indeterminate shimmer bar along the bottom edge of `rect`.
pub fn busy_bar(ctx: &egui::Context, painter: &egui::Painter, rect: Rect) {
    let t = ctx.input(|i| i.time) as f32;
    let track = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 2.0), rect.max);
    painter.rect_filled(track, CornerRadius::ZERO, ACCENT.gamma_multiply(0.10));
    let span = track.width() * 0.28;
    let phase = (t * 0.75).fract();
    let x = track.left() - span + (track.width() + span) * easing::sin_in_out(phase);
    let seg = Rect::from_min_max(Pos2::new(x.max(track.left()), track.top()), Pos2::new((x + span).min(track.right()), track.bottom()));
    if seg.width() > 0.0 {
        painter.rect_filled(seg, CornerRadius::same(1), ACCENT);
    }
    ctx.request_repaint();
}

/// A breathing status dot.
pub fn pulse_dot(ui: &mut Ui, color: Color32, animate: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    let c = rect.center();
    if animate {
        let t = ui.ctx().input(|i| i.time) as f32;
        let k = (t * 1.6).fract();
        ui.painter().circle_filled(c, 3.5 + 4.0 * k, color.gamma_multiply(0.35 * (1.0 - k)));
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
    ui.painter().circle_filled(c, 3.5, color);
}

pub fn modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::same(22))
        .shadow(Shadow { offset: [0, 18], blur: 48, spread: 0, color: Color32::from_black_alpha(170) })
}

/// Title row used inside dialogs.
pub fn dialog_title(ui: &mut Ui, icon: &str, color: Color32, title: &str) {
    dialog_header(ui, icon, color, title, false);
}

/// Dialog heading; with `closable`, a close button on the right. Returns true when it was clicked.
pub fn dialog_header(ui: &mut Ui, icon: &str, color: Color32, title: &str, closable: bool) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(10), color.gamma_multiply(0.16));
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(16.0), color);
        ui.add_space(4.0);
        ui.label(egui::RichText::new(title).size(17.0).strong().color(TEXT));
        if closable {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.add(Action::ghost("").icon("✖").small()).on_hover_text("닫기 (Esc)").clicked();
            });
        }
    });
    ui.add_space(8.0);
    close
}

/// Short, unique label for a resource path: folder/stem without `assets/<ns>/` or extension.
pub fn resource_label(name: &str) -> String {
    let tail = name.splitn(3, '/').nth(2).filter(|_| name.starts_with("assets/")).unwrap_or(name);
    let tail = tail.strip_suffix(".png.mcmeta").map(|t| format!("{t}.mcmeta")).unwrap_or_else(|| tail.rsplit_once('.').map_or(tail, |(s, _)| s).to_owned());
    tail.strip_prefix("textures/").map(str::to_owned).unwrap_or(tail)
}

/// Wrapped chips for related resources; shows `limit` and a toggle for the rest.
/// Returns the resource name that was clicked.
pub fn resource_chips(ui: &mut Ui, id: impl std::hash::Hash, names: &[String], limit: usize) -> Option<String> {
    let id = ui.make_persistent_id(id);
    let mut expanded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let mut go = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
        let shown = if expanded { names.len() } else { names.len().min(limit) };
        for name in &names[..shown] {
            let kind = crate::catalog::kind(name);
            let text = egui::RichText::new(format!("{} {}", kind_glyph(kind), resource_label(name))).size(12.0).color(SOFT);
            if ui.add(egui::Button::new(text).corner_radius(CornerRadius::same(255)).stroke(Stroke::new(1.0_f32, kind_color(kind).gamma_multiply(0.35)))).on_hover_text(name).clicked() {
                go = Some(name.clone());
            }
        }
        if names.len() > limit {
            let label = if expanded { "접기".to_owned() } else { format!("+{}개 더", names.len() - limit) };
            if ui.add(Action::ghost(&label).small()).clicked() {
                expanded = !expanded;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(id, expanded));
    go
}

// ─── Editor building blocks ────────────────────────────────────────────

/// Animated on/off switch.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(34.0, 18.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let value = *on;
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), value, ""));
    if ui.is_rect_visible(rect) {
        let t = ease(ui, response.id, value);
        let h = ease(ui, response.id.with("h"), response.hovered());
        let p = ui.painter();
        p.rect(rect, CornerRadius::same(255), RAISED.lerp_to_gamma(ACCENT_DEEP, t), Stroke::new(1.0_f32, BORDER.lerp_to_gamma(ACCENT, t * 0.8 + h * 0.2)), StrokeKind::Inside);
        let x = egui::lerp(rect.left() + 9.0..=rect.right() - 9.0, t);
        p.circle_filled(Pos2::new(x, rect.center().y), 6.0 + h, MUTED.lerp_to_gamma(ACCENT, t));
    }
    paint_focus(ui, &response, 8);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Square icon toggle for tool palettes.
pub fn tool_button(ui: &mut Ui, icon: &str, tooltip: &str, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, tooltip));
    if ui.is_rect_visible(rect) {
        let h = ease(ui, response.id.with("h"), response.enabled() && response.hovered());
        let s = ease(ui, response.id.with("s"), selected);
        let p = ui.painter();
        p.rect(rect, CornerRadius::same(8), HOVER.gamma_multiply(0.7 * h * (1.0 - s)), Stroke::NONE, StrokeKind::Inside);
        if s > 0.01 {
            p.rect(rect.shrink(1.0 - s), CornerRadius::same(8), ACCENT.gamma_multiply(0.16 * s), Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.7 * s)), StrokeKind::Inside);
        }
        let color = MUTED.lerp_to_gamma(TEXT, h).lerp_to_gamma(ACCENT, s);
        p.text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(15.0 + h), color);
    }
    paint_focus(ui, &response, 8);
    response.on_hover_text(tooltip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Thin vertical divider for toolbars.
pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(9.0, 22.0), Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0_f32, BORDER));
}

pub fn toolbar_frame() -> egui::Frame {
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin::symmetric(8, 5))
}

/// Background for an inspector column inside an editor.
/// Keep a resizable inspector within the current editor region, not the
/// physical screen. Preserve normal controls at standard window sizes.
pub(crate) fn shader_panel_heights(available: f32, diagnostics_visible: bool) -> (f32, f32) {
    let available = available.max(0.0);
    // Reserve status, autocomplete and frame spacing; prioritize the code.
    let body = (available - 100.0).max(0.0);
    let diagnostics = if diagnostics_visible { (body * 0.28).min(130.0) } else { 0.0 };
    ((body - diagnostics).max(48.0), diagnostics)
}

pub(crate) fn inspector_widths(available: f32, preferred: f32, limit: f32) -> (f32, f32, f32) {
    let available = available.max(0.0);
    // Retain a useful main work area when there is space for both panels.
    let max = (available * 0.45).min((available - 340.0).max(260.0)).min(limit).min(available);
    let min = 260.0_f32.min(max);
    (min, preferred.clamp(min, max), max)
}

pub fn inspector_frame() -> egui::Frame {
    egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0_f32, BORDER)).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin::same(10))
}

/// Collapsible card with an animated chevron and body.
pub fn section<R>(ui: &mut Ui, id: impl std::hash::Hash, icon: &str, title: &str, default_open: bool, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = ui.make_persistent_id(id);
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let mut out = None;
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin { left: 10, right: 10, top: 4, bottom: 6 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
            if response.clicked() {
                state.toggle(ui);
            }
            let open = state.openness(ui.ctx());
            let h = ease(ui, response.id.with("h"), response.hovered());
            let p = ui.painter();
            let c = Pos2::new(rect.left() + 7.0, rect.center().y);
            let angle = std::f32::consts::FRAC_PI_2 * open;
            let rot = |v: Vec2| Vec2::new(v.x * angle.cos() - v.y * angle.sin(), v.x * angle.sin() + v.y * angle.cos());
            let pts = [c + rot(Vec2::new(-2.5, -4.0)), c + rot(Vec2::new(3.0, 0.0)), c + rot(Vec2::new(-2.5, 4.0))];
            p.add(egui::Shape::convex_polygon(pts.to_vec(), MUTED.lerp_to_gamma(ACCENT, h.max(open * 0.5)), Stroke::NONE));
            p.text(Pos2::new(rect.left() + 26.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(13.0), ACCENT.gamma_multiply(0.6 + 0.4 * h));
            p.text(Pos2::new(rect.left() + 38.0, rect.center().y), Align2::LEFT_CENTER, title, FontId::proportional(13.0), SOFT.lerp_to_gamma(TEXT, h));
            response.widget_info(|| WidgetInfo::labeled(WidgetType::CollapsingHeader, response.enabled(), title));
            paint_focus(ui, &response, 7);
            out = state.show_body_unindented(ui, |ui| {
                ui.add_space(2.0);
                add(ui)
            }).map(|r| r.inner);
        });
    ui.add_space(4.0);
    out
}

// ─── Toasts ────────────────────────────────────────────────────────────────

const TOAST_LIFE: f32 = 3.6;
const TOAST_ENTER: f32 = 0.32;
const TOAST_EXIT: f32 = 0.4;

// Animate the short transitions smoothly, then update only the visible
// lifetime bar at 10 Hz. Never sleep past a transition or the expiration.
fn toast_repaint_delay(age: f32) -> Option<Duration> {
    if age >= TOAST_LIFE { return None; }
    let boundary = TOAST_LIFE - TOAST_EXIT;
    let seconds = if age < TOAST_ENTER {
        0.016_f32.min(TOAST_ENTER - age)
    } else if age < boundary {
        0.1_f32.min(boundary - age)
    } else {
        0.016_f32.min(TOAST_LIFE - age)
    };
    Some(Duration::from_secs_f32(seconds.max(0.001)))
}
struct Toast {
    id: u64,
    text: String,
    color: Color32,
    born: Instant,
}
pub struct Toasts {
    items: Vec<Toast>,
    last_status: String,
    next: u64,
}
impl Toasts {
    pub fn new(initial_status: &str) -> Self {
        Self { items: vec![], last_status: initial_status.to_owned(), next: 0 }
    }
    pub fn push(&mut self, text: impl Into<String>, color: Color32) {
        self.next += 1;
        self.items.push(Toast { id: self.next, text: text.into(), color, born: Instant::now() });
        if self.items.len() > 4 {
            self.items.remove(0);
        }
    }
    /// Turn status-line changes into transient notifications.
    pub fn observe_status(&mut self, status: &str) {
        if status != self.last_status {
            self.last_status = status.to_owned();
            if !status.is_empty() {
                self.push(status, ACCENT);
            }
        }
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        self.items.retain(|t| t.born.elapsed().as_secs_f32() < TOAST_LIFE);
        if self.items.is_empty() {
            return;
        }
        let mut offset = 44.0;
        let mut repaint: Option<Duration> = None;
        for toast in self.items.iter().rev() {
            let age = toast.born.elapsed().as_secs_f32();
            if let Some(delay) = toast_repaint_delay(age) {
                repaint = Some(repaint.map_or(delay, |previous| previous.min(delay)));
            } else {
                // The item may expire between retain() and this iteration.
                // Schedule one cleanup frame rather than leaving it visible.
                repaint = Some(Duration::ZERO);
                continue;
            }
            let enter = easing::back_out((age / TOAST_ENTER).clamp(0.0, 1.0));
            let exit = easing::cubic_out(((TOAST_LIFE - age) / TOAST_EXIT).clamp(0.0, 1.0));
            let alpha = (age / 0.2).clamp(0.0, 1.0).min(exit);
            let y = ctx.animate_value_with_time(Id::new(("toast_y", toast.id)), offset, 0.2);
            let slide = (1.0 - enter) * 60.0 + (1.0 - exit) * 30.0;
            let area = egui::Area::new(Id::new(("toast", toast.id)))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-18.0 + slide, -y));
            let response = area.show(ctx, |ui| {
                ui.multiply_opacity(alpha);
                egui::Frame::new()
                    .fill(RAISED)
                    .stroke(Stroke::new(1.0_f32, toast.color.gamma_multiply(0.45)))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(egui::Margin::symmetric(14, 10))
                    .shadow(Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(140) })
                    .show(ui, |ui| {
                        ui.set_max_width(340.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("✔").color(toast.color).strong());
                            ui.add(egui::Label::new(egui::RichText::new(&toast.text).color(TEXT)).wrap());
                        });
                        let life = 1.0 - (age / TOAST_LIFE).clamp(0.0, 1.0);
                        let r = ui.min_rect();
                        let bar = Rect::from_min_size(Pos2::new(r.left(), r.bottom() + 6.0), Vec2::new(r.width() * life, 2.0));
                        ui.painter().rect_filled(bar, CornerRadius::same(1), toast.color.gamma_multiply(0.6));
                    });
            });
            offset += response.response.rect.height() + 10.0;
        }
        if let Some(delay) = repaint {
            ctx.request_repaint_after(delay);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyboard_enter_activates_focused_action_only() {
        let ctx = egui::Context::default();
        let frame = |events: Vec<egui::Event>, enabled: bool, focus: bool| {
            let mut clicks = (false, false);
            let raw = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))), ..Default::default() };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let a = ui.add_enabled(enabled, Action::primary("first"));
                    let b = ui.add(Action::secondary("second"));
                    if focus { a.request_focus(); }
                    clicks = (a.clicked(), b.clicked());
                });
            });
            clicks
        };
        let enter = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() };
        assert_eq!(frame(vec![], true, true), (false, false));
        assert_eq!(frame(vec![enter(true)], true, false), (true, false));
        assert_eq!(frame(vec![enter(false)], false, false), (false, false));
        assert_eq!(frame(vec![enter(true)], false, false), (false, false));
    }

    #[test]
    fn compact_counts() {
        assert_eq!(compact(42), "42");
        assert_eq!(compact(9_999), "9999");
        assert_eq!(compact(12_345), "12.3k");
    }
    #[test]
    fn shader_panels_prioritize_code_and_reclaim_hidden_diagnostics() {
        for height in [0.0, 160.0, 320.0, 600.0, 1000.0] {
            let (code, diagnostics) = shader_panel_heights(height, true);
            let (expanded, hidden) = shader_panel_heights(height, false);
            assert!(code >= 48.0 && expanded >= code);
            assert!((0.0..=130.0).contains(&diagnostics));
            assert_eq!(hidden, 0.0);
            if height >= 200.0 {
                assert!(code + diagnostics <= height - 100.0 + 0.01);
                assert!(expanded > code);
            }
        }
    }

    #[test]
    fn inspector_widths_reserve_workspace_and_bound_defaults() {
        for (preferred, limit) in [(360.0, 620.0), (330.0, 560.0)] {
            for available in [0.0, 200.0, 500.0, 700.0, 960.0, 1200.0, 2400.0] {
                let (min, default, max) = inspector_widths(available, preferred, limit);
                assert!(0.0 <= min && min <= default && default <= max);
                assert!(max <= available * 0.45 && max <= limit);
                if available >= 600.0 { assert!(available - max >= 340.0); }
            }
            assert_eq!(inspector_widths(1600.0, preferred, limit).1, preferred);
            assert_eq!(inspector_widths(2400.0, preferred, limit).2, limit);
        }
        assert_eq!(inspector_widths(700.0, 360.0, 620.0), (260.0, 315.0, 315.0));
    }

    #[test]
    fn toast_repaint_is_bounded_by_animation_phase_and_expiration() {
        let fast = Duration::from_millis(17);
        assert!(toast_repaint_delay(0.0).unwrap() <= fast);
        assert!(toast_repaint_delay(TOAST_ENTER - 0.002).unwrap() <= Duration::from_millis(3));
        let steady = toast_repaint_delay(1.0).unwrap();
        assert!(steady >= Duration::from_millis(99) && steady <= Duration::from_millis(101));
        assert!(toast_repaint_delay(TOAST_LIFE - TOAST_EXIT - 0.002).unwrap() <= Duration::from_millis(3));
        assert!(toast_repaint_delay(TOAST_LIFE - 0.1).unwrap() <= fast);
        assert!(toast_repaint_delay(TOAST_LIFE - 0.002).unwrap() <= Duration::from_millis(3));
        assert_eq!(toast_repaint_delay(TOAST_LIFE), None);
        assert_eq!(toast_repaint_delay(TOAST_LIFE + 1.0), None);
    }

    #[test]
    fn status_changes_become_toasts_once() {
        let mut t = Toasts::new("ready");
        t.observe_status("ready");
        assert!(t.items.is_empty());
        t.observe_status("saved");
        t.observe_status("saved");
        assert_eq!(t.items.len(), 1);
        for i in 0..8 {
            t.push(format!("{i}"), ACCENT);
        }
        assert_eq!(t.items.len(), 4);
    }
    #[test]
    fn segmented_switches_value_on_click() {
        let ctx = egui::Context::default();
        let mut value = 0;
        let mut frame = |events: Vec<egui::Event>, value: &mut i32| {
            let raw = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 200.0))), ..Default::default() };
            let mut changed = false;
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    changed = segmented(ui, "seg", value, &[(0, "A"), (1, "B")]);
                });
            });
            changed
        };
        assert!(!frame(vec![], &mut value));
        // Second option sits to the right of the first; click well inside it.
        let at = Pos2::new(8.0 + 3.0 + 22.0 + 10.0 + 14.0, 8.0 + 14.0);
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(at)], &mut value);
        let changed = frame(vec![press(true), press(false)], &mut value);
        assert!(changed);
        assert_eq!(value, 1);
    }
}
