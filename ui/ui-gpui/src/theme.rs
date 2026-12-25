//! The palettes of the design (the same values as `ui-egui/src/theme.rs` and the web UI's
//! `theme.css`), put into the component library's theme.

use application::usecases::ThemePreference;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Global, Hsla, WindowAppearance, px, rgb};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub bg: Hsla,
    pub surface: Hsla,
    pub chrome: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub accent_soft: Hsla,
    pub success: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    /// The fill of primary buttons: the light accent in both themes, so white text stays
    /// readable.
    pub primary: Hsla,
    pub sql_keyword: Hsla,
    pub sql_function: Hsla,
    pub sql_string: Hsla,
    pub sql_number: Hsla,
    pub sql_comment: Hsla,
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            bg: c(0xFFFFFF),
            surface: c(0xF6F7F9),
            chrome: c(0xF1F2F4),
            border: c(0xE4E6EB),
            border_strong: c(0xCBD0D8),
            text: c(0x20242C),
            text_muted: c(0x5F6572),
            text_faint: c(0x8A909C),
            accent: c(0x4C65D9),
            accent_text: c(0x3C54C4),
            accent_soft: c(0xEAF0FF),
            success: c(0x1D7052),
            danger: c(0xA93D3B),
            danger_soft: c(0xFFF0EF),
            warning: c(0x7D5A14),
            warning_soft: c(0xFFF7E6),
            primary: c(0x4C65D9),
            sql_keyword: c(0x0000C8),
            sql_function: c(0x785000),
            sql_string: c(0xA31515),
            sql_number: c(0x076E48),
            sql_comment: c(0x007000),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: c(0x1C1E23),
            surface: c(0x23252B),
            chrome: c(0x282A30),
            border: c(0x34373F),
            border_strong: c(0x555C69),
            text: c(0xE6E8ED),
            text_muted: c(0xA9AFBB),
            text_faint: c(0x7B8392),
            accent: c(0x8498FF),
            accent_text: c(0xA0B0FF),
            accent_soft: c(0x2A3555),
            success: c(0x6DC5A3),
            danger: c(0xE99793),
            danger_soft: c(0x3B292D),
            warning: c(0xE2B967),
            warning_soft: c(0x433A27),
            primary: c(0x4C65D9),
            sql_keyword: c(0x6CB0E8),
            sql_function: c(0xDCDCAA),
            sql_string: c(0xD89D85),
            sql_number: c(0xB5CEA8),
            sql_comment: c(0x86B36F),
        }
    }
}

impl Global for Palette {}

/// The palette of the theme in force.
pub fn palette(cx: &App) -> Palette {
    cx.try_global::<Palette>()
        .copied()
        .unwrap_or_else(Palette::light)
}

/// Whether the preference, on a system that looks like `appearance`, means the dark theme.
pub fn is_dark(preference: ThemePreference, appearance: WindowAppearance) -> bool {
    match preference {
        ThemePreference::Light => false,
        ThemePreference::Dark => true,
        ThemePreference::System => matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    }
}

/// The sizes of text, as in the web UI: what is read, what stands beside it and what only
/// labels it.
pub const BODY: f32 = 13.;
pub const SMALL: f32 = 12.;
pub const TINY: f32 = 11.;

/// Installs one of the two themes and redraws.
pub fn apply(dark: bool, cx: &mut App) {
    let p = if dark {
        Palette::dark()
    } else {
        Palette::light()
    };
    cx.set_global(p);
    let mode = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |t| {
        t.font_size = px(14.);
        t.mono_font_size = px(13.);
        t.radius = px(6.);
        t.radius_lg = px(12.);
        let white = c(0xFFFFFF);
        let clear = gpui_kit::transparent_black();
        let c = &mut t.colors;
        c.background = p.bg;
        c.foreground = p.text;
        c.border = p.border;
        c.input = p.border_strong;
        c.ring = p.accent;
        c.caret = p.text;
        c.selection = p.accent.opacity(0.25);
        c.muted = p.surface;
        c.muted_foreground = p.text_muted;
        c.accent = p.accent_soft;
        c.accent_foreground = p.text;
        c.link = p.accent_text;
        c.link_hover = p.accent_text;
        c.link_active = p.accent_text;
        c.primary = p.primary;
        c.primary_hover = p.primary.opacity(0.88);
        c.primary_active = p.primary.opacity(0.8);
        c.primary_foreground = white;
        c.button = p.bg;
        c.button_hover = p.surface;
        c.button_active = p.accent_soft;
        c.button_foreground = p.text;
        c.button_primary = p.primary;
        c.button_primary_hover = p.primary.opacity(0.88);
        c.button_primary_active = p.primary.opacity(0.8);
        c.button_primary_foreground = white;
        c.secondary = p.surface;
        c.secondary_hover = p.chrome;
        c.secondary_active = p.accent_soft;
        c.secondary_foreground = p.text;
        c.danger = p.danger;
        c.danger_foreground = if p.dark { p.bg } else { white };
        c.danger_hover = p.danger.opacity(0.88);
        c.danger_active = p.danger.opacity(0.8);
        c.warning = p.warning;
        c.success = p.success;
        c.popover = p.bg;
        c.popover_foreground = p.text;
        c.title_bar = p.chrome;
        c.title_bar_border = p.border;
        c.status_bar = p.chrome;
        c.status_bar_border = p.border;
        c.sidebar = p.surface;
        c.sidebar_foreground = p.text;
        c.sidebar_border = p.border;
        c.list = clear;
        c.list_hover = p.chrome;
        c.list_active = p.accent_soft;
        c.list_active_border = clear;
        c.table = p.bg;
        c.table_head = p.surface;
        c.table_head_foreground = p.text_muted;
        c.table_row_border = p.border;
        c.table_hover = p.surface;
        // Drawn over the cell, so it must let the text through.
        c.table_active = p.accent.opacity(0.1);
        c.table_active_border = p.accent;
        c.table_even = p.bg;
        // The editor and its gutter are part of the page.
        let mut highlight = (*t.highlight_theme).clone();
        highlight.style.editor_background = Some(p.bg);
        highlight.style.editor_foreground = Some(p.text);
        highlight.style.editor_gutter_background = Some(p.bg);
        highlight.style.editor_active_line = Some(p.surface.opacity(0.7));
        highlight.style.editor_line_number = Some(p.text_faint);
        highlight.style.editor_active_line_number = Some(p.text_muted);
        t.highlight_theme = std::sync::Arc::new(highlight);
    });
}
