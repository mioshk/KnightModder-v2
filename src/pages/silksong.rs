//! 丝之歌 BepInEx 页面：与 Modding API 一样是 首页 / 本地模组 / 在线模组 三页，
//! 数据换成 Thunderstore 社区包。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, rgb, AnyElement, Context, Div, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Window,
};

use crate::app::AppRoot;
use crate::backend::mods::ModSource;
use crate::backend::thunderstore::{self, ThunderMod};
use crate::backend::{art, config, launch, mods};
use crate::pages::detail::DetailSections;
use crate::pages::local_common as common;
use crate::state::{version_transition, DetailTarget, Dialog, DialogAction};
use crate::theme::*;
use crate::widgets::*;

/// 底栏在任意选中项时出现：单选显示单项启停/卸载，多选显示批量操作。
fn bottom_bar_visible(selected_count: usize) -> bool {
    selected_count > 0
}

/// 列表行显示的文本：开启译文时优先取包键对应的 Mod 名与简介译文。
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
        let has_path = !self.state.silksong_game_path.is_empty();
        let path = if has_path {
            self.state.silksong_game_path.clone()
        } else {
            "未选择游戏路径".to_string()
        };
        let downloads = self.state.settings.silk_downloads.clone();
        let plugins = if has_path {
            format!(
                "{}\\BepInEx\\plugins",
                self.state.silksong_game_path.trim_end_matches(['\\', '/'])
            )
        } else {
            "选择目录后显示".to_string()
        };

        // 丝之歌与空洞骑士各有独立笔记文件，但共用同一个图片目录。
        let note_path = if has_path || !config::notes_file_override("silk").is_empty() {
            mods::notes_file_for_key("silk", Path::new(&self.state.silksong_game_path))
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };
        let image_dir = config::note_images_dir().to_string_lossy().to_string();

        // ---------- HERO：游戏图标 + 标题 + 快捷操作 ----------
        let hero = card()
            .relative()
            .w_full()
            .p(px(18.))
            .gap(px(16.))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(12.))
                    .bottom(px(12.))
                    .w(px(3.))
                    .rounded_full()
                    .bg(rgb(if has_path { VIOLET } else { TEXT_FAINT })),
            )
            .child(
                row()
                    .gap(px(16.))
                    .flex_wrap()
                    .items_center()
                    .child(
                        div()
                            .size(px(64.))
                            .flex_shrink_0()
                            .p(px(10.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(R_LG))
                            .bg(rgb(VIOLET_SOFT))
                            .border_1()
                            .border_color(rgb(BORDER_STRONG))
                            .child(
                                img(art::hero_icon_asset(true))
                                    .w_full()
                                    .h_full()
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w(px(280.))
                            .gap(px(6.))
                            .items_start()
                            .child(
                                div()
                                    .text_size(px(FS_XL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(TEXT))
                                    .child("空洞骑士：丝之歌"),
                            )
                            .child(
                                div()
                                    .text_size(px(FS_BASE))
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Thunderstore 插件、BepInEx 与笔记，集中在这里打理。"),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                btn_icon("启动游戏", "play", Btn::Subtle)
                                    .id("silk-hero-launch")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.launch_game(false, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                btn_icon("打开目录", "folder", Btn::Ghost)
                                    .id("silk-hero-open-dir")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let dir = PathBuf::from(&this.state.silksong_game_path);
                                        this.open_in_shell(if dir.as_os_str().is_empty() {
                                            None
                                        } else {
                                            Some(dir)
                                        }, "游戏目录");
                                        cx.notify();
                                    })),
                            ),
                    ),
            );

        div()
            .id("silk-home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                col()
                    .gap(px(14.))
                    .p(px(20.))
                    .child(hero)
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
                                    )
                                    .child(
                                        btn("自动检测", Btn::Subtle)
                                            .id("silk-btn-auto-detect")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.auto_detect_silksong_dirs(cx);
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
                            .child(section_head("book", "笔记与图片"))
                            .child(path_setting_row(
                                "丝之歌笔记",
                                "book",
                                ACCENT_HOVER,
                                note_path,
                                vec![
                                    btn("更改", Btn::Subtle)
                                        .id("silk-btn-note-file-change")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_notes_file("silk", cx);
                                            cx.notify();
                                        })),
                                    btn("打开", Btn::Ghost)
                                        .id("silk-btn-note-file-open")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let file = mods::notes_file_for_key(
                                                "silk",
                                                Path::new(&this.state.silksong_game_path),
                                            );
                                            let parent = file
                                                .parent()
                                                .filter(|p| !p.as_os_str().is_empty())
                                                .map(|p| p.to_path_buf());
                                            this.open_in_shell(parent, "笔记目录");
                                            cx.notify();
                                        })),
                                    btn("恢复默认", Btn::Ghost)
                                        .id("silk-btn-note-file-reset")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_notes_file("silk", cx);
                                            cx.notify();
                                        })),
                                ],
                            ))
                            .child(path_setting_row(
                                "笔记图片",
                                "image",
                                SUCCESS,
                                image_dir,
                                vec![
                                    btn("更改", Btn::Subtle)
                                        .id("silk-btn-note-images-change")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_note_images_dir(cx);
                                            cx.notify();
                                        })),
                                    btn("打开", Btn::Ghost)
                                        .id("silk-btn-note-images-open")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let dir = config::note_images_dir();
                                            let _ = std::fs::create_dir_all(&dir);
                                            this.open_in_shell(Some(dir), "笔记图片目录");
                                            cx.notify();
                                        })),
                                    btn("恢复默认", Btn::Ghost)
                                        .id("silk-btn-note-images-reset")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_note_images_dir(cx);
                                            cx.notify();
                                        })),
                                ],
                            ))
                            .child(faint("恢复默认只切换路径，不会删除已经写好的笔记或图片。")),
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
        // 安装记录不存封面，按 namespace-name 对齐在线列表的图标与简介。
        let mut mod_info: std::collections::HashMap<String, (String, String)> =
            std::collections::HashMap::new();
        for info in &self.state.silk.mods {
            mod_info.insert(
                info.key().to_ascii_lowercase(),
                (info.icon_url.clone(), info.description.clone()),
            );
        }
        let visible: Vec<(
            String,
            String,
            String,
            String,
            String,
            bool,
            bool,
            Option<String>,
            ModSource,
        )> = self
            .state
            .silk
            .filtered_installed()
            .into_iter()
            .filter(|record| {
                self.state.silk.local_kind != 3
                    || mods::has_note_data(
                        &self.state.silksong_game_path,
                        &record.key,
                    )
            })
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
                    thunderstore::install_source(record),
                )
            })
            .collect();
        let local_keys: Vec<String> = visible.iter().map(|row| row.0.clone()).collect();
        let silk_local_scroll = self.silk_local_scroll.clone();
        let silk_local_scroll_bounds = self.silk_local_scroll_bounds.clone();
        let plugins_dir = if self.state.silksong_game_path.is_empty() {
            PathBuf::new()
        } else {
            PathBuf::from(&self.state.silksong_game_path)
                .join("BepInEx")
                .join("plugins")
        };
        let plugins_dir_exists = !plugins_dir.as_os_str().is_empty() && plugins_dir.is_dir();
        let plugins_folder = plugins_dir.to_string_lossy().into_owned();

        // ---------------- 左侧列表 ----------------
        let empty = if visible.is_empty() {
            Some(common::empty_list(if self.state.silksong_game_path.is_empty() {
                "还没有选择游戏路径"
            } else if !plugins_dir_exists {
                "BepInEx/plugins 目录还不存在，请到在线模组页安装第一个 Mod"
            } else if installed.is_empty() {
                "BepInEx/plugins 目录是空的，请到在线模组页挑选你想要安装的mod"
            } else {
                "没有符合条件的 Mod"
            }))
        } else {
            None
        };
        let mut row_elements: Vec<AnyElement> = Vec::new();
        for (
            index,
            (key, name, namespace, version, icon_url, framework, enabled, update_to, source),
        ) in visible.into_iter().enumerate()
        {
            let active = self
                .state
                .is_detail_target(&DetailTarget::SilkLocal(key.clone()))
                || self.state.silk.local_selected.iter().any(|v| v == &key);
            let id = common::mod_element_id(&key);
            let click_keys = local_keys.clone();
            let drag_keys = local_keys.clone();
            let key_for_right = key.clone();
            let key_for_update = key.clone();
            let key_for_detail = key.clone();
            let secondary = format!(
                "{}{} · {}",
                namespace,
                if framework { " · 框架" } else { "" },
                version_transition(&version, update_to.as_deref())
            );
            let trailing = update_to.clone().map(|_| {
                let key_for_update = key_for_update.clone();
                common::row_update_button("silk-update", index)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_silk(key_for_update.clone(), cx);
                    }))
                    .into_any_element()
            });

            row_elements.push(common::local_row(
                common::LocalRowContent {
                    id: ("silk-local-row", id),
                    pick_id: ("silk-local-pick", id),
                    selected: active,
                    enabled,
                    leading: Some(silk_image(self, cx, &icon_url, 40., 40., true)),
                    primary: name,
                    secondary,
                    badges: vec![common::source_badge(source)],
                    trailing,
                },
                common::LocalRowCallbacks {
                    left_down: Arc::new(
                        move |this: &mut AppRoot,
                              event: &MouseDownEvent,
                              window: &mut Window,
                              cx: &mut Context<AppRoot>| {
                            let multi = event.modifiers.control
                                || event.modifiers.shift
                                || this.state.multi_select_mode;
                            this.focus_local_list(window);
                            this.state.silk.local_dragging = true;
                            apply_silk_local_selection(
                                &mut this.state,
                                &click_keys,
                                index,
                                multi && !event.modifiers.shift,
                                event.modifiers.shift,
                                false,
                            );
                            if multi {
                                this.state.close_detail();
                            } else {
                                let target = DetailTarget::SilkLocal(key_for_detail.clone());
                                let closing =
                                    this.state.detail_target.as_ref() == Some(&target);
                                this.state.toggle_detail(target);
                                if closing {
                                    this.state.silk.local_selected.clear();
                                    this.state.silk.local_anchor = None;
                                    this.state.silk.installed_selected = None;
                                }
                            }
                            this.ensure_silk_local_readme(cx);
                            cx.notify();
                        },
                    ),
                    mouse_move: Arc::new(
                        move |this: &mut AppRoot,
                              event: &MouseMoveEvent,
                              _window: &mut Window,
                              cx: &mut Context<AppRoot>| {
                            if event.pressed_button == Some(MouseButton::Left)
                                && this.state.silk.local_dragging
                            {
                                this.state.close_detail();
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
                        },
                    ),
                    left_up: Arc::new(
                        move |this: &mut AppRoot,
                              _event: &MouseUpEvent,
                              _window: &mut Window,
                              cx: &mut Context<AppRoot>| {
                            this.state.silk.local_dragging = false;
                            cx.notify();
                        },
                    ),
                    right_down: Arc::new(
                        move |this: &mut AppRoot,
                              _event: &MouseDownEvent,
                              window: &mut Window,
                              cx: &mut Context<AppRoot>| {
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
                                        this.state.log_success(format!(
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
                        },
                    ),
                },
                cx,
            ));
        }
        let list = card()
            .min_w(px(0.))
            .min_h(px(0.))
            .id("silk-local-list")
            .overflow_y_scroll()
            .track_scroll(&silk_local_scroll)
            .p(px(6.))
            .flex_1()
            .child(common::local_rows(empty, row_elements));
        // 与空洞骑士一致：列表占满剩余宽度，详情卡按比例伸缩并封顶。
        let list_pane = col()
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .when(compact, |d| d.w_full())
            .child(
                div()
                    .id("silk-local-list-pane")
                    .track_scroll(&silk_local_scroll_bounds)
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .pr(px(SCROLL_GUTTER))
                    .child(list)
                    .child(Scrollbar::new_with_bounds(
                        silk_local_scroll,
                        silk_local_scroll_bounds,
                        self.silk_local_scrollbar_drag.clone(),
                    )),
            );

        let main = list_pane;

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
                    .child(self.search_field_with_clear(
                        self.silk_local_search.clone(),
                        "silk-local-search-clear",
                        cx,
                    )),
            )
            .child(
                common::install_files_button("silk-btn-install-mod").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.pick_silk_mod_files(cx);
                        cx.notify();
                    },
                )),
            )
            .child(
                common::mod_dir_button("silk-local-open-root").on_click(
                    cx.listener(move |this, _, _, cx| {
                        let folder = plugins_folder.clone();
                        this.open_silk_folder(folder, cx);
                    }),
                ),
            );

        // 第二行：与空洞骑士一致的全部 / 已启用 / 已停用 / 笔记。
        let kind = self.state.silk.local_kind;
        let silk_game_path = self.state.silksong_game_path.clone();
        let noted = installed
            .iter()
            .filter(|r| mods::has_note_data(&silk_game_path, &r.key))
            .count();
        let labels = common::filter_labels(
            installed.len(),
            installed.iter().filter(|r| r.enabled).count(),
            noted,
        );
        let mut chips = row().gap(px(2.)).flex_shrink_0();
        for (value, label) in [
            (0u8, labels[0].clone()),
            (1, labels[1].clone()),
            (2, labels[2].clone()),
            (3, labels[3].clone()),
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
            .child(
                common::multi_select_checkbox(
                    self.state.multi_select_mode,
                    "silk-local-multi-select",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    let enabled = !this.state.multi_select_mode;
                    this.state.set_multi_select_mode(enabled);
                    cx.notify();
                })),
            )
            .child(chips)
            .child(div().flex_1())
            .child(
                common::sort_button(
                    common::sort_label(self.state.silk.local_sort.label()),
                    "silk-local-sort-btn",
                )
                .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                    let was_open = this.state.silk_local_sort_open;
                    this.state.close_dropdowns();
                    let pos = event.position();
                    this.state.dropdown_origin =
                        Some(gpui::point(pos.x - px(88.), pos.y + px(20.)));
                    this.state.silk_local_sort_open = !was_open;
                    cx.notify();
                })),
            );

        // 底栏在选中本地模组时出现：单选放单项操作，多选放批量操作。
        let selected = self.state.silk.local_selected.clone();
        let has_selection = bottom_bar_visible(selected.len());
        let single_key = if selected.len() == 1 {
            selected.first().cloned()
        } else {
            None
        };
        let mut bottom_bar = common::bottom_bar(pad, compact);
        if let Some(key) = single_key {
            let enabled_now = self
                .state
                .silk
                .installed
                .iter()
                .find(|r| r.key == key)
                .map(|r| r.enabled)
                .unwrap_or(false);
            let key_for_toggle = key.clone();
            let key_for_uninstall = key;
            bottom_bar = bottom_bar
                .child(
                    common::toggle_button(enabled_now, "silk-local-toggle").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let path = this.state.silksong_game_path.clone();
                            let enabled = this
                                .state
                                .silk
                                .installed
                                .iter()
                                .find(|r| r.key == key_for_toggle)
                                .map(|r| r.enabled)
                                .unwrap_or(enabled_now);
                            let target = !enabled;
                            match thunderstore::set_mod_enabled(&path, &key_for_toggle, target) {
                                Ok(()) => {
                                    if enabled {
                                        this.state.log_success(format!(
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
                        }),
                    ),
                )
                .child(
                    common::delete_button("silk-local-uninstall").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.uninstall_silk(key_for_uninstall.clone(), cx);
                        },
                    )),
                )
                .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER)))
                .child(common::selected_count(1));
        } else {
            let for_enable = selected.clone();
            let for_disable = selected.clone();
            let for_uninstall = selected.clone();
            bottom_bar = bottom_bar
                .child(
                    common::batch_enable_button("silk-batch-enable").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.state.batch_set_silk_enabled(&for_enable, true);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    common::batch_disable_button("silk-batch-disable").on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.state.batch_set_silk_enabled(&for_disable, false);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    common::batch_remove_button("silk-batch-uninstall").on_click(
                        cx.listener(move |this, _, _, cx| {
                            let keys = for_uninstall.clone();
                            let body = format!(
                                "确定删除选中的 {} 个 Mod 吗？\n\n会从 BepInEx 中删除对应文件，无法撤销。",
                                keys.len()
                            );
                            this.state.dialog = Some(Dialog {
                                id: this.state.next_dialog_id(),
                                title: "批量删除 Mod".to_string(),
                                body,
                                danger: true,
                                confirm_label: Some("删除".to_string()),
                                action: DialogAction::UninstallSilkMods(keys),
                                choices: Vec::new(),
                            });
                            cx.notify();
                        }),
                    ),
                )
                .child(div().w(px(1.)).h(px(20.)).bg(rgb(BORDER)))
                .child(common::selected_count(selected.len()));
        }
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
            .when(has_selection, |d| d.child(bottom_bar))
    }

    /// 丝之歌本地插件详情：README 与元数据滚动，路径 / 配置 / 启停固定底栏。
    pub(crate) fn silk_local_detail(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> DetailSections {
        let Some(record) = self
            .state
            .silk
            .installed
            .iter()
            .find(|r| r.key == key)
            .cloned()
        else {
            return DetailSections {
                body: common::empty_detail("插件已卸载", "它不在 BepInEx 插件目录里了。")
                    .into_any_element(),
                actions: div().into_any_element(),
            };
        };

        let mut mod_info: HashMap<String, (String, String)> = HashMap::new();
        for info in &self.state.silk.mods {
            mod_info.insert(
                info.key().to_ascii_lowercase(),
                (info.icon_url.clone(), info.description.clone()),
            );
        }
        let key_for_update = record.key.clone();
        let update_to = self.state.silk_update_for(&record.key);
        let enabled = record.enabled;
        let key_lower = record.key.to_ascii_lowercase();
        let detail_icon = mod_info
            .get(&key_lower)
            .map(|(icon, _)| icon.clone())
            .unwrap_or_default();
        let summary = if !record.description.trim().is_empty() {
            record.description.clone()
        } else if let Some((_, online_desc)) = mod_info.get(&key_lower) {
            online_desc.clone()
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
            .get(&record.key)
            .cloned()
            .unwrap_or_default();
        let has_full_readme =
            !record.readme.trim().is_empty() || !cached_readme.trim().is_empty();
        let body_text = if !record.readme.trim().is_empty() {
            record.readme.clone()
        } else if !cached_readme.trim().is_empty() {
            cached_readme
        } else {
            summary.clone()
        };
        let readme_loading =
            self.silk_local_readme_loading.as_deref() == Some(record.key.as_str());
        let readme_body: AnyElement = if has_full_readme {
            readme_view(&body_text).into_any_element()
        } else {
            col()
                .gap(px(6.))
                .child(readme_view(&body_text))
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
        let game_root = PathBuf::from(&self.state.silksong_game_path);
        let folder = if self.state.silksong_game_path.is_empty() {
            PathBuf::new()
        } else if record.framework {
            game_root.join("BepInEx")
        } else {
            game_root.join("BepInEx").join("plugins").join(&record.folder)
        };
        let config_file = if self.state.silksong_game_path.is_empty() {
            None
        } else {
            thunderstore::find_config_file(&self.state.silksong_game_path, &record)
        };

        let note_key = record.key.clone();
        let note_game_path = self.state.silksong_game_path.clone();
        let note = mods::read_note_data(&note_game_path, &note_key);
        let has_note = !note.is_empty();
        let note_card = self.note_detail_card(&note, "silk-note-detail-image", cx);

        let body = col()
            .w_full()
            .min_w(px(0.))
            .gap(px(10.))
            .child(
                row()
                    .gap(px(12.))
                    .w_full()
                    .items_start()
                    .child(silk_icon(self, cx, &detail_icon, 72.))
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
                                    .child(format!("{}/{}", record.namespace, record.name)),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.))
                                    .text_size(px(FS_SM))
                                    .line_height(px(18.))
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(summary),
                            ),
                    ),
            )
            .child(
                row()
                    .gap(px(5.))
                    .flex_wrap()
                    .child(common::source_badge(thunderstore::install_source(&record)))
                    .child(badge(
                        version_transition(&record.version, update_to.as_deref()),
                        if update_to.is_some() { WARNING } else { SUCCESS },
                        if update_to.is_some() { WARNING_SOFT } else { SUCCESS_SOFT },
                    ))
                    .child(badge(
                        if record.framework { "前置框架" } else { "插件" },
                        TEXT_MUTED,
                        RAISED,
                    ))
                    .child(badge(
                        if enabled { "已启用" } else { "已停用" },
                        if enabled { SUCCESS } else { TEXT_FAINT },
                        if enabled { SUCCESS_SOFT } else { RAISED },
                    )),
            )
            .child(divider())
            .child(section_head("book", "说明（README）"))
            .child(readme_body)
            .child(faint(format!(
                "作者 / 团队：{} · 安装于 {}",
                record.namespace, record.installed_at
            )))
            .when(has_note, |d| d.child(note_card));

        let actions = col()
            .w_full()
            .gap(px(6.))
            .child({
                let target = folder.clone();
                common::open_mod_folder_button("silk-local-open").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.open_silk_folder(
                            target.to_string_lossy().into_owned(),
                            cx,
                        );
                    },
                ))
            })
            .child(common::config_file_button(
                config_file,
                "silk-local-config",
                cx,
            ))
            .when_some(update_to.clone(), |col, update| {
                col.child(
                    common::update_button(
                        format!("更新到 v{update}"),
                        "silk-local-update",
                        Btn::Primary,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_silk(key_for_update.clone(), cx);
                    })),
                )
            })
            .child(self.note_edit_button(
                "btn-silk-note",
                note_key.clone(),
                note_game_path.clone(),
                cx,
            ));

        DetailSections {
            body: body.into_any_element(),
            actions: actions.into_any_element(),
        }
    }

    pub(crate) fn silk_online_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let loading = self.state.silk.loading;
        let total = self.state.silk.total;
        let query = self.state.silk.query.clone();
        let error = self.state.silk.error.clone();
        let list_translating = !self.state.silk.translating_descriptions.is_empty();
        let silk_scroll = self.silk_scroll.clone();
        let silk_scroll_bounds = self.silk_scroll_bounds.clone();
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
            .silk_filtered()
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
        // 列表没有用虚拟容器：只构造可视范围附近的几十行，其余用等高占位撑开滚动区，
        // 避免一帧里把 400+ 行全部建成元素并请求封面。
        // 不能用 top_item()/bottom_item()：它们数的是当前已构造的子元素（占位 + 几十行），
        // 不是原始 Mod 行号，滚到深处就会一直渲染顶部附近的行，表现为列表空白。
        const ROW_HEIGHT: f32 = 58.0;
        const LIST_PADDING: f32 = 6.0;
        const OVERSCAN_ROWS: usize = 8;
        const MIN_RENDER_ROWS: usize = 24;
        // gpui 向下滚动时 offset.y 是负值，自定义滚动条也是按 -offset.y 算进度。
        let scroll_top = (-f32::from(silk_scroll.offset().y) - LIST_PADDING).max(0.0);
        let viewport_height = f32::from(silk_scroll.bounds().size.height).max(0.0);
        let first_visible = (scroll_top / ROW_HEIGHT) as usize;
        let visible_rows = (viewport_height / ROW_HEIGHT) as usize;
        let first_visible = first_visible.saturating_sub(OVERSCAN_ROWS).min(rows.len());
        let last_visible = first_visible
            .saturating_add(visible_rows)
            .saturating_add(OVERSCAN_ROWS * 2)
            .max(first_visible.saturating_add(MIN_RENDER_ROWS))
            .min(rows.len());
        if first_visible > 0 {
            list = list.child(
                div()
                    .h(px(ROW_HEIGHT * first_visible as f32))
                    .flex_shrink_0(),
            );
        }
        for (index, (key, name, namespace, description, icon_url, downloads, size, pinned, installed)) in rows
            .iter()
            .enumerate()
            .skip(first_visible)
            .take(last_visible.saturating_sub(first_visible))
        {
            let load_icon = true;
            let active = self
                .state
                .is_detail_target(&DetailTarget::SilkOnline(key.clone()));
            let task = self.state.silk.tasks.get(key).cloned();
            let pick_key = key.clone();
            let install_key = key.clone();
            let update_to = self.state.silk_update_for(key);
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
            } else if update_to.is_some() {
                btn("更新", Btn::Subtle)
                    .w(px(64.))
                    .id(("silk-online-row-action", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.install_silk(install_key.clone(), cx);
                        cx.notify();
                    }))
                    .into_any_element()
            } else if installed.is_some() {
                btn_disabled("已安装")
                    .w(px(64.))
                    .text_color(rgb(SUCCESS))
                    .id(("silk-online-row-action", index))
                    .into_any_element()
            } else {
                btn("安装", Btn::Primary)
                    .w(px(64.))
                    .id(("silk-online-row-action", index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.install_silk(install_key.clone(), cx);
                        cx.notify();
                    }))
                    .into_any_element()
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
                    .child(silk_image(self, cx, icon_url, 52., 44., load_icon))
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
                                this.state.toggle_detail(DetailTarget::SilkOnline(
                                    pick_key.clone(),
                                ));
                                this.maybe_auto_translate_silk_detail(&pick_key, cx);
                                cx.notify();
                            })),
                    )
                    .child(action),
            );
        }
        if last_visible < rows.len() {
            list = list.child(
                div()
                    .h(px(ROW_HEIGHT * (rows.len() - last_visible) as f32))
                    .flex_shrink_0(),
            );
        }

        col()
            .id("silk-online-page")
            .size_full()
            .flex_1()
            .min_h(px(0.))
            .gap(px(10.))
            .child(
                // 搜索独占一行，操作按钮排在下面一行；两个在线页共用同一容器样式。
                online_toolbar()
                    // 第一行：搜索框铺满整行。
                    .child(
                        row()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(self.search_field_with_clear(
                                        self.silk_search.clone(),
                                        "silk-search-clear",
                                        cx,
                                    )),
                            ),
                    )
                    // 第二行：排序 / 筛选 / 翻译 / 刷新 / 数量。
                    .child(
                        row()
                            .gap(px(8.))
                            .items_center()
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
            // 详情移到全高右侧抽屉后，列表独占中间栏的全部宽度。
            .child(
                col()
                    .px(px(18.))
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .gap(px(8.))
                    .child(
                        row()
                            .gap(px(10.))
                            .items_center()
                            .child(icon("box", 17., ACCENT))
                            .child(title("模组列表"))
                            .child(div().flex_1())
                            .child({
                                let labels = self.state.silk_install_labels();
                                let label =
                                    labels[self.state.silk_install_filter as usize].clone();
                                btn(format!("{label}  ▾"), Btn::Subtle)
                                    .id("btn-silk-install-filter")
                                    .on_click(cx.listener(
                                        |this, event: &gpui::ClickEvent, _, cx| {
                                            let pos = event.position();
                                            this.state.close_dropdowns();
                                            this.state.dropdown_origin = Some(gpui::point(
                                                pos.x - px(70.),
                                                pos.y + px(20.),
                                            ));
                                            this.state.silk_install_filter_open = true;
                                            cx.notify();
                                        },
                                    ))
                            }),
                    )
                    .child(
                        div()
                            .id("silk-online-list-pane")
                            .track_scroll(&silk_scroll_bounds)
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .pr(px(SCROLL_GUTTER))
                            .child(list)
                            .child(Scrollbar::new_with_bounds(
                                silk_scroll,
                                silk_scroll_bounds,
                                self.silk_scrollbar_drag.clone(),
                            )),
                    ),
            )
    }

    /// 丝之歌在线详情：README 滚动，安装 / 更新 / 翻译固定底栏。
    pub(crate) fn silk_online_detail(
        &mut self,
        key: &str,
        cx: &mut Context<Self>,
    ) -> DetailSections {
        let item = self
            .state
            .silk
            .detail
            .iter()
            .find(|m| m.key() == key)
            .cloned()
            .or_else(|| {
                self.state
                    .silk
                    .mods
                    .iter()
                    .find(|m| m.key() == key)
                    .cloned()
            });
        let Some(item) = item else {
            return DetailSections {
                body: common::empty_detail("找不到这个包", "它可能已从 Thunderstore 下架。")
                    .into_any_element(),
                actions: div().into_any_element(),
            };
        };

        let key = item.key();
        let auto_translate = self.state.settings.silk_detail_auto_translate;
        let detail_task = self.state.silk.tasks.get(&key).cloned();
        let installed_version = self.state.silk_installed_version(&key);
        let update_to = self.state.silk_update_for(&key);
        let page_url = item.page_url();
        let body_text = if item.readme.trim().is_empty() {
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
            detail_translation.clone().unwrap_or_else(|| body_text.clone())
        } else {
            body_text
        };
        let detail_translating = self.state.silk.detail_translating;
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
            let url = website.clone();
            header_links = header_links.child(
                badge("GitHub", CYAN, CYAN_SOFT)
                    .id("silk-detail-github")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = launch::open_url(&url) {
                            this.state.log_error(e);
                        }
                        cx.notify();
                    })),
            );
        }
        if item.download_url.is_empty() && self.state.silk.detail_loading {
            header_links = header_links.child(badge("补全中…", WARNING, WARNING_SOFT));
        }

        let mut body = col()
            .w_full()
            .min_w(px(0.))
            .gap(px(10.))
            .child(
                card().p(px(12.)).gap(px(10.)).child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(12.))
                        .child(silk_icon(self, cx, &item.icon_url, 72.))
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
            body = body.child(tags);
        }
        body = body
            .child(section_head("book", "说明（README）"))
            .child(readme_view(&display_body));
        if !item.dependencies.is_empty() {
            let mut deps = row().gap(px(5.)).flex_wrap();
            for dep in &item.dependencies {
                let label = clean_md(dep);
                let installed = thunderstore::parse_dependency(dep)
                    .and_then(|(namespace, name, _)| {
                        self.state
                            .silk_installed_version(&format!("{namespace}-{name}"))
                    })
                    .is_some();
                if installed {
                    deps = deps.child(
                        row()
                            .gap(px(4.))
                            .child(badge(label, SUCCESS, SUCCESS_SOFT))
                            .child(installed_dot()),
                    );
                } else {
                    deps = deps.child(badge(label, ACCENT, ACCENT_SOFT));
                }
            }
            body = body
                .child(divider())
                .child(section_head("link", "依赖"))
                .child(deps);
        }

        let actions = col()
            .w_full()
            .gap(px(8.))
            .child(
                row()
                    .id("silk-detail-auto-translate")
                    .h(px(28.))
                    .gap(px(8.))
                    .items_center()
                    .cursor_pointer()
                    .px(px(2.))
                    .rounded(px(R_SM))
                    .hover(|s| s.bg(rgb(RAISED)))
                    .child(filter_checkbox(auto_translate))
                    .child(
                        div()
                            .text_size(px(FS_SM))
                            .text_color(rgb(if auto_translate { SUCCESS } else { TEXT_MUTED }))
                            .child("总是打开一键翻译"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_silk_detail_auto_translate(cx);
                    })),
            )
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
                let update_key = key.clone();
                btn_icon(format!("更新到 v{update}"), "download", Btn::Primary)
                    .w_full()
                    .id("silk-online-install")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update_silk(update_key.clone(), cx);
                    }))
                    .into_any_element()
            } else if installed_version.is_some() {
                btn_disabled("已安装")
                    .w_full()
                    .text_color(rgb(SUCCESS))
                    .id("silk-online-install")
                    .into_any_element()
            } else {
                let install_key = key.clone();
                btn_icon("安装", "download", Btn::Primary)
                    .w_full()
                    .id("silk-online-install")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.install_silk(install_key.clone(), cx);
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
            )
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
                .w_full()
                .id("silk-detail-translate")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_silk_detail_translate(cx);
                })),
            );

        DetailSections {
            body: body.into_any_element(),
            actions: actions.into_any_element(),
        }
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
    this: &mut AppRoot,
    cx: &mut Context<AppRoot>,
    url: &str,
    width: f32,
    height: f32,
    load: bool,
) -> AnyElement {
    if !url.is_empty() {
        if let Ok(cache) = this.silk_images.lock() {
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
        if load {
            this.request_silk_image(url, cx);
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
    this: &mut AppRoot,
    cx: &mut Context<AppRoot>,
    url: &str,
    size: f32,
) -> AnyElement {
    if !url.is_empty() {
        if let Ok(cache) = this.silk_images.lock() {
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
        this.request_silk_image(url, cx);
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
pub(crate) fn clean_md(line: &str) -> String {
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
/// 空洞骑士在线详情也复用这份渲染，保证两种详情的说明区样式一致。
pub(crate) fn readme_view(body: &str) -> Div {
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

/// 丝之歌的薄包装：共用选区核心，只把结果写回本游戏的字段。
fn apply_silk_local_selection(
    state: &mut crate::state::AppState,
    keys: &[String],
    index: usize,
    ctrl: bool,
    shift: bool,
    dragging: bool,
) {
    let Some(outcome) = common::selection_outcome(
        keys,
        &state.silk.local_selected,
        state.silk.local_anchor,
        index,
        ctrl,
        shift,
        dragging,
    ) else {
        return;
    };
    state.silk.local_selected = outcome.selected;
    if let common::AnchorUpdate::Set(anchor) = outcome.anchor {
        state.silk.local_anchor = Some(anchor);
    }
    state.silk.installed_selected = Some(outcome.current);
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{bottom_bar_visible, silk_list_display_texts};
    use crate::backend::thunderstore::ThunderMod;

    #[test]
    fn bottom_bar_shows_for_any_selection() {
        assert!(!bottom_bar_visible(0));
        assert!(bottom_bar_visible(1));
        assert!(bottom_bar_visible(2));
    }

    #[test]
    fn online_toolbar_has_no_card_mode_or_community_button() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let toolbar_start = code
            .find("fn silk_online_view(")
            .expect("应有在线模组页");
        let toolbar = &code[toolbar_start..];
        assert!(
            !toolbar.contains("SilkViewMode")
                && !toolbar.contains("view_mode")
                && !toolbar.contains("\"卡片\"")
                && !toolbar.contains("silk-view-list")
                && !toolbar.contains("silk-view-cards"),
            "在线页不能再有列表/卡片展示模式切换"
        );
        assert!(
            !toolbar.contains("silk-online-community")
                && !toolbar.contains("btn_icon(\"Thunderstore\""),
            "在线页工具栏不能再有 Thunderstore 外链按钮"
        );
        assert!(
            toolbar.contains("online_toolbar()"),
            "两个在线页应复用同一工具栏容器"
        );
        assert!(
            toolbar.contains("第一行：搜索框铺满整行")
                && toolbar.contains("第二行：排序 / 筛选 / 翻译 / 刷新 / 数量"),
            "搜索必须独占一行，其他按钮排到下一行"
        );
        let list_header = toolbar
            .find("title(\"模组列表\")")
            .expect("丝之歌在线页应有带图标的模组列表标题");
        let before_header = &toolbar[list_header.saturating_sub(600)..list_header];
        assert!(
            before_header.contains("icon(\"box\", 17., ACCENT)")
                && before_header.contains(".px(px(18.))")
                && before_header.contains(".gap(px(10.))"),
            "列表标题必须用与顶部相同的图标尺寸/间距，并随 18px 列表边距一起对齐"
        );
        assert!(
            code.contains("btn-silk-install-filter")
                && code.contains("silk_install_labels()")
                && !code.contains("faint(format!(\"{} / {total}\", rows.len()))"),
            "模组列表右侧应是带数量的安装状态下拉，不再是 x/total 文本"
        );
        assert!(
            code.contains(".silk_filtered()") && !code.contains(".silk\n            .filtered()"),
            "丝之歌在线列表应按当前安装状态筛选"
        );
        let app = include_str!("../app.rs");
        let app = app.split("#[cfg(test)]").next().unwrap_or(app);
        let install_start = app
            .find("} else if self.state.silk_install_filter_open {")
            .expect("应有丝之歌安装状态下拉");
        let install_end = app[install_start..]
            .find("} else if self.state.online_sort_open {")
            .map(|offset| install_start + offset)
            .unwrap_or(app.len());
        let install = &app[install_start..install_end];
        assert!(
            install.contains("silk-install-filter-menu")
                && install.contains("silk_install_labels()")
                && install.contains("silk-install-filter-option"),
            "丝之歌安装状态下拉应列出全部/已安装/未安装/待更新及各自数量"
        );
        let widgets = include_str!("../widgets.rs");
        let widgets = widgets.split("#[cfg(test)]").next().unwrap_or(widgets);
        let container_start = widgets
            .find("fn online_toolbar()")
            .expect("应有共享工具栏容器");
        let container = &widgets[container_start..container_start + 280];
        assert!(
            container.contains("bg(rgb(PANEL))") && !container.contains("rounded("),
            "共享工具栏必须去掉圆角"
        );

        let state = include_str!("../state.rs");
        let state = state.split("#[cfg(test)]").next().unwrap_or(state);
        assert!(
            !state.contains("SilkViewMode") && !state.contains("view_mode"),
            "状态里不能再保留卡片模式字段"
        );
    }

    #[test]
    fn silk_online_list_builds_only_rows_near_viewport() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        for needle in [
            "const ROW_HEIGHT: f32 = 58.0;",
            "const MIN_RENDER_ROWS: usize = 24;",
            "-f32::from(silk_scroll.offset().y)",
            "f32::from(silk_scroll.bounds().size.height)",
            ".skip(first_visible)",
            ".take(last_visible.saturating_sub(first_visible))",
            "ROW_HEIGHT * first_visible as f32",
            "ROW_HEIGHT * (rows.len() - last_visible) as f32",
            "silk_image(self, cx, icon_url, 52., 44., load_icon)",
        ] {
            assert!(code.contains(needle), "缺少可见行渲染约束: {needle}");
        }
        assert!(
            !code.contains("silk_scroll.top_item()") && !code.contains("silk_scroll.bottom_item()"),
            "虚拟列表不能再用当前子元素索引推算原始行号"
        );
    }

    #[test]
    fn silk_online_rows_have_same_install_action_as_hollow() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        for needle in [
            "(\"silk-online-row-action\", index)",
            "btn(\"更新\", Btn::Subtle)",
            "btn_disabled(\"已安装\")",
            "btn(\"安装\", Btn::Primary)",
            "this.install_silk(install_key.clone(), cx)",
        ] {
            assert!(code.contains(needle), "丝之歌在线行缺少动作按钮: {needle}");
        }
        assert!(
            code.matches("this.install_silk(install_key.clone(), cx)").count() >= 2,
            "安装和更新都应直接调用 install_silk"
        );
    }

    #[test]
    fn silk_detail_install_button_is_clickable_before_detail_loads() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn silk_online_detail(")
            .expect("应有丝之歌在线详情抽屉");
        let end = code
            .find("fn pick_silk_download_dir(")
            .expect("应能定位详情抽屉末尾");
        let detail = &code[start..end];
        assert!(
            !detail.contains("详情加载中…"),
            "详情未加载完不能再禁用安装按钮"
        );
        assert!(
            detail.contains("btn_icon(\"安装\", \"download\", Btn::Primary)")
                && detail.contains("this.install_silk(install_key.clone(), cx)"),
            "详情打开时就应显示可点击的安装按钮"
        );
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

    #[test]
    fn silk_detail_auto_translate_toggle_is_wired() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(code.contains("id(\"silk-detail-auto-translate\")"));
        assert!(code.contains("总是打开一键翻译"));
        assert!(code.contains("toggle_silk_detail_auto_translate(cx)"));
        assert!(code.contains("maybe_auto_translate_silk_detail"));

        let app = include_str!("../app.rs");
        assert!(app.contains("pub fn toggle_silk_detail_auto_translate"));
        assert!(app.contains("config::set_silk_detail_auto_translate(enabled)"));
        assert!(app.contains("pub fn maybe_auto_translate_silk_detail"));
        assert!(app.contains("this.maybe_auto_translate_silk_detail(&selected_key, cx)"));

        let config = include_str!("../backend/config.rs");
        assert!(config.contains("pub fn silk_detail_auto_translate()"));
        assert!(config.contains("pub fn set_silk_detail_auto_translate(enabled: bool)"));

        let state = include_str!("../state.rs");
        assert!(state.contains("silk_detail_auto_translate: config::silk_detail_auto_translate()"));
    }
}
