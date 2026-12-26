//! 丝之歌 BepInEx 页面：与 Modding API 一样是 首页 / 本地模组 / 在线模组 三页，
//! 数据换成 Thunderstore 社区包。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, img, prelude::*, px, AnyElement, Context, Div, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Window,
};

use crate::app::AppRoot;
use crate::backend::mods::ModSource;
use crate::backend::thunderstore::{self, ThunderMod};
use crate::backend::{art, config, launch, mods, profiles};
use crate::pages::detail::DetailSections;
use crate::pages::local_common as common;
use crate::state::{
    version_transition, DetailTarget, Dialog, DialogAction, OnlineInstallFilter,
};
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

        // 丝之歌与空洞骑士各有独立笔记文件，但共用同一个图片目录。
        let note_path = if has_path || !config::notes_file_override("silk").is_empty() {
            mods::notes_file_for_key("silk", Path::new(&self.state.silksong_game_path))
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };
        let image_dir = config::note_images_dir().to_string_lossy().to_string();
        // 除 config.json 外的配置文件统一放在游戏目录 KMData 下。
        let data_dir = if has_path {
            crate::backend::paths::km_data_dir(Path::new(&self.state.silksong_game_path))
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };
        // 方案元数据随游戏目录存放，不同位置的 KnightModder 共用同一份方案。
        let profiles_path = if has_path {
            profiles::silk_profiles_path(&self.state.silksong_game_path)
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };
        let favorites_path = if has_path {
            crate::backend::paths::favorites_file(Path::new(&self.state.silksong_game_path))
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };

        let data_card = card()
            .p(px(16.))
            .gap(px(10.))
            .child(section_head("layers", "数据文件"))
            .child(path_setting_row(
                "数据目录",
                "folder",
                ACCENT,
                data_dir,
                vec![btn_icon("打开", "folder", Btn::Ghost)
                    .id("silk-btn-profiles-open")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.state.silksong_game_path.trim().is_empty() {
                            return;
                        }
                        let dir = crate::backend::paths::km_data_dir(Path::new(
                            &this.state.silksong_game_path,
                        ));
                        let _ = std::fs::create_dir_all(&dir);
                        this.open_in_shell(Some(dir), "数据目录");
                        cx.notify();
                    }))],
            ))
            .child(path_setting_row(
                "方案数据",
                "layers",
                ACCENT,
                profiles_path,
                vec![btn_icon("打开", "file", Btn::Ghost)
                    .id("silk-btn-profiles-file-open")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.state.silksong_game_path.trim().is_empty() {
                            return;
                        }
                        let file = profiles::silk_profiles_path(&this.state.silksong_game_path);
                        this.open_setting_file(file, "{}", "方案数据文件");
                        cx.notify();
                    }))],
            ))
            .child(path_setting_row(
                "收藏夹",
                "star",
                ACCENT,
                favorites_path,
                vec![btn_icon("打开", "file", Btn::Ghost)
                    .id("silk-btn-favorites-open")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.state.silksong_game_path.trim().is_empty() {
                            return;
                        }
                        let file = crate::backend::paths::favorites_file(Path::new(
                            &this.state.silksong_game_path,
                        ));
                        this.open_setting_file(file, "[]", "收藏夹文件");
                        cx.notify();
                    }))],
            ));

        // ---------- HERO：游戏图标 + 标题 + 快捷操作 ----------
        // 左侧 4px 满高色条直接画在卡片左边框上（border-left 4px 等价实现），
        // 外缘与卡片 8px 圆角一起弯曲，内缘自然收进 4px 边框，丝之歌用 VIOLET。
        let hero = div()
            .relative()
            .w_full()
            .rounded(px(R_LG))
            .overflow_hidden()
            .child(
                card()
                    .w_full()
                    .p(px(18.))
                    .pl(px(21.))
                    .gap(px(16.))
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
                                    .child("Thunderstore支持，拥有市面上绝大多数Mod"),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .flex_shrink_0()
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
            )
            )
            .child(
                div()
                    .absolute()
                    .inset(px(0.))
                    .rounded(px(R_LG))
                    .border_l_4()
                    .border_color(rgb(VIOLET)),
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
                                    .gap(px(10.))
                                    .child(section_head("pin", "游戏根目录"))
                                    .when(!has_path, |d| {
                                        d.child(dot(TEXT_MUTED)).child(
                                            div()
                                                .text_size(px(FS_SM))
                                                .text_color(rgb(TEXT_MUTED))
                                                .child("请选择游戏根目录"),
                                        )
                                    })
                                    .child(div().flex_1()),
                            )
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(path_box(path))
                                    .child(
                                        btn_icon("浏览", "folder", Btn::Subtle)
                                            .id("silk-btn-browse")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_game_dir(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        btn_icon("自动检测", "refresh", Btn::Subtle)
                                            .id("silk-btn-auto-detect")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.auto_detect_silksong_dirs(cx);
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(data_card)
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
                                vec![btn_icon("打开", "file", Btn::Ghost)
                                    .id("silk-btn-note-file-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.state.silksong_game_path.trim().is_empty()
                                            && config::notes_file_override("silk").is_empty()
                                        {
                                            return;
                                        }
                                        let file = mods::notes_file_for_key(
                                            "silk",
                                            Path::new(&this.state.silksong_game_path),
                                        );
                                        this.open_setting_file(file, "{}", "笔记文件");
                                        cx.notify();
                                    }))],
                            ))
                            .child(path_setting_row(
                                "笔记图片",
                                "image",
                                SUCCESS,
                                image_dir,
                                vec![btn_icon("打开", "folder", Btn::Ghost)
                                    .id("silk-btn-note-images-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let dir = config::note_images_dir();
                                        let _ = std::fs::create_dir_all(&dir);
                                        this.open_in_shell(Some(dir), "笔记图片目录");
                                        cx.notify();
                                    }))],
                            ))
                    )
                    .child(
                        card()
                            .p(px(16.))
                            .gap(px(10.))
                            .child(section_head("folder", "下载与缓存"))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(path_box(downloads))
                                    .child(
                                        btn_icon("打开", "folder", Btn::Ghost)
                                            .id("silk-btn-dl-open")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let dir = config::silksong_download_dir();
                                                let _ = std::fs::create_dir_all(&dir);
                                                this.open_in_shell(Some(dir), "丝之歌下载缓存目录");
                                                cx.notify();
                                            })),
                                    ),
                            )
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
            .filter(|record| match self.state.silk.local_kind {
                // 3 = 笔记，4 = 有更新；其余档位在 filtered_installed() 里处理，这里放行。
                3 => mods::has_note_data(&self.state.silksong_game_path, &record.key),
                4 => self.state.silk_update_for(&record.key).is_some(),
                _ => true,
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
                    self.state.silk_effective_source(record),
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
            (key, name, _namespace, version, icon_url, framework, enabled, update_to, source),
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
            let key_for_detail = key.clone();
            let row_task = self.state.silk.tasks.get(&key);
            let row_downloading = row_task.is_some();
            let row_paused = row_task.map(|task| task.paused).unwrap_or(false);
            let row_percent = row_task.map(|task| task.percent()).unwrap_or(0);
            // 两行结构：第一行仅名称，第二行徽章（来源 / 版本 / 框架）；笔记胶囊放行尾「已启用」之前。
            let mut tags: Vec<AnyElement> = Vec::new();
            tags.push(common::source_meta(source));
            if !version.trim().is_empty() {
                tags.push(meta_sep().into_any_element());
                tags.push(meta_version(format!("v{version}")).into_any_element());
            }
            if framework {
                tags.push(tag("前置框架").into_any_element());
            }
            let note_status = if mods::has_note_data(&self.state.silksong_game_path, &key) {
                Some(status_note_pill("笔记").into_any_element())
            } else {
                None
            };
            // 有更新且不在下载中时，行尾显示「可更新」状态胶囊 + 行内「更新」按钮（与在线模组位置一致）。
            let update_action = if !row_downloading {
                update_to.clone().map(|update| {
                    let text = version_transition(&version, Some(&update));
                    let key_for_update = key.clone();
                    row()
                        .gap(px(8.))
                        .flex_shrink_0()
                        .items_center()
                        .child(status_dot_pill(format!("可更新 {text}"), Tone::Amber))
                        .child(
                            btn_row_icon("更新", "refresh", Btn::Warning)
                                .id(("silk-local-row-update", id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.update_local_silk_mod(key_for_update.clone(), cx);
                                    cx.notify();
                                })),
                        )
                        .into_any_element()
                })
            } else {
                None
            };
            // 下载中：进度胶囊放行尾（与在线模组一致），后跟暂停 / 取消按钮。
            let downloading = if row_downloading {
                let (pos, total) = row_task
                    .as_ref()
                    .map(|task| task.pill_position(self.state.silk_task_position(&key)))
                    .unwrap_or((1, 1));
                let pill_name = row_task
                    .as_ref()
                    .map(|task| task.current_name())
                    .unwrap_or_else(|| name.clone());
                let pause_key = key.clone();
                let cancel_key = key.clone();
                Some(
                    row()
                        .gap(px(6.))
                        .flex_shrink_0()
                        .items_center()
                        .child(status_download_pill(
                            pill_name,
                            pos,
                            total,
                            row_percent,
                        ))
                        .child(
                            btn_row_icon_only(if row_paused { "play" } else { "pause" })
                                .id(("silk-local-row-pause", id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_silk_pause(pause_key.clone(), cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            btn_row_icon_only("close")
                                .id(("silk-local-row-cancel", id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.cancel_silk(cancel_key.clone(), cx);
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                )
            } else {
                None
            };

            row_elements.push(common::local_row(
                common::LocalRowContent {
                    id: ("silk-local-row", id),
                    pick_id: ("silk-local-pick", id),
                    selected: active,
                    enabled,
                    leading: Some(silk_image(self, cx, &icon_url, 34., 34., true)),
                    primary: name,
                    secondary: String::new(),
                    tags,
                    update_action,
                    downloading,
                    note_status,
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
                            this.local_drag_origin = Some((
                                f32::from(event.position.x),
                                f32::from(event.position.y),
                            ));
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
                                let reached = match this.local_drag_origin {
                                    Some((ox, oy)) => {
                                        let dx = f32::from(event.position.x) - ox;
                                        let dy = f32::from(event.position.y) - oy;
                                        dx * dx + dy * dy >= 36.0
                                    }
                                    None => true,
                                };
                                if !reached {
                                    return;
                                }
                                this.local_drag_origin = None;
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
                            this.local_drag_origin = None;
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
        let list = col()
            .min_w(px(0.))
            .min_h(px(0.))
            .id("silk-local-list")
            .overflow_y_scroll()
            .track_scroll(&silk_local_scroll)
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
            .flex_nowrap()
            .items_center()
            .flex_shrink_0()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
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

        // 第二行：与空洞骑士一致的全部 / 已启用 / 已停用 / 有更新 / 笔记。
        let kind = self.state.silk.local_kind;
        let silk_game_path = self.state.silksong_game_path.clone();
        let noted = installed
            .iter()
            .filter(|r| mods::has_note_data(&silk_game_path, &r.key))
            .count();
        // 「有更新」数量按全量安装记录统计，与其余档位一致，不受当前筛选影响。
        let outdated = installed
            .iter()
            .filter(|r| self.state.silk_update_for(&r.key).is_some())
            .count();
        let total_installed = installed.len();
        let enabled_installed = installed.iter().filter(|r| r.enabled).count();
        let mut chips = row().gap(px(6.)).flex_shrink_0();
        // 笔记仍用 3（与过滤链一致），新增「有更新」用 4，避免改动既有取值。
        for (value, label, count, dot) in [
            (0u8, "全部", total_installed, None),
            (1, "已启用", enabled_installed, Some(Tone::Green)),
            (
                2,
                "已停用",
                total_installed.saturating_sub(enabled_installed),
                Some(Tone::Neutral),
            ),
            (4, "有更新", outdated, Some(Tone::Amber)),
            (3, "笔记", noted, Some(Tone::Note)),
        ] {
            chips = chips.child(
                filter_chip(label, count, kind == value, dot)
                    .id(("silk-local-kind", value as usize))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.silk.local_kind = value;
                        cx.notify();
                    })),
            );
        }
        let filters = row()
            .gap(px(8.))
            .flex_nowrap()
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
            .child(
                div()
                    .min_w(px(0.))
                    .flex_shrink()
                    .overflow_hidden()
                    .child(chips),
            )
            .child(div().flex_1())
            .child(
                common::sort_button(self.state.silk.local_sort.label(), "silk-local-sort-btn")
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

        // 选中后在列表底部出现操作栏：单选给这个 Mod 的启用 / 停用 / 删除，多选给批量操作；
        // 详情抽屉底栏不再放启停与删除按钮。
        let selected = self.state.silk.local_selected.clone();
        let has_selection = bottom_bar_visible(selected.len());
        let mut bottom_bar = common::bottom_bar(pad, compact);
        if has_selection {
            if selected.len() == 1 {
                let key = selected[0].clone();
                let enabled_now = self
                    .state
                    .silk
                    .installed
                    .iter()
                    .find(|r| r.key == key)
                    .map(|r| r.enabled)
                    .unwrap_or(true);
                let for_toggle = key.clone();
                let for_delete = key.clone();
                let toggle_button = if enabled_now {
                    common::single_disable_button("silk-local-disable")
                } else {
                    common::single_enable_button("silk-local-enable")
                };
                bottom_bar = bottom_bar
                    .child(toggle_button.on_click(cx.listener(move |this, _, _, cx| {
                        let path = this.state.silksong_game_path.clone();
                        let target = !enabled_now;
                        match thunderstore::set_mod_enabled(&path, &for_toggle, target) {
                            Ok(()) => {
                                if enabled_now {
                                    this.state.log_success(format!("已停用：{for_toggle}"));
                                } else {
                                    this.state.log_success(format!("已启用：{for_toggle}"));
                                }
                                this.state
                                    .silk
                                    .mark_installed_enabled(&[for_toggle.clone()], target);
                            }
                            Err(e) => this.state.show_error("操作失败", e),
                        }
                        cx.notify();
                    })))
                    .child(
                        common::single_remove_button("silk-local-delete").on_click(
                            cx.listener(move |this, _, _, cx| {
                                let keys = vec![for_delete.clone()];
                                let body = format!(
                                    "确定删除「{for_delete}」吗？\n\n会从 BepInEx 中删除对应文件，无法撤销。"
                                );
                                this.state.dialog = Some(Dialog {
                                    id: this.state.next_dialog_id(),
                                    title: "删除 Mod".to_string(),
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
                    .child(common::right_click_hint());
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
                    .child(common::selected_count(selected.len()))
                    .child(common::right_click_hint());
            }
        }
        div()
            .id("silk-local-page")
            .size_full()
            .flex()
            .flex_col()
            .child(
                // 底部不留边距：列表滚动区直接贴住日志坞顶部。
                col()
                    .gap(px(12.))
                    .pt(pad)
                    .pl(pad)
                    .pr(pad)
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
                rail: div().into_any_element(),
                translate: div().into_any_element(),
                note_entry: div().into_any_element(),
            };
        };

        let mut mod_info: HashMap<String, (String, String)> = HashMap::new();
        for info in &self.state.silk.mods {
            mod_info.insert(
                info.key().to_ascii_lowercase(),
                (info.icon_url.clone(), info.description.clone()),
            );
        }
        let update_to = self.state.silk_update_for(&record.key);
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
        self.ensure_silk_local_readme_for(&record.key, cx);
        let cached_readme = self
            .silk_local_readmes
            .get(&record.key)
            .cloned()
            .unwrap_or_default();
        let has_full_readme =
            !record.readme.trim().is_empty() || !cached_readme.trim().is_empty();
        let body_text = if !cached_readme.trim().is_empty() {
            cached_readme
        } else if !record.readme.trim().is_empty() {
            record.readme.clone()
        } else {
            summary.clone()
        };
        let cache_key = format!("ss:{}", record.key);
        if !self.local_detail_translations.contains_key(&cache_key) {
            self.maybe_auto_translate_silk_local(&record.key, cx);
        }
        let readme_translating =
            self.local_detail_translating.as_deref() == Some(cache_key.as_str());
        let showing_translated =
            self.local_detail_showing_translated.as_deref() == Some(cache_key.as_str());
        let readme_translation = self.local_detail_translations.get(&cache_key).cloned();
        let display_body = if showing_translated {
            readme_translation
                .clone()
                .unwrap_or_else(|| body_text.clone())
        } else {
            body_text.clone()
        };
        let readme_loading =
            self.silk_local_readme_loading.as_deref() == Some(record.key.as_str());
        let readme_body: AnyElement = if has_full_readme {
            readme_view(&display_body).into_any_element()
        } else {
            col()
                .gap(px(6.))
                .child(readme_view(&display_body))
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

        let has_note = mods::has_note_data(&self.state.silksong_game_path, &record.key);
        let note_entry = self.note_entry_button(has_note, cx);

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
                    .when(update_to.is_some(), |r| {
                        r.child(soft_amber_tag(
                            format!("可更新 v{}", update_to.clone().unwrap_or_default()),
                            None,
                        ))
                    })
                    .when(update_to.is_none(), |r| {
                        r.child(tag_version(version_transition(&record.version, None)))
                    })
                    .when(record.framework, |r| r.child(tag("前置框架")))
                    .child(common::source_badge(self.state.silk_effective_source(&record))),
            )
            .child(divider())
            .child(section_head("book", "说明（README）"))
            .child(readme_body)
            .child(faint(format!(
                "作者 / 团队：{} · 安装于 {}",
                record.namespace, record.installed_at
            )));

        let auto_translate = self.state.settings.silk_detail_auto_translate;
        let translate_key = cache_key.clone();
        let translate_body = body_text.clone();
        let translate_target = DetailTarget::SilkLocal(record.key.clone());
        let is_thunderstore_pkg = !record.key.to_ascii_lowercase().starts_with("local-")
            && !matches!(record.namespace.as_str(), "本地安装" | "手动安装")
            && !record.namespace.trim().is_empty()
            && !record.name.trim().is_empty();
        let page_url = if is_thunderstore_pkg {
            thunderstore::page_url_for(&record.namespace, &record.name)
        } else {
            String::new()
        };
        let website = if is_thunderstore_pkg {
            self.state
                .silk
                .mods
                .iter()
                .find(|info| info.key().eq_ignore_ascii_case(&record.key))
                .map(|info| info.website_url.clone())
                .filter(|url| !url.trim().is_empty())
                .or_else(|| {
                    thunderstore::cached_detail(&record.namespace, &record.name)
                        .map(|detail| detail.website_url)
                        .filter(|url| !url.trim().is_empty())
                })
                .unwrap_or_default()
        } else {
            String::new()
        };
        let task = self.state.silk.tasks.get(&record.key).cloned();
        let hovered = self.detail_rail_hover;
        let translate_hovered = self.detail_translate_open();
        let mut rail = row().gap(px(6.)).items_center();
        if let Some(task) = task {
            let pause_key = record.key.clone();
            let cancel_key = record.key.clone();
            let paused = task.paused;
            rail = rail
                .child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "silk-local-pause",
                        if paused { "继续下载" } else { "暂停下载" },
                        if paused { "play" } else { "pause" },
                        RailKind::Normal,
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_silk_pause(pause_key.clone(), cx);
                    })),
                )
                .child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "silk-local-cancel",
                        "取消下载",
                        "close",
                        RailKind::Danger,
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cancel_silk(cancel_key.clone(), cx);
                    })),
                );
        } else {
            let folder_target = folder.to_string_lossy().into_owned();
            rail = rail.child(
                common::detail_rail_button(
                    cx,
                    hovered,
                    "silk-local-open",
                    "打开",
                    "folder",
                    RailKind::Normal,
                    false,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_silk_folder(folder_target.clone(), cx);
                })),
            );
            rail = rail.child(common::detail_rail_config(
                cx,
                hovered,
                "silk-local-config",
                config_file,
                true,
            ));
            let link_btn = if !page_url.is_empty() {
                let url = page_url.clone();
                common::detail_rail_button(
                    cx,
                    hovered,
                    "silk-local-thunderstore",
                    "Thunderstore",
                    "thunderstore",
                    RailKind::Normal,
                    true,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = launch::open_url(&url) {
                        this.state.log_error(e);
                    }
                    cx.notify();
                }))
            } else if !website.is_empty() {
                let url = website.clone();
                common::detail_rail_button(
                    cx,
                    hovered,
                    "silk-local-github",
                    "GitHub",
                    "github",
                    RailKind::Normal,
                    true,
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = launch::open_url_direct(&url) {
                        this.state.log_error(e);
                    }
                    cx.notify();
                }))
            } else {
                common::detail_rail_button(
                    cx,
                    hovered,
                    "silk-local-github",
                    "GitHub",
                    "github",
                    RailKind::Normal,
                    true,
                    true,
                )
                .opacity(0.55)
            };
            rail = rail.child(link_btn);
        }
        let translate = common::detail_translate_rail(
            cx,
            common::TranslateRailState {
                hovered: translate_hovered,
                translating: readme_translating,
                showing_translated,
                auto: auto_translate,
                pos: self.detail_translate_pos.unwrap_or_else(|| {
                    common::default_translate_pos(self.detail_viewport_h)
                }),
            },
            move |this, cx| {
                this.toggle_local_detail_translate(
                    translate_key.clone(),
                    translate_body.clone(),
                    translate_target.clone(),
                    cx,
                );
            },
            |this, cx| {
                this.toggle_silk_detail_auto_translate(cx);
            },
        );

        DetailSections {
            body: body.into_any_element(),
            rail: rail.into_any_element(),
            translate,
            note_entry,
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
        let showing_translated = self.state.silk.listing_translated;
        let translated_names = self.state.silk.translated_names.clone();
        let translated_descriptions = self.state.silk.translated_descriptions.clone();
        let rows: Vec<(
            String,
            String,
            String,
            String,
            String,
            u64,
            String,
            bool,
            Option<String>,
            String,
            Vec<String>,
            String,
        )> = self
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
                    m.version.clone(),
                    m.categories.clone(),
                    m.author.clone(),
                )
            })
            .collect();

        let ordering = self.state.silk.ordering;
        let active_filters = self.state.silk.included_categories.len()
            + self.state.silk.excluded_categories.len()
            + usize::from(!self.state.silk.section.is_empty())
            + usize::from(self.state.silk.deprecated)
            + usize::from(self.state.silk.nsfw);

        let mut list = col()
            .w_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .id("silk-online-list")
            .overflow_y_scroll()
            .track_scroll(&silk_scroll);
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
        const ROW_HEIGHT: f32 = 60.0;
        const ROW_STRIDE: f32 = 66.0;
        const LIST_PADDING: f32 = 0.0;
        const OVERSCAN_ROWS: usize = 8;
        const MIN_RENDER_ROWS: usize = 24;
        // gpui 向下滚动时 offset.y 是负值，自定义滚动条也是按 -offset.y 算进度。
        let scroll_top = (-f32::from(silk_scroll.offset().y) - LIST_PADDING).max(0.0);
        let viewport_height = f32::from(silk_scroll.bounds().size.height).max(0.0);
        let first_visible = (scroll_top / ROW_STRIDE) as usize;
        let visible_rows = (viewport_height / ROW_STRIDE) as usize;
        let first_visible = first_visible.saturating_sub(OVERSCAN_ROWS).min(rows.len());
        let last_visible = first_visible
            .saturating_add(visible_rows)
            .saturating_add(OVERSCAN_ROWS * 2)
            .max(first_visible.saturating_add(MIN_RENDER_ROWS))
            .min(rows.len());
        if first_visible > 0 {
            list = list.child(
                div()
                    .h(px(ROW_STRIDE * first_visible as f32))
                    .flex_shrink_0(),
            );
        }
        for (
            index,
            (key, name, _namespace, _description, icon_url, _downloads, size, _pinned, installed, version, _categories, _author),
        ) in rows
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
            let star_key = crate::state::AppState::silk_favorite_key(key);
            let is_fav = self.state.is_favorite(&star_key);
            let fav_raw = key.clone();
            let outer_star: AnyElement = btn_row_star(is_fav)
                .id(("silk-online-star", index))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let key = crate::state::AppState::silk_favorite_key(&fav_raw);
                    let label = if this.state.is_favorite(&key) {
                        "已取消收藏"
                    } else {
                        "已收藏"
                    };
                    match this.state.toggle_favorite(key) {
                        Ok(_) => this.state.log_info(label),
                        Err(e) => this.state.log_error(format!("收藏失败：{e}")),
                    }
                    cx.notify();
                }))
                .into_any_element();
            // 行尾：状态胶囊 + 操作按钮，按下载 / 可更新 / 已安装 / 未安装切换。
            let action_id = ("silk-online-row-action", index);
            let side: AnyElement = if let Some(task) = task {
                let pause_key = key.clone();
                let cancel_key = key.clone();
                let paused = task.paused;
                let (pos, total) = task.pill_position(self.state.silk_task_position(&key));
                row()
                    .gap(px(6.))
                    .flex_shrink_0()
                    .items_center()
                    .child(status_download_pill(
                        task.current_name(),
                        pos,
                        total,
                        task.percent(),
                    ))
                    .child(
                        btn_row_icon_only(if paused { "play" } else { "pause" })
                            .id(("silk-pause", index))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_silk_pause(pause_key.clone(), cx);
                            })),
                    )
                    .child(
                        btn_row_icon_only("close")
                            .id(("silk-cancel", index))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cancel_silk(cancel_key.clone(), cx);
                            })),
                    )
                    .child(btn_row_disabled("安装中", "download", true).id(action_id))
                    .into_any_element()
            } else if let Some(update) = update_to.clone() {
                let text = version_transition(
                    installed.as_deref().unwrap_or(""),
                    Some(&update),
                );
                row()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .items_center()
                    .child(status_dot_pill(format!("可更新 {text}"), Tone::Amber))
                    .child(
                        btn_row_icon("更新", "refresh", Btn::Warning)
                            .id(action_id)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.install_silk(install_key.clone(), cx);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            } else if let Some(installed_v) = installed.clone() {
                row()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .items_center()
                    .child(btn_row_icon("已安装", "check", Btn::Success).id(action_id))
                    .into_any_element()
            } else {
                row()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        btn_row_icon("安装", "download", Btn::Install)
                            .id(action_id)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.install_silk(install_key.clone(), cx);
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            };
            // 行与行之间留 6px 间隙（行卡片高 60 + 间隙 6 = 66）的独立圆角行卡片。
            list = list.child(
                col()
                    .w_full()
                    .h(px(ROW_STRIDE))
                    .flex_shrink_0()
                    .pb(px(6.))
                    .child(
                        row()
                    .id(("silk-online-row", index))
                    .relative()
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .flex_shrink_0()
                    .gap(px(10.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(PANEL))
                    .items_center()
                    .when(active, |d| d.bg(rgb(ACCENT_SOFT)).border_color(rgb(ACCENT)))
                    .when(!active, |d| {
                        d.hover(|s| {
                            s.bg(rgb(PANEL_HOVER)).border_color(rgb(BORDER_STRONG))
                        })
                    })
                    .child(outer_star)
                    .child(silk_image(self, cx, icon_url, 34., 34., load_icon))
                    .child(
                        row()
                            .id(("silk-online-pick", index))
                            .flex_1()
                            .min_w(px(0.))
                            .h_full()
                            .gap(px(10.))
                            .overflow_hidden()
                            .items_center()
                            .cursor_pointer()
                            .child(
                                col()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .gap(px(4.))
                                    .child(
                                        row()
                                            .gap(px(7.))
                                            .min_w(px(0.))
                                            .items_center()
                                            .child(
                                                div()
                                                    .min_w(px(0.))
                                                    .text_size(px(13.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(rgb(TEXT))
                                                    .whitespace_nowrap()
                                                    .text_ellipsis()
                                                    .overflow_hidden()
                                                    .child(name.clone()),
                                            ),
                                    )
                                    .child({
                                        let mut badge_row =
                                            row().gap(px(5.)).flex_nowrap().overflow_hidden();
                                        if !version.trim().is_empty() {
                                            badge_row = badge_row
                                                .child(meta_version(format!("v{version}")))
                                                .child(meta_sep());
                                        }
                                        badge_row.child(meta_size(size.clone()))
                                    }),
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
                    .child(side),
                    ),
            );
        }
        if last_visible < rows.len() {
            list = list.child(
                div()
                    .h(px(ROW_STRIDE * (rows.len() - last_visible) as f32))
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
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .child(self.search_field_with_clear(
                                        self.silk_search.clone(),
                                        "silk-search-clear",
                                        cx,
                                    )),
                            )
                    )
                    // 第二行：排序 / 筛选 / 翻译 / 刷新 / 数量。
                    .child(
                        row()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                btn_sort_small(ordering.label())
                                    .id("silk-sort-btn")
                                    .on_click(cx.listener(
                                        |this, event: &gpui::ClickEvent, _, cx| {
                                            this.state.close_dropdowns();
                                            let pos = event.position();
                                            this.state.dropdown_origin = Some(gpui::point(
                                                pos.x - px(96.),
                                                pos.y + px(20.),
                                            ));
                                            this.state.silk_sort_open = true;
                                            cx.notify();
                                        },
                                    )),
                            )
                            .child({
                                let mut filter_btn =
                                    btn_toolbar_icon("筛选", "box").id("silk-filter-btn");
                                if active_filters > 0 {
                                    filter_btn = filter_btn.child(
                                        toolbar_count_pill(active_filters),
                                    );
                                }
                                filter_btn.on_click(cx.listener(
                                    |this, event: &gpui::ClickEvent, _, cx| {
                                        this.state.close_dropdowns();
                                        let pos = event.position();
                                        this.state.dropdown_origin = Some(gpui::point(
                                            pos.x - px(120.),
                                            // 菜单较高，往上贴住按钮展开，避免底部“清除全部筛选”被窗口裁掉。
                                            pos.y - px(40.),
                                        ));
                                        this.state.silk_filter_open = true;
                                        cx.notify();
                                    },
                                ))
                            })
                            .child(
                                btn_toolbar_icon(
                                    if list_translating {
                                        "翻译中…".to_string()
                                    } else if showing_translated {
                                        "显示原文".to_string()
                                    } else {
                                        "一键翻译".to_string()
                                    },
                                    "sparkle",
                                )
                                .id("silk-list-translate")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_silk_list_translate(cx);
                                })),
                            )
                            .child(
                                btn_favorite(
                                    self.state.favorites_only,
                                    self.state.favorite_count(true),
                                )
                                .id("silk-online-favorites")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.favorites_only = !this.state.favorites_only;
                                    cx.notify();
                                })),
                            )
                            .child(
                                btn_toolbar_icon(if loading { "拉取中…" } else { "刷新数据" }, "refresh")
                                    .id("silk-online-refresh")
                                    .on_click(cx.listener(|this, _, _, cx| this.fetch_silk(cx))),
                            )
                            .child(div().flex_1())
                            .child(faint(if loading {
                                format!("{} · 拉取中…", rows.len())
                            } else if total > rows.len() {
                                format!("{} / {total}", rows.len())
                            } else {
                                format!("共 {} 个", rows.len())
                            })),
                    )
            )
            .when(!error.is_empty(), |c| c.child(faint(format!("部分数据拉取失败：{error}"))))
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
                            .flex_nowrap()
                            .items_center()
                            .child(icon("box", 17., ACCENT))
                            .child(title("模组列表"))
                            // 与本地模组页一致：安装状态横排标签紧跟在标题右侧。
                            .child(div().min_w(px(0.)).flex_shrink().overflow_hidden().child({
                                let labels = self.state.silk_install_labels();
                                let counts = self.state.silk_install_counts();
                                let current = self.state.silk_install_filter;
                                let mut chips = row().gap(px(6.));
                                for (index, (value, label)) in OnlineInstallFilter::ALL
                                    .iter()
                                    .zip(labels)
                                    .enumerate()
                                {
                                    let value = *value;
                                    let text = label
                                        .split(' ')
                                        .next()
                                        .unwrap_or(label.as_str())
                                        .to_string();
                                    let dot = match value {
                                        OnlineInstallFilter::All => None,
                                        OnlineInstallFilter::Installed => Some(Tone::Green),
                                        OnlineInstallFilter::NotInstalled => Some(Tone::Neutral),
                                        OnlineInstallFilter::Outdated => Some(Tone::Amber),
                                    };
                                    chips = chips.child(
                                        filter_chip(&text, counts[index], current == value, dot)
                                            .id(("silk-install-chip", index))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.silk_install_filter = value;
                                                this.state.silk.selected = None;
                                                cx.notify();
                                            })),
                                    );
                                }
                                chips
                            })),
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
                rail: div().into_any_element(),
                translate: div().into_any_element(),
                note_entry: div().into_any_element(),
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
            .gap(px(5.))
            .flex_wrap()
            .child(tag_version(if item.version.is_empty() {
                "版本加载中".to_string()
            } else {
                format!("v{}", item.version)
            }))
            .child(tag_size(item.size_text()));
        for category in &item.categories {
            header_links =
                header_links.child(category_tag(crate::app::silk_filter_label(category)));
        }
        if item.download_url.is_empty() && self.state.silk.detail_loading {
            header_links = header_links.child(icon_tag("补全中…", "refresh", Tone::Amber));
        }
        let mut status_row = row().gap(px(5.)).flex_wrap();
        if let Some(task) = detail_task.as_ref() {
            let (pos, total) = task.pill_position(self.state.silk_task_position(&key));
            status_row = status_row.child(status_download_pill(
                task.current_name(),
                pos,
                total,
                task.percent(),
            ));
        } else if let Some(update) = update_to.clone() {
            let text = version_transition(
                installed_version.as_deref().unwrap_or(""),
                Some(&update),
            );
            status_row = status_row.child(status_dot_pill(format!("可更新 {text}"), Tone::Amber));
            if let Some(version) = installed_version.clone() {
                let label = if version.trim().is_empty() {
                    "已安装".to_string()
                } else {
                    format!("已安装 v{version}")
                };
                status_row = status_row.child(status_check_pill(label));
            }
        } else if let Some(version) = installed_version.clone() {
            let label = if version.trim().is_empty() {
                "已安装".to_string()
            } else {
                format!("已安装 v{version}")
            };
            status_row = status_row.child(status_check_pill(label));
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
            .child(divider())
            .child(status_row)
            .child(divider())
            .child(
                row()
                    .gap(px(6.))
                    .flex_wrap()
                    .child(meta_chip(format!("作者 {}", item.author)))
                    .child(meta_chip(format!("下载 {}", item.download_count))),
            );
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

        let hovered = self.detail_rail_hover;
        let translate_hovered = self.detail_translate_open();
        let mut rail = row().gap(px(6.)).items_center();
        if let Some(task) = detail_task {
            let pause_key = key.clone();
            let cancel_key = key.clone();
            let paused = task.paused;
            rail = rail
                .child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "silk-detail-pause",
                        if paused { "继续下载" } else { "暂停下载" },
                        if paused { "play" } else { "pause" },
                        RailKind::Normal,
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_silk_pause(pause_key.clone(), cx);
                    })),
                )
                .child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "silk-detail-cancel",
                        "取消下载",
                        "close",
                        RailKind::Danger,
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cancel_silk(cancel_key.clone(), cx);
                    })),
                );
        } else {
            let open_url = page_url.clone();
            rail = rail.child(
                common::detail_rail_button(
                    cx,
                    hovered,
                    "silk-online-open",
                    "Thunderstore",
                    "thunderstore",
                    RailKind::Normal,
                    true,
                    false,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = launch::open_url(&open_url) {
                        this.state.log_error(e);
                    }
                    cx.notify();
                })),
            );
            if !website.trim().is_empty() {
                let url = website.clone();
                rail = rail.child(
                    common::detail_rail_button(
                        cx,
                        hovered,
                        "silk-detail-github",
                        "GitHub",
                        "github",
                        RailKind::Normal,
                        true,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = launch::open_url_direct(&url) {
                            this.state.log_error(e);
                        }
                        cx.notify();
                    })),
                );
            }
        }
        let translate = common::detail_translate_rail(
            cx,
            common::TranslateRailState {
                hovered: translate_hovered,
                translating: detail_translating,
                showing_translated: showing_detail_translated,
                auto: auto_translate,
                pos: self.detail_translate_pos.unwrap_or_else(|| {
                    common::default_translate_pos(self.detail_viewport_h)
                }),
            },
            |this, cx| {
                this.toggle_silk_detail_translate(cx);
            },
            |this, cx| {
                this.toggle_silk_detail_auto_translate(cx);
            },
        );

        DetailSections {
            body: body.into_any_element(),
            rail: rail.into_any_element(),
            translate,
            note_entry: div().into_any_element(),
        }
    }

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
    fn silk_downloading_row_shows_installing_and_keeps_favorite_on_right() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("let side: AnyElement = if let Some(task) = task")
            .expect("应有下载态操作区");
        let end = code[start..]
            .find("} else if let Some(update) = update_to.clone()")
            .map(|offset| start + offset)
            .unwrap_or(code.len());
        let block = &code[start..end];
        let progress = block
            .find("status_download_pill(")
            .expect("下载态应有进度状态胶囊");
        let pause = block.find("if paused").expect("下载态应有暂停按钮");
        let cancel = block
            .find("btn_row_icon_only(\"close\")")
            .expect("下载态应有取消按钮");
        let installing = block
            .find("btn_row_disabled(\"安装中\", \"download\", true)")
            .expect("最右按钮应改为安装中");
        assert!(
            progress < pause && pause < cancel && cancel < installing,
            "下载态应为 进度胶囊 → 暂停 → 取消 → 安装中"
        );
        let row_at = code.find(".id((\"silk-online-row\", index))").unwrap();
        let row = &code[row_at..row_at + 1400];
        assert!(
            row.contains(".child(outer_star)")
                && row.find(".child(outer_star)").unwrap()
                    < row.find(".child(side)").unwrap_or(row.len()),
            "收藏星标固定在行首，行尾为状态 + 操作"
        );
    }

    #[test]
    fn silk_online_view_has_no_extra_summary_progress_bar() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            !code.contains("when_some(installing"),
            "行内已有进度，不应再显示列表上方的汇总进度条"
        );
        assert!(
            !code.contains("progress_bar(percent("),
            "丝之歌在线页不应保留汇总进度条"
        );
    }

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
        let before_start = toolbar[..list_header]
            .char_indices()
            .map(|(i, _)| i)
            .find(|&i| i >= list_header.saturating_sub(600))
            .unwrap_or(0);
        let before_header = &toolbar[before_start..list_header];
        assert!(
            before_header.contains("icon(\"box\", 17., ACCENT)")
                && before_header.contains(".px(px(18.))")
                && before_header.contains(".gap(px(10.))"),
            "列表标题必须用与顶部相同的图标尺寸/间距，并随 18px 列表边距一起对齐"
        );
        assert!(
            code.contains("silk-install-chip")
                && code.contains("silk_install_labels()")
                && code.contains("filter_chip(")
                && !code.contains("btn-silk-install-filter")
                && !code.contains("faint(format!(\"{} / {total}\", rows.len()))"),
            "模组列表应是和本地页同款的筛选胶囊，不再是下拉或 x/total 文本"
        );
        let title_at = code
            .find("title(\"模组列表\")")
            .expect("应有模组列表标题");
        let chip_at = code
            .find("silk-install-chip")
            .expect("应有安装状态标签");
        assert!(
            !code[title_at..chip_at].contains("flex_1()"),
            "安装状态标签必须紧贴「模组列表」标题右侧，不能被占位撑到最右边"
        );
        assert!(
            code.contains(".silk_filtered()") && !code.contains(".silk\n            .filtered()"),
            "丝之歌在线列表应按当前安装状态筛选"
        );
        let app = include_str!("../app.rs");
        let app = app.split("#[cfg(test)]").next().unwrap_or(app);
        assert!(
            !app.contains("silk_install_filter_open")
                && !app.contains("silk-install-filter-menu")
                && !app.contains("silk-install-filter-option"),
            "丝之歌安装状态已改成横排标签，不能再保留下拉菜单"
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
            "const ROW_HEIGHT: f32 = 60.0;",
            "const ROW_STRIDE: f32 = 66.0;",
            "const MIN_RENDER_ROWS: usize = 24;",
            "-f32::from(silk_scroll.offset().y)",
            "f32::from(silk_scroll.bounds().size.height)",
            ".skip(first_visible)",
            ".take(last_visible.saturating_sub(first_visible))",
            "ROW_STRIDE * first_visible as f32",
            "ROW_STRIDE * (rows.len() - last_visible) as f32",
            "silk_image(self, cx, icon_url, 34., 34., load_icon)",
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
            "btn_row_icon(\"更新\", \"refresh\", Btn::Warning)",
            "btn_row_icon(\"已安装\", \"check\", Btn::Success)",
            "btn_row_icon(\"安装\", \"download\", Btn::Install)",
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
    fn silk_detail_has_no_install_or_update_button() {
        let src = include_str!("silksong.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("fn silk_online_detail(")
            .expect("应有丝之歌在线详情抽屉");
        // silk_online_detail 现为 impl 中最后一个方法，切片到非测试代码末尾即可。
        let end = code.len();
        let detail = &code[start..end];
        assert!(
            !detail.contains("详情加载中…"),
            "详情未加载完不能再禁用安装按钮"
        );
        assert!(
            detail.contains("silk-online-open") && detail.contains("silk-detail-github"),
            "在线详情底栏应保留 Thunderstore 与 GitHub 按钮"
        );
        assert!(
            detail.contains("launch::open_url_direct(&url)"),
            "GitHub 按钮必须打开 github.com 直链，不能走镜像"
        );
        for banned in [
            "silk-detail-folder",
            "silk-detail-config",
            "icon_tag(\"GitHub\"",
            "launch::open_url(&url)",
            "note_entry_button",
        ] {
            assert!(
                !detail.contains(banned),
                "在线详情不应有文件夹/配置/头部 GitHub 标签/镜像链接/笔记入口: {banned}"
            );
        }
        for banned in [
            "silk-online-install",
            "RailKind::Blue",
            "RailKind::Amber",
            "this.install_silk(",
            "this.update_silk(",
            "更新到 v",
        ] {
            assert!(
                !detail.contains(banned),
                "详情底部操作栏不再放安装/更新按钮（只在模组列表页）: {banned}"
            );
        }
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
        assert!(code.contains("common::detail_translate_rail("));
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

    #[test]
    fn local_detail_readme_and_translate_are_wired() {
        let local = include_str!("local.rs");
        let silk = include_str!("silksong.rs");
        for needle in [
            "self.ensure_hollow_local_readme(&name, cx)",
            "说明（README）",
            "common::detail_translate_rail(",
            "toggle_local_detail_translate(",
            "maybe_auto_translate_hollow_local",
            "hollow-local-github",
            "\"github\"",
        ] {
            assert!(local.contains(needle), "空洞本地详情缺少: {needle}");
        }
        for needle in [
            "self.ensure_silk_local_readme_for(&record.key, cx)",
            "说明（README）",
            "common::detail_translate_rail(",
            "toggle_local_detail_translate(",
            "maybe_auto_translate_silk_local",
            "silk-local-thunderstore",
            "silk-local-github",
            "\"thunderstore\"",
            "\"github\"",
        ] {
            assert!(silk.contains(needle), "丝之歌本地详情缺少: {needle}");
        }
        let app = include_str!("../app.rs");
        for needle in [
            "pub fn ensure_hollow_local_readme",
            "pub fn ensure_silk_local_readme_for",
            "pub fn toggle_local_detail_translate",
            "pub fn maybe_auto_translate_hollow_local",
            "pub fn maybe_auto_translate_silk_local",
            "read_local_readme_with_path(&self.state.game_path, name)",
            "read_installed_readme(&self.state.silksong_game_path, &record)",
            "translate_markdown_cached(&body)",
        ] {
            assert!(app.contains(needle), "app.rs 缺少本地 README/翻译逻辑: {needle}");
        }
    }
}
