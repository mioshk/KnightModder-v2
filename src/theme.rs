//! 设计令牌：「石墨 + 冷光」的暗色系（空洞骑士）/「深红」系（丝之歌）。
//!
//! 三层表面（BG / PANEL / RAISED）+ 两层描边。主强调色随游戏切换：
//! 空洞骑士是冷蓝，丝之歌因封面红色占比高改为深红。下面这组 `*_CN` 常量是冷蓝原值，
//! 全局主题标志翻转后，`rgb()` / `rgba()` 会把冷蓝色板映射为对应的深红色板，
//! 因此界面代码只需照常写 `rgb(ACCENT)`，无需按游戏分支。图标仍走 `currentColor` 上色。

/// 界面字体：Windows 上优先雅黑（含中文），DirectWrite 会做缺字回退。
pub const UI_FONT: &str = "Microsoft YaHei UI";
/// 等宽字体，用于路径、版本号与日志。
pub const MONO_FONT: &str = "Cascadia Mono";

// 表面
pub const BG: u32 = 0x0A0C12;
pub const BG_SOFT: u32 = 0x0D1018;
pub const SIDEBAR: u32 = 0x0C0F17;
pub const PANEL: u32 = 0x121722;
pub const PANEL_HOVER: u32 = 0x18202E;
pub const RAISED: u32 = 0x1B2333;
pub const BORDER: u32 = 0x1F2836;
pub const BORDER_STRONG: u32 = 0x2E3A4E;

// 文字
pub const TEXT: u32 = 0xE9EEF8;
pub const TEXT_MUTED: u32 = 0x9AA7BF;
pub const TEXT_FAINT: u32 = 0x5F6C84;

// 强调
pub const ACCENT: u32 = 0x5B8CFF;
pub const ACCENT_HOVER: u32 = 0x7CA2FF;
pub const ACCENT_DEEP: u32 = 0x3C67DE;
pub const ACCENT_SOFT: u32 = 0x17243C;
pub const VIOLET: u32 = 0x9C7BFF;
pub const VIOLET_SOFT: u32 = 0x241C3D;
pub const CYAN: u32 = 0x43D3E8;
pub const CYAN_SOFT: u32 = 0x102B33;

// 语义
pub const SUCCESS: u32 = 0x45C98C;
pub const SUCCESS_SOFT: u32 = 0x12291F;
pub const WARNING: u32 = 0xE9B04C;
pub const WARNING_SOFT: u32 = 0x2B2314;
pub const DANGER: u32 = 0xF0616A;
pub const DANGER_DEEP: u32 = 0xCF414B;
pub const DANGER_SOFT: u32 = 0x2E181C;
pub const PINK: u32 = 0xF07FB4;
pub const PINK_SOFT: u32 = 0x2C1624;
pub const ORANGE: u32 = 0xF2995A;
pub const ORANGE_HOVER: u32 = 0xF7B66F;
pub const ORANGE_DEEP: u32 = 0xD8782F;
pub const ORANGE_SOFT: u32 = 0x2C1E12;
pub const TEAL: u32 = 0x3FD3C4;
pub const TEAL_SOFT: u32 = 0x0F2A29;

// 圆角
pub const R_SM: f32 = 6.0;
pub const R_MD: f32 = 8.0;
pub const R_LG: f32 = 12.0;
pub const R_XL: f32 = 16.0;

// 字号
pub const FS_XS: f32 = 11.0;
pub const FS_SM: f32 = 12.0;
pub const FS_BASE: f32 = 13.0;
pub const FS_LG: f32 = 15.0;
pub const FS_XL: f32 = 18.0;

// 布局
pub const SIDEBAR_W: f32 = 226.0;
pub const HEADER_H: f32 = 52.0;
/// 本地 / 在线模组页共用：详情卡宽度与列表间距，保证切页时宽度不跳。
/// 右侧详情抽屉：占满整列高度，宽度收窄后把空间还给列表。
pub const DETAIL_DRAWER_W: f32 = 360.0;
/// 自定义滚动条画在滚动容器右侧 10px 内，列表必须多留 6px，避免行尾状态/箭头贴住滚动条。
pub const SCROLL_GUTTER: f32 = 16.0;

/// 分类标签配色：按 XML 里的 `<TagsCN>` 关键字上色，让列表一眼分清类型。
/// 返回 (前景, 背景)。
pub fn tag_color(tag: &str) -> (u32, u32) {
    let tag = tag.trim();
    if tag.contains("BOSS") || tag.contains("Boss") || tag.contains("敌人") {
        (DANGER, DANGER_SOFT)
    } else if tag.contains("玩法") || tag.contains("挑战") {
        (VIOLET, VIOLET_SOFT)
    } else if tag.contains("装饰") || tag.contains("皮肤") || tag.contains("外观") {
        (PINK, PINK_SOFT)
    } else if tag.contains("前置") || tag.contains("依赖") {
        (TEAL, TEAL_SOFT)
    } else if tag.contains("工具") || tag.contains("辅助") || tag.contains("优化") {
        (ACCENT, ACCENT_SOFT)
    } else if tag.contains("音乐") || tag.contains("音频") {
        (CYAN, CYAN_SOFT)
    } else if tag.contains("地图") || tag.contains("场景") {
        (ORANGE, ORANGE_SOFT)
    } else {
        (TEXT_MUTED, RAISED)
    }
}

// ---------------- 丝之歌深红主题 ----------------
//
// 丝之歌封面红色占比高，整体改深红更协调。实现方式是包装 `rgb` / `rgba`：
// 全局标志翻转后，把冷蓝色板的每个值精确映射到深红对应值；语义色（成功/警告/危险等）
// 保持不变，避免"绿色=成功"这种语义被破坏。界面代码到处都是 `rgb(ACCENT)`，
// 只要把 import 从 gpui 换成这里的包装函数，切主题时无需改任何调用点。

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

/// true = 丝之歌深红主题。启动时按当前游戏设置，切换游戏时翻转。
static SILK_THEME: AtomicBool = AtomicBool::new(false);

// 圆形揭示窗口要和主窗口同时显示两个不同主题：全局标志保持旧主题，
// 当前渲染线程在 AppRoot::render 入口用这个覆盖值决定该窗口的配色。
thread_local! {
    static RENDER_THEME: Cell<Option<bool>> = const { Cell::new(None) };
}

/// 当前窗口这一帧使用的主题；没有覆盖时退回全局标志。
pub fn set_render_theme(silk: bool) {
    RENDER_THEME.set(Some(silk));
}

#[cfg(test)]
pub fn clear_render_theme() {
    RENDER_THEME.set(None);
}

fn active_is_silk() -> bool {
    RENDER_THEME.get().unwrap_or_else(is_silk_theme)
}

pub fn set_silk_theme(enabled: bool) {
    SILK_THEME.store(enabled, Ordering::Relaxed);
}

pub fn is_silk_theme() -> bool {
    SILK_THEME.load(Ordering::Relaxed)
}

/// 冷蓝 → 深红配色映射（精确值 → 精确值）。未列出的颜色原样返回。
fn silk_color(hex: u32) -> u32 {
    match hex {
        // 表面：冷蓝黑 → 暗红黑
        BG => 0x120B0E,
        BG_SOFT => 0x170D11,
        SIDEBAR => 0x140B0F,
        PANEL => 0x1D1014,
        PANEL_HOVER => 0x27151A,
        RAISED => 0x2A171C,
        BORDER => 0x341B21,
        BORDER_STRONG => 0x4A2830,
        // 文字：冷白 → 暖白（带一点红）
        TEXT => 0xF7EDF0,
        TEXT_MUTED => 0xBCA4AB,
        TEXT_FAINT => 0x866E76,
        // 强调：冷蓝 → 亮红；hover/深/软 配套
        ACCENT => 0xF2544E,
        ACCENT_HOVER => 0xFF746E,
        ACCENT_DEEP => 0xC93A3A,
        ACCENT_SOFT => 0x3A181D,
        // 副强调：紫 → 橙红
        VIOLET => 0xFF8A5B,
        VIOLET_SOFT => 0x3A1F17,
        // 青 → 琥珀（否则在深红底上突兀）
        CYAN => 0xF0B95B,
        CYAN_SOFT => 0x33260F,
        // 历史硬编码的冷蓝色值：一并转红，避免输入框光标、滚动条和筛选 hover 残留蓝色。
        0x4C8DFF => 0xF2544E,
        0x9AB4FF => 0xF7A8A0,
        0x20345A => 0x5A1F24,
        0x2A3D63 => 0x6A2A32,
        0x22324F => 0x5A2730,
        _ => hex,
    }
}

/// 按指定主题取色，不依赖全局标志或线程局部覆盖。
/// 圆形揭示窗口需要在主线程色板翻转前拿到「目标游戏」的描边色。
pub fn color_for(hex: u32, silk: bool) -> u32 {
    if silk {
        silk_color(hex)
    } else {
        hex
    }
}

/// 主题感知的 rgb：丝之歌主题下把冷蓝色板映射为深红。
pub fn rgb(hex: u32) -> gpui::Rgba {
    gpui::rgb(if active_is_silk() { silk_color(hex) } else { hex })
}

/// 主题感知的 rgba：只映射 RGB 部分，保留 alpha 字节。
pub fn rgba(hex: u32) -> gpui::Rgba {
    if !active_is_silk() {
        return gpui::rgba(hex);
    }
    let alpha = hex & 0xFF;
    let mapped = silk_color(hex >> 8) << 8 | alpha;
    gpui::rgba(mapped)
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn silk_mapping_only_touches_palette() {
        assert_ne!(silk_color(BG), BG);
        assert_ne!(silk_color(ACCENT), ACCENT);
        // 语义色不变
        assert_eq!(silk_color(SUCCESS), SUCCESS);
        assert_eq!(silk_color(DANGER), DANGER);
        // 未知色不变
        assert_eq!(silk_color(0x123456), 0x123456);
    }

    #[test]
    fn silk_theme_flag_toggles() {
        set_silk_theme(true);
        assert!(is_silk_theme());
        set_silk_theme(false);
        assert!(!is_silk_theme());
    }

    #[test]
    fn render_theme_override_controls_colors_without_global_flag() {
        // 只验证线程局部覆盖：另一个窗口可以保持全局旧主题。
        set_render_theme(true);
        assert!(active_is_silk());
        assert_eq!(rgb(ACCENT), gpui::rgb(0xF2544E));
        clear_render_theme();
    }
}
