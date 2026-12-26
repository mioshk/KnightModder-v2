//! 空洞骑士 / 丝之歌本地模组页共用的控件与选区核心。
//!
//! 样式一律以空洞骑士本地页为准；两个页面只传入游戏专属数据、路径和回调，
//! 不再各写一套「安装 / 打开 / 编辑 / 启停 / 删除」按钮。

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, BoxShadow, Context, Div,
    MouseButton, MouseDownEvent, FontWeight, MouseMoveEvent, MouseUpEvent, Pixels, SharedString,
    Stateful, Window,
};

use crate::app::AppRoot;
use crate::backend::launch;
use crate::backend::mods::ModSource;
use crate::theme::*;
use crate::widgets::{
    btn_danger_soft_sm, btn_detail_link, btn_detail_link_disabled, btn_grid_disabled, btn_grid_icon,
    btn_icon, btn_row_icon, btn_sm_icon, btn_sort_small, col, filter_checkbox, icon,
    icon_tag, icon_tile, meta_source, muted, rail_button, row, status_off, status_soft_on,
    title as title_text, tone_label, Btn, RailKind, Tone,
};

/// 两个本地页共用的「多选」复选框：开启后单击只加选，不打开详情抽屉。
pub(crate) fn multi_select_checkbox(checked: bool, id: &'static str) -> Stateful<Div> {
    div()
        .h(px(32.))
        .flex()
        .items_center()
        .gap(px(7.))
        .px(px(11.))
        .rounded(px(8.))
        .border_1()
        .border_color(match checked {
            true => raw_rgb(ST_GREEN),
            false => rgb(BORDER_STRONG),
        })
        .bg(match checked {
            true => raw_rgb(ST_GREEN_BG),
            false => rgb(PANEL),
        })
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(match checked {
            true => raw_rgb(ST_GREEN),
            false => rgb(TEXT_MUTED),
        })
        .hover(|s| s.bg(rgb(PANEL_HOVER)))
        .child(filter_checkbox(checked))
        .child(if checked { "多选中" } else { "多选" })
        .id(id)
}

/// 右键快捷操作提示：底栏里的一行纯文字，不带边框/底色/图标。
pub(crate) fn right_click_hint() -> Div {
    div()
        .flex_shrink_0()
        .text_size(px(FS_BASE))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ACCENT))
        .child("提示：右键模组可快速启停")
}

/// 两个本地页共用的安装来源标识（详情页用）：柔色徽章，只去掉图标。
pub(crate) fn source_badge(source: ModSource) -> AnyElement {
    match source {
        ModSource::OneClick => tone_label("一键安装", Tone::Blue).into_any_element(),
        ModSource::Manual => tone_label("手动安装", Tone::Neutral).into_any_element(),
    }
}

/// 两个本地页共用的安装来源元信息（列表第二行用）：纯文字、不带底色与描边。
pub(crate) fn source_meta(source: ModSource) -> AnyElement {
    match source {
        ModSource::OneClick => meta_source("一键安装").into_any_element(),
        ModSource::Manual => meta_source("手动安装").into_any_element(),
    }
}

/// 底栏的统一容器样式。
pub(crate) fn bottom_bar(pad: Pixels, _compact: bool) -> Div {
    // 高度固定：批量按钮出现/消失只改变内容，不再挤压列表造成行位跳变。
    row()
        .gap(px(8.))
        .flex_nowrap()
        .overflow_hidden()
        .items_center()
        .flex_shrink_0()
        .h(px(50.))
        .px(pad)
        .py(px(8.))
        .border_t_1()
        .border_color(rgb(BORDER))
}

/// 列表空状态：图标 + 说明文字，两个页面共用空洞骑士的样式。
pub(crate) fn empty_list(message: impl Into<SharedString>) -> Div {
    col()
        .gap(px(6.))
        .p(px(28.))
        .items_center()
        .child(icon("box", 26., BORDER_STRONG))
        .child(muted(message))
}

/// 详情空状态：占位块 + 标题 + 说明文字。
pub(crate) fn empty_detail(
    heading: impl Into<SharedString>,
    message: impl Into<SharedString>,
) -> Div {
    col()
        .gap(px(8.))
        .p(px(8.))
        .items_center()
        .child(icon_tile("?", 44.))
        .child(title_text(heading))
        .child(muted(message))
}

/// 顶部「手动安装Mod」按钮：文字、图标、配色都只在这里定义一次，
/// 与后面的「打开模组目录」保持同一套次级按钮配色。
pub(crate) fn install_files_button(id: &'static str) -> Stateful<Div> {
    btn_icon("手动安装Mod", "box", Btn::Subtle).id(id)
}

/// 详情卡 2×2 网格里的「打开」：文案精简为 2 字。
pub(crate) fn open_mod_folder_button(id: &'static str) -> Stateful<Div> {
    btn_grid_icon("打开", "folder").id(id)
}

/// 详情卡轻量操作区的「打开」：无框文字链，减少按钮堆叠感。
pub(crate) fn open_mod_folder_link(id: &'static str) -> Stateful<Div> {
    btn_detail_link("打开", "folder").id(id)
}

/// 顶部「打开模组目录」按钮，紧跟在「手动安装Mod」后面。
pub(crate) fn mod_dir_button(id: &'static str) -> Stateful<Div> {
    btn_icon("打开模组目录", "folder", Btn::Subtle).id(id)
}

/// 详情卡 2×2 网格里的「编辑配置文件」：有文件时可直接打开，没有文件时保持中性灰禁用态。
/// 两个页面共用同一套文字、图标、颜色和点击行为。
pub(crate) fn config_file_button(
    file: Option<PathBuf>,
    id: &'static str,
    cx: &mut Context<AppRoot>,
) -> AnyElement {
    if let Some(file) = file {
        btn_grid_icon("编辑配置", "sliders")
            .flex_1()
            .id(id)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Err(e) = launch::open_path(&file) {
                    this.state.show_error("无法打开配置文件", e);
                } else {
                    this.state
                        .log_info(format!("已打开配置文件：{}", file.display()));
                }
                cx.notify();
            }))
            .into_any_element()
    } else {
        btn_grid_disabled("编辑配置", "sliders")
            .flex_1()
            .id(id)
            .into_any_element()
    }
}

/// 详情卡轻量操作区的「编辑配置文件」：有文件时可直接打开，没有文件时保持中性灰禁用态。
pub(crate) fn config_file_link_button(
    file: Option<PathBuf>,
    id: &'static str,
    cx: &mut Context<AppRoot>,
) -> AnyElement {
    if let Some(file) = file {
        btn_detail_link("编辑配置", "sliders")
            .flex_1()
            .id(id)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Err(e) = launch::open_path(&file) {
                    this.state.show_error("无法打开配置文件", e);
                } else {
                    this.state
                        .log_info(format!("已打开配置文件：{}", file.display()));
                }
                cx.notify();
            }))
            .into_any_element()
    } else {
        btn_detail_link_disabled("编辑配置", "sliders")
            .flex_1()
            .id(id)
            .into_any_element()
    }
}

/// 详情卡底栏的「启用 / 停用」开关：已启用为绿色实心开关，已停用为灰色虚位。
pub(crate) fn detail_switch(enabled: bool, id: &'static str) -> Stateful<Div> {
    let label = if enabled { "已启用" } else { "已停用" };
    let (fg, track) = if enabled {
        (raw_rgb(ST_GREEN), raw_rgb(ST_GREEN))
    } else {
        (rgb(TEXT_FAINT), rgb(RAISED))
    };
    let knob = div()
        .size(px(16.))
        .rounded_full()
        .bg(if enabled { raw_rgb(0xFFFFFF) } else { raw_rgb(TEXT_FAINT) })
        .flex_shrink_0();
    let mut switch = row()
        .id(id)
        .h(px(28.))
        .gap(px(7.))
        .cursor_pointer()
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .whitespace_nowrap()
        .flex_shrink_0();
    switch = if enabled {
        switch.child(
            row()
                .w(px(34.))
                .h(px(20.))
                .px(px(2.))
                .rounded_full()
                .bg(track)
                .justify_end()
                .child(knob),
        )
    } else {
        switch.child(
            row()
                .w(px(34.))
                .h(px(20.))
                .px(px(2.))
                .rounded_full()
                .border_1()
                .border_color(rgb(BORDER_STRONG))
                .bg(track)
                .justify_start()
                .child(knob),
        )
    };
    switch.child(label)
}

/// 详情卡底栏的「删除」：28px 柔红按钮（两个页面共用的 id 由调用方传入）。
pub(crate) fn delete_button(id: &'static str) -> Stateful<Div> {
    btn_danger_soft_sm("删除", "trash").id(id)
}

/// 详情卡底栏的「笔记」入口：小号柔紫文字按钮，放在标签行/README 行，不占用操作区。
pub(crate) fn note_button(id: &'static str) -> Stateful<Div> {
    btn_grid_icon("笔记", "book").id(id)
}

/// 详情底部操作栏按钮：默认完整显示图标 + 文字，不再依赖悬停展开。
pub(crate) fn detail_rail_button(
    cx: &mut Context<AppRoot>,
    hovered: Option<&'static str>,
    key: &'static str,
    label: impl Into<SharedString>,
    icon_name: &'static str,
    kind: RailKind,
    is_logo: bool,
    expand_right: bool,
) -> Stateful<Div> {
    let _ = (cx, hovered, expand_right);
    rail_button(label, icon_name, kind, is_logo, true, expand_right).id(key)
}

/// 详情左下角翻译入口的展示状态。
#[derive(Clone, Copy)]
pub(crate) struct TranslateRailState {
    pub hovered: bool,
    pub translating: bool,
    pub showing_translated: bool,
    pub auto: bool,
    /// 相对详情抽屉左下角的 (left, bottom) 像素位置。
    pub pos: (f32, f32),
}

/// 翻译按钮默认停在左边缘、竖直居中。
pub(crate) fn default_translate_pos(viewport_h: f32) -> (f32, f32) {
    (0.0, ((viewport_h - 122.0) / 2.0).max(70.0))
}

/// 详情顶部固定的翻译控件：一个「翻译说明 / 显示原文」按钮 + 「总是翻译」开关，固定显示在 Mod 名上方。
pub(crate) fn detail_translate_rail<F, G>(
    cx: &mut Context<AppRoot>,
    state: TranslateRailState,
    on_translate: F,
    on_toggle_auto: G,
) -> AnyElement
where
    F: Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static,
    G: Fn(&mut AppRoot, &mut Context<AppRoot>) + 'static,
{
    let _ = (state.hovered, state.pos);
    let showing = state.showing_translated;
    let translating = state.translating;
    let active = showing || translating;
    let label = if translating {
        "翻译中…"
    } else if showing {
        "显示原文"
    } else {
        "翻译说明"
    };
    let on_translate = std::rc::Rc::new(on_translate);
    let on_toggle_auto = std::rc::Rc::new(on_toggle_auto);
    // 未翻译：与工具条中性按钮一致（上亮下暗渐变 + BORDER_STRONG 边 + 悬停主题色描边）；
    // 已翻译 / 翻译中：柔色强调（ACCENT_SOFT 底 + 主题色描边 + ACCENT_HOVER 字），不再用高饱和实色。
    let translate_btn = div()
        .id("detail-translate-btn")
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .gap(px(6.))
        .h(px(28.))
        .px(px(11.))
        .rounded(px(7.))
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(RAISED), 0.),
            linear_color_stop(rgb(PANEL), 1.),
        ))
        .text_color(rgb(TEXT))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .cursor_pointer()
        .when(active, |d| {
            d.bg(rgb(ACCENT_SOFT))
                .border_color(rgba(with_alpha(ACCENT, 0x73)))
                .text_color(rgb(ACCENT_HOVER))
        })
        .hover(|s| {
            if active {
                s.bg(rgb(ACCENT_SOFT_HOVER))
                    .border_color(rgba(with_alpha(ACCENT_HOVER, 0xA6)))
            } else {
                s.bg(rgb(PANEL_HOVER)).border_color(rgb(ACCENT))
            }
        })
        .child(if active {
            icon("swap", 13., ACCENT_HOVER)
        } else {
            icon("swap", 13., TEXT_MUTED)
        })
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| on_translate(this, cx)));

    let toggle_track = div()
        .w(px(28.))
        .h(px(16.))
        .rounded_full()
        .flex()
        .items_center()
        .px(px(2.))
        .when(state.auto, |t| t.justify_end().bg(rgb(ACCENT)))
        .when(!state.auto, |t| {
            t.justify_start()
                .bg(rgb(RAISED))
                .border_1()
                .border_color(rgb(BORDER_STRONG))
        })
        .child(
            div()
                .size(px(10.))
                .rounded_full()
                .flex_shrink_0()
                .bg(if state.auto {
                    raw_rgb(0xFFFFFF)
                } else {
                    rgb(TEXT_MUTED)
                }),
        );
    let auto_btn = div()
        .id("detail-translate-auto")
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(px(6.))
        .h(px(28.))
        .px(px(9.))
        .rounded(px(7.))
        .border_1()
        .border_color(rgb(BORDER_STRONG))
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(RAISED), 0.),
            linear_color_stop(rgb(PANEL), 1.),
        ))
        .text_color(rgb(TEXT_MUTED))
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .when(state.auto, |d| {
            d.bg(rgb(ACCENT_SOFT))
                .border_color(rgba(with_alpha(ACCENT, 0x73)))
                .text_color(rgb(TEXT))
        })
        .hover(|s| {
            s.bg(if state.auto {
                rgb(ACCENT_SOFT_HOVER)
            } else {
                rgb(PANEL_HOVER)
            })
        })
        .child("总是翻译")
        .child(toggle_track)
        .on_click(cx.listener(move |this, _, _, cx| on_toggle_auto(this, cx)));

    div()
        .w_full()
        .flex_shrink_0()
        .pl(px(14.))
        // 右侧给详情右上角的「笔记」按钮预留位置，两者同处一行。
        .pr(px(66.))
        .pt(px(10.))
        // 底部留出余量，避免翻译按钮直接贴住下方正文 / 图片。
        .pb(px(8.))
        .child(
            row()
                .w_full()
                .gap(px(8.))
                .items_center()
                .child(translate_btn)
                .child(auto_btn),
        )
        .into_any_element()
}

/// 详情右侧悬浮操作栏的「打开 Mod 文件夹」。
pub(crate) fn detail_rail_folder(
    cx: &mut Context<AppRoot>,
    hovered: Option<&'static str>,
    key: &'static str,
    dir: PathBuf,
    expand_right: bool,
) -> Stateful<Div> {
    detail_rail_button(
        cx,
        hovered,
        key,
        "打开",
        "folder",
        RailKind::Normal,
        false,
        expand_right,
    )
    .on_click(cx.listener(move |this, _, _, cx| {
        this.open_in_shell(Some(dir.clone()), "Mod 文件夹");
        cx.notify();
    }))
}

/// 详情右侧悬浮操作栏的「编辑配置」，无配置文件时保持收起/禁用外观。
pub(crate) fn detail_rail_config(
    cx: &mut Context<AppRoot>,
    hovered: Option<&'static str>,
    key: &'static str,
    file: Option<PathBuf>,
    expand_right: bool,
) -> Stateful<Div> {
    let btn = detail_rail_button(
        cx,
        hovered,
        key,
        "编辑配置",
        "sliders",
        RailKind::Normal,
        false,
        expand_right,
    );
    match file {
        Some(file) => btn.on_click(cx.listener(move |this, _, _, cx| {
            if let Err(e) = launch::open_path(&file) {
                this.state.show_error("无法打开配置文件", e);
            } else {
                this.state
                    .log_info(format!("已打开配置文件：{}", file.display()));
            }
            cx.notify();
        })),
        None => btn.opacity(0.55),
    }
}

/// 批量「删除」按钮。
pub(crate) fn batch_remove_button(id: &'static str) -> Stateful<Div> {
    btn_sm_icon("批量删除", "trash", Btn::Danger).id(id)
}

/// 批量启用 / 批量停用按钮。
pub(crate) fn batch_toggle_button(text: &'static str, id: &'static str) -> Stateful<Div> {
    btn_sm_icon(text, "power", Btn::Subtle).id(id)
}

/// 批量启用按钮。
pub(crate) fn batch_enable_button(id: &'static str) -> Stateful<Div> {
    batch_toggle_button("批量启用", id)
}

/// 批量停用按钮。
pub(crate) fn batch_disable_button(id: &'static str) -> Stateful<Div> {
    batch_toggle_button("批量停用", id)
}

/// 单个 Mod 的「启用」按钮：与批量启用同款 UI，只去掉「批量」前缀。
pub(crate) fn single_enable_button(id: &'static str) -> Stateful<Div> {
    batch_toggle_button("启用", id)
}

/// 单个 Mod 的「停用」按钮：与批量停用同款 UI。
pub(crate) fn single_disable_button(id: &'static str) -> Stateful<Div> {
    batch_toggle_button("停用", id)
}

/// 单个 Mod 的「删除」按钮：与批量删除同款 UI。
pub(crate) fn single_remove_button(id: &'static str) -> Stateful<Div> {
    btn_sm_icon("删除", "trash", Btn::Danger).id(id)
}

/// 详情卡主操作「更新到 vX.Y.Z」：整行 34px 实色按钮（设计稿 `detail-primary`）。
pub(crate) fn update_button(
    text: impl Into<SharedString>,
    id: &'static str,
    kind: Btn,
) -> Stateful<Div> {
    btn_icon(text, "refresh", kind)
        .h(px(34.))
        .rounded(px(8.))
        .w_full()
        .id(id)
}

/// 列表行内的「更新」按钮：保留给旧入口使用（新设计里更新入口在主操作按钮）。
pub(crate) fn row_update_button(id_prefix: &'static str, index: usize) -> Stateful<Div> {
    btn_row_icon("更新", "refresh", Btn::Warning)
        // 行外壳在 mouse_down 时会打开详情抽屉；更新按钮必须先吞掉按下事件。
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .id((id_prefix, index))
}

/// 底栏已选数量提示：设计稿用蓝色小标签展示「已选 n 个」。
pub(crate) fn selected_count(count: usize) -> Div {
    icon_tag(format!("已选 {count} 个"), "check", Tone::Blue)
}

/// 排序按钮：28px 中性小按钮 + 等宽排序名 + 下拉箭头。
pub(crate) fn sort_button(label: &str, id: &'static str) -> Stateful<Div> {
    btn_sort_small(label).id(id)
}

type RowLeftDown =
    dyn Fn(&mut AppRoot, &MouseDownEvent, &mut Window, &mut Context<AppRoot>) + 'static;
type RowMouseMove =
    dyn Fn(&mut AppRoot, &MouseMoveEvent, &mut Window, &mut Context<AppRoot>) + 'static;
type RowLeftUp = dyn Fn(&mut AppRoot, &MouseUpEvent, &mut Window, &mut Context<AppRoot>) + 'static;
type RowRightDown =
    dyn Fn(&mut AppRoot, &MouseDownEvent, &mut Window, &mut Context<AppRoot>) + 'static;

/// 两个本地页共用的列表行事件。游戏专属的启停调用留在调用方，但绑定位置统一在共用行组件里。
pub(crate) struct LocalRowCallbacks {
    pub left_down: Arc<RowLeftDown>,
    pub mouse_move: Arc<RowMouseMove>,
    pub left_up: Arc<RowLeftUp>,
    pub right_down: Arc<RowRightDown>,
}

/// 一行列表需要展示的内容；不同游戏的封面与标签通过插槽传进来。
pub(crate) struct LocalRowContent {
    pub id: (&'static str, u64),
    pub pick_id: (&'static str, u64),
    pub selected: bool,
    pub enabled: bool,
    /// 左侧 34×34 方块或封面，不传时默认用 box 图标方块。
    pub leading: Option<AnyElement>,
    pub primary: String,
    pub secondary: String,
    /// 第二行徽章（来源 / 版本等）；可更新与笔记状态胶囊放在行尾，不放分类 tag、不放「已是最新」，下载中也不放进度胶囊。
    pub tags: Vec<AnyElement>,
    /// 有更新时行尾的「可更新」状态胶囊 + 行内「更新」按钮（与在线模组一致），放在启停状态胶囊之前。
    pub update_action: Option<AnyElement>,
    /// 下载中：行尾的进度胶囊 + 暂停 / 取消按钮（与在线模组同一位置，替代状态胶囊）。
    pub downloading: Option<AnyElement>,
    /// 有笔记时行尾的紫色「笔记」胶囊，放在「已启用 / 已停用」之前，样式与「已启用」一致。
    pub note_status: Option<AnyElement>,
}

/// 列表容器：每行是独立圆角行卡片，行与行之间留 6px 间隙、不再用分隔线，与设计稿一致。
pub(crate) fn local_rows(empty: Option<Div>, rows: Vec<AnyElement>) -> Div {
    let mut list = col().gap(px(6.));
    if let Some(empty) = empty {
        list = list.child(empty);
    }
    for row in rows {
        list = list.child(row);
    }
    list
}

/// 真正的共用列表行：封面 + 「名称行 + 徽章行」两层结构 + 右侧状态胶囊、更新按钮与箭头。
pub(crate) fn local_row(
    content: LocalRowContent,
    callbacks: LocalRowCallbacks,
    cx: &mut Context<AppRoot>,
) -> AnyElement {
    let LocalRowContent {
        id,
        pick_id,
        selected,
        enabled,
        leading,
        primary,
        secondary,
        tags,
        update_action,
        downloading,
        note_status,
    } = content;
    let LocalRowCallbacks {
        left_down,
        mouse_move,
        left_up,
        right_down,
    } = callbacks;

    // 没有封面时不画重复的默认方块图标，让 Mod 名直接占据视觉中心。
    let tile: Option<AnyElement> = leading.map(|tile| {
        div()
            .flex_shrink_0()
            .when(!enabled, |d| d.opacity(0.5))
            .child(tile)
            .into_any_element()
    });

    let has_tags = !tags.is_empty();
    let mut tags_row = row().gap(px(5.)).flex_nowrap().overflow_hidden();
    for tag in tags {
        tags_row = tags_row.child(tag);
    }

    let mut title_row = row().gap(px(7.)).min_w(px(0.)).child(
        div()
            .min_w(px(0.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(if enabled { TEXT } else { TEXT_MUTED }))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(primary),
    );
    if !secondary.trim().is_empty() {
        title_row = title_row.child(
            div()
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(rgb(TEXT_FAINT))
                .whitespace_nowrap()
                .child(secondary),
        );
    }
    let mut main_col = col().flex_1().min_w(px(0.)).gap(px(6.)).child(title_row);
    if has_tags {
        main_col = main_col.child(tags_row);
    }

    let pick = row()
        .id(pick_id)
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .gap(px(10.))
        .cursor_pointer()
        .when_some(tile, |d, tile| d.child(tile))
        .child(main_col)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event, window, cx| {
                left_down(this, event, window, cx)
            }),
        )
        .on_mouse_move(cx.listener(move |this, event, window, cx| {
            mouse_move(this, event, window, cx)
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(move |this, event, window, cx| {
            left_up(this, event, window, cx)
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event, window, cx| {
                right_down(this, event, window, cx)
            }),
        );

    let is_downloading = downloading.is_some();
    // 独立行卡片：PANEL 底 + 细描边 + 圆角 8；选中行用 ACCENT_SOFT 底 + 主题色描边 + 左侧竖条。
    let shell = row()
        .id(id)
        .relative()
        .w_full()
        .h(px(60.))
        .gap(px(10.))
        .px(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .when(selected, |d| d.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT)))
        .when(!selected, |d| {
            d.hover(|s| s.bg(rgb(PANEL_HOVER)).border_color(rgb(BORDER_STRONG)))
        })
        .child(pick)
        .when_some(update_action, |d, action| d.child(action))
        .when_some(downloading, |d, pill| d.child(pill))
        .when_some(note_status, |d, note| d.child(note))
        .when(!is_downloading, |d| {
            d.child(if enabled {
                status_soft_on("已启用")
            } else {
                status_off("已停用")
            })
        })
        .child(icon("chevron", 13., TEXT_FAINT).flex_shrink_0());
    shell.into_any_element()
}

/// 五档筛选的统一文案口径：全部 / 已启用 / 已停用 / 有更新 / 笔记，数量都来自同一处计算。
pub(crate) fn filter_labels(
    total: usize,
    enabled: usize,
    outdated: usize,
    noted: usize,
) -> [String; 5] {
    [
        format!("全部 {total}"),
        format!("已启用 {enabled}"),
        format!("已停用 {}", total.saturating_sub(enabled)),
        format!("有更新 {outdated}"),
        format!("笔记 {noted}"),
    ]
}

/// 用 Mod 名 / 包名生成稳定元素 id：列表重排后不会把交互状态串到别的 Mod。
pub(crate) fn mod_element_id(name: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in name.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// 选区锚点在普通点击和 Ctrl 点击时更新，Shift 连选与拖拽时保持不变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnchorUpdate {
    Keep,
    Set(usize),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SelectionOutcome {
    pub selected: Vec<String>,
    pub anchor: AnchorUpdate,
    pub current: String,
}

/// 两页共用的选区核心：普通点击单选，Ctrl 点选，Shift 连选，拖拽多选。
/// 这里只算结果，不碰 AppState——空洞骑士和丝之歌的字段名不同，由各自的薄包装写回。
pub(crate) fn selection_outcome(
    names: &[String],
    existing: &[String],
    anchor: Option<usize>,
    index: usize,
    ctrl: bool,
    shift: bool,
    dragging: bool,
) -> Option<SelectionOutcome> {
    let name = names.get(index)?.clone();
    if dragging {
        let mut selected = existing.to_vec();
        if !selected.contains(&name) {
            selected.push(name.clone());
        }
        return Some(SelectionOutcome {
            selected,
            anchor: AnchorUpdate::Keep,
            current: name,
        });
    }
    if shift {
        let start_anchor = anchor.unwrap_or(0).min(names.len().saturating_sub(1));
        let (start, end) = if start_anchor <= index {
            (start_anchor, index)
        } else {
            (index, start_anchor)
        };
        return Some(SelectionOutcome {
            selected: names[start..=end].to_vec(),
            anchor: AnchorUpdate::Keep,
            current: name,
        });
    }
    if ctrl {
        let mut selected = existing.to_vec();
        if let Some(position) = selected.iter().position(|value| value == &name) {
            selected.remove(position);
        } else {
            selected.push(name.clone());
        }
        return Some(SelectionOutcome {
            selected,
            anchor: AnchorUpdate::Set(index),
            current: name,
        });
    }
    Some(SelectionOutcome {
        selected: vec![name.clone()],
        anchor: AnchorUpdate::Set(index),
        current: name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn selection_core_handles_click_ctrl_shift_and_drag() {
        let all = names(&["a", "b", "c", "d"]);

        let plain = selection_outcome(&all, &[], None, 2, false, false, false).unwrap();
        assert_eq!(plain.selected, names(&["c"]));
        assert_eq!(plain.anchor, AnchorUpdate::Set(2));

        let ctrl = selection_outcome(&all, &plain.selected, Some(2), 0, true, false, false).unwrap();
        assert_eq!(ctrl.selected, names(&["c", "a"]));
        assert_eq!(ctrl.anchor, AnchorUpdate::Set(0));

        let shift = selection_outcome(&all, &ctrl.selected, Some(0), 2, false, true, false).unwrap();
        assert_eq!(shift.selected, names(&["a", "b", "c"]));
        assert_eq!(shift.anchor, AnchorUpdate::Keep);

        let drag = selection_outcome(&all, &shift.selected, Some(0), 3, false, false, true).unwrap();
        assert_eq!(drag.selected, names(&["a", "b", "c", "d"]));
        assert_eq!(drag.anchor, AnchorUpdate::Keep);
    }

    #[test]
    fn filter_labels_keep_disabled_count_non_negative() {
        assert_eq!(
            filter_labels(5, 2, 1, 3),
            [
                "全部 5".to_string(),
                "已启用 2".to_string(),
                "已停用 3".to_string(),
                "有更新 1".to_string(),
                "笔记 3".to_string(),
            ]
        );
        assert_eq!(filter_labels(1, 2, 0, 0)[2], "已停用 0");
        assert_eq!(filter_labels(1, 2, 0, 0)[3], "有更新 0");
        assert_eq!(filter_labels(1, 2, 0, 0)[4], "笔记 0");
    }

    #[test]
    fn bottom_bar_height_does_not_depend_on_batch_buttons() {
        let src = include_str!("local_common.rs");
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = src.find("pub(crate) fn bottom_bar").unwrap();
        let end = start + src[start..].find("/// 列表空状态").unwrap();
        let block = &src[start..end];
        assert!(block.contains(".h(px(50.))"), "底栏必须固定高度");
        assert!(block.contains(".flex_nowrap()"), "批量按钮不能换行撑高底栏");
        assert!(
            !src.contains("fn cache_button(") && !src.contains("btn_icon(\"下载缓存\""),
            "共享控件里不能再保留下载缓存按钮"
        );

        // 选中任意 Mod 都显示底栏：单选给启用 / 停用 / 删除，多选给批量操作。
        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            let page = page.split("#[cfg(test)]").next().unwrap_or(page);
            assert!(
                page.contains("let has_selection =")
                    && page.contains(".when(has_selection, |d| d.child(bottom_bar))"),
                "底栏必须只在有选中时渲染，不能空占一行"
            );
            assert!(
                page.contains("let has_selection = !selected.is_empty();")
                    || page.contains("let has_selection = bottom_bar_visible(selected.len());"),
                "底栏在单选与多选时都要出现"
            );
            assert!(
                !page.contains("\n            .child(bottom_bar)\n"),
                "不能有恒显的底栏，否则无选中时留空条"
            );
        }
    }

    #[test]
    fn single_local_actions_live_in_bottom_bar_only() {
        for (src, detail_fn, page_id, enable_id, disable_id, delete_id) in [
            (
                include_str!("local.rs"),
                "hollow_local_detail",
                "local-page",
                "local-enable",
                "local-disable",
                "local-delete",
            ),
            (
                include_str!("silksong.rs"),
                "silk_local_detail",
                "silk-local-page",
                "silk-local-enable",
                "silk-local-disable",
                "silk-local-delete",
            ),
        ] {
            let code = src.split("#[cfg(test)]").next().unwrap_or(src);
            let detail_start = code.find(detail_fn).expect("本地页应保留详情构建函数");
            let detail = &code[detail_start..];
            assert!(
                !detail.contains("RailKind::Toggle("),
                "详情底栏不应再放启用 / 停用按钮"
            );
            assert!(
                !detail.contains("删除这个 Mod"),
                "详情底栏不应再放删除按钮"
            );
            assert!(!detail.contains(enable_id), "详情底栏不应包含 {enable_id}");
            assert!(!detail.contains(disable_id), "详情底栏不应包含 {disable_id}");
            assert!(!detail.contains(delete_id), "详情底栏不应包含 {delete_id}");

            let bar_start = code
                .find("let mut bottom_bar = common::bottom_bar")
                .expect("本地页应有底栏");
            let page_start = code
                .find(&format!(".id(\"{page_id}\")"))
                .expect("本地页应有页面根节点");
            assert!(bar_start < page_start);
            let bar = &code[bar_start..page_start];
            assert!(bar.contains(enable_id), "底栏应包含 {enable_id}");
            assert!(bar.contains(disable_id), "底栏应包含 {disable_id}");
            assert!(bar.contains(delete_id), "底栏应包含 {delete_id}");
            assert!(
                bar.contains("if enabled_now {"),
                "单选底栏只能按状态显示启用或停用其中一个按钮"
            );
            assert_eq!(code.matches(enable_id).count(), 1, "{enable_id} 不能重复");
            assert_eq!(
                code.matches(disable_id).count(),
                1,
                "{disable_id} 不能重复"
            );
            assert_eq!(code.matches(delete_id).count(), 1, "{delete_id} 不能重复");
        }
    }

    #[test]
    fn element_ids_are_stable_for_same_name() {
        assert_eq!(mod_element_id("Owner-Mod"), mod_element_id("Owner-Mod"));
        assert_ne!(mod_element_id("Owner-Mod"), mod_element_id("Other-Mod"));
    }

    #[test]
    fn both_local_pages_share_the_same_source_badge() {
        let common = include_str!("local_common.rs");
        let common = common.split("#[cfg(test)]").next().unwrap_or(common);
        assert!(common.contains("pub(crate) fn source_badge"));
        assert!(common.contains("pub(crate) fn source_meta"));
        assert!(common.contains("\"一键安装\""));
        assert!(common.contains("\"手动安装\""));

        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            let code = page.split("#[cfg(test)]").next().unwrap_or(page);
            assert_eq!(
                code.matches("common::source_badge(").count(),
                1,
                "详情抽屉使用共享来源徽章"
            );
            assert_eq!(
                code.matches("common::source_meta(").count(),
                1,
                "列表徽章行使用共享来源元信息"
            );
            assert!(!code.contains("if one_click { \"一键安装\""));
            assert!(!code.contains("if is_local { \"本地安装\""));
        }
    }

    #[test]
    fn shared_local_controls_are_not_duplicated() {
        let sources = [
            include_str!("local_common.rs"),
            include_str!("local.rs"),
            include_str!("silksong.rs"),
        ];
        for (pattern, expected) in [
            ("btn_icon(\"手动安装Mod\"", 1),
            ("btn_grid_icon(\"编辑配置\"", 1),
            ("btn_grid_disabled(\"编辑配置\"", 1),
            ("btn_grid_icon(\"打开\"", 1),
            ("btn_icon(\"打开模组目录\"", 1),
            ("batch_toggle_button(\"批量启用\"", 1),
            ("batch_toggle_button(\"批量停用\"", 1),
            ("btn_sm_icon(\"批量删除\"", 1),
        ] {
            let count: usize = sources.iter().map(|src| src.matches(pattern).count()).sum();
            assert_eq!(count, expected, "控件「{pattern}」应只在共享组件里定义");
        }

        let common = include_str!("local_common.rs");
        let code = common.split("#[cfg(test)]").next().unwrap_or(common);
        let start = code
            .find("pub(crate) fn install_files_button")
            .expect("安装按钮应在共享组件里");
        let end = code[start..]
            .find("/// 详情卡 2×2 网格里的「打开」")
            .expect("安装按钮函数应有明确边界")
            + start;
        let block = &code[start..end];
        assert!(block.contains("\"box\""), "安装按钮应使用侧边栏同款 box 图标");
        assert!(!block.contains("\"install\""), "安装按钮不再使用画坏的 install 图标");
        assert!(!block.contains("\"download\""), "安装按钮不能再显示下载图标");
        assert!(
            block.contains("\"手动安装Mod\""),
            "安装按钮文案必须是手动安装Mod"
        );
        assert!(
            !code.contains("pub(crate) fn select_all_button"),
            "本地页不应再提供全选按钮"
        );
        for page in [
            include_str!("local.rs"),
            include_str!("silksong.rs"),
            common,
        ] {
            let page = page.split("#[cfg(test)]").next().unwrap_or(page);
            assert!(
                !page.contains("\"打开文件夹\""),
                "详情底栏「打开文件夹」已精简为「打开」"
            );
        }
    }

    #[test]
    fn local_filter_has_outdated_tab_between_disabled_and_noted() {
        let hk = include_str!("local.rs");
        let hk = hk.split("#[cfg(test)]").next().unwrap_or(hk);
        let chips = hk.find("let mut chips = row().gap(px(6.))").unwrap();
        let hk_chips = &hk[chips..chips + 900];
        let disabled = hk_chips.find("\"已停用\"").unwrap();
        let outdated = hk_chips.find("\"有更新\"").unwrap();
        let noted = hk_chips.find("\"笔记\"").unwrap();
        assert!(
            disabled < outdated && outdated < noted,
            "空洞骑士筛选栏必须是 已停用 → 有更新 → 笔记"
        );

        let silk = include_str!("silksong.rs");
        let silk = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        let chips = silk.find("let mut chips = row().gap(px(6.))").unwrap();
        let silk_chips = &silk[chips..chips + 1000];
        let disabled = silk_chips.find("\"已停用\"").unwrap();
        let outdated = silk_chips.find("\"有更新\"").unwrap();
        let noted = silk_chips.find("\"笔记\"").unwrap();
        assert!(
            disabled < outdated && outdated < noted,
            "丝之歌筛选栏必须是 已停用 → 有更新 → 笔记"
        );
    }

    #[test]
    fn local_pages_put_mod_dir_button_after_install_and_drop_refresh() {
        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            let code = page.split("#[cfg(test)]").next().unwrap_or(page);
            let install = code
                .find("common::install_files_button(")
                .expect("本地页应有安装按钮");
            let mod_dir = code
                .find("common::mod_dir_button(")
                .expect("本地页应有打开模组目录按钮");
            assert!(
                install < mod_dir,
                "打开模组目录必须紧跟在手动安装Mod后面"
            );
            assert_eq!(code.matches("common::mod_dir_button(").count(), 1);
            assert!(
                !code.contains("common::refresh_button("),
                "本地页不能再保留刷新按钮"
            );
        }
    }

    #[test]
    fn local_pages_keep_sort_row_clear_of_hint() {
        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            let code = page.split("#[cfg(test)]").next().unwrap_or(page);
            assert!(
                !code.contains("common::select_all_button("),
                "本地页不应再出现全选按钮"
            );
            let multi = code
                .find("common::multi_select_checkbox(")
                .expect("本地页应有多选按钮");
            let chips = code
                .find(".child(chips)")
                .expect("本地页应把全部/已启用/已停用筛选放进筛选行");
            assert!(multi < chips, "多选按钮必须在“全部”筛选左侧");
            let bottom = code
                .find("let mut bottom_bar = common::bottom_bar")
                .expect("本地页应有选中后的操作底栏");
            let bottom_block = &code[bottom..];
            assert!(
                bottom_block.contains("common::right_click_hint()"),
                "右键贴士必须放在选中后的操作底栏，不能占用筛选行宽度"
            );
            assert!(
                !code.contains("common::cache_button("),
                "本地页底栏不应再出现下载缓存按钮"
            );
            assert!(code.contains("common::sort_button("), "筛选行应保留排序按钮");
        }

        let app = include_str!("../app.rs");
        let app_code = app.split("#[cfg(test)]").next().unwrap_or(app);
        let log_start = app_code
            .find("fn log_dock(")
            .expect("应有共用日志坞");
        let header_start = app_code
            .find("fn header(")
            .expect("应有共用标题栏");
        let log_block = &app_code[log_start..header_start];
        assert!(
            !log_block.contains("right_click_hint"),
            "贴士不能再放在日志坞标题栏"
        );
        assert!(log_block.contains(".child(faint(summary))"));
        let header_block = &app_code[header_start..];
        assert!(
            !header_block.contains("local_common::right_click_hint()"),
            "右键贴士已移到选中底栏，标题栏不能再显示"
        );
        assert!(
            !header_block.contains("管理 BepInEx/plugins 里的插件"),
            "原来的模糊小字应被贴士替换"
        );

        let common = include_str!("local_common.rs");
        let code = common.split("#[cfg(test)]").next().unwrap_or(common);
        let start = code
            .find("pub(crate) fn right_click_hint")
            .expect("应有共享右键提示");
        let end = start
            + code[start..]
                .find("/// 两个本地页共用的安装来源标识")
                .unwrap();
        let block = &code[start..end];
        assert!(block.contains("提示：右键模组可快速启停"));
        assert!(block.contains("FS_BASE"), "提示字号不能再偏小");
        assert!(!block.contains("ACCENT_SOFT"), "提示不应有底色");
        assert!(!block.contains("border"), "提示不应有边框");
        assert!(!block.contains("rounded("), "提示不应有圆角框");
        assert!(!block.contains("icon("), "提示应只显示文字");
        assert!(!block.contains("faint("), "提示不能再用弱色小字");

        let update_start = code
            .find("pub(crate) fn row_update_button")
            .expect("应有共用更新按钮");
        let update_end = code[update_start..]
            .find("/// 底栏已选数量提示")
            .map(|offset| update_start + offset)
            .unwrap_or(code.len());
        let update_block = &code[update_start..update_end];
        assert!(
            update_block.contains("on_any_mouse_down")
                && update_block.contains("stop_propagation"),
            "更新按钮必须吞掉鼠标按下事件，避免抢先打开详情抽屉"
        );
    }

    #[test]
    fn disabling_mods_is_not_logged_as_warning() {
        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            let code = page.split("#[cfg(test)]").next().unwrap_or(page);
            for marker in [
                "已快速停用：",
                "批量停用 ",
                "已停用：",
            ] {
                let mut from = 0;
                while let Some(found) = code[from..].find(marker) {
                    let at = from + found;
                    let before = &code[at.saturating_sub(80)..at];
                    assert!(
                        !before.contains("log_warning"),
                        "停用日志不应记为警告：{marker}"
                    );
                    from = at + marker.len();
                }
            }
        }
    }

    #[test]
    fn local_list_rows_are_rendered_by_shared_component() {
        let common = include_str!("local_common.rs");
        let code = common.split("#[cfg(test)]").next().unwrap_or(common);
        let row_at = code.find("pub(crate) fn local_row(").expect("应有共用行");
        let row_block = &code[row_at..];
        assert!(
            row_block.contains("leading.map(")
                && row_block.contains(".when_some(tile, |d, tile| d.child(tile))")
                && !row_block.contains("unwrap_or_else("),
            "共用行只绘制真实封面，不再画重复的默认方块图标"
        );
        assert!(
            row_block.contains("for tag in tags")
                && row_block.contains("tags_row")
                && row_block.contains(".when_some(update_action"),
            "列表行恢复两行结构：第二行徽章 + 有更新时的行内更新按钮"
        );
        assert!(
            row_block.contains("status_soft_on(\"已启用\")"),
            "共用行应绘制弱化配色的启用状态胶囊"
        );
        assert!(
            row_block.contains("status_off(\"已停用\")"),
            "停用行应绘制空心点状态胶囊"
        );
        assert!(
            !code.contains(".when_some(trailing"),
            "旧右侧槽位应已移除"
        );

        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            assert_eq!(page.matches("common::local_row(").count(), 1);
            assert_eq!(page.matches("common::local_rows(").count(), 1);
            assert_eq!(page.matches("common::sort_button(").count(), 1);
            assert_eq!(page.matches("common::row_update_button(").count(), 0);
            assert_eq!(page.matches("common::multi_select_checkbox(").count(), 1);
            assert!(!page.contains(".h(px(54.))"), "行高不能再在页面里各写一份");
            assert!(
                !page.contains("col().gap(px(2.))"),
                "行距必须由 local_rows 统一给出"
            );
        }
    }
}
