//! 丝之歌 BepInEx 页面：与 Modding API 一样是 首页 / 本地模组 / 在线模组 三页，
//! 数据换成 Thunderstore 社区包。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui::{
    div, img, prelude::*, px, relative, rgb, AnyElement, Context, Div, FontWeight, Image,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit,
};

use crate::app::AppRoot;
use crate::backend::thunderstore::{self, ThunderMod};
use crate::backend::{config, launch};
use crate::state::{version_transition, Dialog, DialogAction, SilkViewMode};
use crate::theme::*;
use crate::widgets::*;

const COMMUNITY_URL: &str = "https://thunderstore.io/c/hollow-knight-silksong/";

/// 批量按钮只在真正多选时出现；单选时仍保留右侧详情里的单项启停/卸载。
fn batch_controls_visible(selected_count: usize) -> bool {
    selected_count > 1
}

/// 列表行/卡片共用的显示文本：开启译文时优先取包键对应的 Mod 名与简介译文。
fn silk_list_display_texts(
    m: &ThunderMod,
    showing_translated: bool,
    translated_names: &HashMap<String, String>,
    translated_descriptions: &HashMap<String, String>,
) -> (String, String) {
    if !showing_translated {
        return (m.name.clone(), m.description.clone());
    }
    let key = m.key();
    (
        translated_names
            .get(&key)
            .cloned()
            .unwrap_or_else(|| m.name.clone()),
        translated_descriptions
            .get(&key)
            .cloned()
            .unwrap_or_else(|| m.description.clone()),
    )
}

impl AppRoot {
    pub(crate) fn silk_home_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let path = if self.state.silksong_game_path.is_empty() {
            "未选择游戏路径".to_string()
        } else {
            self.state.silksong_game_path.clone()
        };
        let installed = self.state.silk.installed.len();
        let downloads = self.state.settings.silk_downloads.clone();
        let plugins = if self.state.silksong_game_path.is_empty() {
            "选择目录后显示".to_string()
        } else {
            format!("{}\\BepInEx\\plugins", self.state.silksong_game_path.trim_end_matches(['\\', '/']))
        };

        div()
            .id("silk-home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                col()
                    .gap(px(14.))
                    .p(px(20.))
                    .child(
                        card().p(px(12.)).child(
                            row()
                                .gap(px(14.))
                                .items_center()
                                .child(
                                    col().gap(px(6.)).child(
                                        row()
                                            .gap(px(8.))
                                            .child(
                                                div()
                                                    .text_size(px(FS_TITLE))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(TEXT))
                                                    .child("空洞骑士：丝之歌"),
                                            )
                                            .child(badge("BepInEx", ACCENT_HOVER, ACCENT_SOFT)),
                                    ),
                                )
                                .child(div().flex_1())
                                .child(stat_block("box", format!("{installed}"), "已装插件", ACCENT_HOVER))
                                .child(stat_block("cloud", "TS", "Thunderstore", CYAN)),
                        ),
                    )
                    .child(
                        card()
                            .p(px(16.))
                            .gap(px(12.))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(section_head("pin", "游戏根目录"))
                                    .child(div().flex_1()),
                            )
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(path_box(path))
                                    .child(
                                        btn("浏览", Btn::Subtle)
                                            .id("silk-btn-browse")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_game_dir(cx);
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(divider())
                            .child(faint(format!("插件目录：{plugins}"))),
                    )
                    .child(
                        card()
                            .p(px(16.))
                            .gap(px(10.))
                            .child(section_head("folder", "下载缓存（丝之歌专用）"))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(path_box(downloads))
                                    .child(
                                        btn("更改", Btn::Subtle)
                                            .id("silk-btn-dl-change")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_silk_download_dir(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        btn("打开", Btn::Ghost)
                                            .id("silk-btn-dl-open")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let dir = config::silksong_download_dir();
                                                let _ = std::fs::create_dir_all(&dir);
                                                this.open_in_shell(Some(dir), "丝之歌下载缓存目录");
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(faint(
                                "空洞骑士使用自己的 downloads；这里的 Thunderstore 包、封面和详情互不影响。",
                            )),
                    ),
            )
    }

    pub(crate) fn silk_local_view(
        &mut self,
        page_width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // 与空洞骑士的本地模组页保持一致：宽窗口两栏，窄窗口上下排。
        let compact = page_width < 720.;
        let pad = if compact { px(12.) } else { px(20.) };
        let installed = self.state.silk.installed.clone();
        let selected = self.state.silk.installed_selected.clone();
        let detail = installed.iter().find(|r| Some(&r.key) == selected.as_ref());
        // 安装记录不存封面，按 namespace-name 对齐在线列表的图标与简介。
        let mut mod_info: std::collections::HashMap<String, (String, String)> =
            std::collections::HashMap::new();
        for info in &self.state.silk.mods {
            mod_info.insert(
                info.key().to_ascii_lowercase(),
                (info.icon_url.clone(), info.description.clone()),
            );
        }
        let visible: Vec<(String, String, String, String, String, bool, bool, Option<String>)> = self
            .state
            .silk
            .filtered_installed()
            .into_iter()
            .map(|record| {
                let icon = mod_info
                    .get(&record.key.to_ascii_lowercase())
                    .map(|(icon, _)| icon.clone())
                    .unwrap_or_default();
                let update_to = self.state.silk_update_for(&record.key);
                (
                    record.key.clone(),
                    record.name.clone(),
                    record.namespace.clone(),
                    record.version.clone(),
                    icon,
                    record.framework,
                    record.enabled,
                    update_to,
                )
            })
            .collect();
        let visible_count = visible.len();
        let local_keys: Vec<String> = visible.iter().map(|row| row.0.clone()).collect();
        let silk_local_scroll = self.silk_local_scroll.clone();
        let plugins_folder = if self.state.silksong_game_path.is_empty() {
            String::new()
        } else {
            format!(
                "{}\\BepInEx\\plugins",
                self.state.silksong_game_path.trim_end_matches(['\\', '/'])
            )
        };

        // ---------------- 左侧列表 ----------------
        let mut list = card()
            .min_w(px(0.))
            .min_h(px(0.))
            .id("silk-local-list")
            .overflow_y_scroll()
            .track_scroll(&silk_local_scroll)
            .p(px(6.))
            .flex_1();
        if visible.is_empty() {
            list = list.child(
                col()
                    .gap(px(8.))
                    .p(px(28.))
                    .items_center()
                    .child(icon("box", 26., BORDER_STRONG))
                    .child(faint(if installed.is_empty() {
                        "还没有安装记录，去「在线模组」挑一个 Thunderstore 包吧"
                    } else {
                        "没有符合筛选条件的插件"
                    })),
            );
        }
        for (index, (key, name, namespace, version, icon_url, framework, enabled, update_to)) in
            visible.into_iter().enumerate()
        {
            let active = self.state.silk.local_selected.iter().any(|k| k == &key)
                || selected.as_deref() == Some(key.as_str());
            let click_keys = local_keys.clone();
            let drag_keys = local_keys.clone();
            let key_for_right = key.clone();
            list = list.child(
                row()
                    .id(("silk-local-row", index))
                    .w_full()
                    .h(px(54.))
                    .flex_shrink_0()
                    .gap(px(8.))
                    .px(px(8.))
                    .rounded(px(R_MD))
                    .when(active, |d| {
                        d.bg(rgb(ACCENT_SOFT))
                            .border_1()
                            .border_color(rgb(0x2A3D63))
                    })
                    .when(!active, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                    .child(silk_image(&icon_url, 40., 40., &self.silk_images))
                    .child(
                        col()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(FS_BASE))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(TEXT))
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .overflow_hidden()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .text_size(px(FS_XS))
                                    .text_color(rgb(TEXT_FAINT))
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .overflow_hidden()
                                    .child(format!(
                                        "{}{} · {}",
                                        namespace,
                                        if framework { " · 框架" } else { "" },
                                        version_transition(&version, update_to.as_deref())
                                    )),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(5.))
                            .flex_shrink_0()
                            .child(dot(if enabled { SUCCESS } else { TEXT_FAINT }))
                            .child(
                                div()
                                    .text_size(px(FS_XS))
                                    .text_color(rgb(if enabled { SUCCESS } else { TEXT_FAINT }))
                                    .child(if enabled { "已启用" } else { "已停用" }),
                            ),
                    )
                    .child(icon("chevron", 14., TEXT_FAINT).flex_shrink_0())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            this.focus_local_list(window);
                            this.state.silk.local_dragging = true;
                            apply_silk_local_selection(
                                &mut this.state,
                                &click_keys,
                                index,
                                event.modifiers.control,
                                event.modifiers.shift,
                                false,
                            );
                            this.ensure_silk_local_readme(cx);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(MouseButton::Left)
                            && this.state.silk.local_dragging
                        {
                            apply_silk_local_selection(
                                &mut this.state,
                                &drag_keys,
                                index,
                                false,
                                false,
                                true,
                            );
                            this.ensure_silk_local_readme(cx);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        this.state.silk.local_dragging = false;
                        cx.notify();
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            this.focus_local_list(window);
                            if !this.state.silk.local_selected.contains(&key_for_right) {
                                this.state.silk.local_selected = vec![key_for_right.clone()];
                                this.state.silk.local_anchor = None;
                            }
                            this.state.silk.installed_selected = Some(key_for_right.clone());
                            let path = this.state.silksong_game_path.clone();
                            let enabled_now = this
                                .state
                                .silk
                                .installed
                                .iter()
                                .find(|r| r.key == key_for_right)
                                .map(|r| r.enabled)
                                .unwrap_or(enabled);
                            let target = !enabled_now;
                            match thunderstore::set_mod_enabled(&path, &key_for_right, target) {
                                Ok(()) => {
                                    if enabled_now {
                                        this.state.log_warning(format!(
                                            "已快速停用：{key_for_right}"
                                        ));
                                    } else {
                                        this.state.log_success(format!(
                                            "已快速启用：{key_for_right}"
                                        ));
                                    }
                                    this.state.silk.mark_installed_enabled(
                                        &[key_for_right.clone()],
                                        target,
                                    );
                                }
                                Err(e) => this.state.show_error("操作失败", e),
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        // 与空洞骑士一致：列表占满剩余宽度，详情卡按比例伸缩并封顶。
        let list_pane = col()
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .gap(px(10.))
            .when(compact, |d| d.w_full())
            .child(list)
            .child(Scrollbar::new(
                silk_local_scroll,
                self.silk_local_scrollbar_drag.clone(),
            ));

        // ---------------- 右侧详情 ----------------
        let mut detail_card = card()
            .min_w(px(0.))
            .min_h(px(0.))
            .id("silk-local-detail")
            .p(px(if compact { 12. } else { 16. }))
            .gap(px(10.))
            .overflow_y_scroll()
            .when(!compact, |d| {
                d.w(relative(0.34))
                    .min_w(px(260.))
                    .max_w(px(DETAIL_W))
                    .h_full()
                    .flex_shrink_0()
            })
            .when(compact, |d| d.w_full().flex_1());
        if let Some(record) = detail {
            let key = record.key.clone();
            let key_for_toggle = key.clone();
            let key_for_update = key.clone();
            let update_to = self.state.silk_update_for(&key);
            let enabled = record.enabled;
            let key_lower = record.key.to_ascii_lowercase();
            let is_local = key_lower.starts_with("local-");
            let detail_icon = mod_info
                .get(&key_lower)
                .map(|(icon, _)| icon.clone())
                .unwrap_or_default();
            // 一行摘要放在头部；完整说明下面按在线详情页的 README 样式渲染。
            let summary = if !record.description.trim().is_empty() {
                record.description.clone()
            } else if let Some((_, online_desc)) = mod_info.get(&key_lower) {
                if online_desc.trim().is_empty() {
                    String::new()
                } else {
                    online_desc.clone()
                }
            } else {
                String::new()
            };
            let summary = if summary.is_empty() {
                let names: Vec<&str> = record
                    .files
                    .iter()
                    .take(4)
                    .map(|f| f.rel.rsplit('/').next().unwrap_or(&f.rel))
                    .collect();
                let more = if record.files.len() > 4 {
                    format!(" 等 {} 个文件", record.files.len())
                } else {
                    String::new()
                };
                format!(
                    "这个 Mod 没有附带简介。已安装：{}{}；可点下方按钮打开插件目录查看说明文件。",
                    names.join("、"),
                    more
                )
            } else {
                summary
            };
            let cached_readme = self
                .silk_local_readmes
                .get(&key)
                .cloned()
                .unwrap_or_default();
            let has_full_readme = !record.readme.trim().is_empty() || !cached_readme.trim().is_empty();
            let body = if !record.readme.trim().is_empty() {
                record.readme.clone()
            } else if !cached_readme.trim().is_empty() {
                cached_readme
            } else {
                summary.clone()
            };
            let readme_loading = self.silk_local_readme_loading.as_deref() == Some(key.as_str());
            let readme_body: AnyElement = if has_full_readme {
                readme_view(&body).into_any_element()
            } else {
                col()
                    .gap(px(6.))
                    .child(readme_view(&body))
                    .child(if readme_loading {
                        faint("正在读取完整说明…").into_any_element()
                    } else {
                        btn_icon("补全完整说明", "refresh", Btn::Subtle)
                            .id("silk-local-fetch-readme")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ensure_silk_local_readme(cx);
                            }))
                            .into_any_element()
                    })
                    .into_any_element()
            };
            let folder = if self.state.silksong_game_path.is_empty() {
                String::new()
            } else if record.framework {
                format!(
                    "{}\\BepInEx",
                    self.state.silksong_game_path.trim_end_matches(['\\', '/'])
                )
            } else {
                format!(
                    "{}\\BepInEx\\plugins\\{}",
                    self.state.silksong_game_path.trim_end_matches(['\\', '/']),
                    record.folder
                )
            };
            detail_card = detail_card
                .child(
                    col()
                        .w_full()
                        .min_w(px(0.))
                        .gap(px(5.))
                        .child(
                            row()
                                .gap(px(12.))
                                .w_full()
                                .items_start()
                                .child(silk_icon(&detail_icon, 72., &self.silk_images))
                                .child(
                                    col()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .gap(px(5.))
                                        .child(title(record.name.clone()))
                                        .child(
                                            div()
                                                .text_size(px(FS_XS))
                                                .text_color(rgb(TEXT_FAINT))
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .child(format!(
                                                    "{}/{}",
                                                    record.namespace, record.name
                                                )),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .min_w(px(0.))
                                                .text_size(px(FS_SM))
                                                .line_height(px(18.))
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(summary.clone()),
                                        ),
                                ),
                        )
                        .child(
                            row()
                                .gap(px(5.))
                                .flex_wrap()
                                .child(badge(
                                    if is_local { "本地安装" } else { "BepInEx" },
                                    ACCENT_HOVER,
                                    ACCENT_SOFT,
                                ))
                                .child(badge(
                                    version_transition(&record.version, update_to.as_deref()),
                                    if update_to.is_some() { WARNING } else { SUCCESS },
                                    if update_to.is_some() { WARNING_SOFT } else { SUCCESS_SOFT },
                                ))
                                .child(badge(
                                    if record.framework {
                                        "前置框架"
                                    } else {
                                        "插件"
                                    },
                                    TEXT_MUTED,
                                    RAISED,
                                ))
                                .child(badge(
                                    if enabled { "已启用" } else { "已停用" },
                                    if enabled { SUCCESS } else { TEXT_FAINT },
                                    if enabled { SUCCESS_SOFT } else { RAISED },
                                )),
                        ),
                )
                .child(divider())
                .child(section_head("book", "说明（README）"))
                .child(readme_body)
                .child(div().flex_1().min_h(px(0.)))
                .child(faint(format!(
                    "作者 / 团队：{} · 安装于 {}",
                    record.namespace, record.installed_at
                )))
                .child(divider())
                .child(
                    col()
                        .gap(px(8.))
                        .w_full()
                        .child(
                            row()
                                .gap(px(10.))
                                .w_full()
                                .child(
                                    btn_icon(if enabled { "停用" } else { "启用" }, "power", Btn::Subtle)
                                        .flex_1()
                                        .min_w(px(0.))
                                        .id("silk-local-toggle")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let path = this.state.silksong_game_path.clone();
                                            let enabled_now = this
                                                .state
                                                .silk
                                                .installed
                                                .iter()
                                                .find(|r| r.key == key_for_toggle)
                                                .map(|r| r.enabled)
                                                .unwrap_or(enabled);
                                            let target = !enabled_now;
                                            match thunderstore::set_mod_enabled(&path, &key_for_toggle, target) {
                                                Ok(()) => {
                                                    if enabled_now {
                                                        this.state.log_warning(format!(
                                                            "已停用：{key_for_toggle}"
                                                        ));
                                                    } else {
                                                        this.state.log_success(format!(
                                                            "已启用：{key_for_toggle}"
                                                        ));
                                                    }
                                                    this.state.silk.mark_installed_enabled(
                                                        &[key_for_toggle.clone()],
                                                        target,
                                                    );
                                                }
                                                Err(e) => this.state.show_error("操作失败", e),
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    btn_icon("打开插件文件夹", "folder", Btn::Subtle)
                                        .flex_1()
                                        .min_w(px(0.))
                                        .id("silk-local-open")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_silk_folder(folder.clone(), cx);
                                        })),
                                ),
                        )
                        .when_some(update_to.clone(), |col, update| {
                            col.child(
                                btn_icon(format!("更新到 v{update}"), "download", Btn::Primary)
                                    .w_full()
                                    .id("silk-local-update")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.update_silk(key_for_update.clone(), cx);
                                    })),
                            )
                        })
                        .child(
                            btn_icon("卸载", "trash", Btn::Danger)
                                .w_full()
                                .id("silk-local-uninstall")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.uninstall_silk(key.clone(), cx);
                                })),
                        ),
                );
        } else {
            let folder = plugins_folder.clone();
            detail_card = detail_card
                .child(
                    col()
                        .gap(px(8.))
                        .items_center()
                        .child(icon_tile("?", 44.))
                        .child(title("没有选中插件"))
                        .child(muted("在左侧点选一个插件，这里会显示简介与操作按钮。")),
                )
                .child(div().flex_1().min_h(px(0.)))
                .child(
                    btn_icon("打开本地模组文件夹", "folder", Btn::Subtle)
                        .w_full()
                        .id("silk-local-open-root")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_silk_folder(folder.clone(), cx);
                        })),
                )
                .child(faint("手动安装支持 .zip / .dll，普通 Mod 会放进 BepInEx/plugins。"));
        }

        let main = if compact {
            col()
                .gap(px(10.))
                .flex_1()
                .min_h(px(0.))
                .child(list_pane)
                .child(detail_card)
        } else {
            // 同样不能用 widgets::row()：items_center() 会让按内容高度的列表盖住工具栏。
            div()
                .flex()
                .flex_row()
                .gap(px(10.))
                .flex_1()
                .min_h(px(0.))
                .child(list_pane)
                .child(detail_card)
        };

        // 第一行：搜索 + 常用操作，与空洞骑士本地页完全对齐。
        let toolbar = row()
            .gap(px(8.))
            .flex_wrap()
            .items_center()
            .flex_shrink_0()
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .child(self.silk_local_search.clone()),
            )
            .child(
                btn_icon("安装 Mod 文件", "download", Btn::Primary)
                    .id("silk-btn-install-mod")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.pick_silk_mod_files(cx);
                        cx.notify();
                    })),
            )
            .child(
                btn_icon("打开 plugins 文件夹", "folder", Btn::Subtle)
                    .id("silk-local-open-plugins")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let folder = if this.state.silksong_game_path.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "{}\\BepInEx\\plugins",
                                this.state.silksong_game_path.trim_end_matches(['\\', '/'])
                            )
                        };
                        this.open_silk_folder(folder, cx);
                    })),
            )
            .child(
                icon_button("refresh", TEXT_MUTED)
                    .id("silk-local-refresh")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.refresh();
                        this.state.log_info(format!(
                            "已刷新：{} 个插件",
                            this.state.silk.installed.len()
                        ));
                        cx.notify();
                    })),
            );

        // 第二行：与空洞骑士一致的全部 / 已启用 / 已停用。
        let kind = self.state.silk.local_kind;
        let mut chips = row().gap(px(2.)).flex_shrink_0();
        for (value, label) in [
            (0u8, format!("全部 {}", installed.len())),
            (
                1,
                format!(
                    "已启用 {}",
                    installed.iter().filter(|r| r.enabled).count()
                ),
            ),
            (
                2,
                format!(
                    "已停用 {}",
                    installed.iter().filter(|r| !r.enabled).count()
                ),
            ),
        ] {
            chips = chips.child(
                chip(label, kind == value)
                    .id(("silk-local-kind", value as usize))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.silk.local_kind = value;
                        cx.notify();
                    })),
            );
        }
        let filters = row()
            .gap(px(8.))
            .flex_wrap()
            .items_center()
            .flex_shrink_0()
            .child(chips)
            .child(div().flex_1())
            .child(
                btn("全选 (Ctrl+A)", Btn::Ghost)
                    .id("silk-local-select-all")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.silk.select_all_local();
                        cx.notify();
                    })),
            )
            .child(faint(format!(
                "显示 {} / {} 个插件",
                visible_count,
                installed.len()
            )));

        let mut bottom_bar = row()
            .gap(px(8.))
            .flex_wrap()
            .items_center()
            .flex_shrink_0()
            .px(pad)
            .py(px(if compact { 8. } else { 10. }))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(faint(format!("共 {} 个插件", installed.len())));
        if batch_controls_visible(self.state.silk.local_selected.len()) {
            let keys = self.state.silk.local_selected.clone();
            let for_enable = keys.clone();
            let for_disable = keys.clone();
            let for_uninstall = keys.clone();
            bottom_bar = bottom_bar
                .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER)))
                .child(
                    btn_icon("批量启用", "power", Btn::Subtle)
                        .id("silk-batch-enable")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.batch_set_silk_enabled(&for_enable, true);
                            cx.notify();
                        })),
                )
                .child(
                    btn_icon("批量停用", "power", Btn::Subtle)
                        .id("silk-batch-disable")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.batch_set_silk_enabled(&for_disable, false);
                            cx.notify();
                        })),
                )
                .child(
                    btn_icon("批量卸载", "trash", Btn::Danger)
                        .id("silk-batch-uninstall")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let keys = for_uninstall.clone();
                            let body = format!(
                                "确定卸载选中的 {} 个插件吗？\n\n会从 BepInEx 中删除对应文件，无法撤销。",
                                keys.len()
                            );
                            this.state.dialog = Some(Dialog {
                                id: this.state.next_dialog_id(),
                                title: "批量卸载插件".to_string(),
                                body,
                                danger: true,
                                confirm_label: Some("卸载".to_string()),
                                action: DialogAction::UninstallSilkMods(keys),
                            });
                            cx.notify();
                        })),
                )
                .child(faint(format!("已选 {} 个", keys.len())));
        }
        bottom_bar = bottom_bar
            .child(div().flex_1())
            .child(
                btn_icon("下载缓存", "cloud", Btn::Subtle)
                    .id("silk-local-cache")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let dir = config::silksong_download_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        this.open_in_shell(Some(dir), "丝之歌下载缓存目录");
                        cx.notify();
                    })),
            );

        div()
            .id("silk-local-page")
            .size_full()
            .flex()
            .flex_col()
            .child(
                col()
                    .gap(px(12.))
                    .p(pad)
                    .flex_1()
                    .min_h(px(0.))
                    .child(toolbar)
                    .child(filters)
                    .child(main),
            )
            .child(bottom_bar)
    }

    pub(crate) fn silk_online_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = self.state.silk.loading;
        let view_mode = self.state.silk.view_mode;
        let total = self.state.silk.total;
        let query = self.state.silk.query.clone();
        let error = self.state.silk.error.clone();
        let list_translating = !self.state.silk.translating_descriptions.is_empty();
        let silk_scroll = self.silk_scroll.clone();
        let silk_detail_scroll = self.silk_detail_scroll.clone();
        // 底部汇总条显示所有并发任务，不再只跟着最后点的一个走。
        let active_tasks: Vec<_> = self.state.silk.tasks.values().cloned().collect();
        let installing = if active_tasks.is_empty() {
            None
        } else if active_tasks.len() == 1 {
            Some(active_tasks[0].label.clone())
        } else {
            Some(format!("{} 个下载任务", active_tasks.len()))
        };
        let stage = if active_tasks.len() == 1 {
            active_tasks[0].status_text()
        } else {
            format!("{} 个任务进行中", active_tasks.len())
        };
        let progress = if active_tasks.is_empty() {
            None
        } else {
            let done = active_tasks.iter().map(|task| task.done).sum();
            let total = active_tasks.iter().map(|task| task.total).sum();
            Some((done, total))
        };
        let showing_translated = self.state.silk.listing_translated;
        let translated_names = self.state.silk.translated_names.clone();
        let translated_descriptions = self.state.silk.translated_descriptions.clone();
        let rows: Vec<(String, String, String, String, String, u64, String, bool, Option<String>)> = self
            .state
            .silk
            .filtered()
            .into_iter()
            .map(|m| {
                let installed = self.state.silk_installed_version(&m.key());
                let (name, description) = silk_list_display_texts(
                    m,
                    showing_translated,
                    &translated_names,
                    &translated_descriptions,
                );
                (
                    m.key(),
                    name,
                    m.namespace.clone(),
                    description,
                    m.icon_url.clone(),
                    m.download_count,
                    m.size_text(),
                    m.is_pinned,
                    installed,
                )
            })
            .collect();

        let ordering = self.state.silk.ordering;
        let active_filters = self.state.silk.included_categories.len()
            + self.state.silk.excluded_categories.len()
            + usize::from(!self.state.silk.section.is_empty())
            + usize::from(self.state.silk.deprecated)
            + usize::from(self.state.silk.nsfw);

        let mut list = card()
            .w_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .id("silk-online-list")
            .overflow_y_scroll()
            .track_scroll(&silk_scroll)
            .p(px(6.));
        if rows.is_empty() {
            list = list.child(
                col().gap(px(8.)).items_center().p(px(32.)).child(muted(if loading {
                    "正在从 Thunderstore 拉取丝之歌 Mod 列表…"
                } else if !query.trim().is_empty() {
                    "没有匹配的 Mod"
                } else {
                    "列表是空的，点「刷新列表」试一次"
                })),
            );
        }
        if view_mode == SilkViewMode::Cards {
            let mut grid = row().gap(px(10.)).flex_wrap();
            for (index, (key, name, namespace, description, icon_url, downloads, size, pinned, installed)) in
                rows.iter().enumerate()
            {
                let active = self.state.silk.selected.as_deref() == Some(key.as_str());
                let task = self.state.silk.tasks.get(key).cloned();
                let k = key.clone();
                grid = grid.child(
                    card()
                        .id(("silk-online-card", index))
                        .w(px(232.))
                        .min_h(px(172.))
                        .flex_shrink_0()
                        .p(px(10.))
                        .gap(px(8.))
                        .when(active, |d| d.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT)))
                        .when(!active, |d| d.hover(|s| s.border_color(rgb(BORDER_STRONG))))
                        .child(
                            row()
                                .gap(px(9.))
                                .items_center()
                                .child(silk_image(icon_url, 56., 56., &self.silk_images))
                                .child(
                                    col()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .gap(px(3.))
                                        .child(
                                            div()
                                                .text_size(px(FS_BASE))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(TEXT))
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FS_XS))
                                                .text_color(rgb(TEXT_MUTED))
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .child(namespace.clone()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(FS_XS))
                                .text_color(rgb(TEXT_MUTED))
                                .h(px(34.))
                                .overflow_hidden()
                                .child(description.clone()),
                        )
                        .child(
                            row()
                                .gap(px(6.))
                                .items_center()
                                .child(badge(format!("{} 下载", downloads), ACCENT, ACCENT_SOFT))
                                .child(badge(size.clone(), TEAL, TEAL_SOFT))
                                .when(*pinned, |r| r.child(badge("置顶", SUCCESS, SUCCESS_SOFT)))
                                .when(installed.is_some(), |r| {
                                    r.child(badge("已安装", SUCCESS, SUCCESS_SOFT))
                                }),
                        )
                        .when_some(task, |c, task| {
                            c.child(progress_bar(task.percent()))
                                .child(faint(task.status_text()))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_silk(k.clone(), cx);
                        })),
                );
            }
            list = list.child(grid);
        } else {
            for (index, (key, name, namespace, description, icon_url, downloads, size, pinned, installed)) in
                rows.iter().enumerate()
            {
                let active = self.state.silk.selected.as_deref() == Some(key.as_str());
                let task = self.state.silk.tasks.get(key).cloned();
                let pick_key = key.clone();
                // 按钮和选中区是兄弟节点：嵌套 click 在 gpui 下常只有一层收到事件。
                let action: AnyElement = if let Some(task) = task {
                    let pause_key = key.clone();
                    let cancel_key = key.clone();
                    let status = task.status_text();
                    let paused = task.paused;
                    row()
                        .gap(px(4.))
                        .w(px(168.))
                        .items_center()
                        .child(
                            col()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(FS_XS))
                                        .text_color(rgb(TEXT_MUTED))
                                        .whitespace_nowrap()
                                        .child(status),
                                )
                                .child(progress_bar(task.percent())),
                        )
                        .child(
                            btn(if paused { "继续" } else { "暂停" }, Btn::Subtle)
                                .w(px(48.))
                                .id(("silk-pause", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_silk_pause(pause_key.clone(), cx);
                                })),
                        )
                        .child(
                            btn("取消", Btn::Subtle)
                                .w(px(48.))
                                .id(("silk-cancel", index))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_silk(cancel_key.clone(), cx);
                                })),
                        )
                        .into_any_element()
                } else {
                    div().into_any_element()
                };
                list = list.child(
                    row()
                        .id(("silk-online-row", index))
                        .w_full()
                        .h(px(58.))
                        .flex_shrink_0()
                        .gap(px(10.))
                        .px(px(8.))
                        .rounded(px(R_MD))
                        .items_center()
                        .when(active, |d| d.bg(rgb(ACCENT_SOFT)).border_1().border_color(rgb(ACCENT)))
                        .when(!active, |d| d.hover(|s| s.bg(rgb(PANEL_HOVER))))
                        .child(silk_image(icon_url, 52., 44., &self.silk_images))
                        .child(
                            row()
                                .id(("silk-online-pick", index))
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(10.))
                                .items_center()
                                .child(
                                    col()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .gap(px(3.))
                                        .child(
                                            row()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .text_size(px(FS_BASE))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(rgb(TEXT))
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .overflow_hidden()
                                                        .child(name.clone()),
                                                )
                                                .when(*pinned, |r| r.child(badge("置顶", SUCCESS, SUCCESS_SOFT)))
                                                .when(installed.is_some(), |r| {
                                                    r.child(badge("已安装", SUCCESS, SUCCESS_SOFT))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FS_XS))
                                                .text_color(rgb(TEXT_MUTED))
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .overflow_hidden()
                                                .child(format!(
                                                    "{namespace} · {downloads} 下载 · {size} · {description}"
                                                )),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_silk(pick_key.clone(), cx);
                                })),
                        )
                        .child(action),
                );
            }
        }

        let detail = self.state.silk.detail.clone();
        let detail_loading = self.state.silk.detail_loading;
        let mut detail_card = card()
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .id("silk-online-detail")
            .overflow_y_scroll()
            .track_scroll(&silk_detail_scroll)
            .p(px(14.))
            .gap(px(10.));
        if let Some(item) = detail {
            let key = item.key();
            let detail_task = self.state.silk.tasks.get(&key).cloned();
            let installed_version = self.state.silk_installed_version(&key);
            let update_to = self.state.silk_update_for(&key);
            let page_url = item.page_url();
            let body = if item.readme.trim().is_empty() {
                item.description.clone()
            } else {
                item.readme.clone()
            };
            let detail_translation = self
                .state
                .silk
                .detail_translation
                .as_ref()
                .filter(|(cached_key, _)| cached_key == &key)
                .map(|(_, text)| text.clone());
            let showing_detail_translated =
                self.state.silk.detail_showing_translated && detail_translation.is_some();
            let display_body = if showing_detail_translated {
                detail_translation.clone().unwrap_or_else(|| body.clone())
            } else {
                body.clone()
            };
            let detail_translating = self.state.silk.detail_translating;
            // 先用列表项/缓存把头部显示出来：小图标完整展示，标题与简介在右侧，
            // 版本、命名空间和项目链接排成一行，和 Thunderstore 详情页同一套信息层级。
            let detail_ready = !item.download_url.is_empty();
            let website = item.website_url.clone();
            let mut header_links = row()
                .gap(px(6.))
                .flex_wrap()
                .child(badge(
                    if item.version.is_empty() {
                        "版本加载中".to_string()
                    } else {
                        format!("v{}", item.version)
                    },
                    SUCCESS,
                    SUCCESS_SOFT,
                ))
                .child(badge(item.namespace.clone(), ACCENT, ACCENT_SOFT));
            if let Some(version) = &installed_version {
                header_links = header_links.child(badge(
                    format!("已安装 · {}", version_transition(version, update_to.as_deref())),
                    if update_to.is_some() { WARNING } else { SUCCESS },
                    if update_to.is_some() { WARNING_SOFT } else { SUCCESS_SOFT },
                ));
            }
            if !website.is_empty() {
                header_links = header_links.child(
                    badge("GitHub", CYAN, CYAN_SOFT)
                        .id("silk-detail-github")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Err(e) = launch::open_url(&website) {
                                this.state.log_error(e);
                            }
                            cx.notify();
                        })),
                );
            }
            if detail_loading && !detail_ready {
                header_links = header_links.child(badge("补全中…", WARNING, WARNING_SOFT));
            }
            detail_card = detail_card
                .child(
                    card().p(px(12.)).gap(px(10.)).child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap(px(12.))
                            .child(silk_icon(&item.icon_url, 72., &self.silk_images))
                            .child(
                                col().flex_1().min_w(px(0.)).gap(px(6.)).child(
                                    div()
                                        .w_full()
                                        .min_w(px(0.))
                                        .text_size(px(FS_XL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT))
                                        .child(item.name.clone()),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w(px(0.))
                                        .text_size(px(FS_SM))
                                        .line_height(px(18.))
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(item.description.clone()),
                                )
                                .child(header_links),
                            ),
                    ),
                )
                .child(
                    row()
                        .gap(px(6.))
                        .flex_wrap()
                        .child(meta_chip(format!("作者 {}", item.author)))
                        .child(meta_chip(format!("下载 {}", item.download_count)))
                        .child(meta_chip(item.size_text())),
                );
            if !item.categories.is_empty() {
                let mut tags = row().gap(px(5.)).flex_wrap();
                for category in &item.categories {
                    tags = tags.child(tag(category.clone()));
                }
                detail_card = detail_card.child(tags);
            }
            detail_card = detail_card
                .child(
                    col()
                        .gap(px(8.))
                        .child(if let Some(task) = detail_task {
                            let pause_key = key.clone();
                            let cancel_key = key.clone();
                            let status = task.status_text();
                            let paused = task.paused;
                            col()
                                .gap(px(6.))
                                .child(progress_bar(task.percent()))
                                .child(
                                    row()
                                        .gap(px(6.))
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .text_size(px(FS_XS))
                                                .text_color(rgb(TEXT_MUTED))
                                                .child(status),
                                        )
                                        .child(
                                            btn(if paused { "继续" } else { "暂停" }, Btn::Subtle)
                                                .w(px(72.))
                                                .id("silk-detail-pause")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_silk_pause(pause_key.clone(), cx);
                                                })),
                                        )
                                        .child(
                                            btn("取消", Btn::Subtle)
                                                .w(px(72.))
                                                .id("silk-detail-cancel")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.cancel_silk(cancel_key.clone(), cx);
                                                })),
                                        ),
                                )
                                .into_any_element()
                        } else if let Some(update) = update_to.clone() {
                            btn_icon(format!("更新到 v{update}"), "download", Btn::Primary)
                                .w_full()
                                .id("silk-online-install")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_silk(key.clone(), cx);
                                }))
                                .into_any_element()
                        } else if installed_version.is_some() {
                            btn_disabled("已安装")
                                .w_full()
                                .text_color(rgb(SUCCESS))
                                .id("silk-online-install")
                                .into_any_element()
                        } else if detail_loading && !detail_ready {
                            btn_disabled("详情加载中…")
                                .w_full()
                                .id("silk-online-install")
                                .into_any_element()
                        } else {
                            btn_icon("安装", "download", Btn::Primary)
                                .w_full()
                                .id("silk-online-install")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.install_silk(key.clone(), cx);
                                    cx.notify();
                                }))
                                .into_any_element()
                        })
                        .child(
                            btn_icon("在 Thunderstore 打开", "external", Btn::Subtle)
                                .w_full()
                                .id("silk-online-open")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(e) = launch::open_url(&page_url) {
                                        this.state.log_error(e);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(divider())
                .child(
                    row()
                        .gap(px(8.))
                        .items_center()
                        .child(section_head("book", "说明（README）"))
                        .child(div().flex_1())
                        .child(
                            btn_icon(
                                if detail_translating {
                                    "翻译中…".to_string()
                                } else if showing_detail_translated {
                                    "显示原文".to_string()
                                } else {
                                    "一键翻译".to_string()
                                },
                                "sparkle",
                                Btn::Subtle,
                            )
                            .id("silk-detail-translate")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_silk_detail_translate(cx);
                            })),
                        ),
                )
                .child(readme_view(&display_body));
            if !item.dependencies.is_empty() {
                let mut deps = row().gap(px(5.)).flex_wrap();
                for dep in &item.dependencies {
                    deps = deps.child(badge(clean_md(dep), ACCENT, ACCENT_SOFT));
                }
                detail_card = detail_card
                    .child(divider())
                    .child(section_head("link", "依赖"))
                    .child(deps);
            }
            detail_card = detail_card.child(divider());
        } else if detail_loading {
            detail_card = detail_card.child(
                col().gap(px(8.)).child(icon("refresh", 24., ACCENT)).child(faint("正在读取包详情与 README…")),
            );
        } else {
            detail_card = detail_card.child(
                col().gap(px(8.)).child(icon("book", 28., TEXT_FAINT)).child(faint("点左侧 Mod 查看说明、依赖与安装按钮")),
            );
        }

        col()
            .id("silk-online-page")
            .size_full()
            .flex_1()
            .min_h(px(0.))
            .gap(px(10.))
            .child(
                card()
                    .p(px(10.))
                    .gap(px(8.))
                    .child(
                        row()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(self.silk_search.clone()),
                            )
                            .child(
                                btn_icon(format!("排序：{}  ▾", ordering.label()), "sliders", Btn::Subtle)
                                    .id("silk-sort-btn")
                                    .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                        this.state.close_dropdowns();
                                        let pos = event.position();
                                        this.state.dropdown_origin = Some(gpui::point(
                                            pos.x - px(96.),
                                            pos.y + px(20.),
                                        ));
                                        this.state.silk_sort_open = true;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                btn_icon(
                                    if active_filters == 0 {
                                        "筛选  ▾".to_string()
                                    } else {
                                        format!("筛选 {}  ▾", active_filters)
                                    },
                                    "box",
                                    Btn::Subtle,
                                )
                                .id("silk-filter-btn")
                                .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                    this.state.close_dropdowns();
                                    let pos = event.position();
                                    this.state.dropdown_origin = Some(gpui::point(
                                        pos.x - px(120.),
                                        // 菜单较高，往上贴住按钮展开，避免底部“清除全部筛选”被窗口裁掉。
                                        pos.y - px(40.),
                                    ));
                                    this.state.silk_filter_open = true;
                                    cx.notify();
                                })),
                            )
                            .child(
                                badge(
                                    "列表",
                                    if view_mode == SilkViewMode::List { ACCENT } else { TEXT_MUTED },
                                    if view_mode == SilkViewMode::List { ACCENT_SOFT } else { RAISED },
                                )
                                .id("silk-view-list")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.silk.view_mode = SilkViewMode::List;
                                    cx.notify();
                                })),
                            )
                            .child(
                                badge(
                                    "卡片",
                                    if view_mode == SilkViewMode::Cards { ACCENT } else { TEXT_MUTED },
                                    if view_mode == SilkViewMode::Cards { ACCENT_SOFT } else { RAISED },
                                )
                                .id("silk-view-cards")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.silk.view_mode = SilkViewMode::Cards;
                                    cx.notify();
                                })),
                            )
                            .child(
                                btn_icon(
                                    if list_translating {
                                        "翻译中…".to_string()
                                    } else if showing_translated {
                                        "显示原文".to_string()
                                    } else {
                                        "一键翻译".to_string()
                                    },
                                    "sparkle",
                                    Btn::Subtle,
                                )
                                .id("silk-list-translate")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_silk_list_translate(cx);
                                })),
                            )
                            .child(
                                btn_icon(if loading { "拉取中…" } else { "刷新数据" }, "refresh", Btn::Subtle)
                                    .id("silk-online-refresh")
                                    .on_click(cx.listener(|this, _, _, cx| this.fetch_silk(cx))),
                            )
                            .child(
                                btn_icon("Thunderstore", "external", Btn::Subtle)
                                    .id("silk-online-community")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Err(e) = launch::open_url(COMMUNITY_URL) {
                                            this.state.log_error(e);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(badge(
                                if loading {
                                    format!("{} · 拉取中", rows.len())
                                } else if total > rows.len() {
                                    format!("{} / {total}", rows.len())
                                } else {
                                    format!("{} 个", rows.len())
                                },
                                ACCENT,
                                ACCENT_SOFT,
                            )),
                    )
            )
            .when(!error.is_empty(), |c| c.child(faint(format!("部分数据拉取失败：{error}"))))
            .when_some(installing, |c, label| {
                c.child(
                    row()
                        .gap(px(8.))
                        .child(faint(format!("{label} · {stage}")))
                        .child(div().flex_1())
                        .child(progress_bar(percent(progress))),
                )
            })
            // 列宽一次分配到位：左列 flex_1 吃掉剩余空间，右列固定占比并设下限，
            // 列表卡自己只写 w_full()，不再在列内二次乘百分比留下大块空白。
            .child(
                div()
                    .flex()
                    .flex_row()
                    .w_full()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .gap(px(12.))
                    .child(
                        col()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .gap(px(8.))
                            .child(
                                row()
                                    .px(px(2.))
                                    .gap(px(8.))
                                    .items_center()
                                    .child(section_head("box", "模组列表"))
                                    .child(div().flex_1())
                                    .child(faint(format!("{} / {total}", rows.len()))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .min_h(px(0.))
                                    .child(list)
                                    .child(Scrollbar::new(
                                        silk_scroll,
                                        self.silk_scrollbar_drag.clone(),
                                    )),
                            ),
                    )
                    .child(
                        col()
                            .w(gpui::relative(0.45))
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .child(detail_card)
                            .child(Scrollbar::new(
                                silk_detail_scroll,
                                self.silk_detail_scrollbar_drag.clone(),
                            )),
                    ),
            )
    }

    fn pick_silk_download_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择丝之歌下载缓存目录".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.first() {
                    let text = path.to_string_lossy().to_string();
                    this.update(cx, |this, cx| {
                        match config::set_silksong_download_dir(&text) {
                            Ok(()) => {
                                this.state.settings.silk_downloads =
                                    config::silksong_download_dir().to_string_lossy().to_string();
                                this.state.log_success(format!(
                                    "丝之歌下载缓存目录：{}",
                                    this.state.settings.silk_downloads
                                ));
                            }
                            Err(e) => this.state.log_error(e),
                        }
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }
}

fn percent(progress: Option<(u64, u64)>) -> u32 {
    progress
        .map(|(done, total)| {
            if total > 0 {
                (done as f64 / total as f64 * 100.0).round() as u32
            } else {
                0
            }
        })
        .unwrap_or(0)
        .min(100)
}

/// 有缓存就画图标，没有就画占位，避免阻塞列表。
fn silk_image(
    url: &str,
    width: f32,
    height: f32,
    images: &Arc<Mutex<std::collections::HashMap<String, Arc<Image>>>>,
) -> AnyElement {
    if !url.is_empty() {
        if let Ok(cache) = images.lock() {
            if let Some(image) = cache.get(url) {
                return img(image.clone())
                    .w(px(width))
                    .h(px(height))
                    .flex_shrink_0()
                    .rounded(px(R_SM))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element();
            }
        }
    }
    div()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .rounded(px(R_SM))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(RAISED))
        .child(icon("image", 16., TEXT_FAINT))
        .into_any_element()
}

/// 详情横幅：跟随父列宽度，不再用固定 356px 把卡片撑破。
/// 详情头的小图标：方形、完整显示（Contain），不再把方形封面拉宽裁切。
fn silk_icon(
    url: &str,
    size: f32,
    images: &Arc<Mutex<std::collections::HashMap<String, Arc<Image>>>>,
) -> AnyElement {
    if !url.is_empty() {
        if let Ok(cache) = images.lock() {
            if let Some(image) = cache.get(url) {
                return img(image.clone())
                    .w(px(size))
                    .h(px(size))
                    .flex_shrink_0()
                    .rounded(px(R_MD))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element();
            }
        }
    }
    div()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .rounded(px(R_MD))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(RAISED))
        .child(icon("image", 20., TEXT_FAINT))
        .into_any_element()
}

fn meta_chip(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(R_SM))
        .bg(rgb(RAISED))
        .text_size(px(FS_XS))
        .text_color(rgb(TEXT_MUTED))
        .whitespace_nowrap()
        .child(text.into())
}

/// 极简 Markdown 清理：去掉标题/引用/列表标记与链接语法，保留可读文字。
fn clean_md(line: &str) -> String {
    let mut text = line.trim();
    loop {
        let next = text
            .strip_prefix('#')
            .or_else(|| text.strip_prefix('>'))
            .unwrap_or(text);
        if next.len() == text.len() {
            break;
        }
        text = next.trim_start();
    }
    if text.starts_with("- ") || text.starts_with("* ") {
        text = text[2..].trim_start();
    }
    text = text.trim_start_matches('!');

    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(close) = after.find("](") {
            out.push_str(&after[..close]);
            let tail = &after[close + 2..];
            match tail.find(')') {
                Some(end) => rest = &tail[end + 1..],
                None => {
                    rest = tail;
                    break;
                }
            }
        } else {
            out.push('[');
            rest = after;
        }
    }
    out.push_str(rest);
    let mut text = out.replace('`', "").replace("**", "");
    if text.starts_with("[!") {
        if let Some(end) = text.find(']') {
            let kind = text[2..end].to_ascii_uppercase();
            let label = match kind.as_str() {
                "WARNING" => "警告：",
                "NOTE" => "提示：",
                "TIP" => "建议：",
                _ => "说明：",
            };
            text = format!("{}{}", label, text[end + 1..].trim_start());
        }
    }
    text
}

/// 把 README 按行渲染成有层级的文本，避免整块原始 Markdown 糊在一起。
fn readme_view(body: &str) -> Div {
    let mut view = col().gap(px(5.));
    for raw in body.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("```") {
            continue;
        }
        let text = if trimmed.starts_with('|') {
            let cells: Vec<&str> = trimmed
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .filter(|cell| !cell.is_empty())
                .collect();
            if cells.iter().all(|cell| cell.chars().all(|c| c == '-' || c == ':')) {
                continue;
            }
            cells.join(" · ")
        } else {
            clean_md(trimmed)
        };
        if text.is_empty() {
            continue;
        }
        let line: AnyElement = if trimmed.starts_with('#') {
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(FS_LG))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(text)
                .into_any_element()
        } else if trimmed.starts_with('>') {
            div()
                .w_full()
                .min_w(px(0.))
                .pl(px(10.))
                .border_l_2()
                .border_color(rgb(ACCENT))
                .text_size(px(FS_SM))
                .line_height(px(18.))
                .text_color(rgb(TEXT_MUTED))
                .child(text)
                .into_any_element()
        } else if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            row()
                .w_full()
                .gap(px(6.))
                .items_start()
                .child(dot(ACCENT))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(FS_SM))
                        .line_height(px(18.))
                        .text_color(rgb(TEXT))
                        .child(text),
                )
                .into_any_element()
        } else {
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(FS_SM))
                .line_height(px(18.))
                .text_color(rgb(TEXT))
                .child(text)
                .into_any_element()
        };
        view = view.child(line);
    }
    view
}

/// 与空洞骑士本地列表一致：普通点击单选，Ctrl 点选，Shift 连选，按住拖拽多选。
fn apply_silk_local_selection(
    state: &mut crate::state::AppState,
    keys: &[String],
    index: usize,
    ctrl: bool,
    shift: bool,
    dragging: bool,
) {
    let Some(key) = keys.get(index).cloned() else {
        return;
    };
    if dragging {
        if !state.silk.local_selected.contains(&key) {
            state.silk.local_selected.push(key.clone());
        }
        state.silk.installed_selected = Some(key);
        return;
    }
    if shift {
        let anchor = state.silk.local_anchor.unwrap_or(0).min(keys.len().saturating_sub(1));
        let (start, end) = if anchor <= index {
            (anchor, index)
        } else {
            (index, anchor)
        };
        state.silk.local_selected = keys[start..=end].to_vec();
    } else if ctrl {
        if let Some(position) = state.silk.local_selected.iter().position(|value| value == &key) {
            state.silk.local_selected.remove(position);
        } else {
            state.silk.local_selected.push(key.clone());
        }
        state.silk.local_anchor = Some(index);
    } else {
        state.silk.local_selected = vec![key.clone()];
        state.silk.local_anchor = Some(index);
    }
    state.silk.installed_selected = Some(key);
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{batch_controls_visible, silk_list_display_texts};
    use crate::backend::thunderstore::ThunderMod;

    #[test]
    fn batch_controls_only_show_for_multi_select() {
        assert!(!batch_controls_visible(0));
        assert!(!batch_controls_visible(1));
        assert!(batch_controls_visible(2));
    }

    #[test]
    fn list_translation_displays_translated_mod_name() {
        let m = ThunderMod {
            namespace: "ns".into(),
            name: "Cool Mod".into(),
            description: "Does things".into(),
            ..Default::default()
        };
        let mut names = HashMap::new();
        names.insert(m.key(), "酷炫模组".into());
        let mut descriptions = HashMap::new();
        descriptions.insert(m.key(), "做点事情".into());

        assert_eq!(
            silk_list_display_texts(&m, false, &names, &descriptions),
            ("Cool Mod".to_string(), "Does things".to_string())
        );
        assert_eq!(
            silk_list_display_texts(&m, true, &names, &descriptions),
            ("酷炫模组".to_string(), "做点事情".to_string())
        );
    }
}
