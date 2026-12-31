use cpui::{Color, FontSet, Theme};

/// Semantic colors matching the original `src/index.css` light neutral palette.
pub const BG: Color = Color::hex(0xFFFFFF);
pub const FG: Color = Color::hex(0x171717);
pub const MUTED_BG: Color = Color::hex(0xF5F5F5);
pub const MUTED_FG: Color = Color::hex(0x737373);
pub const BORDER: Color = Color::hex(0xE5E5E5);
pub const PRIMARY: Color = Color::hex(0x171717);
pub const PRIMARY_FG: Color = Color::hex(0xFAFAFA);
pub const DANGER: Color = Color::hex(0xDC2626);
pub const SUCCESS: Color = Color::hex(0x109478);
pub const SUCCESS_BG: Color = Color::hex(0x109478).alpha(0.10);
pub const WARNING: Color = Color::hex(0xCA8A04);
pub const WARNING_BG: Color = Color::hex(0xCA8A04).alpha(0.10);
pub const ROW_SELECTED: Color = Color::hex(0xF2F2F2);
pub const ROW_HOVER: Color = Color::hex(0xF8F8F8);

pub fn light_theme() -> Theme {
    let mut t = Theme::light();
    t.background = BG;
    t.foreground = FG;
    t.surface = BG;
    t.muted = MUTED_BG;
    t.muted_foreground = MUTED_FG;
    t.border = BORDER;
    t.accent = PRIMARY;
    t.accent_foreground = PRIMARY_FG;
    t.danger = DANGER;
    t.success = SUCCESS;
    t.warning = WARNING;
    t.font_size = 13.0;
    t.font_size_sm = 12.0;
    t.control_height_sm = 28.0;
    t.control_height = 32.0;
    t
}

pub fn font_set_for_lang(lang_code: &str) -> FontSet {
    let mut set = FontSet::default();
    if lang_code.eq_ignore_ascii_case("zh") {
        set.cjk_language = Some("zh-CN".to_string());
    }
    set
}
