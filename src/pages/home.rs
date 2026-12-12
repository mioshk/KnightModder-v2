use std::path::Path;

use gpui::{div, img, prelude::*, px, rgb, Context, FontWeight, IntoElement, ObjectFit};

use crate::app::AppRoot;
use crate::backend::{art, config, mods};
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
                    .bg(rgb(if !has_path {
                        TEXT_FAINT
                    } else if version_ok {
                        ACCENT
                    } else {
                        DANGER
                    })),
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
                                    .child("本地 Mod、Modding API 与笔记，集中在这里打理。"),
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
                                        btn("浏览", Btn::Subtle)
                                            .id("btn-browse")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_game_dir(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        btn("自动检测", Btn::Subtle)
                                            .id("btn-auto-detect")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.auto_detect_hollow_dirs(cx);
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
                                vec![
                                    btn("更改", Btn::Subtle)
                                        .id("btn-hk-note-file-change")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_notes_file("hk", cx);
                                            cx.notify();
                                        })),
                                    btn("打开", Btn::Ghost)
                                        .id("btn-hk-note-file-open")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let file = mods::notes_file_for_key(
                                                "hk",
                                                Path::new(&this.state.game_path),
                                            );
                                            let parent = file
                                                .parent()
                                                .filter(|p| !p.as_os_str().is_empty())
                                                .map(|p| p.to_path_buf());
                                            this.open_in_shell(parent, "笔记目录");
                                            cx.notify();
                                        })),
                                    btn("恢复默认", Btn::Ghost)
                                        .id("btn-hk-note-file-reset")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_notes_file("hk", cx);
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
                                        .id("btn-note-images-change")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.pick_note_images_dir(cx);
                                            cx.notify();
                                        })),
                                    btn("打开", Btn::Ghost)
                                        .id("btn-note-images-open")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let dir = config::note_images_dir();
                                            let _ = std::fs::create_dir_all(&dir);
                                            this.open_in_shell(Some(dir), "笔记图片目录");
                                            cx.notify();
                                        })),
                                    btn("恢复默认", Btn::Ghost)
                                        .id("btn-note-images-reset")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.reset_note_images_dir(cx);
                                            cx.notify();
                                        })),
                                ],
                            ))
                            .child(faint("恢复默认只切换路径，不会删除已经写好的笔记或图片。")),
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
                                        btn("更改", Btn::Subtle)
                                            .id("btn-dl-change")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_download_dir(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        btn("打开", Btn::Ghost)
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

    fn pick_download_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择下载缓存目录".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.first() {
                    let text = path.to_string_lossy().to_string();
                    this.update(cx, |this, cx| {
                        match config::set_download_dir(&text) {
                            Ok(()) => {
                                this.state.settings.downloads =
                                    config::download_dir().to_string_lossy().to_string();
                                this.state
                                    .log_success(format!("下载缓存目录：{}", this.state.settings.downloads));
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
