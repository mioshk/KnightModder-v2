//! 通知中心数据：从 v2 仓库根目录拉取 `notices.json` 并缓存。
//!
//! 文件格式兼容两种写法：
//! - 数组：`[{ "id": "...", "title": "...", "body": "Markdown", "date": "12-18", "pinned": true }]`
//! - 对象：`{ "notices": [ ... ] }`
//!
//! 字段除 `title` 外都可缺省；数据缺失或网络失败时静默回退到本地缓存。

use std::path::PathBuf;

use serde_json::Value;

use crate::backend::{config, net};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: String,
    pub title: String,
    /// Markdown 正文。
    pub body: String,
    pub date: String,
    pub pinned: bool,
}

pub fn cache_path() -> PathBuf {
    config::hollow_cache_dir().join("notices.cache.json")
}

/// 解析通知 JSON；结构不对时返回空列表，不报错。
pub fn parse(text: &str) -> Vec<Notice> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let items = value
        .as_array()
        .or_else(|| value.get("notices").and_then(Value::as_array));
    let Some(items) = items else {
        return Vec::new();
    };
    let mut notices: Vec<Notice> = items
        .iter()
        .filter_map(|item| {
            let title = string_field(item, "title");
            if title.is_empty() {
                return None;
            }
            let date = string_field(item, "date");
            let mut id = string_field(item, "id");
            if id.is_empty() {
                id = if date.is_empty() {
                    title.clone()
                } else {
                    format!("{date}-{title}")
                };
            }
            let body = if item.get("body").is_some() {
                string_field(item, "body")
            } else {
                string_field(item, "content")
            };
            Some(Notice {
                id,
                title,
                body,
                date,
                pinned: item
                    .get("pinned")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect();
    // 置顶优先，其余保持文件里的原有顺序（稳定排序）。
    notices.sort_by_key(|notice| !notice.pinned);
    notices
}

fn string_field(item: &Value, key: &str) -> String {
    item.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 读本地缓存；没有缓存或解析失败时返回空列表。
pub fn load_cached() -> Vec<Notice> {
    let Ok(text) = std::fs::read_to_string(cache_path()) else {
        return Vec::new();
    };
    parse(&text)
}

/// 从仓库根目录拉取 `notices.json` 并写入本地缓存。
pub fn fetch_and_cache() -> Result<Vec<Notice>, String> {
    let (text, _) = net::fetch_notices_repo()?;
    let notices = parse(&text);
    if notices.is_empty() {
        return Err("notices.json 里没有可用公告".to_string());
    }
    let path = cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let part = path.with_extension("json.part");
    if std::fs::write(&part, &text).is_ok() {
        let _ = std::fs::rename(&part, &path);
    }
    Ok(notices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arrays_objects_and_pins() {
        let list = parse(
            r#"[
                {"id":"a","title":"普通","body":"**正文**","date":"12-17"},
                {"title":"置顶","content":"内容","pinned":true}
            ]"#,
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].title, "置顶");
        assert_eq!(list[0].id, "置顶");
        assert_eq!(list[0].body, "内容");
        assert!(list[0].pinned);
        assert_eq!(list[1].id, "a");
        assert_eq!(list[1].date, "12-17");

        let wrapped = parse(r#"{"notices":[{"title":"只有标题"}]}"#);
        assert_eq!(wrapped.len(), 1);
        assert!(wrapped[0].body.is_empty());
        assert!(parse("not json").is_empty());
        assert!(parse("[]").is_empty());
    }
}
