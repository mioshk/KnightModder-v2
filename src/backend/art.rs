//! 游戏封面：作为随程序发布的资源放在 `assets/art/`，由 `assets.rs` 内嵌。
//!
//! 不再依赖 Steam 接口或用户缓存目录：两张封面跟着源码/安装包一起分发，
//! 用户断网也能看到。README 里的图片仍按需缓存到 `cache/docimg/`。

use std::collections::HashSet;
use std::path::PathBuf;

use crate::backend::config;
use crate::backend::net::{fetch_bytes, proxy_candidates};

/// 商店里的 appid：空洞骑士 / 丝之歌。
pub const HOLLOW_APPID: u32 = 367520;
pub const SILKSONG_APPID: u32 = 1030300;

/// 常见 README 有十几张图；旧的 8 张上限会让后半截永远显示成占位文字。
/// 仍保留上限，避免异常长的文档一次开出过多下载线程。
const MAX_DOC_IMAGES: usize = 64;

/// 给 `img()` 用的资源路径（AssetSource 里的写法）。
pub fn header_asset(appid: u32) -> String {
    format!("art/{appid}_header.jpg")
}

/// HERO 区游戏图标：用户提供的 .ico 已转成透明 PNG 随程序内嵌。
pub fn hero_icon_asset(silksong: bool) -> String {
    if silksong {
        "art/silksong_hero.png".to_string()
    } else {
        "art/hollow_hero.png".to_string()
    }
}

/// 开发者赞赏码：编译期内嵌进程序，点顶部「赞赏支持」直接展示给观众扫码。
/// 不读用户文件夹、不写 config，观众看到的永远是随软件分发的这张图。
pub fn reward_qrcode_data_url() -> String {
    use gpui::AssetSource;
    let bytes = crate::assets::Assets
        .load("art/reward_qrcode.png")
        .ok()
        .flatten()
        .expect("内置赞赏码图片缺失");
    crate::backend::mods::image_data_url("image/png", &bytes)
}

/// 两张封面都已随程序打包，永远可用。
pub fn has_header(appid: u32) -> bool {
    matches!(appid, HOLLOW_APPID | SILKSONG_APPID)
}

/// 文档图片的缓存目录（和游戏封面分开，避免互相污染）。
pub fn doc_image_dir() -> PathBuf {
    config::app_root().join("cache").join("docimg")
}

/// 缓存文件名只由 canonical 图片地址决定，下载端和渲染端必须共用这一处。
fn doc_image_cache_name(base: &str, target: &str) -> String {
    doc_image_name(&doc_image_url(base, target))
}

/// 给 `img()` 用的资源路径；文件名只由图片地址决定，可重复渲染。
pub fn doc_image_asset(base: &str, target: &str) -> String {
    format!("doc/{}", doc_image_cache_name(base, target))
}

/// 图片是否已经缓存到本机。
pub fn doc_image_file(base: &str, target: &str) -> PathBuf {
    doc_image_dir().join(doc_image_cache_name(base, target))
}

pub(crate) fn doc_image_targets_for_download(markdown: &str) -> Vec<String> {
    markdown_image_targets(markdown)
        .into_iter()
        .take(MAX_DOC_IMAGES)
        .collect()
}

/// 下载并缓存单张 README 图片；详情页用它做到「下载一张、显示一张」。
pub(crate) fn ensure_doc_image(base: &str, target: &str) -> Result<(), String> {
    if base.trim().is_empty() {
        return Err("缺少图片基准地址".to_string());
    }
    std::fs::create_dir_all(doc_image_dir())
        .map_err(|e| format!("创建图片缓存目录失败：{e}"))?;

    let urls = doc_image_urls(base, target);
    // 代理只决定从哪里下载，不参与缓存命名；渲染端按同一个 canonical 地址找文件。
    let file = doc_image_dir().join(doc_image_cache_name(base, target));
    if file.exists() {
        return Ok(());
    }
    let mut last_error = "没有可用图片源".to_string();
    for url in urls {
        match fetch_bytes(&url) {
            Ok(bytes) if bytes.len() > 128 && !bytes.starts_with(b"<") => {
                if std::fs::write(&file, &bytes).is_ok() {
                    return Ok(());
                }
                last_error = "写入缓存失败".to_string();
            }
            Ok(_) => last_error = "返回内容不是图片".to_string(),
            Err(e) => last_error = e,
        }
    }
    Err(last_error)
}

/// 把 README 里的 `![alt](path)` 图片提前下载到本地。
/// 失败只记录原因，文档正文照常显示（渲染时不会插入任何文字占位）。
pub fn ensure_doc_images(markdown: &str, base: &str) -> (usize, Vec<String>) {
    let targets = doc_image_targets_for_download(markdown);
    if targets.is_empty() {
        return (0, Vec::new());
    }
    let mut downloaded = 0;
    let mut errors = Vec::new();
    let (tx, rx) = std::sync::mpsc::channel();
    // 并行下载：坏链接最多拖一次超时，而不是 N 张图串起来等 N 次。
    for target in targets {
        let base = base.to_string();
        let tx = tx.clone();
        std::thread::spawn(move || {
            let result = ensure_doc_image(&base, &target);
            let _ = tx.send((target, result));
        });
    }
    drop(tx);
    for (target, result) in rx {
        match result {
            Ok(()) => downloaded += 1,
            Err(e) => errors.push(format!("{target}：{e}")),
        }
    }
    (downloaded, errors)
}

fn doc_image_url(base: &str, target: &str) -> String {
    let target = target.trim();
    if target.starts_with("http://") || target.starts_with("https://") {
        return target.to_string();
    }
    format!("{}/{}", base.trim_end_matches('/'), target.trim_start_matches("./"))
}

/// GitHub 图片走统一代理候选，非 GitHub 地址保持原样。
fn doc_image_urls(base: &str, target: &str) -> Vec<String> {
    proxy_candidates(&doc_image_url(base, target))
}

fn doc_image_name(url: &str) -> String {
    let ext = url
        .split('?')
        .next()
        .and_then(|part| part.rsplit('/').next())
        .and_then(|file| file.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"))
        .unwrap_or_else(|| "png".to_string());

    // FNV-1a：地址到缓存文件名的稳定映射，不需要额外依赖。
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}.{ext}")
}

/// README 里直接写 HTML `<img>` 时用到的属性；不解析其他 HTML 标签。
#[derive(Clone, Debug)]
pub(crate) struct HtmlImage {
    pub src: String,
    pub alt: String,
    pub width: Option<String>,
}

pub(crate) fn parse_html_image(tag: &str) -> Option<HtmlImage> {
    let trimmed = tag.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("<img") {
        return None;
    }
    match trimmed.as_bytes().get(4).copied() {
        Some(byte) if byte.is_ascii_whitespace() || byte == b'/' || byte == b'>' => {}
        _ => return None,
    }
    let src = html_attr(trimmed, "src")?;
    if src.trim().is_empty() {
        return None;
    }
    Some(HtmlImage {
        src,
        alt: html_attr(trimmed, "alt").unwrap_or_default(),
        width: html_attr(trimmed, "width"),
    })
}

fn html_attr(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len()
            && (bytes[i].is_ascii_whitespace() || bytes[i] == b'<' || bytes[i] == b'/')
        {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let attr = &tag[start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let value = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let value = tag[start..i].to_string();
            if i < bytes.len() {
                i += 1;
            }
            value
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            tag[start..i].to_string()
        };
        if attr.eq_ignore_ascii_case(name) {
            return Some(value);
        }
    }
    None
}

fn html_image_targets(markdown: &str) -> Vec<String> {
    let lower = markdown.to_ascii_lowercase();
    let mut targets = Vec::new();
    let mut offset = 0;
    while let Some(found) = lower[offset..].find("<img") {
        let start = offset + found;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let end = start + end_rel;
        if let Some(image) = parse_html_image(&markdown[start..=end]) {
            targets.push(image.src);
        }
        offset = end + 1;
    }
    targets
}

fn markdown_image_targets(markdown: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for line in markdown.lines() {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i + 1 < chars.len() {
            if chars[i] == '!' && chars[i + 1] == '[' {
                let mut close = i + 2;
                while close < chars.len() && chars[close] != ']' {
                    close += 1;
                }
                if close + 1 < chars.len() && chars[close + 1] == '(' {
                    let mut end = close + 2;
                    while end < chars.len() && chars[end] != ')' {
                        end += 1;
                    }
                    if end < chars.len() {
                        let target: String = chars[close + 2..end].iter().collect();
                        if !target.trim().is_empty() {
                            targets.push(target);
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
            i += 1;
        }
    }
    targets.extend(html_image_targets(markdown));
    let mut seen = HashSet::new();
    targets.retain(|target| seen.insert(target.clone()));
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reward_qrcode_is_embedded_as_png_data_url() {
        let url = reward_qrcode_data_url();
        assert!(url.starts_with("data:image/png;base64,"), "赞赏码必须是内嵌 PNG data URL");
        assert!(url.len() > 1000, "内嵌赞赏码不该是空图");
    }

    #[test]
    fn doc_image_cache_key_ignores_proxy_candidate() {
        let base = "https://raw.githubusercontent.com/AngelSassin/Abskoth/master/";
        let target = "images/game_option.png";
        let canonical = doc_image_url(base, target);
        let proxies = proxy_candidates(&canonical);
        assert_ne!(proxies[0], canonical, "GitHub 图片应展开代理候选");
        assert_ne!(
            doc_image_name(&proxies[0]),
            doc_image_name(&canonical),
            "代理地址不能成为缓存键，否则下载成功也会渲染成占位文字"
        );
        assert_eq!(
            doc_image_asset(base, target),
            format!("doc/{}", doc_image_name(&canonical))
        );
        assert_eq!(
            doc_image_file(base, target),
            doc_image_dir().join(doc_image_name(&canonical))
        );
    }

    #[test]
    fn markdown_image_targets_keep_relative_paths() {
        let markdown = "![one](images/one.png)\ntext ![inline](images/two.png)\n![abs](https://example.com/three.png)";
        assert_eq!(
            markdown_image_targets(markdown),
            vec![
                "images/one.png".to_string(),
                "images/two.png".to_string(),
                "https://example.com/three.png".to_string(),
            ]
        );
    }

    #[test]
    fn readme_images_are_not_truncated_at_eight() {
        let markdown = (1..=13)
            .map(|n| format!("![image {n}](images/image{n}.png)"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(doc_image_targets_for_download(&markdown).len(), 13);
    }

    #[test]
    fn html_img_tags_are_downloaded_and_parsed() {
        let markdown = "<img src=\"media/a.png\" alt=\"A\" width=\"49%\">\n<IMG SRC='media/b.gif' WIDTH=400 />\n![c](images/c.png)";
        assert_eq!(
            markdown_image_targets(markdown),
            vec![
                "images/c.png".to_string(),
                "media/a.png".to_string(),
                "media/b.gif".to_string(),
            ]
        );
        let image = parse_html_image("<img src=\"media/a.png\" alt=\"A\" width=\"49%\">")
            .expect("应能解析 HTML 图片");
        assert_eq!(image.alt, "A");
        assert_eq!(image.width.as_deref(), Some("49%"));
    }
}

