//! 设计令牌：「石墨 + 冷光」的暗色系。
//!
//! 三层表面（BG / PANEL / RAISED）+ 两层描边，主强调色是冷蓝，副强调是紫与青；
//! 彩色只出现在「有语义的地方」（分类标签、状态、进度、封面），大面积保持中性，
//! 否则界面会花。图标统一 16×16 描边、走 `currentColor` 上色。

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
pub const DANGER_SOFT: u32 = 0x2E181C;
pub const DANGER_HOVER: u32 = 0x3A1E23;
pub const PINK: u32 = 0xF07FB4;
pub const PINK_SOFT: u32 = 0x2C1624;
pub const ORANGE: u32 = 0xF2995A;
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
pub const FS_TITLE: f32 = 24.0;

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
