use cpui::{Color, FontSet, IconName, Style, Theme, Ui};

/// Winc exact window chrome geometry (from `winc-theme/src/lib.rs`).
pub const ISLAND_MARGIN: f32 = 6.0;
pub const TOP_BAR_H: f32 = 40.0;
pub const STATUS_BAR_H: f32 = 26.0;
pub const RADIUS_ISLAND: f32 = 10.0;
pub const RADIUS_ROW: f32 = 6.0;

/// Winc Day ("晴昼") exact light palette tokens.
pub const FRAME_BG: Color = Color::hex(0xE9EBEF);
pub const CARD_BG: Color = Color::hex(0xFFFFFF);
pub const BG: Color = Color::hex(0xFFFFFF);
pub const GROUP_BG: Color = Color::hex(0xF5F6F8);
pub const SEGMENT_TRACK: Color = Color::hex(0xECEEF2);
pub const SEGMENT_ACTIVE_BORDER: Color = Color::hex(0xD5D9E2);

pub const FG: Color = Color::hex(0x24272E);
pub const MUTED_BG: Color = Color::hex(0xF1F2F5);
pub const MUTED_FG: Color = Color::hex(0x5C6370);
pub const DIM_FG: Color = Color::hex(0x949BA7);
pub const BORDER: Color = Color::hex(0xE7E9EF);
pub const CARD_BORDER: Color = Color::hex(0x000000).alpha(0.06);

pub const PRIMARY: Color = Color::hex(0x2B66D2);
pub const PRIMARY_FG: Color = Color::hex(0xFFFFFF);
pub const PRIMARY_BG: Color = Color::hex(0x2B66D2).alpha(0.09);
pub const DANGER: Color = Color::hex(0xC2373A);
pub const DANGER_BG: Color = Color::hex(0xC2373A).alpha(0.10);
pub const CLOSE_HOVER_BG: Color = Color::hex(0xE81123);
pub const SUCCESS: Color = Color::hex(0x16805F);
pub const SUCCESS_BG: Color = Color::hex(0x16805F).alpha(0.10);
pub const WARNING: Color = Color::hex(0x9A6200);
pub const WARNING_BG: Color = Color::hex(0x9A6200).alpha(0.10);

pub const ROW_SELECTED: Color = Color::hex(0xEBF1FB);
pub const ROW_HOVER: Color = Color::hex(0x24272E).alpha(0.04);
pub const NAV_ACTIVE: Color = Color::hex(0x24272E).alpha(0.075);

pub fn light_theme() -> Theme {
    let base = Theme::light().with_accent(PRIMARY).with_font_size(12.5);
    Theme {
        background: FRAME_BG,
        foreground: FG,
        surface: BG,
        muted: MUTED_BG,
        muted_foreground: MUTED_FG,
        border: BORDER,
        border_strong: Color::hex(0xD5D9E2),
        secondary: GROUP_BG,
        secondary_foreground: FG,
        danger: DANGER,
        success: SUCCESS,
        warning: WARNING,
        selection: Color::hex(0xC9DCFA),
        radius_sm: 5.0,
        radius: 6.0,
        radius_lg: 10.0,
        control_height_sm: 26.0,
        control_height: 28.0,
        control_height_lg: 34.0,
        row_height: 30.0,
        spacing: 8.0,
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

/// Winc-style borderless window controls (`—`, `□`, `×`) rendered inside the island card's
/// `TOP_BAR_H` row on Windows and Linux. On macOS, native traffic lights sit on the left.
pub fn winc_window_controls(ui: &mut Ui<'_>, show_min_max: bool) {
    #[cfg(not(target_os = "macos"))]
    {
        let maximized = ui.window_maximized();
        let locale = ui.locale();
        ui.container(Style::row().items_center().gap(2))
            .children(|ui| {
                if show_min_max {
                    if winc_chrome_btn(ui, IconName::Minus, locale.minimize, false) {
                        ui.minimize_window();
                    }
                    let (max_icon, max_label) = if maximized {
                        (IconName::WindowRestore, locale.restore)
                    } else {
                        (IconName::WindowMaximize, locale.maximize)
                    };
                    // Mark with `.maximize_button()` so Windows 11 exposes native Snap Layouts
                    // when hovering over the maximize button, matching standard OS windows.
                    if ui
                        .button(max_label)
                        .ghost()
                        .small()
                        .icon(max_icon)
                        .icon_only()
                        .icon_size(12)
                        .w(28)
                        .tooltip(max_label)
                        .maximize_button()
                        .clicked()
                    {
                        ui.set_window_maximized(!maximized);
                    }
                }
                if winc_chrome_btn(ui, IconName::Close, locale.close, true) {
                    ui.request_close();
                }
            });
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (ui, show_min_max);
    }
}

#[cfg(not(target_os = "macos"))]
fn winc_chrome_btn(ui: &mut Ui<'_>, icon: IconName, tip: &str, is_close: bool) -> bool {
    let base = Style::row().w(28).h(26).center().rounded(RADIUS_ROW);
    let (_, resp) = ui
        .container(base)
        .hover(|s| {
            if is_close {
                s.bg(CLOSE_HOVER_BG.alpha(0.16))
            } else {
                s.bg(ROW_HOVER)
            }
        })
        .children_with_response(|ui| {
            ui.icon(icon).size(12).text_color(FG);
        });
    ui.tooltip(&resp, tip);
    resp.clicked()
}

/// Compact Winc icon-only top/status bar button (`26×26` rounded hover pill with tooltip).
pub fn winc_icon_btn(ui: &mut Ui<'_>, icon: IconName, tip: &str, size: f32) -> bool {
    let (_, resp) = ui
        .container(Style::row().w(size).h(size).center().rounded(RADIUS_ROW))
        .hover(|s| s.bg(ROW_HOVER))
        .children_with_response(|ui| {
            ui.icon(icon).size(14).text_color(MUTED_FG);
        });
    ui.tooltip(&resp, tip);
    resp.clicked()
}
