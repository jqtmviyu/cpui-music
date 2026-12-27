//! 主题构造：浅色/深色两套配色，支持整片背景跟随封面主色（保留可读的按钮与文字对比度）。

use cpui::{Color, Theme};

use crate::ports::ThemeMode;

/// 固定强调色（未开启封面动态取色时使用）。
pub const STATIC_ACCENT: [u8; 3] = [0x25, 0x63, 0xEB];

pub fn appearance_for(mode: ThemeMode) -> cpui::Appearance {
    match mode {
        ThemeMode::Auto => cpui::Appearance::System,
        ThemeMode::Light => cpui::Appearance::Light,
        ThemeMode::Dark => cpui::Appearance::Dark,
    }
}

/// 构造指定深/浅色与背景色的主题；强调色用随深浅主题反转的中性黑白（按钮/进度条/当前曲目跟随主题），不用固定彩色。
pub fn theme_for(dark: bool, bg_seed: Option<[u8; 3]>) -> Theme {
    let base = if dark { Theme::dark() } else { Theme::light() };
    let accent = if dark { Color::hex(0xF4F4F5) } else { Color::hex(0x27272A) };
    let base = base.with_font_size(13.0).with_accent(accent);
    let mut theme = match bg_seed {
        None => base,
        Some(rgb) => apply_background_tint(base, dark, rgb),
    };
    // theme.row_height 控制下拉框/右键菜单项高度：30px；曲目列表行高在 ui.list().row_height(54) 单独指定
    theme.row_height = 30.0;
    theme.motion = 0.0;
    theme
}

fn apply_background_tint(base: Theme, dark: bool, rgb: [u8; 3]) -> Theme {
    // 保持色相不变，把饱和度与明度压到适合铺满整窗的范围（深色 L≈0.17–0.22，浅色 L≈0.91–0.95）
    let (h, s0, _) = rgb_to_hsv(rgb[0], rgb[1], rgb[2]);
    let s = if dark { s0.clamp(0.25, 0.65) } else { s0.clamp(0.22, 0.60) };
    let l_bg = if dark { 0.20 } else { 0.935 };
    let v_bg = if dark { l_bg + s * 0.5 } else { l_bg * 1.05 };
    let bg = hsv_color(h, s * 0.85, v_bg.clamp(0.0, 1.0));
    if !dark {
        // 浅色下再做轻微白色混合，让界面清爽不刺眼
        return tint_light(base, bg);
    }
    tint_dark(base, bg)
}

fn tint_dark(base: Theme, bg: Color) -> Theme {
    let foreground = Color::hex(0xF4F4F5);
    let muted_fg = foreground.mix(bg, 0.32);
    let surface = bg.mix(Color::hex(0xffffff), 0.035);
    let muted = bg.mix(Color::hex(0xffffff), 0.075);
    let secondary = bg.mix(Color::hex(0xffffff), 0.11);
    let border = bg.mix(Color::hex(0xffffff), 0.12);
    Theme {
        background: bg,
        surface,
        muted,
        secondary,
        secondary_foreground: foreground,
        border,
        border_strong: bg.mix(Color::hex(0xffffff), 0.24),
        foreground,
        muted_foreground: muted_fg,
        tooltip: foreground,
        tooltip_foreground: bg,
        ..base
    }
}

fn tint_light(base: Theme, bg: Color) -> Theme {
    let bg = bg.mix(Color::hex(0xffffff), 0.25);
    let foreground = Color::hex(0x18181B);
    // 卡片只比背景亮一点（18% 白），保持同色系层次；muted 面板只做 4% 提亮，避免大面积发白，
    // 同时 muted_foreground 用更深的墨色补偿对比度，保证在背景、卡片、muted 三种底上都 ≥4.5。
    let surface = bg.mix(Color::hex(0xffffff), 0.18);
    let muted = bg.mix(Color::hex(0xffffff), 0.04);
    let muted_fg = Color::hex(0x2D2D36);
    Theme {
        background: bg,
        surface,
        muted,
        secondary: bg.mix(Color::hex(0xffffff), 0.08),
        secondary_foreground: foreground,
        border: bg.mix(Color::hex(0x18181b), 0.10),
        border_strong: bg.mix(Color::hex(0x18181b), 0.22),
        foreground,
        muted_foreground: muted_fg,
        tooltip: foreground,
        tooltip_foreground: bg,
        ..base
    }
}

fn rgb_to_hsv(r8: u8, g8: u8, b8: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r8 as f32 / 255.0, g8 as f32 / 255.0, b8 as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d + 6.0) % 6.0 / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn hsv_color(h: f32, s: f32, v: f32) -> Color {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    let (r, g, b) = match (i as i32).rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    Color { r, g, b, a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_background_tints_whole_window_but_keeps_default_accent() {
        let plain = theme_for(true, None);
        let tinted = theme_for(true, Some([220, 30, 30]));
        // 动态取色改的是窗口底色与面板色，按钮/进度条的 accent 仍是默认蓝
        assert_eq!(tinted.accent, plain.accent);
        assert_ne!(theme_for(false, None).accent, theme_for(true, None).accent, "accent differs between light and dark");
        assert_ne!(tinted.background, plain.background);
        assert!(tinted.background.r > tinted.background.b, "red cover produces red-tinted dark background: {:?}", tinted.background);
        assert!(tinted.is_dark(), "dark tinted background stays dark enough for light text");
        let light_tinted = theme_for(false, Some([220, 30, 30]));
        assert!(light_tinted.background.r > light_tinted.background.b);
        assert!(!light_tinted.is_dark(), "light tinted background stays light enough for dark text");
    }
}
