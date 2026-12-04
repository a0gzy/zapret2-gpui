//! Colors and the small building blocks every screen is laid out from.

use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, linear_color_stop, linear_gradient, point, px, rgb, AnyElement, App, BoxShadow, Div,
    FontWeight, Hsla, Rgba, SharedString,
};

pub const BG: u32 = 0x0d0f12;
pub const SIDEBAR: u32 = 0x101317;
pub const SURFACE: u32 = 0x161a1f;
pub const RAISED: u32 = 0x1d2228;
pub const HOVER: u32 = 0x252b33;
pub const BORDER: u32 = 0x262c34;
pub const BORDER_SOFT: u32 = 0x1c2127;
pub const TEXT: u32 = 0xe8ebef;
pub const TEXT_2: u32 = 0x9fa7b2;
pub const TEXT_3: u32 = 0x66707c;
pub const GOOD: u32 = 0x4ccf8f;
pub const WARN: u32 = 0xe8b05a;
pub const BAD: u32 = 0xee6b63;
/// Text on an accent-filled control.
pub const ON_ACCENT: u32 = 0x071311;

/// Accent choices offered in Settings: (stored value, name, color).
pub const ACCENTS: [(&str, &str, u32); 6] = [
    ("#4FC1A6", "Бирюзовый", 0x4fc1a6),
    ("#5B9DF0", "Синий", 0x5b9df0),
    ("#7CC46A", "Зелёный", 0x7cc46a),
    ("#E0A050", "Янтарный", 0xe0a050),
    ("#E57A8E", "Розовый", 0xe57a8e),
    ("#9B8CF2", "Фиолетовый", 0x9b8cf2),
];

static ACCENT: AtomicU32 = AtomicU32::new(0x4fc1a6);

/// Current accent color.
pub fn accent() -> u32 {
    ACCENT.load(Ordering::Relaxed)
}

fn parse_accent(value: Option<&str>) -> u32 {
    value
        .and_then(|v| u32::from_str_radix(v.trim().trim_start_matches('#'), 16).ok())
        .filter(|v| *v <= 0xff_ffff)
        .unwrap_or(ACCENTS[0].2)
}

/// Applies the dark theme and the accent to the component library, so its
/// switches, inputs and scrollbars match the hand-drawn parts.
pub fn apply(accent_setting: Option<&str>, cx: &mut App) {
    let accent = parse_accent(accent_setting);
    ACCENT.store(accent, Ordering::Relaxed);
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(8.0);
        theme.background = rgb(BG).into();
        theme.foreground = rgb(TEXT).into();
        theme.muted = rgb(RAISED).into();
        theme.muted_foreground = rgb(TEXT_2).into();
        theme.border = rgb(BORDER).into();
        theme.input = rgb(BORDER).into();
        theme.ring = rgb(accent).into();
        theme.caret = rgb(accent).into();
        theme.selection = tint(accent, 0.30);
        theme.primary = rgb(accent).into();
        theme.primary_hover = tint(accent, 0.88);
        theme.primary_active = tint(accent, 0.78);
        theme.primary_foreground = rgb(ON_ACCENT).into();
        theme.secondary = rgb(RAISED).into();
        theme.secondary_hover = rgb(HOVER).into();
        theme.secondary_foreground = rgb(TEXT).into();
        theme.accent = rgb(HOVER).into();
        theme.accent_foreground = rgb(TEXT).into();
        theme.popover = rgb(RAISED).into();
        theme.popover_foreground = rgb(TEXT).into();
        theme.switch = rgb(0x3a424d).into();
        theme.title_bar = rgb(SIDEBAR).into();
        theme.title_bar_border = rgb(BORDER_SOFT).into();
        theme.scrollbar = Hsla::transparent_black();
        theme.scrollbar_thumb = tint(TEXT_3, 0.45);
        theme.scrollbar_thumb_hover = tint(TEXT_2, 0.6);
    });
}

pub fn color(hex: u32) -> Rgba {
    rgb(hex)
}

/// `hex` with the given opacity, for tinted fills and soft borders.
pub fn tint(hex: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(hex).into();
    color.a = alpha;
    color
}

/// Soft colored light around an element.
pub fn glow(hex: u32, alpha: f32, radius: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: tint(hex, alpha),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(radius),
        spread_radius: px(0.0),
        inset: false,
    }]
}

/// A bordered panel: the unit every screen is laid out from.
pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_5()
        .rounded(px(14.0))
        .bg(color(SURFACE))
        .border_1()
        .border_color(color(BORDER_SOFT))
}

/// A card washed with a color from its top-left corner.
pub fn hero_card(hex: u32, strength: f32) -> Div {
    card()
        .bg(linear_gradient(
            135.0,
            linear_color_stop(tint(hex, strength), 0.0),
            linear_color_stop(tint(SURFACE, 1.0), 0.62),
        ))
        .border_color(tint(hex, 0.22 + strength))
}

/// Inner tile on a card.
pub fn tile() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded(px(10.0))
        .bg(color(RAISED))
}

/// Small upper-case caption above a card's main line.
pub fn caps(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(color(TEXT_3))
        .child(text.into())
}

pub fn title(text: impl Into<SharedString>, size: f32) -> Div {
    div()
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(TEXT))
        .child(text.into())
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.5))
        .line_height(px(20.0))
        .text_color(color(TEXT_2))
        .child(text.into())
}

pub fn faint(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(color(TEXT_3))
        .child(text.into())
}

/// Monospace text for addresses, secrets and engine arguments.
pub fn mono(text: impl Into<SharedString>) -> Div {
    div()
        .font_family("Consolas")
        .text_size(px(13.0))
        .text_color(color(TEXT))
        .child(text.into())
}

/// Rounded status label, e.g. "ВКЛ" or "Администратор".
pub fn pill(text: impl Into<SharedString>, hex: u32) -> Div {
    div()
        .flex_none()
        .px_2()
        .py(px(2.0))
        .rounded(px(999.0))
        .bg(tint(hex, 0.14))
        .border_1()
        .border_color(tint(hex, 0.40))
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(color(hex))
        .child(text.into())
}

/// Small filled circle used as a status light.
pub fn dot(hex: u32) -> Div {
    div()
        .size(px(8.0))
        .rounded(px(4.0))
        .bg(color(hex))
        .shadow(glow(hex, 0.55, 6.0))
        .flex_none()
}

fn button_base(text: SharedString) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .px_4()
        .h(px(34.0))
        .rounded(px(9.0))
        .text_size(px(13.5))
        .cursor_pointer()
        .child(text)
}

/// Filled accent button. Give it an id and a click handler at the call site.
pub fn primary_button(text: impl Into<SharedString>) -> Div {
    let accent = accent();
    button_base(text.into())
        .bg(color(accent))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(color(ON_ACCENT))
        .shadow(glow(accent, 0.28, 14.0))
        .hover(move |s| s.bg(tint(accent, 0.86)))
}

/// Neutral outlined button.
pub fn button(text: impl Into<SharedString>) -> Div {
    button_base(text.into())
        .bg(color(RAISED))
        .border_1()
        .border_color(color(BORDER))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color(TEXT))
        .hover(|s| s.bg(color(HOVER)))
}

/// Outlined button for actions that remove or reset something.
pub fn danger_button(text: impl Into<SharedString>) -> Div {
    button_base(text.into())
        .bg(tint(BAD, 0.10))
        .border_1()
        .border_color(tint(BAD, 0.45))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color(BAD))
        .hover(|s| s.bg(tint(BAD, 0.2)))
}

/// A button that cannot be pressed right now: same shape, no handler.
pub fn disabled_button(text: impl Into<SharedString>) -> Div {
    button_base(text.into())
        .cursor_default()
        .bg(color(RAISED))
        .border_1()
        .border_color(color(BORDER_SOFT))
        .text_color(color(TEXT_3))
}

/// Inline text link.
pub fn link(text: impl Into<SharedString>) -> Div {
    let accent = accent();
    div()
        .flex_none()
        .text_size(px(13.0))
        .text_color(color(accent))
        .cursor_pointer()
        .hover(|s| s.text_color(color(TEXT)))
        .child(text.into())
}

/// A pick that can be on or off, e.g. a service in a catalog. Give it an
/// id and a click handler at the call site.
pub fn chip(text: impl Into<SharedString>, on: bool) -> Div {
    let accent = accent();
    let base = div()
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .px_3()
        .h(px(28.0))
        .rounded(px(999.0))
        .border_1()
        .text_size(px(12.5))
        .cursor_pointer();
    if on {
        base.bg(tint(accent, 0.16))
            .border_color(tint(accent, 0.55))
            .text_color(color(TEXT))
            .font_weight(FontWeight::SEMIBOLD)
            .child(Icon::new(IconName::Check).size_3())
            .child(text.into())
    } else {
        base.bg(color(RAISED))
            .border_color(color(BORDER))
            .text_color(color(TEXT_2))
            .hover(|s| s.bg(color(HOVER)).text_color(color(TEXT)))
            .child(text.into())
    }
}

/// One option of a segmented control; wrap several in [`segments`].
pub fn segment(text: impl Into<SharedString>, active: bool) -> Div {
    let base = div()
        .px_3()
        .h(px(28.0))
        .flex()
        .items_center()
        .rounded(px(7.0))
        .text_size(px(13.0))
        .cursor_pointer()
        .child(text.into());
    if active {
        base.bg(color(HOVER))
            .text_color(color(TEXT))
            .font_weight(FontWeight::SEMIBOLD)
    } else {
        base.text_color(color(TEXT_2))
            .hover(|s| s.text_color(color(TEXT)))
    }
}

/// The track that holds [`segment`]s.
pub fn segments() -> Div {
    div()
        .flex_none()
        .flex()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(color(BG))
        .border_1()
        .border_color(color(BORDER))
}

/// Colored notice at the top of a screen or inside a card.
pub fn banner(title: impl Into<SharedString>, text: impl Into<SharedString>, hex: u32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .px_4()
        .py_3()
        .rounded(px(12.0))
        .bg(tint(hex, 0.09))
        .border_1()
        .border_color(tint(hex, 0.38))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(TEXT))
                .child(title.into()),
        )
        .child(muted(text))
}

/// Thin horizontal separator inside a card.
pub fn divider() -> Div {
    div().h(px(1.0)).w_full().bg(color(BORDER_SOFT))
}

/// A setting: name and explanation on the left, its control on the right.
pub fn setting_row(
    name: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    control: impl IntoElement,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color(TEXT))
                        .child(name.into()),
                )
                .child(faint(hint)),
        )
        .child(div().flex_none().child(control))
}

/// Card heading: title, optional explanation, optional control on the right.
pub fn header(
    name: impl Into<SharedString>,
    hint: Option<SharedString>,
    control: Option<AnyElement>,
) -> Div {
    let mut text = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(title(name, 16.0));
    if let Some(hint) = hint {
        text = text.child(faint(hint));
    }
    let mut row = div().flex().items_start().gap_4().child(text);
    if let Some(control) = control {
        row = row.child(div().flex_none().child(control));
    }
    row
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

/// A list that scrolls inside itself, with a scrollbar, once it is taller
/// than `max_h`: long lists must not stretch the page without end. `id`
/// has to be unique on the screen.
pub fn scroll_box(
    id: impl Into<gpui_kit::ElementId>,
    max_h: f32,
) -> gpui_kit::component::scroll::Scrollable<Div> {
    use gpui_kit::component::scroll::ScrollableElement;
    div()
        .flex()
        .flex_col()
        .max_h(px(max_h))
        .pr_3()
        .overflow_y_scrollbar()
        .id(id)
}
