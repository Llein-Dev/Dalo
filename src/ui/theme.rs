//! Hệ thống giao diện và bảng màu chủ đề cho Zalux (GPUI).
//!
//! Hỗ trợ đầy đủ 2 bảng màu **Obsidian Dark** và **Light**, chuyển đổi tức thì
//! cùng với đồng bộ `gpui_component::ThemeMode`.

use gpui::{App, Hsla, Window};
use gpui_component::{Theme, ThemeMode};

/// Chuyển mã màu RGB 24-bit (vd `0x070a10`) thành `gpui::Hsla` (alpha = 1.0).
#[inline]
pub fn hex(v: u32) -> Hsla {
    gpui::rgb(v).into()
}

/// Chuyển mã màu RGB 24-bit kèm độ mờ `a` (`0.0..=1.0`) thành `gpui::Hsla`.
#[inline]
pub fn hexa(v: u32, a: f32) -> Hsla {
    let mut c = gpui::rgb(v);
    c.a = a.clamp(0.0, 1.0);
    c.into()
}

/// Bảng màu toàn cục Zalux (Neutral Charcoal Dark & Clean Light).
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub is_dark: bool,
    pub bg: Hsla,
    pub bg2: Hsla,
    pub rail: Hsla,
    pub rail_fg: Hsla,
    pub rail_hover: Hsla,
    pub rail_active: Hsla,
    pub rail_active_border: Hsla,
    pub panel2: Hsla,
    pub chat_bg: Hsla,
    pub surface: Hsla,
    pub surface2: Hsla,
    pub surface3: Hsla,
    pub glass: Hsla,
    pub border: Hsla,
    pub line_soft: Hsla,
    pub border_strong: Hsla,
    pub pinned_bg: Hsla,
    pub composer_bg: Hsla,
    pub hover_subtle: Hsla,
    pub text: Hsla,
    pub text2: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent2: Hsla,
    pub accent_fg: Hsla,
    pub accent_soft: Hsla,
    pub accent_ink: Hsla,
    pub badge: Hsla,
    pub green: Hsla,
    pub green_hover: Hsla,
    pub mine: Hsla,
    pub mine_border: Hsla,
    pub danger: Hsla,
    pub danger_hover: Hsla,
    pub star: Hsla,
    pub amber: Hsla,
    pub overlay: Hsla,
}

/// Alias tương thích cho các module tham chiếu `ThemePalette`.
#[allow(dead_code)]
pub type ThemePalette = Palette;

/// Kiểm tra chuỗi cấu hình theme có đang là chế độ sáng (`"light"`) hay không.
#[inline]
pub fn is_light_theme(theme: &str) -> bool {
    theme.trim().eq_ignore_ascii_case("light")
}

/// Bảng màu Neutral Charcoal Dark (mặc định — phẳng, dịu mắt, hairline 1px).
pub fn dark_palette() -> Palette {
    Palette {
        is_dark: true,
        bg: hex(0x0d0e11),
        bg2: hex(0x13151a),
        rail: hex(0x0b0c0f),
        rail_fg: hex(0x8e95a3),
        rail_hover: hexa(0xffffff, 0.065),
        rail_active: hexa(0x3b82f6, 0.16),
        rail_active_border: hexa(0x60a5fa, 0.24),
        panel2: hex(0x16181e),
        chat_bg: hex(0x0f1115),
        surface: hex(0x171920),
        surface2: hex(0x1e212a),
        surface3: hex(0x272b36),
        glass: hex(0x16181e),
        border: hexa(0xffffff, 0.09),
        line_soft: hexa(0xffffff, 0.055),
        border_strong: hexa(0xffffff, 0.16),
        pinned_bg: hex(0x151820),
        composer_bg: hex(0x14161c),
        hover_subtle: hexa(0xffffff, 0.055),
        text: hex(0xf1f3f7),
        text2: hex(0xc2c8d4),
        muted: hex(0x949cab),
        faint: hex(0x7c8494),
        accent: hex(0x2563eb),
        accent2: hex(0x3b82f6),
        accent_fg: hex(0x7cb9ff),
        accent_soft: hexa(0x3b82f6, 0.15),
        accent_ink: hex(0xffffff),
        badge: hex(0xe5484d),
        green: hex(0x16a34a),
        green_hover: hex(0x15803d),
        mine: hex(0x1b3459),
        mine_border: hexa(0x60a5fa, 0.20),
        danger: hex(0xdc2626),
        danger_hover: hex(0xb91c1c),
        star: hex(0xeab954),
        amber: hex(0xf59e0b),
        overlay: hexa(0x050608, 0.64),
    }
}

/// Bảng màu giao diện Sáng (Light Theme — tương phản đạt chuẩn WCAG AA).
pub fn light_palette() -> Palette {
    Palette {
        is_dark: false,
        bg: hex(0xf4f4f2),
        bg2: hex(0xffffff),
        rail: hex(0x0068ff),
        rail_fg: hexa(0xffffff, 0.86),
        rail_hover: hexa(0xffffff, 0.15),
        rail_active: hexa(0xffffff, 0.22),
        rail_active_border: hexa(0xffffff, 0.24),
        panel2: hex(0xf7f7f5),
        chat_bg: hex(0xecebe7),
        surface: hex(0xffffff),
        surface2: hex(0xf4f4f2),
        surface3: hex(0xe8e8e5),
        glass: hex(0xffffff),
        border: hexa(0x0f172a, 0.10),
        line_soft: hexa(0x0f172a, 0.06),
        border_strong: hexa(0x0f172a, 0.18),
        pinned_bg: hex(0xf5f6f8),
        composer_bg: hex(0xffffff),
        hover_subtle: hexa(0x0f172a, 0.055),
        text: hex(0x111827),
        text2: hex(0x374151),
        muted: hex(0x525866),
        faint: hex(0x646b7a),
        accent: hex(0x0068ff),
        accent2: hex(0x1877ff),
        accent_fg: hex(0x0056d6),
        accent_soft: hexa(0x0068ff, 0.10),
        accent_ink: hex(0xffffff),
        badge: hex(0xdc2626),
        green: hex(0x16a34a),
        green_hover: hex(0x15803d),
        mine: hex(0xe6f0ff),
        mine_border: hexa(0x0068ff, 0.16),
        danger: hex(0xd92d20),
        danger_hover: hex(0xb42318),
        star: hex(0xd97706),
        amber: hex(0xd97706),
        overlay: hexa(0x0f172a, 0.42),
    }
}

/// Trả về bảng màu ứng với `shell_settings.theme` (`"light"` | `"dark"` | `"system"`).
pub fn palette(theme: &str) -> Palette {
    if is_light_theme(theme) {
        light_palette()
    } else {
        dark_palette()
    }
}

/// Cỡ chữ tin nhắn (px) theo `shell_settings.font_size` (`"small"` | `"medium"` | `"large"`).
#[inline]
pub fn msg_font_px(size: &str) -> f32 {
    match size.trim().to_ascii_lowercase().as_str() {
        "sm" | "small" => 13.0,
        "lg" | "large" => 16.0,
        _ => 14.0,
    }
}

/// Đồng bộ chế độ sáng/tối của `gpui_component::Theme` khớp với `shell_settings.theme`.
///
/// An toàn để gọi nhiều lần: chỉ gọi `Theme::change` khi `mode` thực sự thay đổi
/// nhằm tránh làm mới cửa sổ thừa mỗi frame.
pub fn sync_gpui_component_theme(theme: &str, window: Option<&mut Window>, cx: &mut App) {
    let target = if is_light_theme(theme) {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    let needs_change = cx
        .try_global::<Theme>()
        .map(|t| t.mode != target)
        .unwrap_or(true);
    if needs_change {
        Theme::change(target, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_switches_dark_and_light() {
        let d = palette("dark");
        let l = palette("light");
        assert!(d.is_dark);
        assert!(!l.is_dark);
        assert_ne!(d.bg, l.bg);
        assert_ne!(d.chat_bg, l.chat_bg);
        assert_ne!(d.mine, l.mine);
    }

    #[test]
    fn msg_font_px_maps_sizes() {
        assert_eq!(msg_font_px("small"), 13.0);
        assert_eq!(msg_font_px("medium"), 14.0);
        assert_eq!(msg_font_px("large"), 16.0);
        assert_eq!(msg_font_px(""), 14.0);
    }

    #[test]
    fn hex_and_hexa_preserve_alpha() {
        let opaque = hex(0x0b7cff);
        assert!((opaque.a - 1.0).abs() < 1e-4);
        let soft = hexa(0x0b7cff, 0.16);
        assert!((soft.a - 0.16).abs() < 1e-4);
    }
}
