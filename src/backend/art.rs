//! 游戏封面：作为随程序发布的资源放在 `assets/art/`，由 `assets.rs` 内嵌。
//!
//! 不再依赖 Steam 接口或用户缓存目录：两张封面跟着源码/安装包一起分发，
//! 用户断网也能看到。README 里的图片仍按需缓存到 `cache/docimg/`。

use std::path::PathBuf;

use crate::backend::config;
use crate::backend::net::fetch_bytes;

/// 商店里的 appid：空洞骑士 / 丝之歌。
pub const HOLLOW_APPID: u32 = 367520;
pub const SILKSONG_APPID: u32 = 1030300;

/// 给 `img()` 用的资源路径（AssetSource 里的写法）。
pub fn header_asset(appid: u32) -> String {
    format!("art/{appid}_header.jpg")
}

/// 两张封面都已随程序打包，永远可用。
pub fn has_header(appid: u32) -> bool {
    matches!(appid, HOLLOW_APPID | SILKSONG_APPID)
}

/// 文档图片的缓存目录（和游戏封面分开，避免互相污染）。
pub fn doc_image_dir() -> PathBuf {
    config::app_root().join("cache").join("docimg")
}

/// 给 `img()` 用的资源路径；文件名只由图片地址决定，可重复渲染。
pub fn doc_image_asset(base: &str, target: &str) -> String {
    format!("doc/{}", doc_image_name(&doc_image_url(base, target)))
}

/// 图片是否已经缓存到本机。
pub fn doc_image_file(base: &str, target: &str) -> PathBuf {
    doc_image_dir().join(doc_image_name(&doc_image_url(base, target)))
}

/// 把 README 里的 `![alt](path)` 图片提前下载到本地。
/// 失败只记录原因，文档正文照常显示（渲染时会退化成文字说明）。
pub fn ensure_doc_images(markdown: &str, base: &str) -> (usize, Vec<String>) {
    let targets = markdown_image_targets(markdown);
    if targets.is_empty() || base.trim().is_empty() {
        return (0, Vec::new());
    }
    if let Err(e) = std::fs::create_dir_all(doc_image_dir()) {
        return (0, vec![format!("创建图片缓存目录失败：{e}")]);
    }

    let mut downloaded = 0;
    let mut errors = Vec::new();
    let (tx, rx) = std::sync::mpsc::channel();
    // 并行下载：坏链接最多拖一次超时，而不是 N 张图串起来等 N 次。
    for target in targets.into_iter().take(8) {
        let base = base.to_string();
        let tx = tx.clone();
        std::thread::spawn(move || {
            let urls = doc_image_urls(&base, &target);
            let file = doc_image_dir().join(doc_image_name(&urls[0]));
            let result = if file.exists() {
                Ok(())
            } else {
                let mut last_error = "没有可用图片源".to_string();
                let mut saved = false;
                for url in urls {
                    match fetch_bytes(&url) {
                        Ok(bytes) if bytes.len() > 128 && !bytes.starts_with(b"<") => {
                            if std::fs::write(&file, &bytes).is_ok() {
                                saved = true;
                                break;
                            }
                            last_error = "写入缓存失败".to_string();
                        }
                        Ok(_) => last_error = "返回内容不是图片".to_string(),
                        Err(e) => last_error = e,
                    }
                }
                if saved { Ok(()) } else { Err(last_error) }
            };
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

/// 优先用正文来源同域的地址（它刚刚成功过），失败再换 ghproxy 代理。
fn doc_image_urls(base: &str, target: &str) -> Vec<String> {
    let primary = doc_image_url(base, target);
    let mut urls = vec![primary.clone()];
    if let Some(rest) = primary.split("raw.githubusercontent.com/").nth(1) {
        if !primary.contains("ghproxy.net") {
            urls.push(format!("https://ghproxy.net/https://raw.githubusercontent.com/{rest}"));
        }
    }
    urls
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
    targets
}

