//! 资源加载：内嵌的界面图标 + 内嵌的游戏封面。
//!
//! gpui 的 `svg()` / `img()` 都通过 `AssetSource` 取字节，路径是自己起的名字：
//! - `icons/<名字>.svg` —— 编译期 `include_bytes!` 进来的 16×16 描边图标；
//! - `art/<文件>` —— 编译期 `include_bytes!` 进来的 Steam 封面，随程序发布，
//!   不依赖网络、不写用户缓存目录；
//! - `doc/<文件>` —— 运行时缓存到 `cache/docimg/` 的 README 图片，
//!   找不到就返回 `None`，界面自己退化成纯色块（不 panic、不留白框）。

use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

macro_rules! icon_set {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("../assets/icons/", $name, ".svg")) as &[u8])),*]
    };
}

const ICONS: &[(&str, &[u8])] = icon_set![
    "alert", "bell", "book", "box", "check", "chevron", "chevron-down", "chevron-up", "clock",
    "cloud", "code", "close", "coin", "copy", "download", "external", "file", "folder", "grid",
    "home", "image", "install", "key",
    "link", "pause", "pin", "play", "power", "refresh", "save", "scan", "share", "shield", "sliders", "sparkle",
    "star", "star-fill", "swap", "trash", "user", "plus", "edit", "layers", "upload", "yuque",
    "arrow-left", "spinner", "github", "thunderstore",
];

const ART: &[(&str, &[u8])] = &[
    ("367520_header.jpg", include_bytes!("../assets/art/367520_header.jpg") as &[u8]),
    ("1030300_header.jpg", include_bytes!("../assets/art/1030300_header.jpg") as &[u8]),
    ("hollow_hero.png", include_bytes!("../assets/art/hollow_hero.png") as &[u8]),
    ("silksong_hero.png", include_bytes!("../assets/art/silksong_hero.png") as &[u8]),
    // 开发者赞赏码：随程序内嵌，点「赞赏支持」直接展示，不落用户文件夹。
    ("reward_qrcode.png", include_bytes!("../assets/art/reward_qrcode.png") as &[u8]),
    // 方案卡「使用中」右上角渐变斜带：HK 蓝→青，SS 红→橙。
    ("profile-ribbon.png", include_bytes!("../assets/art/profile-ribbon.png") as &[u8]),
    ("profile-ribbon-ss.png", include_bytes!("../assets/art/profile-ribbon-ss.png") as &[u8]),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(rest) = path.strip_prefix("icons/") {
            let name = rest.trim_end_matches(".svg");
            return Ok(ICONS
                .iter()
                .find(|(icon, _)| *icon == name)
                .map(|(_, bytes)| Cow::Borrowed(*bytes)));
        }
        if let Some(rest) = path.strip_prefix("art/") {
            return Ok(ART
                .iter()
                .find(|(name, _)| *name == rest)
                .map(|(_, bytes)| Cow::Borrowed(*bytes)));
        }
        if let Some(rest) = path.strip_prefix("doc/") {
            let file = crate::backend::art::doc_image_dir().join(rest);
            return Ok(std::fs::read(&file).ok().map(Cow::Owned));
        }
        Ok(None)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_progress_icons_are_bundled() {
        let assets = Assets;
        for path in ["icons/pause.svg", "icons/play.svg", "icons/close.svg"] {
            let bytes = assets.load(path).unwrap().expect("进度条按钮图标缺失");
            assert!(bytes.starts_with(b"<svg"));
        }
    }

    #[test]
    fn log_action_icons_are_bundled() {
        let assets = Assets;
        for path in [
            "icons/copy.svg",
            "icons/trash.svg",
            "icons/chevron-up.svg",
            "icons/chevron-down.svg",
        ] {
            let bytes = assets.load(path).unwrap().expect("日志按钮图标缺失");
            assert!(bytes.starts_with(b"<svg"));
        }
    }

    #[test]
    fn profile_row_icons_are_bundled() {
        let assets = Assets;
        for path in [
            "icons/plus.svg",
            "icons/edit.svg",
            "icons/trash.svg",
            "icons/layers.svg",
        ] {
            let bytes = assets.load(path).unwrap().expect("方案按钮图标缺失");
            assert!(bytes.starts_with(b"<svg"));
        }
    }

    #[test]
    fn bundled_game_covers_are_loadable() {
        let assets = Assets;
        for path in ["art/367520_header.jpg", "art/1030300_header.jpg"] {
            let bytes = assets.load(path).unwrap().expect("内置封面缺失");
            assert!(bytes.len() > 1024);
        }
    }

    #[test]
    fn hero_game_icons_are_bundled() {
        let assets = Assets;
        for path in ["art/hollow_hero.png", "art/silksong_hero.png"] {
            let bytes = assets.load(path).unwrap().expect("HERO 游戏图标缺失");
            assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
            assert!(bytes.len() > 1024);
        }
    }

    #[test]
    fn coin_icon_is_bundled_and_dead_icons_are_removed() {
        let assets = Assets;
        let bytes = assets
            .load("icons/coin.svg")
            .unwrap()
            .expect("金币图标缺失");
        assert!(bytes.starts_with(b"<svg"));
        let swap = assets
            .load("icons/swap.svg")
            .unwrap()
            .expect("切换图标缺失");
        assert!(swap.starts_with(b"<svg"));
        let bell = assets
            .load("icons/bell.svg")
            .unwrap()
            .expect("通知中心铃铛图标缺失");
        assert!(bell.starts_with(b"<svg"));
        let upload = assets
            .load("icons/upload.svg")
            .unwrap()
            .expect("上传图标缺失");
        assert!(upload.starts_with(b"<svg"));
        for logo in ["github", "thunderstore"] {
            let bytes = assets
                .load(&format!("icons/{logo}.svg"))
                .unwrap()
                .expect("官方 Logo 图标缺失");
            assert!(bytes.starts_with(b"<svg"));
        }
        for dead in ["bolt", "search"] {
            assert!(
                assets.load(&format!("icons/{dead}.svg")).unwrap().is_none(),
                "已废弃图标 {dead} 不应再注册"
            );
        }
    }

    #[test]
    fn reward_qrcode_is_bundled() {
        let assets = Assets;
        let bytes = assets
            .load("art/reward_qrcode.png")
            .unwrap()
            .expect("赞赏码图片缺失");
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        assert!(bytes.len() > 1024);
    }

    #[test]
    fn profile_ribbon_is_bundled() {
        let assets = Assets;
        for path in ["art/profile-ribbon.png", "art/profile-ribbon-ss.png"] {
            let bytes = assets.load(path).unwrap().expect("方案卡斜带图片缺失");
            assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
            assert!(bytes.len() > 1024);
        }
        assert!(
            assets.load("icons/profile-ribbon.svg").unwrap().is_none(),
            "旧的单色斜带 SVG 图标已废弃，不应再注册"
        );
    }
}
