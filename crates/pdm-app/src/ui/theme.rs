use cpui::{Color, FontSet, Theme};

/// Winc-inspired light palette ("Winc Day / 晴昼"):
/// soft cool gray window frame + crisp floating island card + refined blue accent.
pub const FRAME_BG: Color = Color::hex(0xE9EBEF);
pub const CARD_BG: Color = Color::hex(0xFBFBFC);
pub const BG: Color = Color::hex(0xFFFFFF);
pub const GROUP_BG: Color = Color::hex(0xF3F4F7);
pub const SEGMENT_TRACK: Color = Color::hex(0xEAECEF);
pub const SEGMENT_ACTIVE_BORDER: Color = Color::hex(0xD2D6DF);

pub const FG: Color = Color::hex(0x24272E);
pub const MUTED_BG: Color = Color::hex(0xF3F4F7);
pub const MUTED_FG: Color = Color::hex(0x5C6370);
pub const DIM_FG: Color = Color::hex(0x8E95A2);
pub const BORDER: Color = Color::hex(0xE0E3EA);
pub const CARD_BORDER: Color = Color::hex(0xD3D7E0);

pub const PRIMARY: Color = Color::hex(0x2B66D2);
pub const PRIMARY_FG: Color = Color::hex(0xFFFFFF);
pub const PRIMARY_BG: Color = Color::hex(0x2B66D2).alpha(0.10);
pub const DANGER: Color = Color::hex(0xC2373A);
pub const DANGER_BG: Color = Color::hex(0xC2373A).alpha(0.10);
pub const SUCCESS: Color = Color::hex(0x16805F);
pub const SUCCESS_BG: Color = Color::hex(0x16805F).alpha(0.10);
pub const WARNING: Color = Color::hex(0x9A6200);
pub const WARNING_BG: Color = Color::hex(0x9A6200).alpha(0.10);

pub const ROW_SELECTED: Color = Color::hex(0x2B66D2).alpha(0.09);
pub const ROW_HOVER: Color = Color::hex(0x24272E).alpha(0.04);

pub fn light_theme() -> Theme {
    let base = Theme::light().with_accent(PRIMARY);
    Theme {
        background: FRAME_BG,
        foreground: FG,
        surface: BG,
        muted: MUTED_BG,
        muted_foreground: MUTED_FG,
        border: BORDER,
        border_strong: CARD_BORDER,
        danger: DANGER,
        success: SUCCESS,
        warning: WARNING,
        selection: Color::hex(0xC9DCFA),
        radius_sm: 5.0,
        radius: 7.0,
        radius_lg: 10.0,
        ..base
    }
}

pub fn font_set_for_lang(lang_code: &str) -> FontSet {
    let mut set = FontSet::default();
    if lang_code.eq_ignore_ascii_case("zh") {
        set.cjk_language = Some("zh-CN".to_string());
    }
    set
}
