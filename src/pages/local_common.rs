//! 空洞骑士 / 丝之歌本地模组页共用的控件与选区核心。
//!
//! 样式一律以空洞骑士本地页为准；两个页面只传入游戏专属数据、路径和回调，
//! 不再各写一套「安装 / 打开 / 编辑 / 启停 / 删除」按钮。

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, Context, Div, MouseButton, MouseDownEvent, FontWeight,
    MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Stateful, Window,
};

use crate::app::AppRoot;
use crate::backend::launch;
use crate::backend::mods::ModSource;
use crate::theme::*;
use crate::widgets::{
    badge, btn_icon, col, dot, faint, filter_checkbox, icon, icon_tile, muted, row,
    title as title_text, Btn,
};

/// 两个本地页共用的「多选」复选框：开启后单击只加选，不打开详情抽屉。
pub(crate) fn multi_select_checkbox(checked: bool, id: &'static str) -> Stateful<Div> {
    div()
        .h(px(30.))
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .rounded(px(R_SM))
        .border_1()
        .border_color(rgb(if checked { SUCCESS } else { BORDER }))
        .bg(rgb(if checked { SUCCESS_SOFT } else { PANEL }))
        .cursor_pointer()
        .text_size(px(FS_SM))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if checked { SUCCESS } else { TEXT_MUTED }))
        .hover(|s| s.bg(rgb(RAISED)))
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

/// 两个本地页共用的安装来源标识：文案与配色必须完全一致。
pub(crate) fn source_badge(source: ModSource) -> AnyElement {
    let (text, fg, bg) = match source {
        ModSource::OneClick => ("一键安装", ACCENT, ACCENT_SOFT),
        ModSource::Manual => ("手动安装", TEXT_MUTED, RAISED),
    };
    badge(text, fg, bg).into_any_element()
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

/// 顶部「手动安装Mod」按钮：文字、图标、主色都只在这里定义一次。
pub(crate) fn install_files_button(id: &'static str) -> Stateful<Div> {
    btn_icon("手动安装Mod", "install", Btn::Primary).id(id)
}

/// 详情卡里整行的「打开 Mod 文件夹」。
pub(crate) fn open_mod_folder_button(id: &'static str) -> Stateful<Div> {
    btn_icon("打开 Mod 文件夹", "folder", Btn::Subtle)
        .w_full()
        .id(id)
}

/// 顶部「打开模组目录」按钮，紧跟在「手动安装Mod」后面。
pub(crate) fn mod_dir_button(id: &'static str) -> Stateful<Div> {
    btn_icon("打开模组目录", "folder", Btn::Subtle).id(id)
}

/// 详情卡里整行的「编辑配置文件」：有文件时可直接打开，没有文件时保持 ghost 禁用样式。
/// 两个页面共用同一套文字、图标、颜色和点击行为。
pub(crate) fn config_file_button(
    file: Option<PathBuf>,
    id: &'static str,
    cx: &mut Context<AppRoot>,
) -> AnyElement {
    if let Some(file) = file {
        btn_icon("编辑配置文件", "sliders", Btn::Subtle)
            .w_full()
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
        btn_icon("编辑配置文件", "sliders", Btn::Ghost)
            .w_full()
            .text_color(rgb(TEXT_FAINT))
            .id(id)
            .into_any_element()
    }
}

/// 本地页底栏的「启用 / 停用」按钮（单选时显示）。
pub(crate) fn toggle_button(enabled: bool, id: &'static str) -> Stateful<Div> {
    btn_icon(if enabled { "停用" } else { "启用" }, "power", Btn::Subtle).id(id)
}

/// 本地页底栏的「删除」按钮（单选时显示）。
pub(crate) fn delete_button(id: &'static str) -> Stateful<Div> {
    btn_icon("删除", "trash", Btn::Danger).id(id)
}

/// 批量「删除」按钮。
pub(crate) fn batch_remove_button(id: &'static str) -> Stateful<Div> {
    btn_icon("批量删除", "trash", Btn::Danger).id(id)
}

/// 批量启用 / 批量停用按钮。
pub(crate) fn batch_toggle_button(text: &'static str, id: &'static str) -> Stateful<Div> {
    btn_icon(text, "power", Btn::Subtle).id(id)
}

/// 批量启用按钮。
pub(crate) fn batch_enable_button(id: &'static str) -> Stateful<Div> {
    batch_toggle_button("批量启用", id)
}

/// 批量停用按钮。
pub(crate) fn batch_disable_button(id: &'static str) -> Stateful<Div> {
    batch_toggle_button("批量停用", id)
}

/// 有更新时的下载按钮。
pub(crate) fn update_button(
    text: impl Into<SharedString>,
    id: &'static str,
    kind: Btn,
) -> Stateful<Div> {
    btn_icon(text, "download", kind).w_full().id(id)
}

/// 列表行内的「更新」按钮：两个本地页共用同一个样式和文案。
pub(crate) fn row_update_button(id_prefix: &'static str, index: usize) -> Stateful<Div> {
    div()
        .h(px(24.))
        .px(px(9.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .rounded(px(R_SM))
        .bg(rgb(ORANGE_SOFT))
        .border_1()
        .border_color(rgb(ORANGE_SOFT))
        .text_size(px(FS_XS))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ORANGE))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(RAISED)).border_color(rgb(ORANGE)))
        // 行外壳在 mouse_down 时会打开详情抽屉；更新按钮必须先吞掉按下事件。
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
        .child(icon("refresh", 12., ORANGE))
        .child("更新")
        .id((id_prefix, index))
}

/// 底栏已选数量提示。
pub(crate) fn selected_count(count: usize) -> Div {
    faint(format!("已选 {count} 个"))
}

/// 排序按钮文案只在这里拼，两个本地页的按钮外观也只在这里定义。
pub(crate) fn sort_label(label: &str) -> String {
    format!("排序：{label}  ▾")
}

pub(crate) fn sort_button(text: impl Into<SharedString>, id: &'static str) -> Stateful<Div> {
    btn_icon(text, "sliders", Btn::Subtle).id(id)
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

/// 一行列表需要展示的内容；不同游戏的封面 / 徽章 / 更新按钮通过插槽传进来。
pub(crate) struct LocalRowContent {
    pub id: (&'static str, u64),
    pub pick_id: (&'static str, u64),
    pub selected: bool,
    pub enabled: bool,
    pub leading: Option<AnyElement>,
    pub primary: String,
    pub secondary: String,
    pub badges: Vec<AnyElement>,
    /// 更新按钮 / 下载进度，紧贴「一键安装 / 手动安装」来源徽章左侧。
    pub update: Option<AnyElement>,
}

/// 列表容器统一用 2px 行距，两个游戏的「两个 Mod 之间」从此完全一致。
pub(crate) fn local_rows(empty: Option<Div>, rows: Vec<AnyElement>) -> Div {
    let mut list = col().gap(px(2.));
    if let Some(empty) = empty {
        list = list.child(empty);
    }
    for row in rows {
        list = list.child(row);
    }
    list
}

/// 真正的共用列表行：外壳、选中态、文本列、启停点、箭头和四种鼠标事件都只写一次。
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
        badges,
        update,
    } = content;
    let LocalRowCallbacks {
        left_down,
        mouse_move,
        left_up,
        right_down,
    } = callbacks;

    let mut pick = row()
        .id(pick_id)
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .gap(px(10.))
        .cursor_pointer()
        .when_some(leading, |d, leading| d.child(leading))
        .child(
            col()
                .min_w(px(0.))
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(FS_BASE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(if enabled { TEXT } else { TEXT_MUTED }))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(primary),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(px(FS_XS))
                        .text_color(rgb(TEXT_FAINT))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(secondary),
                ),
        )
        .child(div().flex_1());
    // 更新按钮紧贴「一键安装 / 手动安装」来源徽章左侧：只占据徽章区最左一个槽，
    // 不会跑到行首，也不会挤掉来源徽章。下载进度同样留在这个位置。
    pick = pick.when_some(update, |d, update| d.child(update));
    for badge in badges {
        pick = pick.child(badge);
    }
    let pick = pick
        .child(
            row()
                .gap(px(5.))
                .child(dot(if enabled { SUCCESS } else { TEXT_FAINT }))
                .child(
                    div()
                        .text_size(px(FS_XS))
                        .text_color(rgb(if enabled { SUCCESS } else { TEXT_FAINT }))
                        .child(if enabled { "已启用" } else { "已停用" }),
                ),
        )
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

    let shell = row()
        .id(id)
        .w_full()
        .h(px(54.))
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(R_MD))
        .when(selected, |d| {
            d.bg(rgb(ACCENT_SOFT))
                .border_1()
                .border_color(rgb(0x2A3D63))
        })
        .when(!selected, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
        .child(pick);
    shell
        .child(icon("chevron", 14., TEXT_FAINT).flex_shrink_0())
        .into_any_element()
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

        // 底栏在有选中项时出现：无选中不渲染；单选放单项操作，多选放批量操作。
        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            let page = page.split("#[cfg(test)]").next().unwrap_or(page);
            assert!(
                page.contains("let has_selection =")
                    && page.contains(".when(has_selection, |d| d.child(bottom_bar))"),
                "底栏必须只在有选中项时渲染，不能空占一行"
            );
            assert!(
                page.contains("let has_selection = !selected.is_empty()")
                    || page.contains("let has_selection = bottom_bar_visible(selected.len())"),
                "单选本地模组时也必须显示底栏"
            );
            assert!(
                !page.contains("\n            .child(bottom_bar)\n"),
                "不能有恒显的底栏，否则无选中时留空条"
            );
        }
    }

    #[test]
    fn single_local_actions_live_in_bottom_bar_only() {
        for (src, detail_fn, page_id, toggle_id, delete_id) in [
            (
                include_str!("local.rs"),
                "hollow_local_detail",
                "local-page",
                "btn-local-toggle",
                "btn-local-remove",
            ),
            (
                include_str!("silksong.rs"),
                "silk_local_detail",
                "silk-local-page",
                "silk-local-toggle",
                "silk-local-uninstall",
            ),
        ] {
            let code = src.split("#[cfg(test)]").next().unwrap_or(src);
            let detail_start = code.find(detail_fn).expect("本地页应保留详情构建函数");
            let detail = &code[detail_start..];
            assert!(
                !detail.contains("common::toggle_button(")
                    && !detail.contains("common::delete_button("),
                "单项启停/删除不能再留在详情操作区"
            );

            let bar_start = code
                .find("let mut bottom_bar = common::bottom_bar")
                .expect("本地页应有底栏");
            let page_start = code
                .find(&format!(".id(\"{page_id}\")"))
                .expect("本地页应有页面根节点");
            assert!(bar_start < page_start);
            let bar = &code[bar_start..page_start];
            assert!(bar.contains(toggle_id), "底栏应包含 {toggle_id}");
            assert!(bar.contains(delete_id), "底栏应包含 {delete_id}");
            assert_eq!(code.matches(toggle_id).count(), 1, "{toggle_id} 不能重复");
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
        assert!(common.contains("\"一键安装\""));
        assert!(common.contains("\"手动安装\""));

        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            let code = page.split("#[cfg(test)]").next().unwrap_or(page);
            assert_eq!(
                code.matches("common::source_badge(").count(),
                2,
                "列表行和详情抽屉都必须使用共享来源标识"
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
            ("btn_icon(\"编辑配置文件\"", 2),
            ("btn_icon(\"打开 Mod 文件夹\"", 1),
            ("btn_icon(\"打开模组目录\"", 1),
            ("batch_toggle_button(\"批量启用\"", 1),
            ("batch_toggle_button(\"批量停用\"", 1),
            ("btn_icon(\"批量删除\"", 1),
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
            .find("/// 详情卡里整行的")
            .expect("安装按钮函数应有明确边界")
            + start;
        let block = &code[start..end];
        assert!(block.contains("\"install\""), "安装按钮必须用安装图标");
        assert!(!block.contains("\"download\""), "安装按钮不能再显示下载图标");
        assert!(
            block.contains("\"手动安装Mod\""),
            "安装按钮文案必须是手动安装Mod"
        );
        assert!(
            !code.contains("pub(crate) fn select_all_button"),
            "本地页不应再提供全选按钮"
        );
    }

    #[test]
    fn local_filter_has_outdated_tab_between_disabled_and_noted() {
        let hk = include_str!("local.rs");
        let hk = hk.split("#[cfg(test)]").next().unwrap_or(hk);
        let disabled = hk.find("(Filter::Disabled, labels[2].clone())").unwrap();
        let outdated = hk.find("(Filter::Outdated, labels[3].clone())").unwrap();
        let noted = hk.find("(Filter::Noted, labels[4].clone())").unwrap();
        assert!(
            disabled < outdated && outdated < noted,
            "空洞骑士筛选栏必须是 已停用 → 有更新 → 笔记"
        );

        let silk = include_str!("silksong.rs");
        let silk = silk.split("#[cfg(test)]").next().unwrap_or(silk);
        let disabled = silk.find("(2, labels[2].clone())").unwrap();
        let outdated = silk.find("(4, labels[3].clone())").unwrap();
        let noted = silk.find("(3, labels[4].clone())").unwrap();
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
        let update = code[row_at..]
            .find("pick = pick.when_some(update")
            .map(|offset| row_at + offset)
            .expect("共用行应在徽章区插入更新按钮");
        let leading = code[row_at..]
            .find(".when_some(leading")
            .map(|offset| row_at + offset)
            .expect("共用行应绘制封面");
        let badge_loop = code[row_at..]
            .find("for badge in badges")
            .map(|offset| row_at + offset)
            .expect("共用行应绘制来源徽章");
        let status = code
            .find("child(if enabled { \"已启用\" }")
            .expect("共用行应绘制启用状态");
        assert!(leading < update, "更新按钮不能跑到封面左边的行首");
        assert!(
            update < badge_loop,
            "更新按钮必须紧贴「一键安装 / 手动安装」来源徽章左侧"
        );
        assert!(update < status, "更新按钮必须在启用状态左边");
        assert!(
            !code.contains(".when_some(trailing"),
            "更新按钮不应再占据旧的右侧槽位"
        );

        for page in [include_str!("local.rs"), include_str!("silksong.rs")] {
            assert_eq!(page.matches("common::local_row(").count(), 1);
            assert_eq!(page.matches("common::local_rows(").count(), 1);
            assert_eq!(page.matches("common::sort_button(").count(), 1);
            assert_eq!(page.matches("common::row_update_button(").count(), 1);
            assert_eq!(page.matches("common::multi_select_checkbox(").count(), 1);
            assert!(!page.contains(".h(px(54.))"), "行高不能再在页面里各写一份");
            assert!(
                !page.contains("col().gap(px(2.))"),
                "行距必须由 local_rows 统一给出"
            );
        }
    }
}
