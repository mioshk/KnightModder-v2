use std::path::Path;

use gpui::{div, img, prelude::*, px, Context, FontWeight, IntoElement, ObjectFit};

use crate::app::AppRoot;
use crate::backend::{art, config, mods, profiles};
use crate::theme::*;
use crate::widgets::*;

impl AppRoot {
    pub(crate) fn home_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let version_ok = self.state.version.ok;
        let has_path = !self.state.game_path.is_empty();
        let status_color = if !has_path {
            TEXT_MUTED
        } else if version_ok {
            SUCCESS
        } else {
            DANGER
        };
        let path = if has_path {
            self.state.game_path.clone()
        } else {
            "未选择游戏路径".to_string()
        };
        let exe_hint = "hollow_knight.exe";
        let version_line = if !has_path {
            format!("请选择游戏根目录（里面要有 {exe_hint}）")
        } else if version_ok {
            format!("校验通过 · {}", self.state.version.version)
        } else {
            self.state.version.message.clone()
        };

        let game_name = self.state.game.map(|g| g.name()).unwrap_or("空洞骑士");
        let downloads = self.state.settings.downloads.clone();

        // 笔记与图片的实际落盘位置，首页直接展示，方便用户找到/备份/改路径。
        let note_path = if has_path || !config::notes_file_override("hk").is_empty() {
            mods::notes_file_for_key("hk", Path::new(&self.state.game_path))
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };
        let image_dir = config::note_images_dir().to_string_lossy().to_string();
        // 除 config.json 外的配置文件统一放在游戏目录 KMData 下。
        let data_dir = if has_path {
            crate::backend::paths::km_data_dir(Path::new(&self.state.game_path))
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };
        // 方案元数据随游戏目录存放，不同位置的 KnightModder 共用同一份方案。
        let profiles_path = if has_path {
            profiles::hollow_profiles_path(&self.state.game_path)
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };
        let favorites_path = if has_path {
            crate::backend::paths::favorites_file(Path::new(&self.state.game_path))
                .to_string_lossy()
                .to_string()
        } else {
            "未选择游戏路径".to_string()
        };

        // ---------- HERO：游戏图标 + 标题 + 快捷操作 ----------
        // 左侧 4px 满高色条直接画在卡片左边框上（border-left 4px 等价实现），
        // 外缘与卡片 8px 圆角一起弯曲，内缘自然收进 4px 边框，HK 用 ACCENT。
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
                            .bg(rgb(ACCENT_SOFT))
                            .border_1()
                            .border_color(rgb(BORDER_STRONG))
                            .child(
                                img(art::hero_icon_asset(false))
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
                                    .child(game_name),
                            )
                            .child(
                                div()
                                    .text_size(px(FS_BASE))
                                    .text_color(rgb(TEXT_MUTED))
                                    .child("Modding API支持，必须使用1.5.78版本"),
                            ),
                    )
                    .child(
                        row()
                            .gap(px(8.))
                            .flex_shrink_0()
                            .child(
                                btn_icon("启动游戏", "play", Btn::Subtle)
                                    .id("home-hero-launch")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.launch_game(false, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                btn_icon("打开目录", "folder", Btn::Ghost)
                                    .id("home-hero-open-dir")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let dir = std::path::PathBuf::from(&this.state.game_path);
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
                    .border_color(rgb(ACCENT)),
            );

        div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                col()
                    .gap(px(14.))
                    .p(px(20.))
                    .child(hero)
                    // ---------------- 游戏根目录 ----------------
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
                                        btn_icon("浏览", "folder", Btn::Subtle)
                                            .id("btn-browse")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_game_dir(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        btn_icon("自动检测", "refresh", Btn::Subtle)
                                            .id("btn-auto-detect")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.auto_detect_hollow_dirs(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        btn_icon("打开", "folder", Btn::Ghost)
                                            .id("btn-hk-game-dir-open")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if this.state.game_path.trim().is_empty() {
                                                    this.open_in_shell(None, "游戏目录");
                                                } else {
                                                    this.open_in_shell(
                                                        Some(std::path::PathBuf::from(
                                                            &this.state.game_path,
                                                        )),
                                                        "游戏目录",
                                                    );
                                                }
                                                cx.notify();
                                            })),
                                    ),
                            )
                            .child(divider())
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(dot(status_color))
                                    .child(
                                        div()
                                            .text_size(px(FS_SM))
                                            .text_color(rgb(if has_path && !version_ok {
                                                DANGER
                                            } else {
                                                TEXT_MUTED
                                            }))
                                            .child(version_line),
                                    ),
                            ),
                    )
                    // ---------------- 数据文件 ----------------
                    .child(
                        card()
                            .p(px(16.))
                            .gap(px(10.))
                            .child(section_head("layers", "数据文件"))
                            .child(path_setting_row(
                                "数据目录",
                                "folder",
                                ACCENT,
                                data_dir,
                                vec![btn_icon("打开", "folder", Btn::Ghost)
                                    .id("btn-hk-profiles-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.state.game_path.trim().is_empty() {
                                            return;
                                        }
                                        let dir = crate::backend::paths::km_data_dir(Path::new(
                                            &this.state.game_path,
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
                                    .id("btn-hk-profiles-file-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.state.game_path.trim().is_empty() {
                                            return;
                                        }
                                        let file = profiles::hollow_profiles_path(
                                            &this.state.game_path,
                                        );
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
                                    .id("btn-hk-favorites-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.state.game_path.trim().is_empty() {
                                            return;
                                        }
                                        let file = crate::backend::paths::favorites_file(Path::new(
                                            &this.state.game_path,
                                        ));
                                        this.open_setting_file(file, "[]", "收藏夹文件");
                                        cx.notify();
                                    }))],
                            ))
                    )
                    // ---------------- 笔记与图片路径 ----------------
                    .child(
                        card()
                            .p(px(16.))
                            .gap(px(10.))
                            .child(section_head("book", "笔记与图片"))
                            .child(path_setting_row(
                                "空洞骑士笔记",
                                "book",
                                ACCENT_HOVER,
                                note_path,
                                vec![btn_icon("打开", "file", Btn::Ghost)
                                    .id("btn-hk-note-file-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.state.game_path.trim().is_empty()
                                            && config::notes_file_override("hk").is_empty()
                                        {
                                            return;
                                        }
                                        let file = mods::notes_file_for_key(
                                            "hk",
                                            Path::new(&this.state.game_path),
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
                                    .id("btn-note-images-open")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let dir = config::note_images_dir();
                                        let _ = std::fs::create_dir_all(&dir);
                                        this.open_in_shell(Some(dir), "笔记图片目录");
                                        cx.notify();
                                    }))],
                            ))
                    )
                    // ---------------- 下载与缓存 ----------------
                    .child(
                        card()
                            .p(px(16.))
                            .gap(px(10.))
                            .child(section_head("cloud", "下载与缓存"))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(path_box(downloads))
                                    .child(
                                        btn_icon("打开", "folder", Btn::Ghost)
                                            .id("btn-dl-open")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let dir = config::download_dir();
                                                let _ = std::fs::create_dir_all(&dir);
                                                this.open_in_shell(Some(dir), "下载缓存目录");
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            )
    }
}
