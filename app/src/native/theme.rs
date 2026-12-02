//! Visual language of the native GUI: a calm graphite dark theme with one
//! accent color, plus the handful of widgets every page shares.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Response,
    RichText, Sense, Stroke, TextStyle, Ui, Vec2,
};

pub const BG: Color32 = Color32::from_rgb(17, 19, 22);
pub const SIDEBAR: Color32 = Color32::from_rgb(21, 24, 28);
pub const SURFACE: Color32 = Color32::from_rgb(25, 28, 33);
pub const RAISED: Color32 = Color32::from_rgb(33, 37, 43);
pub const HOVER: Color32 = Color32::from_rgb(40, 45, 52);
pub const BORDER: Color32 = Color32::from_rgb(44, 49, 56);
pub const TEXT: Color32 = Color32::from_rgb(228, 231, 235);
pub const TEXT_2: Color32 = Color32::from_rgb(160, 167, 176);
pub const TEXT_3: Color32 = Color32::from_rgb(110, 118, 128);
pub const GOOD: Color32 = Color32::from_rgb(82, 196, 138);
pub const WARN: Color32 = Color32::from_rgb(226, 170, 82);
pub const BAD: Color32 = Color32::from_rgb(232, 108, 100);

/// Built-in accent presets: (settings value, label, color).
pub const ACCENTS: &[(&str, &str, Color32)] = &[
    ("#4FC1A6", "Бирюзовый", Color32::from_rgb(0x4F, 0xC1, 0xA6)),
    ("#5B9DF0", "Синий", Color32::from_rgb(0x5B, 0x9D, 0xF0)),
    ("#7CC46A", "Зелёный", Color32::from_rgb(0x7C, 0xC4, 0x6A)),
    ("#E0A050", "Янтарный", Color32::from_rgb(0xE0, 0xA0, 0x50)),
    ("#E57A8E", "Розовый", Color32::from_rgb(0xE5, 0x7A, 0x8E)),
    ("#B8C0CA", "Графит", Color32::from_rgb(0xB8, 0xC0, 0xCA)),
];

pub const SEMIBOLD: &str = "semibold";

pub fn parse_accent(value: Option<&str>) -> Color32 {
    value
        .and_then(|hex| {
            let hex = hex.trim_start_matches('#');
            (hex.len() == 6).then_some(())?;
            let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
            Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?))
        })
        .unwrap_or(ACCENTS[0].2)
}

/// Dimmed accent for selected backgrounds.
pub fn wash(color: Color32, alpha: f32) -> Color32 {
    let mix = |c: u8, base: u8| (base as f32 + (c as f32 - base as f32) * alpha) as u8;
    Color32::from_rgb(
        mix(color.r(), SURFACE.r()),
        mix(color.g(), SURFACE.g()),
        mix(color.b(), SURFACE.b()),
    )
}

/// Loads Segoe UI from the system when present: it renders Cyrillic far
/// better than the bundled fallback and matches the rest of Windows.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var("WINDIR")
        .map(|w| std::path::PathBuf::from(w).join("Fonts"))
        .unwrap_or_else(|_| std::path::PathBuf::from(r"C:\Windows\Fonts"));
    let mut load = |name: &str, file: &str| -> bool {
        match std::fs::read(dir.join(file)) {
            Ok(bytes) => {
                fonts
                    .font_data
                    .insert(name.to_owned(), Arc::new(FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        }
    };
    let regular = load("segoe", "segoeui.ttf");
    let semibold = load("segoe-semibold", "seguisb.ttf");
    let mono = load("consolas", "consola.ttf");

    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    if regular {
        proportional.insert(0, "segoe".to_owned());
    }
    let mut strong = Vec::new();
    if semibold {
        strong.push("segoe-semibold".to_owned());
    }
    strong.extend(
        fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default(),
    );
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), strong);
    if mono {
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "consolas".to_owned());
    }
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context, accent: Color32) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.window_shadow = egui::Shadow {
        offset: [0, 8],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(90),
    };
    visuals.extreme_bg_color = Color32::from_rgb(14, 16, 19);
    visuals.faint_bg_color = RAISED;
    visuals.code_bg_color = RAISED;
    visuals.hyperlink_color = accent;
    visuals.selection.bg_fill = wash(accent, 0.35);
    visuals.selection.stroke = Stroke::new(1.0_f32, accent);
    visuals.override_text_color = None;

    let radius = CornerRadius::same(7);
    let w = &mut visuals.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_2);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = RAISED;
    w.inactive.weak_bg_fill = RAISED;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.inactive.corner_radius = radius;

    w.hovered.bg_fill = HOVER;
    w.hovered.weak_bg_fill = HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(64, 71, 80));
    w.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = Color32::from_rgb(48, 54, 62);
    w.active.weak_bg_fill = Color32::from_rgb(48, 54, 62);
    w.active.bg_stroke = Stroke::new(1.0_f32, accent);
    w.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;

    w.open = w.active;
    ctx.set_visuals(visuals);

    ctx.style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        style.spacing.interact_size = Vec2::new(40.0, 30.0);
        style.spacing.combo_height = 300.0;
        style.spacing.scroll = egui::style::ScrollStyle::thin();
        style.interaction.selectable_labels = false;
        style.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Name(SEMIBOLD.into()))),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
    });
}

// ----------------------------------------------------------------------
// Text helpers
// ----------------------------------------------------------------------

pub fn strong(text: impl Into<String>) -> RichText {
    RichText::new(text.into())
        .family(FontFamily::Name(SEMIBOLD.into()))
        .color(TEXT)
}

pub fn title(text: impl Into<String>, size: f32) -> RichText {
    strong(text).size(size)
}

pub fn muted(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(TEXT_2)
}

pub fn faint(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(TEXT_3).size(12.5)
}

pub fn caps(text: impl Into<String>) -> RichText {
    RichText::new(text.into().to_uppercase())
        .family(FontFamily::Name(SEMIBOLD.into()))
        .size(11.0)
        .color(TEXT_3)
}

/// Wrapping paragraph in the secondary color.
pub fn paragraph(ui: &mut Ui, text: impl Into<String>) {
    ui.add(egui::Label::new(muted(text)).wrap());
}

// ----------------------------------------------------------------------
// Containers
// ----------------------------------------------------------------------

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(10)
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Columns hand out justified layouts; cards never stretch widgets.
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), add)
                .inner
        })
        .inner
}

/// Card with a title row; `actions` renders right-aligned controls.
pub fn section<R>(
    ui: &mut Ui,
    heading: &str,
    subtitle: Option<&str>,
    actions: impl FnOnce(&mut Ui),
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    card(ui, |ui| {
        header(ui, heading, subtitle, actions);
        add(ui)
    })
}

/// Title row of a card; `actions` renders right-aligned controls.
pub fn header(ui: &mut Ui, heading: &str, subtitle: Option<&str>, actions: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width((ui.available_width() - 220.0).max(220.0));
            ui.label(title(heading, 16.0));
            if let Some(subtitle) = subtitle {
                ui.add(egui::Label::new(muted(subtitle).size(13.0)).wrap());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
    });
    ui.add_space(6.0);
}

/// Tinted banner for warnings and errors.
pub fn banner<R>(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(wash(color, 0.12))
        .stroke(Stroke::new(1.0_f32, wash(color, 0.45)))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Inner tile on top of a card.
pub fn tile<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    egui::Frame::new()
        .fill(RAISED)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, add)
}

// ----------------------------------------------------------------------
// Controls
// ----------------------------------------------------------------------

pub fn accent(ui: &Ui) -> Color32 {
    ui.visuals().selection.stroke.color
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    primary_enabled(ui, true, text)
}

pub fn primary_enabled(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let color = accent(ui);
    let button = egui::Button::new(strong(text).color(Color32::from_rgb(12, 16, 18)))
        .fill(color)
        .stroke(Stroke::NONE)
        .corner_radius(7)
        .min_size(Vec2::new(0.0, 32.0));
    ui.add_enabled(enabled, button)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn button(ui: &mut Ui, text: &str) -> Response {
    button_enabled(ui, true, text)
}

pub fn button_enabled(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let button = egui::Button::new(RichText::new(text).color(TEXT))
        .corner_radius(7)
        .min_size(Vec2::new(0.0, 32.0));
    ui.add_enabled(enabled, button)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn danger(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let button = egui::Button::new(RichText::new(text).color(BAD))
        .fill(wash(BAD, 0.12))
        .stroke(Stroke::new(1.0_f32, wash(BAD, 0.4)))
        .corner_radius(7)
        .min_size(Vec2::new(0.0, 32.0));
    ui.add_enabled(enabled, button)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Text-only button for secondary actions inside rows.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    let color = accent(ui);
    ui.add(egui::Button::new(RichText::new(text).color(color)).frame(false))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Switch-style toggle. Returns a response marked changed when flipped.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    toggle_enabled(ui, true, on)
}

pub fn toggle_enabled(ui: &mut Ui, enabled: bool, on: &mut bool) -> Response {
    let size = Vec2::new(38.0, 22.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut response) = ui.allocate_exact_size(size, sense);
    if enabled && response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let value = *on;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, value, "")
    });
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let off_fill = if response.hovered() && enabled { HOVER } else { RAISED };
        let fill = lerp_color(off_fill, accent(ui), t);
        let fill = if enabled { fill } else { fill.gamma_multiply(0.5) };
        let radius = rect.height() / 2.0;
        ui.painter().rect(
            rect,
            radius,
            fill,
            Stroke::new(1.0_f32, if *on { fill } else { BORDER }),
            egui::StrokeKind::Inside,
        );
        let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        let knob = if enabled { Color32::from_rgb(240, 242, 245) } else { TEXT_3 };
        ui.painter()
            .circle_filled(egui::pos2(x, rect.center().y), radius - 4.0, knob);
    }
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Segmented control. Returns the newly picked value when it changed.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    current: T,
    options: &[(T, &str)],
) -> Option<T> {
    let mut picked = None;
    egui::Frame::new()
        .fill(Color32::from_rgb(20, 23, 27))
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(8)
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (value, label) in options {
                    let active = *value == current;
                    let text = if active {
                        strong(*label).size(13.5)
                    } else {
                        RichText::new(*label).size(13.5).color(TEXT_2)
                    };
                    let button = egui::Button::new(text)
                        .fill(if active { RAISED } else { Color32::TRANSPARENT })
                        .stroke(if active {
                            Stroke::new(1.0_f32, BORDER)
                        } else {
                            Stroke::NONE
                        })
                        .corner_radius(6)
                        .min_size(Vec2::new(0.0, 26.0));
                    if ui
                        .add(button)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        && !active
                    {
                        picked = Some(*value);
                    }
                }
            });
        });
    picked
}

/// Small rounded label, e.g. "АКТИВЕН".
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    egui::Frame::new()
        .fill(wash(color, 0.16))
        .stroke(Stroke::new(1.0_f32, wash(color, 0.4)))
        .corner_radius(20)
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .family(FontFamily::Name(SEMIBOLD.into()))
                    .size(11.0)
                    .color(color),
            );
        })
        .response
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// Setting row: title and description on the left, control on the right.
pub fn setting_row(
    ui: &mut Ui,
    heading: &str,
    description: &str,
    control: impl FnOnce(&mut Ui),
) {
    ui.horizontal(|ui| {
        let text_width = (ui.available_width() - 200.0).max(240.0);
        ui.vertical(|ui| {
            ui.set_width(text_width);
            ui.label(strong(heading).size(14.0));
            if !description.is_empty() {
                ui.add(egui::Label::new(muted(description).size(13.0)).wrap());
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control);
    });
}

pub fn divider(ui: &mut Ui) {
    ui.add_space(4.0);
    let rect = ui.available_rect_before_wrap();
    let y = rect.top();
    ui.painter()
        .hline(rect.left()..=rect.right(), y, Stroke::new(1.0_f32, BORDER));
    ui.add_space(8.0);
}

/// Single-line text field with consistent height.
pub fn input(ui: &mut Ui, value: &mut String, hint: &str, width: f32) -> Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(RichText::new(hint).color(TEXT_3))
            .desired_width(width)
            .margin(Margin::symmetric(10, 7)),
    )
}

/// Spinner with a caption, for running operations.
pub fn busy(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(14.0).color(accent(ui)));
        ui.label(muted(text));
    });
}

pub fn status_color(status: crate::engine::probes::ProbeStatus) -> Color32 {
    use crate::engine::probes::ProbeStatus;
    match status {
        ProbeStatus::Operational => GOOD,
        ProbeStatus::Degraded => WARN,
        ProbeStatus::Blocked => BAD,
        ProbeStatus::Checking => TEXT_3,
    }
}

pub fn status_text(status: crate::engine::probes::ProbeStatus) -> &'static str {
    use crate::engine::probes::ProbeStatus;
    match status {
        ProbeStatus::Operational => "Работает",
        ProbeStatus::Degraded => "Замедлено",
        ProbeStatus::Blocked => "Недоступно",
        ProbeStatus::Checking => "Проверяем",
    }
}

pub fn format_uptime(secs: u64) -> String {
    let h = secs / 3600;
    let m = secs % 3600 / 60;
    let s = secs % 60;
    if h > 0 {
        format!("{h} ч {m} мин")
    } else if m > 0 {
        format!("{m} мин {s} с")
    } else {
        format!("{s} с")
    }
}

pub fn format_ago(epoch: u64) -> String {
    let now = super::backend::now_epoch();
    let delta = now.saturating_sub(epoch);
    if delta < 60 {
        "только что".to_owned()
    } else if delta < 3600 {
        format!("{} мин назад", delta / 60)
    } else if delta < 86_400 {
        format!("{} ч назад", delta / 3600)
    } else {
        format!("{} дн назад", delta / 86_400)
    }
}

/// Checkbox with a visible box (the stock one nearly vanishes on cards).
pub fn check(ui: &mut Ui, value: &mut bool, text: impl Into<egui::WidgetText>) -> Response {
    let galley_text: egui::WidgetText = text.into();
    let response = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
            let label = ui.add(egui::Label::new(galley_text).selectable(false));
            (rect, label.rect)
        })
        .inner;
    let (boxr, label_rect) = response;
    let full = boxr.union(label_rect);
    let mut resp = ui.interact(full, ui.id().with(("check", full.min.x as i32, full.min.y as i32)), Sense::click());
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }
    let on = *value;
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, ""));
    let color = accent(ui);
    let painter = ui.painter();
    let r = boxr.shrink(1.0);
    if on {
        painter.rect_filled(r, 4, color);
        let stroke = Stroke::new(2.0_f32, Color32::from_rgb(12, 16, 18));
        let a = r.left_center() + Vec2::new(3.5, 0.0);
        let b = r.center_bottom() + Vec2::new(-1.0, -4.0);
        let c = r.right_top() + Vec2::new(-3.5, 4.0);
        painter.line_segment([a, b], stroke);
        painter.line_segment([b, c], stroke);
    } else {
        let border = if resp.hovered() { TEXT_3 } else { Color32::from_rgb(70, 77, 86) };
        painter.rect(r, 4, RAISED, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Russian plural form: plural(5, "запись", "записи", "записей").
pub fn plural(n: usize, one: &str, few: &str, many: &str) -> String {
    let form = match (n % 10, n % 100) {
        (1, r) if r != 11 => one,
        (2..=4, r) if !(12..=14).contains(&r) => few,
        _ => many,
    };
    format!("{n} {form}")
}

/// Modal dialog with the app's card styling.
pub fn modal(id: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::new(id)).frame(
        egui::Frame::new()
            .fill(SURFACE)
            .stroke(Stroke::new(1.0_f32, BORDER))
            .corner_radius(12)
            .inner_margin(Margin::same(22))
            .shadow(egui::Shadow {
                offset: [0, 10],
                blur: 30,
                spread: 0,
                color: Color32::from_black_alpha(120),
            }),
    )
}
