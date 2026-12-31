//! 云端引用清单。
//!
//! 所有可变外部地址集中放在仓库根目录的 `refs.json`：
//! API release 源、在线模组目录、教程/关于文档、更新检查文件。
//! 程序启动时后台刷新并写入本地缓存；断网或刷新失败时用缓存，缓存也没有时用内置默认值。

use std::path::PathBuf;

use serde::Deserialize;

use crate::backend::{config, net};

const DEFAULT_REPO: &str = "https://github.com/mioshk/KnightModder";
/// 使用教程和关于文档都跟随 Rust 重写版仓库，不再读旧项目。
const DEFAULT_DOCS_REPO: &str = "https://github.com/mioshk/KnightModder-v2";
const DEFAULT_USAGE_DOC_PATH: &str = "docs/usage-hollow-knight-modding-api.md";
const DEFAULT_USAGE_SILK_DOC_PATH: &str = "docs/usage-hollow-knight-silksong.md";
const DEFAULT_ABOUT_DOC_PATH: &str = "README.md";
/// 检查更新只跟随 Rust 重写版仓库，不再读旧 Python 项目的 version.json。
const DEFAULT_UPDATE_REPO: &str = "https://github.com/mioshk/KnightModder-v2";
/// `version.json` 的完整地址直接写进 refs，避免再拼 repo + path。
const DEFAULT_VERSION_URL: &str =
    "https://raw.githubusercontent.com/mioshk/KnightModder-v2/main/version.json";
/// 插件中心目录跟随 v2 仓库根目录，所有用户读同一份云端清单。
const DEFAULT_PLUGIN_REPO: &str = "https://github.com/mioshk/KnightModder-v2";
const DEFAULT_PLUGIN_PATH: &str = "plugins.json";
/// `refs.json` 自身的引导源，固定指向 v2 源码仓库。
pub(crate) const DEFAULT_BOOTSTRAP_REPO: &str =
    "https://github.com/mioshk/KnightModder-v2";
const DEFAULT_ONLINE_REPO: &str = "https://github.com/hk-modding/modlinks";
const DEFAULT_TRANSLATIONS_REPO: &str =
    "https://github.com/mioshk/ModLinks-CN-Translations";
const DEFAULT_API_RELEASES: &str =
    "https://api.github.com/repos/hk-modding/api/releases/latest";
const DEFAULT_API_DOWNLOAD_BASE: &str =
    "https://github.com/hk-modding/api/releases/latest/download";
const DEFAULT_API_RELEASE_PAGE: &str = "https://github.com/hk-modding/api/releases";
/// 顶栏「联系我」弹窗的默认内容（云端 refs.json 的 contact 字段优先，可在线修改）。
const DEFAULT_CONTACT_URL: &str =
    "https://github.com/mioshk/KnightModder-v2/blob/main/contact.md";
const DEFAULT_CONTACT_BUTTON: &str = "打开联系页面";

#[derive(Clone, Debug, Deserialize)]
pub struct ApiRefs {
    #[serde(default = "default_api_releases")]
    pub releases_api: String,
    #[serde(default = "default_api_download_base")]
    pub download_base: String,
    #[serde(default = "default_api_release_page")]
    pub release_page: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TranslationsRef {
    #[serde(default = "default_translations_repo")]
    pub repo: String,
    #[serde(default = "default_translations_path")]
    pub path: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OnlineRefs {
    #[serde(default = "default_online_repo")]
    pub repo: String,
    #[serde(default = "default_modlinks_path")]
    pub modlinks_path: String,
    /// 在线模组页原地址，供外部引用；程序内部用 repo + path 拉取数据。
    #[allow(dead_code)]
    #[serde(default = "default_online_page")]
    pub page_url: String,
    /// 中文翻译表；旧版缓存没有这个字段时用默认值兜底。
    #[serde(default)]
    pub translations: TranslationsRef,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DocRef {
    #[serde(default = "default_repo")]
    pub repo: String,
    pub path: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DocsRefs {
    #[serde(default = "default_usage_doc")]
    pub usage: DocRef,
    #[serde(default = "default_usage_silk_doc")]
    pub usage_silksong: DocRef,
    #[serde(default = "default_about_doc")]
    pub about: DocRef,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UpdateRefs {
    /// 更新检查读 Rust 重写版仓库，不跟随 online_mods 换源。
    #[serde(default = "default_update_repo")]
    pub repo: String,
    /// 旧格式回退用；优先用下面的 version_url。
    #[serde(default = "default_version_path")]
    pub version_path: String,
    /// version.json 的完整 URL，随 refs 一起走国内代理。
    #[serde(default = "default_version_url")]
    pub version_url: String,
}

/// 插件中心清单：仓库 + 文件名，走和更新检查同一套国内代理。
#[derive(Clone, Debug, Deserialize)]
pub struct PluginRefs {
    #[serde(default = "default_plugin_repo")]
    pub repo: String,
    #[serde(default = "default_plugin_path")]
    pub path: String,
}

/// 顶栏「分享」按钮复制到剪贴板的文案。
/// 放在云端 refs.json 里，改分享语不需要重新发版；缺失时用内置默认值。
#[derive(Clone, Debug, Deserialize)]
pub struct ShareRefs {
    #[serde(default = "default_share_text")]
    pub text: String,
}

/// 顶栏「联系我」弹窗内容与链接。
/// 放在云端 refs.json 的 contact 字段里，改文案或换链接不需要重新发版；缺失时用内置默认值。
#[derive(Clone, Debug, Deserialize)]
pub struct ContactRefs {
    #[serde(default = "default_contact_text")]
    pub text: String,
    #[serde(default = "default_contact_url")]
    pub url: String,
    #[serde(default = "default_contact_button")]
    pub button: String,
}

/// 云端引用清单。`schema` 不同或字段缺失时按默认值兜底。
#[derive(Clone, Debug, Deserialize)]
pub struct Refs {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub api: ApiRefs,
    #[serde(default)]
    pub online_mods: OnlineRefs,
    #[serde(default)]
    pub docs: DocsRefs,
    #[serde(default)]
    pub update: UpdateRefs,
    #[serde(default)]
    pub plugins: PluginRefs,
    #[serde(default)]
    pub share: ShareRefs,
    #[serde(default)]
    pub contact: ContactRefs,
}

fn default_schema() -> u32 {
    3
}
fn default_repo() -> String {
    DEFAULT_REPO.to_string()
}
fn default_online_repo() -> String {
    DEFAULT_ONLINE_REPO.to_string()
}
fn default_modlinks_path() -> String {
    "ModLinks.xml".to_string()
}
fn default_online_page() -> String {
    format!("{DEFAULT_ONLINE_REPO}/blob/main/ModLinks.xml")
}
fn default_translations_repo() -> String {
    DEFAULT_TRANSLATIONS_REPO.to_string()
}
fn default_translations_path() -> String {
    "translations.json".to_string()
}
fn default_api_releases() -> String {
    DEFAULT_API_RELEASES.to_string()
}
fn default_api_download_base() -> String {
    DEFAULT_API_DOWNLOAD_BASE.to_string()
}
fn default_api_release_page() -> String {
    DEFAULT_API_RELEASE_PAGE.to_string()
}
fn default_version_path() -> String {
    "version.json".to_string()
}
fn default_update_repo() -> String {
    DEFAULT_UPDATE_REPO.to_string()
}
fn default_version_url() -> String {
    DEFAULT_VERSION_URL.to_string()
}
fn default_plugin_repo() -> String {
    DEFAULT_PLUGIN_REPO.to_string()
}
fn default_plugin_path() -> String {
    DEFAULT_PLUGIN_PATH.to_string()
}
fn default_share_text() -> String {
    "我正在用 KnightModder 管理《空洞骑士》/《丝之歌》Mod，装 Mod、换皮肤都很方便。使用教程：https://www.yuque.com/u56387201/gpl4og/xtet0rs0rpg41tru".to_string()
}
fn default_contact_text() -> String {
    "遇到问题欢迎点击下面的按钮联系我".to_string()
}
fn default_contact_url() -> String {
    DEFAULT_CONTACT_URL.to_string()
}
fn default_contact_button() -> String {
    DEFAULT_CONTACT_BUTTON.to_string()
}
fn default_usage_doc() -> DocRef {
    DocRef {
        repo: DEFAULT_DOCS_REPO.to_string(),
        path: DEFAULT_USAGE_DOC_PATH.to_string(),
    }
}
fn default_usage_silk_doc() -> DocRef {
    DocRef {
        repo: DEFAULT_DOCS_REPO.to_string(),
        path: DEFAULT_USAGE_SILK_DOC_PATH.to_string(),
    }
}
fn default_about_doc() -> DocRef {
    DocRef {
        repo: DEFAULT_DOCS_REPO.to_string(),
        path: DEFAULT_ABOUT_DOC_PATH.to_string(),
    }
}

impl Default for ApiRefs {
    fn default() -> Self {
        Self {
            releases_api: default_api_releases(),
            download_base: default_api_download_base(),
            release_page: default_api_release_page(),
        }
    }
}

impl Default for TranslationsRef {
    fn default() -> Self {
        Self {
            repo: default_translations_repo(),
            path: default_translations_path(),
        }
    }
}

impl Default for OnlineRefs {
    fn default() -> Self {
        Self {
            repo: default_online_repo(),
            modlinks_path: default_modlinks_path(),
            page_url: default_online_page(),
            translations: TranslationsRef::default(),
        }
    }
}

impl Default for DocsRefs {
    fn default() -> Self {
        Self {
            usage: default_usage_doc(),
            usage_silksong: default_usage_silk_doc(),
            about: default_about_doc(),
        }
    }
}

impl Default for UpdateRefs {
    fn default() -> Self {
        Self {
            repo: default_update_repo(),
            version_path: default_version_path(),
            version_url: default_version_url(),
        }
    }
}

impl Default for PluginRefs {
    fn default() -> Self {
        Self {
            repo: default_plugin_repo(),
            path: default_plugin_path(),
        }
    }
}

impl Default for ShareRefs {
    fn default() -> Self {
        Self { text: default_share_text() }
    }
}

impl Default for ContactRefs {
    fn default() -> Self {
        Self {
            text: default_contact_text(),
            url: default_contact_url(),
            button: default_contact_button(),
        }
    }
}

impl Default for Refs {
    fn default() -> Self {
        Self {
            schema: default_schema(),
            api: ApiRefs::default(),
            online_mods: OnlineRefs::default(),
            docs: DocsRefs::default(),
            update: UpdateRefs::default(),
            plugins: PluginRefs::default(),
            share: ShareRefs::default(),
            contact: ContactRefs::default(),
        }
    }
}

/// 读当前引用清单（缓存或默认值）。
pub fn load() -> Refs {
    Refs::load()
}

/// 刷新云端引用清单并写入缓存。
pub fn refresh() -> Result<Refs, String> {
    Refs::refresh()
}

impl Refs {
    /// 本地缓存路径：`refs.json` 放在下载目录，用户换程序位置也不会丢。
    pub fn cache_path() -> PathBuf {
        config::hollow_cache_dir().join("refs.cache.json")
    }

    /// 读缓存；不存在、解析失败或 schema 不认识时用默认值。
    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(Self::cache_path()) else {
            return Self::default();
        };
        serde_json::from_str::<Self>(&text)
            .ok()
            .filter(|refs| refs.is_valid())
            .unwrap_or_default()
    }

    /// 从固定 bootstrap 源拉取云端清单并写缓存。
    pub fn refresh() -> Result<Self, String> {
        let (text, _) = net::fetch_bootstrap_repo("refs.json")?;
        let refs: Self = serde_json::from_str(&text)
            .map_err(|e| format!("refs.json 解析失败：{e}"))?;
        if !refs.is_valid() {
            return Err("refs.json 结构不完整或 schema 不受支持".to_string());
        }
        let path = Self::cache_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let part = path.with_extension("json.part");
        std::fs::write(&part, &text)
            .map_err(|e| format!("写入 refs 缓存失败：{e}"))?;
        std::fs::rename(&part, &path)
            .map_err(|e| format!("保存 refs 缓存失败：{e}"))?;
        Ok(refs)
    }

    fn is_valid(&self) -> bool {
        self.schema == 3
            && !self.api.releases_api.trim().is_empty()
            && !self.api.download_base.trim().is_empty()
            && !self.online_mods.repo.trim().is_empty()
            && !self.online_mods.modlinks_path.trim().is_empty()
            && !self.online_mods.translations.repo.trim().is_empty()
            && !self.online_mods.translations.path.trim().is_empty()
            && !self.docs.usage.repo.trim().is_empty()
            && !self.docs.usage.path.trim().is_empty()
            && !self.docs.usage_silksong.repo.trim().is_empty()
            && !self.docs.usage_silksong.path.trim().is_empty()
            && !self.docs.about.repo.trim().is_empty()
            && !self.docs.about.path.trim().is_empty()
            && !self.update.repo.trim().is_empty()
            && !self.update.version_path.trim().is_empty()
            && !self.plugins.repo.trim().is_empty()
            && !self.plugins.path.trim().is_empty()
    }

    /// 在线目录仓库的 owner/repo，用于拼 ghproxy / raw / jsDelivr 多源。
    pub fn owner_repo(&self) -> (String, String) {
        parse_owner_repo(&self.online_mods.repo).unwrap_or_else(|| {
            parse_owner_repo(DEFAULT_ONLINE_REPO)
                .unwrap_or_else(|| ("hk-modding".into(), "modlinks".into()))
        })
    }

    /// 中文翻译仓库的 owner/repo。
    pub fn translations_owner_repo(&self) -> (String, String) {
        parse_owner_repo(&self.online_mods.translations.repo).unwrap_or_else(|| {
            parse_owner_repo(DEFAULT_TRANSLATIONS_REPO).unwrap_or_else(|| {
                ("mioshk".into(), "ModLinks-CN-Translations".into())
            })
        })
    }

    /// 更新检查仓库的 owner/repo，和在线 Mod 目录分开。
    pub fn update_owner_repo(&self) -> (String, String) {
        parse_owner_repo(&self.update.repo).unwrap_or_else(|| {
            parse_owner_repo(DEFAULT_UPDATE_REPO)
                .unwrap_or_else(|| ("mioshk".into(), "KnightModder-v2".into()))
        })
    }

    pub fn doc(&self, key: &str) -> DocRef {
        match key {
            "usage" => self.docs.usage.clone(),
            "usage_silksong" => self.docs.usage_silksong.clone(),
            _ => self.docs.about.clone(),
        }
    }

    pub fn modlinks_path(&self) -> String {
        let path = self.online_mods.modlinks_path.trim();
        if path.is_empty() {
            default_modlinks_path()
        } else {
            path.to_string()
        }
    }

    pub fn translations_path(&self) -> String {
        let path = self.online_mods.translations.path.trim();
        if path.is_empty() {
            default_translations_path()
        } else {
            path.to_string()
        }
    }

    /// 分享文案：云端 refs.json 的 share.text 优先；留空或缺失时用内置默认文案。
    pub fn share_text(&self) -> String {
        let text = self.share.text.trim();
        if text.is_empty() {
            default_share_text()
        } else {
            text.to_string()
        }
    }

    /// 联系我弹窗正文：云端 refs.json 的 contact.text 优先；留空或缺失时用内置默认文案。
    pub fn contact_text(&self) -> String {
        let text = self.contact.text.trim();
        if text.is_empty() {
            default_contact_text()
        } else {
            text.to_string()
        }
    }

    /// 联系我弹窗打开的链接：云端 refs.json 的 contact.url 优先；留空或缺失时用内置默认链接。
    pub fn contact_url(&self) -> String {
        let url = self.contact.url.trim();
        if url.is_empty() {
            default_contact_url()
        } else {
            url.to_string()
        }
    }

    /// 联系我弹窗确认按钮文案：云端 refs.json 的 contact.button 优先；留空或缺失时用内置默认文案。
    pub fn contact_button(&self) -> String {
        let label = self.contact.button.trim();
        if label.is_empty() {
            default_contact_button()
        } else {
            label.to_string()
        }
    }
}

pub(crate) fn parse_owner_repo(repo: &str) -> Option<(String, String)> {
    let trimmed = repo.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .or_else(|| trimmed.strip_prefix("github.com/"))
        .unwrap_or(trimmed);
    let mut parts = rest.split('/');
    let owner = parts.next()?.trim().to_string();
    let repo = parts
        .next()?
        .trim()
        .trim_end_matches(".git")
        .to_string();
    if owner.is_empty() || repo.is_empty() {
        None
    } else {
        Some((owner, repo))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_refs_are_valid() {
        let refs = Refs::default();
        assert!(refs.is_valid());
        assert_eq!(refs.schema, 3);
        assert_eq!(refs.owner_repo(), ("hk-modding".to_string(), "modlinks".to_string()));
        assert_eq!(refs.modlinks_path(), "ModLinks.xml");
        assert_eq!(refs.translations_path(), "translations.json");
        assert_eq!(
            refs.update_owner_repo(),
            ("mioshk".to_string(), "KnightModder-v2".to_string())
        );
        assert_eq!(refs.update.version_url, DEFAULT_VERSION_URL);
        assert_eq!(refs.doc("usage").repo, DEFAULT_DOCS_REPO);
        assert_eq!(refs.doc("usage").path, DEFAULT_USAGE_DOC_PATH);
        assert_eq!(refs.doc("usage_silksong").repo, DEFAULT_DOCS_REPO);
        assert_eq!(refs.doc("usage_silksong").path, DEFAULT_USAGE_SILK_DOC_PATH);
        assert_eq!(refs.doc("about").repo, DEFAULT_DOCS_REPO);
        assert_eq!(refs.doc("about").path, DEFAULT_ABOUT_DOC_PATH);
    }

    #[test]
    fn parses_cloud_refs() {
        let body = r#"{
            "schema": 3,
            "api": {
                "releases_api": "https://api.example.com/latest",
                "download_base": "https://example.com/download"
            },
            "online_mods": {
                "repo": "https://github.com/acme/Mods",
                "modlinks_path": "Links.xml"
            },
            "docs": {
                "usage": { "repo": "https://github.com/acme/Docs", "path": "Guide.md" },
                "usage_silksong": { "repo": "https://github.com/acme/Docs", "path": "SilkGuide.md" },
                "about": { "repo": "https://github.com/acme/Docs", "path": "Info.md" }
            },
            "update": {
                "version_path": "ver.json",
                "version_url": "https://example.com/ver.json"
            }
        }"#;
        let refs: Refs = serde_json::from_str(body).unwrap();
        assert!(refs.is_valid());
        assert_eq!(refs.owner_repo(), ("acme".to_string(), "Mods".to_string()));
        assert_eq!(refs.doc("usage").path, "Guide.md");
        assert_eq!(refs.doc("usage_silksong").path, "SilkGuide.md");
        assert_eq!(refs.modlinks_path(), "Links.xml");
        assert_eq!(refs.update.version_path, "ver.json");
        assert_eq!(refs.update.version_url, "https://example.com/ver.json");
        assert_eq!(
            refs.update_owner_repo(),
            ("mioshk".to_string(), "KnightModder-v2".to_string())
        );
        assert_eq!(refs.api.release_page, default_api_release_page());
        assert_eq!(refs.translations_path(), "translations.json");
        assert_eq!(
            refs.translations_owner_repo(),
            ("mioshk".to_string(), "ModLinks-CN-Translations".to_string())
        );
    }

    #[test]
    fn bad_schema_is_rejected() {
        let body = r#"{"schema": 99}"#;
        let refs: Refs = serde_json::from_str(body).unwrap();
        assert!(!refs.is_valid());
    }

    #[test]
    fn share_text_comes_from_cloud_refs_with_old_cache_fallback() {
        let refs = Refs::default();
        assert!(refs.share_text().contains("https://www.yuque.com/u56387201/gpl4og/xtet0rs0rpg41tru"));

        // 旧缓存没有 share 字段时仍有效，并用默认文案。
        let legacy = r#"{"schema": 3}"#;
        let parsed: Refs = serde_json::from_str(legacy).unwrap();
        assert!(parsed.is_valid());
        assert_eq!(parsed.share_text(), refs.share_text());

        let custom = r#"{"schema": 3, "share": {"text": "  自定义分享语  "}}"#;
        let parsed: Refs = serde_json::from_str(custom).unwrap();
        assert!(parsed.is_valid());
        assert_eq!(parsed.share_text(), "自定义分享语");
    }

    #[test]
    fn contact_content_comes_from_cloud_refs_with_fallback() {
        let refs = Refs::default();
        assert_eq!(
            refs.contact_url(),
            "https://github.com/mioshk/KnightModder-v2/blob/main/contact.md"
        );
        assert_eq!(refs.contact_text(), "遇到问题欢迎点击下面的按钮联系我");
        assert_eq!(refs.contact_button(), "打开联系页面");

        // 旧缓存没有 contact 字段时仍有效，并用内置默认内容。
        let legacy: Refs = serde_json::from_str(r#"{"schema": 3}"#).unwrap();
        assert!(legacy.is_valid());
        assert_eq!(legacy.contact_url(), refs.contact_url());
        assert_eq!(legacy.contact_text(), refs.contact_text());
        assert_eq!(legacy.contact_button(), refs.contact_button());

        // 云端 contact 字段可在线覆盖文案、链接和按钮文字。
        let custom: Refs = serde_json::from_str(
            r#"{"schema": 3, "contact": {"text": "  新联系文案  ", "url": "https://example.com/contact", "button": "去看看"}}"#,
        )
        .unwrap();
        assert!(custom.is_valid());
        assert_eq!(custom.contact_text(), "新联系文案");
        assert_eq!(custom.contact_url(), "https://example.com/contact");
        assert_eq!(custom.contact_button(), "去看看");

        // 留空字段回退内置默认值。
        let blank: Refs = serde_json::from_str(
            r#"{"schema": 3, "contact": {"text": "   ", "url": "", "button": " "}}"#,
        )
        .unwrap();
        assert_eq!(blank.contact_text(), default_contact_text());
        assert_eq!(blank.contact_url(), default_contact_url());
        assert_eq!(blank.contact_button(), default_contact_button());
    }
}
