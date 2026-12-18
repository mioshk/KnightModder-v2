//! 精彩视频：云端 `videos.json`（分类 + 视频列表 + 投稿入口）、
//! 主流视频平台元数据抓取（B 站为主，YouTube 与网页兜底）以及封面/元数据缓存。
//!
//! 云端文件格式（仓库根目录 `videos.json`）：
//! ```json
//! {
//!   "categories": ["精彩操作", "Mod 使用教程", "速通", "modboss"],
//!   "videos": [
//!     { "url": "https://www.bilibili.com/video/BV...", "category": "速通" }
//!   ],
//!   "submit_url": "",
//!   "issue_endpoint": "https://knightmodder-submit.example.workers.dev"
//! }
//! ```
//! 视频条目只需填 `url` 与 `category`，其余字段（标题 / UP 主 / 时长 / 封面）
//! 缺失时客户端会自动抓取并写入本地元数据缓存，再生成视频卡片。
//! 投稿在软件内 POST 到 Cloudflare Worker 中转（`issue_endpoint`），
//! 由 Worker 在服务端用环境变量里的 GitHub 令牌创建 Issue，仓库里不保存令牌。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backend::{config, net};

/// 默认分类：云端 `videos.json` 没写分类时兜底展示。
pub const DEFAULT_CATEGORIES: &[&str] = &["精彩操作", "Mod 使用教程", "速通", "modboss"];

/// 视频所属游戏大类。
pub const GAME_HOLLOW: &str = "hollow";
pub const GAME_SILKSONG: &str = "silksong";
pub const GAME_BOTH: &str = "both";

/// 把各种写法归一化为 `hollow` / `silksong` / `both`；无法识别时返回空串。
pub fn normalize_game(value: &str) -> String {
    let text = value.trim().to_lowercase();
    match text.as_str() {
        "hollow" | "hk" | "空洞骑士" | "空洞" => GAME_HOLLOW.to_string(),
        "silksong" | "silk" | "ss" | "丝之歌" | "空洞骑士：丝之歌" | "空洞骑士:丝之歌" => {
            GAME_SILKSONG.to_string()
        }
        "both" | "all" | "通用" | "两者通用" | "两者都同步" | "全部" | "空洞骑士 / 丝之歌" => {
            GAME_BOTH.to_string()
        }
        _ => String::new(),
    }
}

/// 游戏大类的界面展示名。
pub fn game_label(game: &str) -> &'static str {
    match normalize_game(game).as_str() {
        GAME_HOLLOW => "空洞骑士",
        GAME_SILKSONG => "丝之歌",
        GAME_BOTH => "空洞骑士 / 丝之歌",
        _ => "",
    }
}

/// 视频是否属于指定游戏筛选（筛选为空或视频为「两者通用」/未标注时都展示）。
pub fn game_matches(game: &str, selected: &str) -> bool {
    let selected = normalize_game(selected);
    if selected.is_empty() {
        return true;
    }
    let game = normalize_game(game);
    game.is_empty() || game == GAME_BOTH || game == selected
}

const META_TIMEOUT: Duration = Duration::from_secs(10);
const COVER_TIMEOUT: Duration = Duration::from_secs(20);
const ISSUE_TIMEOUT: Duration = Duration::from_secs(20);

/// 视频元数据（也是 `video-meta.cache.json` 的条目形状）。
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoMeta {
    pub platform: String,
    pub title: String,
    pub author: String,
    pub duration: u64,
    pub cover: String,
}

/// 一条精彩视频。云端 JSON 字段全部可缺省（`url` 除外）。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Video {
    pub id: String,
    pub url: String,
    pub category: String,
    pub title: String,
    pub author: String,
    pub duration: u64,
    pub cover: String,
    pub platform: String,
    /// 所属游戏大类：`hollow` / `silksong` / `both`，空串表示未标注（两者都展示）。
    pub game: String,
}

impl Video {
    /// 还缺元数据字段（标题 / UP 主 / 时长 / 封面 / 平台），需要联网补全。
    pub fn needs_meta(&self) -> bool {
        self.title.is_empty()
            || self.author.is_empty()
            || self.duration == 0
            || self.cover.is_empty()
            || self.platform.is_empty()
    }

    /// 把抓到的元数据填进空字段；云端已填写的字段优先保留。
    pub fn apply_meta(&mut self, meta: &VideoMeta) {
        if self.title.is_empty() {
            self.title = meta.title.trim().to_string();
        }
        if self.author.is_empty() {
            self.author = meta.author.trim().to_string();
        }
        if self.duration == 0 {
            self.duration = meta.duration;
        }
        if self.cover.is_empty() {
            self.cover = normalize_cover_url(&meta.cover);
        }
        if self.platform.is_empty() {
            self.platform = meta.platform.trim().to_string();
        }
    }
}

/// 平台代码 → 界面展示名。
pub fn platform_label(platform: &str) -> &'static str {
    match platform {
        "bilibili" => "B站",
        "youtube" => "YouTube",
        "douyin" => "抖音",
        "kuaishou" => "快手",
        "xiaohongshu" => "小红书",
        _ => "",
    }
}

/// 云端视频看板：分类、视频列表与投稿配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoBoard {
    pub categories: Vec<String>,
    pub videos: Vec<Video>,
    pub submit_url: String,
    /// Cloudflare Worker 投稿中转地址（POST JSON `{title, body}` 创建 GitHub Issue）。
    pub issue_endpoint: String,
}

impl Default for VideoBoard {
    fn default() -> Self {
        Self {
            categories: DEFAULT_CATEGORIES.iter().map(|s| s.to_string()).collect(),
            videos: Vec::new(),
            submit_url: String::new(),
            issue_endpoint: String::new(),
        }
    }
}

pub fn cache_path() -> PathBuf {
    config::hollow_cache_dir().join("videos.cache.json")
}

fn meta_cache_path() -> PathBuf {
    config::hollow_cache_dir().join("video-meta.cache.json")
}

/// 解析 `videos.json`；结构不对时返回默认看板（默认分类 + 空列表）。
pub fn parse(text: &str) -> VideoBoard {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return VideoBoard::default();
    };
    let mut board = VideoBoard::default();

    if let Some(items) = value.get("categories").and_then(Value::as_array) {
        let mut categories: Vec<String> = Vec::new();
        for item in items {
            let name = match item {
                Value::String(s) => s.trim().to_string(),
                Value::Object(_) => string_field(item, "name"),
                _ => String::new(),
            };
            if !name.is_empty() && !categories.contains(&name) {
                categories.push(name);
            }
        }
        if !categories.is_empty() {
            board.categories = categories;
        }
    }

    if let Some(items) = value.get("videos").and_then(Value::as_array) {
        for item in items {
            let url = first_non_empty(&[
                string_field(item, "url"),
                string_field(item, "link"),
                string_field(item, "video_url"),
            ]);
            if url.is_empty() {
                continue;
            }
            let category = first_non_empty(&[
                string_field(item, "category"),
                string_field(item, "category_name"),
            ]);
            let title = string_field(item, "title");
            let author = first_non_empty(&[
                string_field(item, "author"),
                string_field(item, "up"),
                string_field(item, "uploader"),
            ]);
            let duration = item
                .get("duration")
                .map(parse_duration_value)
                .unwrap_or(0);
            let cover = string_field(item, "cover");
            let mut platform = string_field(item, "platform");
            if platform.is_empty() {
                platform = if extract_bvid(&url).is_some() {
                    "bilibili".to_string()
                } else {
                    platform_of_url(&url).to_string()
                };
            }
            let id = {
                let given = string_field(item, "id");
                if given.is_empty() {
                    derived_video_id(&url)
                } else {
                    given
                }
            };
            let game = normalize_game(&first_non_empty(&[
                string_field(item, "game"),
                string_field(item, "game_name"),
                string_field(item, "big_category"),
            ]));
            if !category.is_empty() && !board.categories.contains(&category) {
                board.categories.push(category.clone());
            }
            board.videos.push(Video {
                id,
                url,
                category,
                title,
                author,
                duration,
                cover,
                platform,
                game,
            });
        }
    }

    // 投稿配置既支持顶层字段，也支持 nested 的 "submit": { "url" } 与 "issue": { "endpoint" }。
    let submit = value.get("submit");
    let issue = value.get("issue");
    board.submit_url = first_non_empty(&[
        string_field_typed(&value, "submit_url"),
        submit.map(|s| string_field(s, "url")).unwrap_or_default(),
    ]);
    board.issue_endpoint = first_non_empty(&[
        string_field_typed(&value, "issue_endpoint"),
        issue.map(|s| string_field(s, "endpoint")).unwrap_or_default(),
    ]);
    board
}

fn string_field(item: &Value, key: &str) -> String {
    item.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn string_field_typed(item: &Value, key: &str) -> String {
    string_field(item, key)
}

fn first_non_empty(values: &[String]) -> String {
    values
        .iter()
        .find(|v| !v.trim().is_empty())
        .cloned()
        .unwrap_or_default()
}

fn derived_video_id(url: &str) -> String {
    if let Some(bvid) = extract_bvid(url) {
        return bvid;
    }
    format!("v-{:016x}", fnv1a(url.as_bytes()))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// 解析 duration 字段：数字（秒）或 `"03:42"` / `"PT3M42S"` 这类文本。
pub fn parse_duration_value(value: &Value) -> u64 {
    match value {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f.max(0.0).round() as u64))
            .unwrap_or(0),
        Value::String(s) => parse_duration_text(s),
        _ => 0,
    }
}

pub fn parse_duration_text(text: &str) -> u64 {
    let text = text.trim();
    if text.is_empty() {
        return 0;
    }
    if let Some(rest) = text.strip_prefix("PT") {
        let mut total = 0u64;
        let mut number = String::new();
        for ch in rest.chars() {
            if ch.is_ascii_digit() {
                number.push(ch);
            } else {
                let value = number.parse::<u64>().unwrap_or(0);
                number.clear();
                match ch {
                    'H' => total = total.saturating_add(value.saturating_mul(3600)),
                    'M' => total = total.saturating_add(value.saturating_mul(60)),
                    'S' => total = total.saturating_add(value),
                    _ => {}
                }
            }
        }
        return total;
    }
    if text.contains(':') {
        let mut total = 0u64;
        for part in text.split(':') {
            let value = part.trim().parse::<u64>().unwrap_or(0);
            total = total.saturating_mul(60).saturating_add(value);
        }
        return total;
    }
    text.trim_end_matches('s')
        .parse::<f64>()
        .map(|v| v.max(0.0).round() as u64)
        .unwrap_or(0)
}

/// 秒数 → `mm:ss`（超过 1 小时用 `h:mm:ss`）；0 表示未知，返回空串。
pub fn format_duration(seconds: u64) -> String {
    if seconds == 0 {
        return String::new();
    }
    let h = seconds / 3600;
    let m = (seconds % 3600) / 60;
    let s = seconds % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// B 站封面常见 `http://i0.hdslb.com/...`，统一升级为 https 以免被混合内容/重定向坑到。
pub fn normalize_cover_url(url: &str) -> String {
    let trimmed = url.trim();
    if let Some(rest) = trimmed.strip_prefix("http://") {
        if rest.to_ascii_lowercase().starts_with("i0.hdslb.com")
            || rest.to_ascii_lowercase().starts_with("i1.hdslb.com")
            || rest.to_ascii_lowercase().starts_with("i2.hdslb.com")
            || rest.to_ascii_lowercase().starts_with("archive.biliimg.com")
        {
            return format!("https://{rest}");
        }
    }
    trimmed.to_string()
}

/// 识别出的视频引用：平台、稳定 id、规范播放页地址。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoRef {
    pub platform: String,
    pub id: String,
    pub url: String,
}

pub fn is_bvid(text: &str) -> bool {
    text.len() == 12
        && text.starts_with("BV")
        && text.as_bytes()[2..].iter().all(|b| b.is_ascii_alphanumeric())
}

/// 从任意文本（分享文案 / 链接 / 裸 BV 号）里找出 BV 号。
pub fn extract_bvid(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i + 12 <= bytes.len() {
        if bytes[i] == b'B' && bytes[i + 1] == b'V' {
            let candidate = &input[i..i + 12];
            if candidate.as_bytes()[2..].iter().all(|b| b.is_ascii_alphanumeric()) {
                return Some(candidate.to_string());
            }
        }
        i += 1;
    }
    None
}

fn youtube_id(input: &str) -> Option<String> {
    let lower = input.to_ascii_lowercase();
    let id_from = |tail: &str| -> Option<String> {
        let id: String = tail
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
            .collect();
        (!id.is_empty()).then_some(id)
    };
    if let Some(pos) = lower.find("youtu.be/") {
        return id_from(&input[pos + "youtu.be/".len()..]);
    }
    for marker in ["youtube.com/watch?v=", "youtube.com/shorts/", "youtube.com/embed/"] {
        if let Some(pos) = lower.find(marker) {
            return id_from(&input[pos + marker.len()..]);
        }
    }
    None
}

/// 判断 URL 主机名是否等于给定域名（忽略 `www.` 前缀与端口）。
fn host_is(url: &str, domain: &str) -> bool {
    let host = url
        .split("//")
        .nth(1)
        .and_then(|s| s.split('/').next())
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    host == domain
}

fn platform_of_url(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    if lower.contains("bilibili.com") || lower.contains("b23.tv") || lower.contains("bili2233.cn") {
        "bilibili"
    } else if lower.contains("youtube.com") || lower.contains("youtu.be") {
        "youtube"
    } else if lower.contains("douyin.com") || lower.contains("iesdouyin.com") {
        "douyin"
    } else if lower.contains("kuaishou.com") {
        "kuaishou"
    } else if lower.contains("xiaohongshu.com") || lower.contains("xhslink.com") {
        "xiaohongshu"
    } else {
        "web"
    }
}

/// 把用户粘贴的内容（链接 / 分享文案 / 裸 BV 号）解析成规范视频引用。
pub fn resolve_video_ref(input: &str) -> Result<VideoRef, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("请先填写视频链接".to_string());
    }
    if let Some(bvid) = extract_bvid(trimmed) {
        return Ok(VideoRef {
            platform: "bilibili".to_string(),
            id: bvid.clone(),
            url: format!("https://www.bilibili.com/video/{bvid}"),
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("请输入有效的视频链接（支持 B 站、YouTube 等平台的 http/https 地址）".to_string());
    }
    let platform = platform_of_url(trimmed).to_string();
    if platform == "youtube" {
        if let Some(id) = youtube_id(trimmed) {
            return Ok(VideoRef {
                platform,
                id: id.clone(),
                url: format!("https://www.youtube.com/watch?v={id}"),
            });
        }
    }
    let id = if let Some(bvid) = extract_bvid(trimmed) {
        bvid
    } else {
        String::new()
    };
    Ok(VideoRef {
        platform,
        id,
        url: trimmed.to_string(),
    })
}

/// 短链（b23.tv 等）先跟随跳转拿到真实地址，再解析成规范引用。
pub fn resolve_meta_input(input: &str) -> Result<VideoRef, String> {
    let mut video_ref = resolve_video_ref(input)?;
    if host_is(&video_ref.url, "b23.tv") || host_is(&video_ref.url, "bili2233.cn") {
        let final_url = net::resolve_redirect(&video_ref.url, META_TIMEOUT)?;
        match resolve_video_ref(&final_url) {
            Ok(resolved) => video_ref = resolved,
            Err(_) => video_ref.url = final_url,
        }
    }
    Ok(video_ref)
}

/// 联网抓取视频信息：B 站走官方 view 接口，YouTube 走 oEmbed，其余平台解析网页 meta。
pub fn fetch_meta(input: &str) -> Result<VideoMeta, String> {
    let video_ref = resolve_meta_input(input)?;
    match video_ref.platform.as_str() {
        "bilibili" => {
            let bvid = extract_bvid(&video_ref.url)
                .or_else(|| (!video_ref.id.is_empty() && is_bvid(&video_ref.id)).then(|| video_ref.id.clone()))
                .ok_or_else(|| "无法识别 B 站视频 BV 号".to_string())?;
            fetch_bilibili_meta(&bvid)
        }
        "youtube" => fetch_youtube_meta(&video_ref),
        _ => fetch_web_meta(&video_ref.url),
    }
}

fn fetch_bilibili_meta(bvid: &str) -> Result<VideoMeta, String> {
    let api = format!("https://api.bilibili.com/x/web-interface/view?bvid={bvid}");
    let (text, _) = net::fetch_text_with_headers(
        &api,
        &[("Referer", "https://www.bilibili.com/")],
        META_TIMEOUT,
    )?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| "B 站接口返回的不是有效 JSON".to_string())?;
    let code = value.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知错误");
        return Err(format!("B 站接口返回错误（{code}）：{message}"));
    }
    parse_bilibili_view(&value).ok_or_else(|| "B 站接口缺少视频数据".to_string())
}

/// 解析 B 站 `x/web-interface/view` 返回体（单独拆出便于离线测试）。
pub fn parse_bilibili_view(value: &Value) -> Option<VideoMeta> {
    let data = value.get("data")?;
    let title = string_field(data, "title");
    if title.is_empty() {
        return None;
    }
    let cover = normalize_cover_url(&string_field(data, "pic"));
    let duration = data.get("duration").map(parse_duration_value).unwrap_or(0);
    let author = data
        .get("owner")
        .map(|owner| string_field(owner, "name"))
        .unwrap_or_default();
    Some(VideoMeta {
        platform: "bilibili".to_string(),
        title: title.clone(),
        author,
        duration,
        cover,
    })
}

fn fetch_youtube_meta(video_ref: &VideoRef) -> Result<VideoMeta, String> {
    if video_ref.id.is_empty() {
        return Err("无法识别 YouTube 视频 ID".to_string());
    }
    let api = format!(
        "https://www.youtube.com/oembed?url=https://www.youtube.com/watch?v={}&format=json",
        video_ref.id
    );
    let (text, _) = net::fetch_text_with_headers(&api, &[], META_TIMEOUT)
        .map_err(|e| format!("YouTube 信息获取失败（可能需要系统代理）：{e}"))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| "YouTube 返回的不是有效 JSON".to_string())?;
    let title = string_field(&value, "title");
    if title.is_empty() {
        return Err("YouTube 接口缺少标题".to_string());
    }
    Ok(VideoMeta {
        platform: "youtube".to_string(),
        title,
        author: string_field(&value, "author_name"),
        duration: 0,
        cover: string_field(&value, "thumbnail_url"),
    })
}

fn fetch_web_meta(url: &str) -> Result<VideoMeta, String> {
    let (bytes, final_url) =
        net::fetch_bytes_with_headers(url, &[("Accept-Language", "zh-CN,zh;q=0.9")], META_TIMEOUT)?;
    let html = String::from_utf8_lossy(&bytes);
    let meta = parse_web_meta(&html);
    if meta.title.is_empty() && meta.cover.is_empty() {
        return Err("未能从该链接解析到视频信息，请手动填写标题".to_string());
    }
    let mut meta = meta;
    if meta.platform.is_empty() || meta.platform == "web" {
        meta.platform = platform_of_url(&final_url).to_string();
    }
    Ok(meta)
}

/// 通用网页兜底解析：og:title / og:image / `<title>` / author / duration。
pub fn parse_web_meta(html: &str) -> VideoMeta {
    let title = first_non_empty(&[
        meta_content(html, "property", "og:title"),
        meta_content(html, "name", "twitter:title"),
        html_title(html),
    ]);
    let cover = first_non_empty(&[
        meta_content(html, "property", "og:image"),
        meta_content(html, "name", "twitter:image"),
    ]);
    let author = first_non_empty(&[
        meta_content(html, "name", "author"),
        meta_content(html, "property", "og:video:director"),
    ]);
    let duration = first_non_empty(&[
        meta_content(html, "itemprop", "duration"),
        meta_content(html, "property", "video:duration"),
    ]);
    VideoMeta {
        platform: "web".to_string(),
        title: decode_entities(&title),
        author: decode_entities(&author),
        duration: parse_duration_text(&duration),
        cover: decode_entities(&normalize_cover_url(&cover)),
    }
}

fn meta_content(html: &str, key: &str, needle: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut offset = 0;
    while let Some(found) = lower[offset..].find("<meta") {
        let start = offset + found;
        let Some(end_rel) = lower[start..].find('>') else {
            break;
        };
        let end = start + end_rel;
        let tag = &html[start..=end];
        let key_value = tag_attr(tag, key);
        if key_value.eq_ignore_ascii_case(needle) {
            let content = tag_attr(tag, "content");
            if !content.trim().is_empty() {
                return content.trim().to_string();
            }
        }
        offset = end + 1;
    }
    String::new()
}

fn tag_attr(tag: &str, name: &str) -> String {
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'<' || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'>' {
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
            let vstart = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let value = tag[vstart..i].to_string();
            if i < bytes.len() {
                i += 1;
            }
            value
        } else {
            let vstart = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            tag[vstart..i].to_string()
        };
        if attr.eq_ignore_ascii_case(name) {
            return value;
        }
    }
    String::new()
}

fn html_title(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let Some(start) = lower.find("<title") else {
        return String::new();
    };
    let Some(open_end) = lower[start..].find('>') else {
        return String::new();
    };
    let body_start = start + open_end + 1;
    let Some(close_rel) = lower[body_start..].find("</title>") else {
        return String::new();
    };
    html[body_start..body_start + close_rel].trim().to_string()
}

fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

// ---------------- 本地缓存 ----------------

/// 读本地缓存的视频看板；没有缓存时返回默认看板（默认分类 + 空列表）。
pub fn load_cached() -> VideoBoard {
    let Ok(text) = std::fs::read_to_string(cache_path()) else {
        return VideoBoard::default();
    };
    parse(&text)
}

/// 从仓库根目录拉取 `videos.json` 并写入本地缓存。
pub fn fetch_and_cache() -> Result<VideoBoard, String> {
    let (text, _) = net::fetch_videos_repo()?;
    if serde_json::from_str::<Value>(&text).is_err() {
        return Err("videos.json 不是有效的 JSON".to_string());
    }
    let board = parse(&text);
    let path = cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let part = path.with_extension("json.part");
    if std::fs::write(&part, &text).is_ok() {
        let _ = std::fs::rename(&part, &path);
    }
    Ok(board)
}

pub fn load_meta_cache() -> HashMap<String, VideoMeta> {
    let Ok(text) = std::fs::read_to_string(meta_cache_path()) else {
        return HashMap::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_meta_cache(cache: &HashMap<String, VideoMeta>) {
    let path = meta_cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(cache) {
        let _ = std::fs::write(path, text);
    }
}

fn cover_dir() -> PathBuf {
    config::hollow_cache_dir().join("video-covers")
}

fn cover_cache_path(url: &str) -> PathBuf {
    cover_dir().join(format!("{:016x}.img", fnv1a(url.trim().as_bytes())))
}

pub fn cached_cover_bytes(url: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(cover_cache_path(url)).ok()?;
    (bytes.len() > 64).then_some(bytes)
}

pub fn cache_cover_bytes(url: &str, bytes: &[u8]) {
    if bytes.len() <= 64 {
        return;
    }
    let path = cover_cache_path(url);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, bytes);
}

/// 裁掉封面图片两侧（或上下）自带的纯黑边，返回裁剪后的图片字节；没有明显黑边时返回 None。
///
/// B 站很多封面是 16:9 画布中间放一张较窄的截图，左右自带黑条；不裁掉时卡片里会看到两条黑边。
pub fn trim_cover_black_bars(bytes: &[u8]) -> Option<Vec<u8>> {
    let format = image::guess_format(bytes).ok()?;
    let img = image::load_from_memory_with_format(bytes, format).ok()?;
    let rgb = img.to_rgb8();
    let (w, h) = (rgb.width(), rgb.height());
    if w < 64 || h < 32 {
        return None;
    }
    let dark_sum = |px: &image::Rgb<u8>| {
        u32::from(px[0]) + u32::from(px[1]) + u32::from(px[2])
    };
    let col_dark = |x: u32| -> bool {
        let step = (h / 48).max(1);
        let (mut sum, mut count) = (0u32, 0u32);
        let mut y = 0;
        while y < h {
            sum += dark_sum(rgb.get_pixel(x, y));
            count += 1;
            y += step;
        }
        count > 0 && sum <= count * 42
    };
    let row_dark = |y: u32| -> bool {
        let step = (w / 96).max(1);
        let (mut sum, mut count) = (0u32, 0u32);
        let mut x = 0;
        while x < w {
            sum += dark_sum(rgb.get_pixel(x, y));
            count += 1;
            x += step;
        }
        count > 0 && sum <= count * 42
    };
    let (mut left, mut right) = (0u32, w - 1);
    while left < w / 4 && col_dark(left) {
        left += 1;
    }
    while right > w * 3 / 4 && col_dark(right) {
        right -= 1;
    }
    let min_col_bar = (w / 100).max(2);
    let (crop_left, crop_right) = if left >= min_col_bar && (w - 1 - right) >= min_col_bar {
        (left, right + 1)
    } else {
        (0, w)
    };
    let (mut top, mut bottom) = (0u32, h - 1);
    while top < h / 4 && row_dark(top) {
        top += 1;
    }
    while bottom > h * 3 / 4 && row_dark(bottom) {
        bottom -= 1;
    }
    let min_row_bar = (h / 100).max(2);
    let (crop_top, crop_bottom) = if top >= min_row_bar && (h - 1 - bottom) >= min_row_bar {
        (top, bottom + 1)
    } else {
        (0, h)
    };
    let new_w = crop_right.saturating_sub(crop_left);
    let new_h = crop_bottom.saturating_sub(crop_top);
    if new_w == w && new_h == h {
        return None;
    }
    if new_w < w * 3 / 5 || new_h < h * 3 / 5 {
        return None;
    }
    let cropped = image::DynamicImage::ImageRgb8(rgb).crop_imm(crop_left, crop_top, new_w, new_h);
    let mut out = Vec::new();
    let ok = match format {
        image::ImageFormat::Jpeg => {
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
            encoder.encode_image(&cropped).is_ok()
        }
        _ => cropped
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .is_ok(),
    };
    (ok && out.len() > 64).then_some(out)
}

/// 读取或下载封面图字节（带磁盘缓存），并自动裁掉图片自带的黑边。
pub fn fetch_cover_bytes(url: &str) -> Result<Vec<u8>, String> {
    let url = normalize_cover_url(url);
    if url.is_empty() {
        return Err("缺少封面地址".to_string());
    }
    if let Some(bytes) = cached_cover_bytes(&url) {
        if let Some(trimmed) = trim_cover_black_bars(&bytes) {
            cache_cover_bytes(&url, &trimmed);
            return Ok(trimmed);
        }
        return Ok(bytes);
    }
    let bilibili_host = host_is(&url, "hdslb.com")
        || url.to_ascii_lowercase().contains("hdslb.com")
        || url.to_ascii_lowercase().contains("biliimg.com");
    let headers: &[(&str, &str)] = if bilibili_host {
        &[("Referer", "https://www.bilibili.com/")]
    } else {
        &[]
    };
    let (bytes, _) = net::fetch_bytes_with_headers(&url, headers, COVER_TIMEOUT)?;
    if bytes.len() <= 64 {
        return Err("封面内容无效".to_string());
    }
    if let Some(trimmed) = trim_cover_black_bars(&bytes) {
        cache_cover_bytes(&url, &trimmed);
        return Ok(trimmed);
    }
    cache_cover_bytes(&url, &bytes);
    Ok(bytes)
}

// ---------------- 投稿 ----------------

/// 一次投稿提交的内容。
#[derive(Clone, Debug, Default)]
pub struct SubmitPayload {
    pub kind: String,
    pub url: String,
    pub title: String,
    pub author: String,
    pub duration: String,
    pub platform: String,
    pub cover: String,
    /// 所属游戏大类：`hollow` / `silksong` / `both`。
    pub game: String,
    pub category: String,
    pub new_category: String,
    pub contact: String,
    pub note: String,
}

impl SubmitPayload {
    /// 投稿类型的中文说明。
    pub fn kind_label(&self) -> &'static str {
        match self.kind.as_str() {
            "category" => "申请添加分类",
            "video_category" => "视频投稿 + 申请新分类",
            _ => "视频投稿",
        }
    }

    fn display_title(&self) -> String {
        let title = self.title.trim();
        if !title.is_empty() {
            return title.to_string();
        }
        let url = self.url.trim();
        if !url.is_empty() {
            return url.to_string();
        }
        let new_category = self.new_category.trim();
        if !new_category.is_empty() {
            return new_category.to_string();
        }
        "未命名投稿".to_string()
    }

    /// GitHub Issue 标题。
    pub fn issue_title(&self) -> String {
        match self.kind.as_str() {
            "category" => format!("[分类申请] {}", self.display_title()),
            "video_category" => format!("[精彩视频投稿·新分类] {}", self.display_title()),
            _ => format!("[精彩视频投稿] {}", self.display_title()),
        }
    }

    /// GitHub Issue 正文：Markdown 表格，只列出填写过的字段。
    pub fn issue_body(&self) -> String {
        let pairs = [
            ("投稿类型", self.kind_label().to_string()),
            ("所属游戏", game_label(&self.game).to_string()),
            ("视频链接", self.url.clone()),
            ("标题", self.title.clone()),
            ("UP主", self.author.clone()),
            ("时长", self.duration.clone()),
            ("平台", self.platform.clone()),
            ("封面", self.cover.clone()),
            ("分类", self.category.clone()),
            ("申请新分类", self.new_category.clone()),
            ("联系方式", self.contact.clone()),
            ("备注", self.note.clone()),
        ];
        let mut body = String::from("### 精彩视频投稿\n\n| 字段 | 内容 |\n| --- | --- |\n");
        for (key, value) in pairs {
            let value = value
                .trim()
                .replace(['\r', '\n'], " ")
                .replace('|', "\\|");
            if value.is_empty() {
                continue;
            }
            body.push_str(&format!("| {key} | {value} |\n"));
        }
        body.push_str("\n> 由 KnightModder 软件内投稿功能自动提交。");
        body
    }
}

/// 投稿成功后在 GitHub 上创建的 Issue 信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueSubmitted {
    pub number: u64,
    pub url: String,
}

/// 把投稿 POST 到 Cloudflare Worker 中转（`issue_endpoint`），由 Worker 在服务端
/// 用环境变量里的 GitHub 令牌创建 Issue，仓库里不保存任何令牌。
pub fn submit_video_issue(endpoint: &str, payload: &SubmitPayload) -> Result<IssueSubmitted, String> {
    let endpoint = endpoint.trim();
    if endpoint.is_empty() {
        return Err("作者尚未配置投稿服务地址，暂时无法在软件内投稿。".to_string());
    }
    if !endpoint.starts_with("http://") && !endpoint.starts_with("https://") {
        return Err("投稿服务地址配置无效（需要以 https:// 开头）".to_string());
    }
    let body = serde_json::json!({
        "title": payload.issue_title(),
        "body": payload.issue_body(),
    });
    let body_text = serde_json::to_string(&body)
        .map_err(|e| format!("组装投稿内容失败：{e}"))?;
    let text = net::post_json_with_fallback(endpoint, &[], &body_text, ISSUE_TIMEOUT)
        .map_err(|e| format!("提交投稿失败：{e}"))?;
    parse_issue_response(&text)
}

/// 解析投稿 Worker 返回的 JSON：`{ok:true, number, url}` 或 `{ok:false, error}`。
fn parse_issue_response(text: &str) -> Result<IssueSubmitted, String> {
    let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    if value.get("ok").and_then(Value::as_bool) != Some(true) {
        let message = value
            .get("error")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("投稿服务返回异常");
        return Err(format!("投稿失败：{message}"));
    }
    let number = value.get("number").and_then(Value::as_u64).unwrap_or(0);
    let url = value
        .get("url")
        .or_else(|| value.get("html_url"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if number == 0 && url.is_empty() {
        return Err("投稿服务返回内容异常，未能确认投稿是否成功".to_string());
    }
    Ok(IssueSubmitted { number, url })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_board_with_defaults_and_links() {
        let board = parse(
            r#"{
                "categories": ["速通", {"name": "modboss"}, "速通", "  "],
                "videos": [
                    {"url": "https://www.bilibili.com/video/BV1GJ411x7h7", "category": "速通"},
                    {"url": "https://www.bilibili.com/video/BV1xx411c7mD", "category": "新分类", "title": "手填标题", "duration": "03:42"}
                ],
                "submit_url": "https://example.com/form"
            }"#,
        );
        assert_eq!(board.categories, vec!["速通", "modboss", "新分类"]);
        assert_eq!(board.videos.len(), 2);
        let first = &board.videos[0];
        assert_eq!(first.category, "速通");
        assert_eq!(first.platform, "bilibili");
        assert_eq!(first.id, "BV1GJ411x7h7");
        assert!(first.title.is_empty());
        assert!(first.needs_meta());
        let second = &board.videos[1];
        assert_eq!(second.title, "手填标题");
        assert_eq!(second.duration, 222);
        assert_eq!(board.submit_url, "https://example.com/form");
        assert_eq!(board.issue_endpoint, "");

        let empty = parse("not json");
        assert_eq!(empty.categories.len(), DEFAULT_CATEGORIES.len());
        assert!(empty.videos.is_empty());
        assert_eq!(empty.issue_endpoint, "");
    }

    #[test]
    fn parses_issue_endpoint_config() {
        let board = parse(
            r#"{
                "issue_endpoint": "  https://knightmodder-submit.example.workers.dev  "
            }"#,
        );
        assert_eq!(
            board.issue_endpoint,
            "https://knightmodder-submit.example.workers.dev"
        );

        let nested = parse(
            r#"{
                "issue": { "endpoint": "https://example.com/submit" }
            }"#,
        );
        assert_eq!(nested.issue_endpoint, "https://example.com/submit");
    }

    #[test]
    fn parses_duration_and_formats_cards() {
        assert_eq!(parse_duration_text("03:42"), 222);
        assert_eq!(parse_duration_text("1:02:03"), 3723);
        assert_eq!(parse_duration_text("PT1M23S"), 83);
        assert_eq!(parse_duration_value(&serde_json::json!(213)), 213);
        assert_eq!(parse_duration_value(&serde_json::json!("90")), 90);
        assert_eq!(format_duration(0), "");
        assert_eq!(format_duration(222), "03:42");
        assert_eq!(format_duration(3723), "1:02:03");
    }

    #[test]
    fn resolves_bilibili_and_other_platform_links() {
        let direct = resolve_video_ref("https://www.bilibili.com/video/BV1GJ411x7h7/?spm_id_from=333").unwrap();
        assert_eq!(direct.platform, "bilibili");
        assert_eq!(direct.id, "BV1GJ411x7h7");
        assert_eq!(direct.url, "https://www.bilibili.com/video/BV1GJ411x7h7");

        let share = resolve_video_ref("【标题】 https://www.bilibili.com/video/BV1GJ411x7h7 快来看").unwrap();
        assert_eq!(share.id, "BV1GJ411x7h7");

        let bare = resolve_video_ref("BV1GJ411x7h7").unwrap();
        assert_eq!(bare.url, "https://www.bilibili.com/video/BV1GJ411x7h7");

        let yt = resolve_video_ref("https://youtu.be/dQw4w9WgXcQ").unwrap();
        assert_eq!(yt.platform, "youtube");
        assert_eq!(yt.id, "dQw4w9WgXcQ");

        assert!(resolve_video_ref("不是链接").is_err());
        assert!(resolve_video_ref("").is_err());
    }

    #[test]
    fn parses_bilibili_view_and_web_meta() {
        let view = serde_json::json!({
            "code": 0,
            "data": {
                "title": "测试视频",
                "pic": "http://i0.hdslb.com/bfs/archive/a.jpg",
                "duration": 213,
                "owner": {"name": "测试UP"}
            }
        });
        let meta = parse_bilibili_view(&view).unwrap();
        assert_eq!(meta.title, "测试视频");
        assert_eq!(meta.author, "测试UP");
        assert_eq!(meta.duration, 213);
        assert_eq!(meta.cover, "https://i0.hdslb.com/bfs/archive/a.jpg");
        assert_eq!(meta.platform, "bilibili");

        let html = r#"<html><head>
            <meta property="og:title" content="网页标题 &amp; 测试">
            <meta name="author" content="作者甲">
            <meta property="og:image" content="https://example.com/cover.jpg">
            <meta itemprop="duration" content="PT2M5S">
            <title>备用标题</title></head></html>"#;
        let web = parse_web_meta(html);
        assert_eq!(web.title, "网页标题 & 测试");
        assert_eq!(web.author, "作者甲");
        assert_eq!(web.duration, 125);
        assert_eq!(web.cover, "https://example.com/cover.jpg");
    }

    #[test]
    fn apply_meta_keeps_cloud_overrides() {
        let mut video = Video {
            id: "x".into(),
            url: "https://www.bilibili.com/video/BV1GJ411x7h7".into(),
            category: "速通".into(),
            title: "云端标题".into(),
            ..Default::default()
        };
        let meta = VideoMeta {
            platform: "bilibili".into(),
            title: "接口标题".into(),
            author: "UP".into(),
            duration: 233,
            cover: "http://i1.hdslb.com/a.jpg".into(),
        };
        video.apply_meta(&meta);
        assert_eq!(video.title, "云端标题");
        assert_eq!(video.author, "UP");
        assert_eq!(video.duration, 233);
        assert_eq!(video.cover, "https://i1.hdslb.com/a.jpg");
        assert!(!video.needs_meta());
    }

    #[test]
    #[ignore]
    fn network_fetches_bilibili_meta() {
        let meta = fetch_meta("https://www.bilibili.com/video/BV1GJ411x7h7").unwrap();
        assert_eq!(meta.platform, "bilibili");
        assert!(!meta.title.is_empty());
        assert!(!meta.author.is_empty());
        assert!(meta.duration > 0);
        assert!(meta.cover.starts_with("https://"));
        let bytes = fetch_cover_bytes(&meta.cover).unwrap();
        assert!(bytes.len() > 128);
    }

    #[test]
    fn submit_payload_builds_issue_title_and_body() {
        let payload = SubmitPayload {
            kind: "video_category".into(),
            url: "https://www.bilibili.com/video/BV1GJ411x7h7".into(),
            title: "标题".into(),
            category: "速通".into(),
            game: GAME_SILKSONG.into(),
            new_category: "modboss".into(),
            contact: "QQ 123".into(),
            ..Default::default()
        };
        assert_eq!(payload.issue_title(), "[精彩视频投稿·新分类] 标题");
        let body = payload.issue_body();
        assert!(body.contains("| 投稿类型 | 视频投稿 + 申请新分类 |"));
        assert!(body.contains("| 所属游戏 | 丝之歌 |"));
        assert!(body.contains("| 分类 | 速通 |"));
        assert!(body.contains("| 申请新分类 | modboss |"));
        assert!(body.contains("| 联系方式 | QQ 123 |"));
        assert!(!body.contains("| 备注 |"));

        let category_only = SubmitPayload {
            kind: "category".into(),
            new_category: "modboss".into(),
            ..Default::default()
        };
        assert_eq!(category_only.issue_title(), "[分类申请] modboss");
        let plain = SubmitPayload {
            kind: "video".into(),
            url: "https://www.bilibili.com/video/BV1GJ411x7h7".into(),
            ..Default::default()
        };
        assert_eq!(
            plain.issue_title(),
            "[精彩视频投稿] https://www.bilibili.com/video/BV1GJ411x7h7"
        );

        let err = submit_video_issue("  ", &plain).unwrap_err();
        assert!(err.contains("未配置"));
        let err = submit_video_issue("not-a-url", &plain).unwrap_err();
        assert!(err.contains("配置无效"));

        let ok = parse_issue_response(
            r#"{"ok":true,"number":12,"url":"https://github.com/mioshk/KnightModder-v2/issues/12"}"#,
        )
        .unwrap();
        assert_eq!(ok.number, 12);
        assert_eq!(ok.url, "https://github.com/mioshk/KnightModder-v2/issues/12");

        let failed = parse_issue_response(r#"{"ok":false,"error":"Worker 未配置 GITHUB_TOKEN"}"#)
            .unwrap_err();
        assert_eq!(failed, "投稿失败：Worker 未配置 GITHUB_TOKEN");

        let malformed = parse_issue_response("oops").unwrap_err();
        assert!(malformed.contains("异常"));
    }

    #[test]
    fn parses_and_matches_video_game() {
        assert_eq!(normalize_game("空洞骑士"), GAME_HOLLOW);
        assert_eq!(normalize_game("丝之歌"), GAME_SILKSONG);
        assert_eq!(normalize_game("两者通用"), GAME_BOTH);
        assert_eq!(normalize_game("不存在的游戏"), "");
        assert_eq!(game_label(GAME_SILKSONG), "丝之歌");
        assert!(game_matches("", GAME_HOLLOW));
        assert!(game_matches(GAME_BOTH, GAME_SILKSONG));
        assert!(game_matches(GAME_HOLLOW, GAME_HOLLOW));
        assert!(!game_matches(GAME_HOLLOW, GAME_SILKSONG));
        assert!(game_matches(GAME_SILKSONG, ""));
        let board = parse(
            r#"{"videos": [
                {"url": "https://www.bilibili.com/video/BV1GJ411x7h7", "category": "速通", "game": "丝之歌"},
                {"url": "https://www.bilibili.com/video/BV1xx411c7mD", "category": "速通", "game": "both"}
            ]}"#,
        );
        assert_eq!(board.videos[0].game, GAME_SILKSONG);
        assert_eq!(board.videos[1].game, GAME_BOTH);
    }

    #[test]
    fn trims_baked_in_black_bars_from_cover() {
        use image::{Rgb, RgbImage};
        let mut img = RgbImage::from_pixel(200, 100, Rgb([180, 120, 60]));
        for x in 0..30 {
            for y in 0..100 {
                img.put_pixel(x, y, Rgb([0, 0, 0]));
                img.put_pixel(199 - x, y, Rgb([0, 0, 0]));
            }
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png),
                image::ImageFormat::Png,
            )
            .unwrap();
        let trimmed = trim_cover_black_bars(&png).expect("应裁掉左右黑边");
        let decoded = image::load_from_memory(&trimmed).unwrap().to_rgb8();
        assert_eq!(decoded.width(), 140);
        assert_eq!(decoded.height(), 100);

        let clean = RgbImage::from_pixel(160, 90, Rgb([120, 130, 140]));
        let mut clean_png = Vec::new();
        image::DynamicImage::ImageRgb8(clean)
            .write_to(
                &mut std::io::Cursor::new(&mut clean_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert!(trim_cover_black_bars(&clean_png).is_none());
    }
}
