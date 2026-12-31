use cpui::{Color, FontSet, Theme};

/// Colors matching CPUI's stock `Theme::light()` palette (no custom black override).
pub const BG: Color = Color::hex(0xFFFFFF);
pub const FG: Color = Color::hex(0x18181B);
pub const MUTED_BG: Color = Color::hex(0xF4F4F5);
pub const MUTED_FG: Color = Color::hex(0x6D6D76);
pub const BORDER: Color = Color::hex(0xE4E4E7);
pub const PRIMARY: Color = Color::hex(0x2563EB);
pub const PRIMARY_FG: Color = Color::hex(0xFFFFFF);
pub const DANGER: Color = Color::hex(0xDC2626);
pub const SUCCESS: Color = Color::hex(0x16A34A);
pub const SUCCESS_BG: Color = Color::hex(0x16A34A).alpha(0.10);
pub const WARNING: Color = Color::hex(0xD97706);
pub const WARNING_BG: Color = Color::hex(0xD97706).alpha(0.10);
pub const ROW_SELECTED: Color = Color::hex(0x2563EB).alpha(0.08);
pub const ROW_HOVER: Color = Color::hex(0xF4F4F5);

pub fn light_theme() -> Theme {
    Theme::light()
}

pub fn font_set_for_lang(lang_code: &str) -> FontSet {
    let mut set = FontSet::default();
    if lang_code.eq_ignore_ascii_case("zh") {
        set.cjk_language = Some("zh-CN".to_string());
    }
    set
}
