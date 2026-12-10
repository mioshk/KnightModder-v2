use gpui::{div, prelude::*, px, rgb, Context, FontWeight, IntoElement};

use crate::app::AppRoot;
use crate::backend::config;
use crate::state::{Game, Mode};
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
        let api_on = self.state.api_enabled;
        let path = if self.state.game_path.is_empty() {
            "未选择游戏路径".to_string()
        } else {
            self.state.game_path.clone()
        };
        let exe_hint = if self.state.game == Some(Game::Silksong) {
            "Silksong.exe"
        } else {
            "hollow_knight.exe"
        };
        let version_line = if !has_path {
            format!("请选择游戏根目录（里面要有 {exe_hint}）")
        } else if version_ok {
            format!("校验通过 · {}", self.state.version.version)
        } else {
            self.state.version.message.clone()
        };

        let mod_count = self.state.local_mods.len();
        let mode = self.state.mode.unwrap_or(Mode::ModdingApi);
        let mode_name = mode.name();
        let game_name = self.state.game.map(|g| g.name()).unwrap_or("空洞骑士");
        let is_bepinex = mode == Mode::BepInEx;
        let downloads = self.state.settings.downloads.clone();

        let hero = card()
            .p(px(12.))
            .child(
                row()
                    .gap(px(14.))
                    .items_center()
                    .child(
                        col()
                            .gap(px(6.))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(FS_TITLE))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(TEXT))
                                            .child(game_name),
                                    )
                                    .child(badge(mode_name, ACCENT_HOVER, ACCENT_SOFT))
                                    .when(!is_bepinex, |row| {
                                        row.child(if !has_path {
                                            badge("未选择", TEXT_MUTED, RAISED)
                                        } else if version_ok {
                                            badge("1.5.78", SUCCESS, SUCCESS_SOFT)
                                        } else {
                                            badge("版本不符", DANGER, DANGER_SOFT)
                                        })
                                    }),
                            )
                    )
                    .child(div().flex_1())
                    .child(
                        row()
                            .gap(px(14.))
                            .w(px(260.))
                            .flex_shrink_0()
                            .child(stat_block(
                                "box",
                                format!("{mod_count}"),
                                "本地 Mod",
                                ACCENT_HOVER,
                            ))
                            .child(stat_block(
                                "shield",
                                if api_on { "已启用" } else { "未启用" },
                                "Modding API",
                                if api_on { SUCCESS } else { WARNING },
                            )),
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
                            )
                    )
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
