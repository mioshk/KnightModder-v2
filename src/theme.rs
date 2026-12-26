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

// 表面：保持空洞骑士原有冷蓝黑配色，不随 SpaceKnife 改色。
pub const BG: u32 = 0x0A0C12;
pub const BG_SOFT: u32 = 0x0D1018;
pub const SIDEBAR: u32 = 0x0C0F17;
pub const PANEL: u32 = 0x121722;
pub const PANEL_HOVER: u32 = 0x18202E;
pub const RAISED: u32 = 0x1B2333;
pub const BORDER: u32 = 0x1F2836;
pub const BORDER_STRONG: u32 = 0x2E3A4E;
/// 输入框底：沿用空洞骑士原始深色。
pub const FIELD: u32 = 0x0A0C12;
/// 菜单、提示卡与对话框的浮层底。
pub const OVERLAY: u32 = 0x121722;
/// 禁用实心按钮底。
pub const ACTIVE: u32 = 0x0D1018;

// 文字：保持空洞骑士原始冷白 / 冷灰层级。
pub const TEXT: u32 = 0xE9EEF8;
pub const TEXT_MUTED: u32 = 0x9AA7BF;
pub const TEXT_FAINT: u32 = 0x5F6C84;
pub const TEXT_DISABLED: u32 = 0x5F6C84;
pub const ON_ACCENT: u32 = 0xFFFFFF;

// 强调：空洞骑士冷蓝原值。
pub const ACCENT: u32 = 0x5B8CFF;
pub const ACCENT_HOVER: u32 = 0x7CA2FF;
pub const ACCENT_DEEP: u32 = 0x3C67DE;
pub const ACCENT_SOFT: u32 = 0x17243C;
pub const ACCENT_SOFT_HOVER: u32 = 0x2B4376;
pub const VIOLET: u32 = 0x9C7BFF;
pub const VIOLET_SOFT: u32 = 0x241C3D;
pub const CYAN: u32 = 0x43D3E8;
pub const CYAN_SOFT: u32 = 0x102B33;

// 语义色：空洞骑士原值。
pub const SUCCESS: u32 = 0x45C98C;
pub const SUCCESS_SOFT: u32 = 0x12291F;
pub const SUCCESS_SOFT_HOVER: u32 = 0x215940;
/// 在线页「已安装」状态：绿色实心 + 深色字，避免深绿底看不清。
pub const INSTALLED_BG: u32 = SUCCESS;
pub const INSTALLED_FG: u32 = 0x08120D;
pub const WARNING: u32 = 0xE9B04C;
pub const WARNING_SOFT: u32 = 0x2B2314;
pub const WARNING_SOFT_HOVER: u32 = 0x644D25;
/// 实色按钮：安装（亮蓝）/ 更新（橙），两套主题共用，不参与丝之歌映射。
pub const INSTALL_BG: u32 = 0x2E7DFF;
pub const INSTALL_BG_HOVER: u32 = 0x4A91FF;
pub const WARNING_BTN_BG: u32 = 0xE07B1F;
pub const WARNING_BTN_BG_HOVER: u32 = 0xF08E2E;
/// 插件中心「扫码下载」按钮（青色）：云端获取，与蓝色「打开插件」、绿色「安装插件」区分。
pub const DOWNLOAD_BTN_BG: u32 = 0x0E93A8;
pub const DOWNLOAD_BTN_BG_HOVER: u32 = 0x15A8BF;
/// 插件中心「安装插件」按钮（绿）：本地新增/安装。
pub const PLUGIN_ADD_BTN_BG: u32 = 0x178A5E;
pub const PLUGIN_ADD_BTN_BG_HOVER: u32 = 0x1FA16F;
pub const DANGER: u32 = 0xF0616A;
pub const DANGER_DEEP: u32 = 0xCF414B;
pub const DANGER_SOFT: u32 = 0x2E181C;
pub const DANGER_SOFT_HOVER: u32 = 0x682E33;
pub const PINK: u32 = 0xF07FB4;
pub const PINK_SOFT: u32 = 0x2C1624;
pub const ORANGE: u32 = 0xF2995A;
pub const ORANGE_HOVER: u32 = 0xF7B66F;
pub const ORANGE_DEEP: u32 = 0xD8782F;
pub const ORANGE_SOFT: u32 = 0x2C1E12;
pub const TEAL: u32 = 0x3FD3C4;
pub const TEAL_SOFT: u32 = 0x0F2A29;

/// 滚动条滑块：保持原冷蓝半透明观感所需的底色。
pub const SCROLL_THUMB: u32 = 0x9AB4FF;
pub const SCROLL_THUMB_HOVER: u32 = 0xB8C8FF;

// ---------------- 细节 UI 固定语义色 ----------------
//
// 标签、状态胶囊与实色按钮的颜色含义固定，不参与丝之歌主题映射：
// 绿色永远是「已启用 / 已安装 / 已是最新」，琥珀永远是「可更新」，
// 红色永远是「危险 / 删除」，蓝色是「安装 / 打开」，青色是「大小 / 下载」，
// 主题色只负责选中行、当前筛选胶囊与聚焦描边等「当前位置」提示。
pub const ST_GREEN: u32 = 0x3DDC97;
pub const ST_GREEN_BG: u32 = 0x0F3826;
pub const ST_GREEN_BD: u32 = 0x1C9668;
pub const ST_AMBER: u32 = 0xFFBC4A;
pub const ST_AMBER_BG: u32 = 0x3B2A0B;
pub const ST_AMBER_BD: u32 = 0x94691A;
pub const ST_RED: u32 = 0xFF6470;
pub const ST_RED_BG: u32 = 0x40161E;
pub const ST_RED_BD: u32 = 0x9C3540;
pub const ST_BLUE: u32 = 0x5FA6FF;
pub const ST_BLUE_BG: u32 = 0x132A55;
pub const ST_BLUE_BD: u32 = 0x3565C2;
pub const ST_VIOLET: u32 = 0xB58CFF;
pub const ST_VIOLET_BG: u32 = 0x2A1C56;
pub const ST_VIOLET_BD: u32 = 0x6446C6;
pub const ST_CYAN: u32 = 0x35DFF5;
pub const ST_CYAN_BG: u32 = 0x0B3442;
pub const ST_CYAN_BD: u32 = 0x18829B;
pub const ST_TEAL: u32 = 0x2FE3D0;
pub const ST_TEAL_BG: u32 = 0x0A3635;
pub const ST_TEAL_BD: u32 = 0x14827A;
pub const ST_PINK: u32 = 0xFF78BC;
pub const ST_PINK_BG: u32 = 0x3D132F;
pub const ST_PINK_BD: u32 = 0x9E3C73;
pub const ST_ORANGE: u32 = 0xFF9647;
pub const ST_ORANGE_BG: u32 = 0x421E09;
pub const ST_ORANGE_BD: u32 = 0xA55520;
/// 大小标签：低饱和钢蓝，与版本号、分类柔色错开。
pub const ST_SIZE: u32 = 0x7FA8BA;
pub const ST_SIZE_BG: u32 = 0x131F27;
pub const ST_SIZE_BD: u32 = 0x29414D;
/// 本地状态弱化色：保留色相但降低饱和与亮度，不抢 Mod 名。
pub const ST_SOFT_GREEN: u32 = 0x4AD9A2;
pub const ST_SOFT_GREEN_BG: u32 = 0x0D3327;
pub const ST_SOFT_GREEN_BD: u32 = 0x1F855E;
pub const ST_SOFT_AMBER: u32 = 0xF6B24F;
pub const ST_SOFT_AMBER_BG: u32 = 0x35240A;
pub const ST_SOFT_AMBER_BD: u32 = 0x8C641B;
/// 收藏按钮：未收藏灰空心星 / 已收藏琥珀实色底 + 深色实心星。
pub const FAV_STAR_IDLE: u32 = 0x6B7890;
pub const FAV_ON_TOP: u32 = 0xF5C065;
pub const FAV_ON_BOTTOM: u32 = 0xDE982B;
pub const FAV_ON_BORDER: u32 = 0xFFD28A;
pub const FAV_ON_FG: u32 = 0x241405;
/// 详情右侧悬浮操作栏尺寸。
pub const RAIL_W_COLLAPSED: f32 = 40.0;
pub const RAIL_W_EXPANDED: f32 = 186.0;
/// 折叠态操作栏按钮高度（完整圆角矩形，不触底，在 44px 底栏内上下居中）。
pub const RAIL_BTN_H: f32 = 32.0;
/// 展开浮层高度。
pub const RAIL_H: f32 = 28.0;
/// 操作栏中性图标色：与「总是翻译」开关同色（主题强调色 ACCENT），丝之歌在 silk_color 里同步映射。
pub const RAIL_ICON: u32 = 0x5B8CFF;
/// 翻译悬浮按钮：默认贴右边缘半隐藏。
pub const TRANSLATE_FAB_SIZE: f32 = 46.0;
pub const TRANSLATE_EDGE_PEEK: f32 = 23.0;

/// 实色按钮渐变端点（固定语义色，不随主题映射）。
pub const BTN_BLUE_TOP: u32 = 0x6098FF;
pub const BTN_BLUE_BOTTOM: u32 = 0x2E78F2;
pub const BTN_BLUE_HOVER_TOP: u32 = 0x74A6FF;
pub const BTN_BLUE_HOVER_BOTTOM: u32 = 0x4A8CFF;
pub const BTN_BLUE_BORDER: u32 = 0x93BAFF8C;
pub const BTN_BLUE_SHADOW: u32 = 0x2E78F252;
pub const BTN_BLUE_SHADOW_HOVER: u32 = 0x2E78F26B;
pub const BTN_AMBER_TOP: u32 = 0xF7AA4B;
pub const BTN_AMBER_BOTTOM: u32 = 0xE27D1F;
pub const BTN_AMBER_HOVER_TOP: u32 = 0xFFB65E;
pub const BTN_AMBER_HOVER_BOTTOM: u32 = 0xF08E2E;
pub const BTN_AMBER_BORDER: u32 = 0xFFD39680;
pub const BTN_AMBER_SHADOW: u32 = 0xE27D1F4D;
pub const BTN_AMBER_SHADOW_HOVER: u32 = 0xE27D1F66;
/// 琥珀实色按钮使用深色文字与图标，解决白字对比度不足。
pub const BTN_AMBER_FG: u32 = 0x241405;
pub const BTN_RED_TOP: u32 = 0xEA5B65;
pub const BTN_RED_BOTTOM: u32 = 0xCE3A46;
pub const BTN_RED_HOVER_TOP: u32 = 0xF56E77;
pub const BTN_RED_HOVER_BOTTOM: u32 = 0xDC4853;
pub const BTN_RED_BORDER: u32 = 0xFFA0A873;
pub const BTN_RED_SHADOW: u32 = 0xCE3A4647;
pub const BTN_CYAN_TOP: u32 = 0x1FBBD2;
pub const BTN_CYAN_BOTTOM: u32 = 0x0D8EA3;
pub const BTN_CYAN_HOVER_TOP: u32 = 0x2CCBDF;
pub const BTN_CYAN_HOVER_BOTTOM: u32 = 0x15A0B6;
pub const BTN_CYAN_BORDER: u32 = 0x93EEFA73;
pub const BTN_GREEN_TOP: u32 = 0x25AE78;
pub const BTN_GREEN_BOTTOM: u32 = 0x15895B;
pub const BTN_GREEN_HOVER_TOP: u32 = 0x2DC288;
pub const BTN_GREEN_HOVER_BOTTOM: u32 = 0x1B9E6B;
pub const BTN_GREEN_BORDER: u32 = 0x96F0CD6B;
/// 加载中（安装中）按钮：压暗蓝，与可点击的亮蓝区分。
pub const BTN_LOADING_TOP: u32 = 0x3F74CC;
pub const BTN_LOADING_BOTTOM: u32 = 0x2B5EB1;
pub const BTN_LOADING_BORDER: u32 = 0x93BAFF59;

/// 标签圆角 / 高度：与 `docs/detail-ui-preview.html` 保持一致。
pub const TAG_H: f32 = 21.0;
pub const TAG_R: f32 = 6.0;
pub const STATUS_H: f32 = 23.0;
pub const CHIP_H: f32 = 30.0;

/// 给主题感知色附加 alpha，低 8 位保持透明度。
pub const fn with_alpha(hex: u32, alpha: u8) -> u32 {
    (hex << 8) | alpha as u32
}

// 圆角：2 / 4 / 6 / 8，与 SpaceKnife radius.xs..lg 一致。
pub const R_SM: f32 = 4.0;
pub const R_MD: f32 = 6.0;
pub const R_LG: f32 = 8.0;
pub const R_XL: f32 = 8.0;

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
/// 右侧详情抽屉：占满整列高度，加宽以容纳更舒展的 README / 译文阅读宽度。
pub const DETAIL_DRAWER_W: f32 = 440.0;
/// 插件独立页面顶部宿主返回栏高度（WebView 从它下方开始覆盖内容区）。
/// 按钮 pt(14) + 高 32 = 46，余下 16px 作为按钮与插件内容之间的固定间距。
pub const PLUGIN_WEB_BACK_H: f32 = 104.0;
/// 自定义滚动条画在滚动容器右侧 10px 内，列表必须多留 6px，避免行尾状态/箭头贴住滚动条。
pub const SCROLL_GUTTER: f32 = 16.0;

/// 分类标签配色：按标签关键字上色，让列表一眼分清类型；没有命中关键字的标签也会
/// 按文字稳定分配一个彩色方案，保证每个标签都有颜色而不是灰色。返回 (前景, 背景)。
pub fn tag_color(tag: &str) -> (u32, u32) {
    let tag = tag.trim();
    let lower = tag.to_lowercase();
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
    } else if tag.contains("多版本") {
        (ORANGE, ORANGE_SOFT)
    } else if tag.contains("版本管理") {
        (WARNING, WARNING_SOFT)
    } else if lower.contains("steam") {
        (CYAN, CYAN_SOFT)
    } else if lower.contains("custom knight") {
        (VIOLET, VIOLET_SOFT)
    } else {
        const FALLBACK: &[(u32, u32)] = &[
            (ACCENT, ACCENT_SOFT),
            (VIOLET, VIOLET_SOFT),
            (CYAN, CYAN_SOFT),
            (ORANGE, ORANGE_SOFT),
            (PINK, PINK_SOFT),
            (TEAL, TEAL_SOFT),
            (WARNING, WARNING_SOFT),
        ];
        let hash = tag
            .bytes()
            .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
        FALLBACK[hash % FALLBACK.len()]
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

/// 当前帧渲染使用的主题（圆形揭示过渡期间以线程局部覆盖为准）。
pub fn current_theme_is_silk() -> bool {
    active_is_silk()
}

/// 冷蓝 → 深红配色映射（精确值 → 精确值）。未列出的颜色原样返回。
fn silk_color(hex: u32) -> u32 {
    match hex {
        // 表面：冷蓝黑 → 暗红黑（恢复空洞骑士原值后再映射）
        BG | FIELD => 0x120B0E,
        BG_SOFT | ACTIVE => 0x170D11,
        SIDEBAR => 0x140B0F,
        PANEL | OVERLAY => 0x1D1014,
        PANEL_HOVER => 0x27151A,
        RAISED => 0x2A171C,
        BORDER => 0x341B21,
        BORDER_STRONG => 0x4A2830,
        // 文字：冷白 → 暖白（带一点红）
        TEXT => 0xF7EDF0,
        TEXT_MUTED => 0xBCA4AB,
        TEXT_FAINT | TEXT_DISABLED => 0x866E76,
        // 收藏按钮未收藏星标：冷蓝灰 → 丝之歌暖灰，避免暗红底上残留冷蓝。
        FAV_STAR_IDLE => 0xA38B93,
        // 强调：冷蓝 → 亮红；hover/深/软 配套
        ACCENT => 0xF2544E,
        ACCENT_HOVER => 0xFF746E,
        ACCENT_DEEP => 0xC93A3A,
        ACCENT_SOFT => 0x3A181D,
        ACCENT_SOFT_HOVER => 0x712A2C,
        // 副强调：紫 → 橙红，青 → 天蓝
        VIOLET => 0xFF8A5B,
        VIOLET_SOFT => 0x3A1F17,
        CYAN => 0x72C6F2,
        CYAN_SOFT => 0x132836,
        // 详情操作栏中性图标（RAIL_ICON）与 ACCENT 同值，随上面的 ACCENT 映射为丝之歌强调色。
        // 语义色：空洞骑士绿/金保持不变语义；丝之歌改用莓果粉 / 柔橙，去掉绿金紫。
        SUCCESS => 0xEC6F8E,
        SUCCESS_SOFT => 0x31171F,
        SUCCESS_SOFT_HOVER => 0x562834,
        INSTALLED_FG => 0x280C14,
        WARNING => 0xFF9A6B,
        WARNING_SOFT => 0x38201A,
        WARNING_SOFT_HOVER => 0x5E372A,
        // 滚动条亮蓝 → 暗红亮色
        SCROLL_THUMB_HOVER => 0xFFC0B8,
        // 方案卡主题令牌：HK 蓝灰 → SS 莓果红棕（与组件库 --profile-* 一致）
        0x171A21 => 0x211216,
        0x2A2F3A => 0x341B21,
        0x3A4150 => 0x4A2830,
        0xE6E8EC => 0xF7EDF0,
        0x9AA3B2 => 0xBCA4AB,
        // 历史硬编码的冷蓝色值：一并转红，避免旧输入框光标等残留蓝色。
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

/// 不随丝之歌主题映射的原始颜色：用于“通过/已应用”状态点等必须保持空洞骑士绿的元素。
pub fn raw_rgb(hex: u32) -> gpui::Rgba {
    gpui::rgb(hex)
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
        // 语义色：丝之歌换成莓果粉 / 柔橙，危险红保持不变
        assert_eq!(silk_color(SUCCESS), 0xEC6F8E);
        assert_eq!(silk_color(WARNING), 0xFF9A6B);
        assert_eq!(silk_color(DANGER), DANGER);
        assert_eq!(silk_color(CYAN), 0x72C6F2);
        // 未知色不变
        assert_eq!(silk_color(0x123456), 0x123456);
        // 方案卡令牌：SS 莓果红棕配色
        assert_eq!(silk_color(0x171A21), 0x211216);
        assert_eq!(silk_color(0x2A2F3A), 0x341B21);
        assert_eq!(silk_color(0x3A4150), 0x4A2830);
        assert_eq!(silk_color(0xE6E8EC), 0xF7EDF0);
        assert_eq!(silk_color(0x9AA3B2), 0xBCA4AB);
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
