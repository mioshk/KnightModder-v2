//! 翻译结果本地缓存：列表短文本与 README/详情长文本都落到丝之歌缓存目录，
//! 下次打开或重启软件后无需重新联网翻译。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backend::config;

/// 一条缓存译文及其对应的原文，原文变化后自动失效。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CachedText {
    pub src: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ListEntry {
    #[serde(default)]
    pub name: Option<CachedText>,
    #[serde(default)]
    pub description: Option<CachedText>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ListCache {
    #[serde(default)]
    pub entries: HashMap<String, ListEntry>,
}

/// 列表里一条译文属于 Mod 名还是简介。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListField {
    Name,
    Description,
}

fn list_cache_path() -> PathBuf {
    config::silksong_cache_dir().join("translations-list.json")
}

fn markdown_cache_path() -> PathBuf {
    config::silksong_cache_dir().join("translations-detail.json")
}

fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_json<T: Serialize>(path: &Path, value: &T) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let _ = std::fs::write(path, text);
    }
}

/// 从磁盘读取列表译文缓存（加载丝之歌列表时用来恢复上次结果）。
pub fn load_list_cache() -> ListCache {
    read_json(&list_cache_path())
}

static LIST_CACHE: OnceLock<Mutex<ListCache>> = OnceLock::new();
static LIST_SAVED_AT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
const LIST_SAVE_INTERVAL: Duration = Duration::from_millis(800);
const MAX_DETAIL_ENTRIES: usize = 300;

fn list_state() -> &'static Mutex<ListCache> {
    LIST_CACHE.get_or_init(|| Mutex::new(load_list_cache()))
}

fn mark_list_saved() {
    if let Ok(mut at) = LIST_SAVED_AT.get_or_init(|| Mutex::new(None)).lock() {
        *at = Some(Instant::now());
    }
}

fn save_list_cache_locked(cache: &ListCache) {
    write_json(&list_cache_path(), cache);
    mark_list_saved();
}

/// 把一批列表翻译结果合并进内存缓存。高频分批返回时最多每 800ms 落盘一次，
/// 全部批次完成后再用 [`flush_list_cache`] 立即写盘。
pub fn merge_list_translations(updates: &[(String, ListField, String, String)]) {
    if updates.is_empty() {
        return;
    }
    let Ok(mut cache) = list_state().lock() else {
        return;
    };
    for (key, field, source, text) in updates {
        let entry = cache.entries.entry(key.clone()).or_default();
        let slot = match field {
            ListField::Name => &mut entry.name,
            ListField::Description => &mut entry.description,
        };
        *slot = Some(CachedText {
            src: source.clone(),
            text: text.clone(),
        });
    }
    let due = LIST_SAVED_AT
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map_or(true, |at| {
            at.map_or(true, |saved| saved.elapsed() >= LIST_SAVE_INTERVAL)
        });
    if due {
        save_list_cache_locked(&cache);
    }
}

/// 立即把当前内存里的列表译文缓存写入磁盘。
pub fn flush_list_cache() {
    let Ok(cache) = list_state().lock() else {
        return;
    };
    save_list_cache_locked(&cache);
}

fn markdown_key(source: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

static DETAIL_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn detail_cache() -> &'static Mutex<HashMap<String, String>> {
    DETAIL_CACHE.get_or_init(|| Mutex::new(read_json(&markdown_cache_path())))
}

/// 按原文哈希查询已缓存的 README/详情译文。
pub fn cached_markdown(source: &str) -> Option<String> {
    let key = markdown_key(source);
    detail_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(&key).cloned())
}

/// 写入一条 README/详情译文并按原文哈希索引，原文不变时下次直接命中。
pub fn store_markdown(source: &str, translated: &str) {
    let key = markdown_key(source);
    let Ok(mut cache) = detail_cache().lock() else {
        return;
    };
    if cache.len() >= MAX_DETAIL_ENTRIES && !cache.contains_key(&key) {
        if let Some(oldest) = cache.keys().next().cloned() {
            cache.remove(&oldest);
        }
    }
    cache.insert(key, translated.to_string());
    write_json(&markdown_cache_path(), &*cache);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "km-translate-cache-{tag}-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[test]
    fn list_cache_roundtrip_keeps_source_and_translation() {
        let path = temp_file("list");
        let mut cache = ListCache::default();
        cache.entries.insert(
            "ns-Mod".into(),
            ListEntry {
                name: Some(CachedText {
                    src: "Mod".into(),
                    text: "模组".into(),
                }),
                description: Some(CachedText {
                    src: "Adds stuff".into(),
                    text: "增加内容".into(),
                }),
            },
        );
        write_json(&path, &cache);
        let loaded: ListCache = read_json(&path);
        let entry = loaded.entries.get("ns-Mod").expect("应读回列表缓存");
        assert_eq!(entry.name.as_ref().map(|c| c.src.as_str()), Some("Mod"));
        assert_eq!(entry.name.as_ref().map(|c| c.text.as_str()), Some("模组"));
        assert_eq!(
            entry.description.as_ref().map(|c| c.text.as_str()),
            Some("增加内容")
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn markdown_key_changes_with_source_text() {
        assert_eq!(markdown_key("hello"), markdown_key("hello"));
        assert_ne!(markdown_key("hello"), markdown_key("hello "));
    }

    #[test]
    fn markdown_cache_roundtrip_by_source_hash() {
        let path = temp_file("detail");
        let source = "Original README";
        let mut map = HashMap::new();
        map.insert(markdown_key(source), "原始说明".to_string());
        write_json(&path, &map);
        let loaded: HashMap<String, String> = read_json(&path);
        assert_eq!(
            loaded.get(&markdown_key(source)).map(String::as_str),
            Some("原始说明")
        );
        assert_eq!(loaded.get(&markdown_key("changed")), None);
        let _ = std::fs::remove_file(&path);
    }
}
