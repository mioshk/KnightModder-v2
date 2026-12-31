//! 界面状态：把 backend 的真实数据整理成界面直接可用的形状。
//!
//! 这里不做任何 IO 之外的逻辑判断（版本门禁在 backend::version、安装/还原在
//! backend::api），只负责持有数据、写日志、弹提示。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::backend::net::DownloadControl;
use crate::backend::{
    api, config, favorites, mods, net, online_install, paths, plugins, profile_store, profiles,
    thunderstore, version,
};
use crate::backend::{MsgLevel, Msg};

/// 一个 Mod 的下载/安装任务。多个任务同时存在时，每行只认自己的 key。
#[derive(Clone)]
pub struct DownloadTask {
    pub label: String,
    pub stage: String,
    /// 当前正在下载的 Mod 名（本体或前置依赖），下载多个包时随安装计划切换。
    pub current: String,
    /// 本次安装要下载的包顺序（前置依赖在前、本体在后），进度胶囊按它显示「第几个 / 共几个」。
    pub plan: Vec<String>,
    /// 当前正在下载的包在计划里的序号（0 起）；还没开始下载时是 0。
    pub plan_index: usize,
    pub done: u64,
    pub total: u64,
    pub paused: bool,
    pub control: DownloadControl,
}

impl DownloadTask {
    pub fn percent(&self) -> u32 {
        if self.total > 0 {
            ((self.done as f64 / self.total as f64) * 100.0).round().min(100.0) as u32
        } else {
            0
        }
    }

    /// 只给阶段文字，不带百分比；行内进度组件自己显示百分比，避免重复。
    pub fn stage_text(&self) -> String {
        if self.paused {
            "已暂停".to_string()
        } else {
            self.stage.clone()
        }
    }

    /// 进度条上方展示的「阶段 · 当前 Mod 名」；没有当前包名时退回纯阶段文字。
    pub fn progress_text(&self) -> String {
        let base = self.stage_text();
        let name = self.current.trim();
        if name.is_empty() || base.contains(name) {
            base
        } else {
            format!("{base} · {name}")
        }
    }

    /// 汇总条等没有独立百分比文字的地方才用这个带百分比的版本。
    pub fn status_text(&self) -> String {
        if !self.paused && self.stage == "下载中" && self.total > 0 {
            format!("{} · {}%", self.stage, self.percent())
        } else {
            self.stage_text()
        }
    }

    /// 进度胶囊里显示的包名：正在下依赖时显示依赖名，没信息时才退回任务自己的名字。
    pub fn current_name(&self) -> String {
        let current = self.current.trim();
        if current.is_empty() {
            self.label.clone()
        } else {
            current.to_string()
        }
    }

    /// 记录「开始下载某个包」：更新当前包名，并把序号推进到它在安装计划里的位置。
    pub fn note_package_start(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.current = name.to_string();
        if let Some(index) = self
            .plan
            .iter()
            .position(|item| name_key(item) == name_key(name))
        {
            self.plan_index = index;
        }
    }

    /// 进度胶囊的序号：优先按安装计划算（前置依赖也算进去），计划还没送到时退回队列位置。
    pub fn pill_position(&self, queue: (usize, usize)) -> (usize, usize) {
        if self.plan.is_empty() {
            return queue;
        }
        let total = self.plan.len().max(1);
        (self.plan_index.min(total - 1) + 1, total)
    }
}

/// 从安装日志里提取当前正在下载/准备的 Mod 名，进度条据此显示本体或前置依赖名。
pub fn download_item_name(text: &str) -> Option<String> {
    for prefix in [
        "开始下载 ",
        "正在下载 ",
        "接着安装依赖：",
        "正在准备 ",
        "正在安装 ",
    ] {
        if let Some(name) = strip_package_prefix(text, prefix) {
            return Some(name);
        }
    }
    None
}

/// 安装日志里表示「开始下载某个包」的行：只有这些行才推进安装计划的序号。
/// 「正在准备」只是解析阶段，不算某个包开始下载。
pub fn download_package_start(text: &str) -> Option<String> {
    for prefix in ["开始下载 ", "正在下载 ", "接着安装依赖："] {
        if let Some(name) = strip_package_prefix(text, prefix) {
            return Some(name);
        }
    }
    None
}

/// 去掉日志前缀与结尾的版本号，只留包名。
fn strip_package_prefix(text: &str, prefix: &str) -> Option<String> {
    let rest = text.strip_prefix(prefix)?;
    let rest = rest.trim_end_matches('…').trim();
    let name = rest.rsplit_once(" v").map(|(name, _)| name).unwrap_or(rest);
    let name = name.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 统一的体积文案：上游没给大小时明确写“未知大小”，不要伪造 0 MB。
pub fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes > 0 {
        format!("{} KB", bytes / 1024)
    } else {
        "未知大小".to_string()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Game {
    Hollow,
    Silksong,
}

impl Game {
    pub fn name(self) -> &'static str {
        match self {
            Game::Hollow => "空洞骑士",
            Game::Silksong => "空洞骑士：丝之歌",
        }
    }

    #[allow(dead_code)]
    pub fn short(self) -> &'static str {
        match self {
            Game::Hollow => "HK",
            Game::Silksong => "SS",
        }
    }

    /// 切换按钮上的短名：完整名「空洞骑士：丝之歌」在侧边栏放不下。
    pub fn short_cn(self) -> &'static str {
        match self {
            Game::Hollow => "空洞骑士",
            Game::Silksong => "丝之歌",
        }
    }

    /// 写进 config.json 的 `last_game` 值。
    pub fn config_key(self) -> &'static str {
        match self {
            Game::Hollow => "hollow",
            Game::Silksong => "silksong",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    ModdingApi,
    BepInEx,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::ModdingApi => "Modding API",
            Mode::BepInEx => "BepInEx",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Home,
    Local,
    Online,
    Plugins,
}

impl Page {
    pub fn all() -> [Page; 4] {
        [Page::Local, Page::Online, Page::Plugins, Page::Home]
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::Home => "设置",
            Page::Local => "本地模组",
            Page::Online => "在线模组",
            Page::Plugins => "插件中心",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Page::Home => "游戏路径与 Modding API",
            Page::Local => "管理已安装到 Managed 目录的 Mod",
            Page::Online => "从社区目录挑选 Mod",
            Page::Plugins => "更多插件与工具即将上线",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Enabled,
    Disabled,
    Noted,
    /// 本地模组筛选：在线目录里有新版本（追加在末尾，避免改动前四档的 chip id）。
    Outdated,
}

/// 插件中心的两个独立页面：商店（可扫码下载）与我的插件（已安装）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(usize)]
pub enum PluginTab {
    #[default]
    Store,
    Installed,
}

/// DLL 插件通过通用 install_mods 发起的一次批量安装；宿主只按 op_id 跟踪，不认识具体插件。
#[derive(Clone, Debug, Default)]
pub struct PluginOp {
    pub plugin_id: String,
    pub op_id: String,
    pub task_keys: Vec<String>,
    pub done: u64,
    pub total: u64,
    pub stage: String,
}

impl PluginOp {
    pub fn is_active(&self) -> bool {
        !self.task_keys.is_empty()
    }
}

/// 两个在线模组页共用的“安装状态”筛选：全部 / 已安装 / 未安装 / 有更新。
/// 界面按本地模组页的横排 chip 呈现，不再收进下拉菜单。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum OnlineInstallFilter {
    All,
    Installed,
    NotInstalled,
    Outdated,
}

impl Default for OnlineInstallFilter {
    fn default() -> Self {
        Self::All
    }
}

impl OnlineInstallFilter {
    pub const ALL: [Self; 4] = [
        Self::All,
        Self::Installed,
        Self::NotInstalled,
        Self::Outdated,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Installed => "已安装",
            Self::NotInstalled => "未安装",
            Self::Outdated => "有更新",
        }
    }
}

/// 筛选标签的统一文案：名称后面跟对应数量，和本地模组页的 chip 一致。
pub fn install_filter_labels(counts: [usize; 4]) -> [String; 4] {
    OnlineInstallFilter::ALL.map(|value| format!("{} {}", value.label(), counts[value as usize]))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LocalSort {
    Name,
    InstalledAt,
}

impl Default for LocalSort {
    fn default() -> Self {
        Self::Name
    }
}

impl LocalSort {
    pub fn label(self) -> &'static str {
        match self {
            LocalSort::Name => "名称",
            LocalSort::InstalledAt => "安装时间",
        }
    }
}

/// 右侧详情抽屉当前展示的对象。只存稳定的名字 / 包键，
/// 不用列表下标，筛选和搜索后仍能对回原来的 Mod。
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum DetailTarget {
    HollowLocal(String),
    HollowOnline(String),
    SilkLocal(String),
    SilkOnline(String),
}

impl DetailTarget {
    pub fn key(&self) -> &str {
        match self {
            DetailTarget::HollowLocal(key)
            | DetailTarget::HollowOnline(key)
            | DetailTarget::SilkLocal(key)
            | DetailTarget::SilkOnline(key) => key,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnlineSort {
    Name,
}

impl OnlineSort {
    pub const ALL: [(Self, &'static str); 1] = [(Self::Name, "按字母顺序")];

    pub fn label(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(value, _)| *value == self)
            .map(|(_, label)| *label)
            .unwrap_or("按字母顺序")
    }
}

/// Thunderstore Cyberstorm 社区列表实际接受的排序方式。
/// `trending` / `new-and-trending` 虽出现在文档中，但该接口会返回 400，不能提供。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SilkOrdering {
    LastUpdated,
    MostDownloaded,
    Newest,
    TopRated,
}

impl Default for SilkOrdering {
    fn default() -> Self {
        Self::LastUpdated
    }
}

impl SilkOrdering {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::LastUpdated, "最近更新"),
        (Self::MostDownloaded, "下载最多"),
        (Self::Newest, "最新发布"),
        (Self::TopRated, "评分最高"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(value, _)| *value == self)
            .map(|(_, label)| *label)
            .unwrap_or("最近更新")
    }
}

/// 列表结果里不带 section 字段；Thunderstore 的 Modpacks 分区等价于 Modpacks 分类。
const MODPACKS_SECTION_UUID: &str = "01990e7b-a39b-3809-2285-98b03b90cf08";
const MODPACKS_CATEGORY_ID: u32 = 1613;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    Info,
    Success,
    Warning,
    Error,
}

pub struct LogLine {
    pub time: String,
    pub level: LogLevel,
    pub text: String,
}

#[derive(Default)]
pub struct OnlineState {
    pub mods: Vec<net::OnlineMod>,
    pub query: String,
    pub selected: usize,
    pub loading: bool,
    pub source: String,
    pub error: String,
    /// 正在安装的 Mod 显示名（非空时禁用安装按钮并显示进度）
    pub installing: Option<String>,
    /// 当前阶段：解析链接 / 转存 / 下载
    pub stage: String,
    /// 当前文件的下载进度（已下载字节, 总字节）；兼容旧的单任务视图。
    pub progress: Option<(u64, u64)>,
    /// 按 Mod 名称索引的并发下载任务。
    pub tasks: HashMap<String, DownloadTask>,
    /// 下载任务入队顺序，决定进度胶囊里的「第几个 / 总数」序号。
    pub task_order: Vec<String>,
    /// Mod 体积缓存：启动时从本地读，后台用 HEAD/Range 预取，下载时也会回填。
    pub sizes: HashMap<String, u64>,
    /// 体积预取是否仍在进行，详情据此显示“大小获取中”。
    pub sizes_loading: bool,
}

pub struct SettingsState {
    /// 空洞骑士下载缓存目录
    pub downloads: String,
    /// 丝之歌下载缓存目录（与空洞骑士分开）
    pub silk_downloads: String,
    pub quark_logged_in: bool,
    /// 丝之歌在线详情展开时自动执行一键翻译
    pub silk_detail_auto_translate: bool,
    /// 空洞骑士在线详情展开时自动执行一键翻译
    pub hollow_detail_auto_translate: bool,
}

/// 列表一键翻译的两类短文本：Mod 名与简介，共用一次批量请求。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilkTranslateField {
    Name,
    Description,
}

/// 丝之歌 BepInEx 页面状态：在线包来自 Thunderstore，安装记录随方案目录隔离。
#[derive(Default)]
pub struct SilkState {
    pub mods: Vec<thunderstore::ThunderMod>,
    pub installed: Vec<thunderstore::InstalledRecord>,
    /// 安装来源缓存：小写 record key -> 是否为手动安装。
    /// `effective_source` 要读文件算 SHA256，绝不能放进每帧渲染；只在 installed 刷新时重建一次。
    pub source_manual: HashSet<String>,
    pub total: usize,
    pub query: String,
    /// 服务端排序与筛选条件，搜索走 Thunderstore `q` 参数而不是本地过滤。
    pub ordering: SilkOrdering,
    pub included_categories: Vec<u32>,
    pub excluded_categories: Vec<u32>,
    pub section: String,
    pub deprecated: bool,
    pub nsfw: bool,
    /// 社区可用分类与预设分区，来自 Cyberstorm filters 接口。
    pub filters: thunderstore::ThunderFilters,
    /// `namespace-name`，Thunderstore 包的唯一键
    pub selected: Option<String>,
    /// 本地模组页当前查看详情的包（最后点击项）
    pub installed_selected: Option<String>,
    /// 本地模组页多选集合（Ctrl / Shift / 拖拽），与空洞骑士的 local_selected 对齐
    pub local_selected: Vec<String>,
    pub local_anchor: Option<usize>,
    pub local_dragging: bool,
    /// 本地模组页搜索词（只过滤已安装插件，不影响在线列表）
    pub local_query: String,
    /// 本地模组页状态筛选（与空洞骑士一致）：0 全部 / 1 已启用 / 2 已停用
    pub local_kind: u8,
    /// 本地模组页排序（与空洞骑士共用同一组：名称 / 安装时间）
    pub local_sort: LocalSort,
    /// 选中包的详情（含 README 原文）
    pub detail: Option<thunderstore::ThunderMod>,
    pub loading: bool,
    pub detail_loading: bool,
    pub installing: Option<String>,
    pub stage: String,
    pub progress: Option<(u64, u64)>,
    /// 按 `namespace-name` 索引的并发下载任务。
    pub tasks: HashMap<String, DownloadTask>,
    /// 下载任务入队顺序，决定进度胶囊里的「第几个 / 总数」序号。
    pub task_order: Vec<String>,
    pub error: String,
    /// 列表 Mod 名译文缓存：key 为 `namespace-name`，只在当前会话有效。
    pub translated_names: HashMap<String, String>,
    /// 列表简介译文缓存：key 为 `namespace-name`，只在当前会话有效。
    pub translated_descriptions: HashMap<String, String>,
    /// 正在翻译的列表简介 key，用于按钮显示“翻译中…”。
    pub translating_descriptions: HashSet<String>,
    /// 列表是否正在展示译文；关闭后仍保留缓存，可随时切回。
    pub listing_translated: bool,
    /// 详情译文缓存：`(包 key, 译文)`，切包后旧译文自动失效。
    pub detail_translation: Option<(String, String)>,
    pub detail_showing_translated: bool,
    pub detail_translating: bool,
}

impl SilkState {
    /// 本地模组页过滤：搜索词同时匹配包名 / 命名空间 / 唯一键；
    /// 第二行筛选与空洞骑士一致：全部 / 已启用 / 已停用。
    pub fn filtered_installed(&self) -> Vec<&thunderstore::InstalledRecord> {
        let q = self.local_query.trim().to_ascii_lowercase();
        let mut result: Vec<&thunderstore::InstalledRecord> = self
            .installed
            .iter()
            .filter(|record| match self.local_kind {
                1 => record.enabled,
                2 => !record.enabled,
                _ => true,
            })
            .filter(|record| {
                if q.is_empty() {
                    return true;
                }
                record.name.to_ascii_lowercase().contains(&q)
                    || record.namespace.to_ascii_lowercase().contains(&q)
                    || record.key.to_ascii_lowercase().contains(&q)
            })
            .collect();
        match self.local_sort {
            LocalSort::Name => result.sort_by(|a, b| {
                a.name
                    .to_lowercase()
                    .cmp(&b.name.to_lowercase())
                    .then_with(|| a.key.cmp(&b.key))
            }),
            LocalSort::InstalledAt => result.sort_by(|a, b| {
                b.installed_at
                    .cmp(&a.installed_at)
                    .then_with(|| a.key.cmp(&b.key))
            }),
        }
        result
    }

    /// Ctrl+A：全选当前筛选/搜索条件下可见的本地插件，而不是所有安装记录。
    pub fn select_all_local(&mut self) -> bool {
        let keys: Vec<String> = self
            .filtered_installed()
            .into_iter()
            .map(|record| record.key.clone())
            .collect();
        if keys.is_empty() {
            return false;
        }
        self.local_selected = keys.clone();
        self.local_anchor = Some(0);
        self.installed_selected = keys.first().cloned();
        true
    }

    /// 启停成功后只改内存里的 enabled，不重新读安装记录。
    /// 重新 load_installed 会按 HashMap 的随机顺序重建列表，点击一次就乱序一次。
    /// 框架包共用 Doorstop 开关，所以要跟着一起改。
    pub fn mark_installed_enabled(&mut self, keys: &[String], enabled: bool) {
        if keys.is_empty() {
            return;
        }
        let includes_framework = self.installed.iter().any(|record| {
            record.framework && keys.iter().any(|key| key == &record.key)
        });
        for record in &mut self.installed {
            let touched = keys.iter().any(|key| key == &record.key)
                || (includes_framework && record.framework);
            if touched {
                record.enabled = enabled;
            }
        }
    }

    /// 自动详情的目标：沿用仍存在的选中项，否则取当前列表第一项。
    pub fn auto_detail_key(&self) -> Option<String> {
        if let Some(key) = &self.selected {
            if self.mods.iter().any(|m| m.key() == key.as_str()) {
                return Some(key.clone());
            }
        }
        self.mods.first().map(|m| m.key())
    }

    /// 是否需要自动补详情：列表已就绪，但详情既没显示也没在拉。
    pub fn should_auto_load_detail(&self) -> bool {
        self.detail.is_none() && !self.detail_loading && self.auto_detail_key().is_some()
    }

    /// 封面预取顺序：当前排序/筛选下能看到的包优先，其余包随后补齐。
    /// 旧实现直接取 `mods` 数组前 160 项，和界面排序无关，导致列表上半部分
    /// 永远显示占位图，只有点进详情才加载那一张。
    pub fn icon_urls(&self, limit: usize) -> Vec<String> {
        use std::collections::HashSet;

        let mut seen = HashSet::new();
        let mut urls = Vec::new();
        let mut push = |url: &str| {
            if !url.is_empty() && seen.insert(url.to_string()) {
                urls.push(url.to_string());
            }
        };
        for m in self.filtered().into_iter().take(limit) {
            push(&m.icon_url);
        }
        for m in self.mods.iter().take(limit) {
            push(&m.icon_url);
        }
        urls
    }

    /// 全量列表只联网拉一次；搜索、排序、分类/分区筛选都在这份数据上即时完成。
    pub fn filtered(&self) -> Vec<&thunderstore::ThunderMod> {
        let query = self.query.trim().to_ascii_lowercase();
        let section_modpacks = if self.section.is_empty() {
            None
        } else {
            Some(self.section_is_modpacks())
        };

        let mut mods: Vec<_> = self
            .mods
            .iter()
            .filter(|m| {
                if !query.is_empty() && !self.matches_query(m, &query) {
                    return false;
                }
                if !self.included_categories.is_empty()
                    && !self
                        .included_categories
                        .iter()
                        .any(|id| self.has_category(m, *id))
                {
                    return false;
                }
                if self
                    .excluded_categories
                    .iter()
                    .any(|id| self.has_category(m, *id))
                {
                    return false;
                }
                if !self.deprecated && m.is_deprecated {
                    return false;
                }
                if !self.nsfw && m.nsfw {
                    return false;
                }
                if let Some(modpacks) = section_modpacks {
                    if self.has_category(m, MODPACKS_CATEGORY_ID) != modpacks {
                        return false;
                    }
                }
                true
            })
            .collect();

        // 与 Thunderstore 一致：置顶包始终在最前，其余按所选字段倒序。
        mods.sort_by(|a, b| {
            b.is_pinned
                .cmp(&a.is_pinned)
                .then_with(|| match self.ordering {
                    SilkOrdering::LastUpdated => b.updated.cmp(&a.updated),
                    SilkOrdering::MostDownloaded => b.download_count.cmp(&a.download_count),
                    SilkOrdering::Newest => b.created.cmp(&a.created),
                    SilkOrdering::TopRated => b.rating_count.cmp(&a.rating_count),
                })
                .then_with(|| a.namespace.cmp(&b.namespace).then_with(|| a.name.cmp(&b.name)))
        });
        mods
    }

    /// 当前筛选下需要翻译的 Mod 名与简介。两条文本可以属于同一个包，
    /// 但都会进入同一次批量请求，避免列表逐行联网。
    pub fn pending_list_translations(&self) -> Vec<(String, SilkTranslateField, String)> {
        let mut pending = Vec::new();
        for m in self.filtered() {
            let key = m.key();
            if !m.name.trim().is_empty() && !self.translated_names.contains_key(&key) {
                pending.push((key.clone(), SilkTranslateField::Name, m.name.clone()));
            }
            if !m.description.trim().is_empty() && !self.translated_descriptions.contains_key(&key) {
                pending.push((key, SilkTranslateField::Description, m.description.clone()));
            }
        }
        pending
    }

    /// 把本地缓存里原文仍一致的列表译文灌回内存：重启或刷新后打开翻译模式直接有译文。
    pub fn hydrate_list_translations(&mut self) {
        let cache = crate::backend::translate_cache::load_list_cache();
        for m in &self.mods {
            let key = m.key();
            let Some(entry) = cache.entries.get(&key) else {
                continue;
            };
            if let Some(name) = &entry.name {
                if name.src == m.name {
                    self.translated_names.insert(key.clone(), name.text.clone());
                }
            }
            if let Some(description) = &entry.description {
                if description.src == m.description {
                    self.translated_descriptions
                        .insert(key.clone(), description.text.clone());
                }
            }
        }
    }

    fn matches_query(&self, m: &thunderstore::ThunderMod, query: &str) -> bool {
        m.name.to_ascii_lowercase().contains(query)
            || m.namespace.to_ascii_lowercase().contains(query)
            || m.description.to_ascii_lowercase().contains(query)
            || m.categories
                .iter()
                .any(|c| c.to_ascii_lowercase().contains(query))
    }

    /// 新数据有分类 ID；旧缓存只有分类名，这里按 metadata 再做一次名称兜底。
    fn has_category(&self, m: &thunderstore::ThunderMod, id: u32) -> bool {
        if m.category_ids.contains(&id) {
            return true;
        }
        self.filters
            .categories
            .iter()
            .find(|c| c.id == id)
            .map(|c| {
                m.categories
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&c.name))
            })
            .unwrap_or_else(|| {
                id == MODPACKS_CATEGORY_ID
                    && m.categories
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case("Modpacks"))
            })
    }

    fn section_is_modpacks(&self) -> bool {
        self.filters
            .sections
            .iter()
            .find(|s| s.uuid == self.section)
            .map(|s| {
                s.slug.eq_ignore_ascii_case("modpacks") || s.name.eq_ignore_ascii_case("modpacks")
            })
            .unwrap_or_else(|| self.section == MODPACKS_SECTION_UUID)
    }
}

/// 弹窗上按钮要做的事。用枚举而不是闭包，状态才好存、好比较。
#[derive(Clone)]
pub enum DialogAction {
    Dismiss,
    DeleteMod(String),
    DeleteMods(Vec<String>),
    /// 删除一组模组预设方案（名字列表，支持多选批量删）。
    DeleteProfiles(Vec<String>),
    UninstallSilkMods(Vec<String>),
    Logout,
    ShowQr(String),
    /// 检查更新进行中；结果回来时按 id 原地替换，用户提前关闭则不复活。
    CheckUpdate,
    /// 自动检测到的游戏目录：每个候选都有独立按钮，点了才写入路径。
    UseDetectedDir { game: Game, path: String },
    /// 删除某条 Mod 笔记（笔记抽屉顶部「删除」确认后触发）。
    DeleteNote { game_path: String, name: String },
    /// 顶栏「联系我」弹窗：点确认后打开外部链接。
    OpenUrl(String),
}

pub struct Dialog {
    /// 弹窗身份标识；异步结果只替换同 id 的弹窗。
    pub id: u64,
    pub title: String,
    pub body: String,
    pub danger: bool,
    /// 有确认按钮时用这个文案；None 表示只有「知道了」。
    pub confirm_label: Option<String>,
    pub action: DialogAction,
    /// 多个候选结果时逐条列出，每项本身可点击。
    pub choices: Vec<(String, DialogAction)>,
}

/// 本地 Mod 笔记编辑弹窗：HK 与丝之歌共用，靠 game_path 区分笔记文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteEditorState {
    pub game_path: String,
    pub name: String,
    pub initial: String,
    /// 打开时已有的图片 data URL，编辑器据此恢复缩略图。
    pub images: Vec<String>,
}

pub struct DocState {
    pub title: String,
    pub body: String,
    /// 未翻译的原文，切换「显示原文」时用它恢复。
    pub original_body: String,
    /// 一键翻译结果缓存（弹窗生命周期内有效）。
    pub translated: Option<String>,
    /// 只有模组 README 弹窗显示翻译按钮；使用教程 / 关于等通用文档不显示。
    pub translatable: bool,
    pub showing_translated: bool,
    pub translating: bool,
    pub source: String,
    pub base_url: String,
    pub loading: bool,
    pub error: Option<String>,
}

/// 夸克登录弹窗的状态机。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LoginStatus {
    #[default]
    Idle,
    /// 正在校验 Cookie（粘贴登录 / 扫码拿到 Cookie 之后）
    Checking,
    /// 浏览器已打开，等用户扫码
    Waiting,
    Ok(String),
    Err(String),
}

pub struct AppState {
    pub game: Option<Game>,
    pub mode: Option<Mode>,
    pub page: Page,
    /// 《空洞骑士》目录：版本校验 / Modding API / 本地 Mod 都走这里。
    pub game_path: String,
    /// 《丝之歌》目录：BepInEx / Thunderstore 专属，和空洞骑士互不覆盖。
    pub silksong_game_path: String,
    pub version: version::Check,
    pub api_enabled: bool,
    /// 本次安装是否真的在下载（本地已有包时安装不显示下载状态）
    pub api_downloading: bool,
    /// API 安装任务：界面把启动按钮位置换成进度条
    pub api_installing: bool,
    pub api_progress: Option<(u64, u64)>,
    pub api_stage: String,
    pub api_control: Option<DownloadControl>,
    pub local_mods: Vec<mods::LocalMod>,
    pub local_query: String,
    pub local_filter: Filter,
    pub local_sort: LocalSort,
    pub local_sort_open: bool,
    /// 方案弹窗：侧边栏底部的「方案」入口打开的管理弹层。
    pub profile_modal_open: bool,
    pub online_sort: OnlineSort,
    pub online_sort_open: bool,
    /// 两个在线页“模组列表”右侧的安装状态筛选标签（与本地页同款横排 chip）。
    pub online_install_filter: OnlineInstallFilter,
    /// Mod 收藏夹：key 为 `hk:<name_key>` / `silk:<namespace-name>`，两游戏互不串。
    pub favorites: std::collections::HashSet<String>,
    /// 空洞骑士的 Mod 方案：每个方案拥有自己的一组 Mod。
    pub hollow_profiles: Vec<profiles::Profile>,
    /// 丝之歌方案：数据结构先备好，界面接入时直接复用。
    pub silk_profiles: Vec<profiles::Profile>,
    /// 当前所在方案：本地列表只显示它名下的 Mod，新装 Mod 也归到它名下。
    pub hollow_current_profile: String,
    /// 已经应用到磁盘的方案；与当前方案不一致时表示「还没应用」。
    pub hollow_applied_profile: String,
    pub silk_current_profile: String,
    pub silk_applied_profile: String,
    /// 在线页“只看收藏”开关，两个游戏共用。
    pub favorites_only: bool,
    pub silk_install_filter: OnlineInstallFilter,
    /// 空洞骑士在线筛选：左侧勾选“包含”，右侧 ⊘ 是“排除”，与丝之歌三态一致。
    pub online_included_tags: Vec<String>,
    pub online_excluded_tags: Vec<String>,
    pub online_filter_open: bool,
    pub silk_sort_open: bool,
    /// 丝之歌本地模组页的排序下拉（与在线页的 silk_sort_open 分开）
    pub silk_local_sort_open: bool,
    pub silk_filter_open: bool,
    pub account_open: bool,
    /// 下拉菜单在窗口中的落点（点击触发按钮时记录）
    pub dropdown_origin: Option<gpui::Point<gpui::Pixels>>,
    pub online: OnlineState,
    pub silk: SilkState,
    pub settings: SettingsState,
    pub log: Vec<LogLine>,
    /// 底部日志坞是否展开（所有页面共用）
    pub log_open: bool,
    /// 短暂提示（例如皮肤已安装、日志已复制），3 秒后自动清除
    pub toast: Option<String>,
    /// 弹窗 id 序列，保证异步结果不会替换后来的弹窗。
    pub dialog_seq: u64,
    pub dialog: Option<Dialog>,
    pub doc: Option<DocState>,
    /// 通知中心：公告列表、本地已读 id 集合、弹窗开关、已展开条目的 id。
    pub notices: Vec<crate::backend::notices::Notice>,
    pub notices_read: HashSet<String>,
    pub notice_open: bool,
    pub notice_expanded: HashSet<String>,
    /// 外置 DLL 插件宿主：扫描到的插件与商店清单。
    pub installed_plugins: Vec<plugins::PluginPackage>,
    pub plugin_catalog: Vec<plugins::CatalogEntry>,
    pub plugin_tab: PluginTab,
    /// 当前在软件窗口内打开的 DLL 插件，以及它返回的界面描述与操作反馈。
    pub active_plugin: Option<plugins::PluginPackage>,
    pub plugin_view: Option<plugins::PluginView>,
    /// 通用插件操作进度：key 为 plugin_id + op_id，宿主不认识任何具体插件。
    pub plugin_ops: HashMap<String, PluginOp>,
    /// 空洞骑士本地详情页打开的多行笔记编辑器；丝之歌页面不设置这个字段。
    pub note_editor: Option<NoteEditorState>,
    /// 夸克账号昵称（验证通过后才有）
    pub quark_account: Option<String>,
    /// 登录弹窗是否打开
    pub login_open: bool,
    pub login_status: LoginStatus,
    /// 扫码登录的后台轮询是否还在跑（按钮据此禁用）
    pub qr_running: bool,
    /// 本地模组页当前选中的 Mod 名
    pub selected_local: Option<String>,
    /// 右侧详情抽屉：None 表示列表占满宽度，点同一项会再次置 None
    pub detail_target: Option<DetailTarget>,
    /// 本地模组页「多选」复选框：开启后单击只加选，不打开详情抽屉
    pub multi_select_mode: bool,
    /// 本地模组多选集合（Ctrl / Shift / 拖拽框选）
    pub local_selected: Vec<String>,
    /// Shift 连选的锚点（当前过滤列表下标）
    pub local_anchor: Option<usize>,
    /// 是否正在拖拽框选
    pub local_dragging: bool,
}

impl AppState {
    pub fn set_api_enabled(&mut self, enabled: bool) {
        self.api_enabled = enabled;
    }

    /// 收藏 key：空洞骑士用规范化 Mod 名，丝之歌用 namespace-name，前缀区分两游戏。
    pub fn hk_favorite_key(name: &str) -> String {
        format!("hk:{}", name_key(name))
    }
    pub fn silk_favorite_key(key: &str) -> String {
        format!("silk:{key}")
    }

    pub fn is_favorite(&self, key: &str) -> bool {
        self.favorites.contains(key)
    }

    /// 当前游戏收藏夹里的 Mod 数量（空洞骑士 `hk:` / 丝之歌 `silk:`）。
    pub fn favorite_count(&self, silk: bool) -> usize {
        let prefix = if silk { "silk:" } else { "hk:" };
        self.favorites
            .iter()
            .filter(|key| key.starts_with(prefix))
            .count()
    }

    /// 切换收藏并整份写回当前游戏目录的 `KMData/favorites.json`；
    /// 写盘失败时回滚内存状态，避免界面与文件不一致。
    pub fn toggle_favorite(&mut self, key: String) -> Result<bool, String> {
        let now_favorite = if self.favorites.remove(&key) {
            false
        } else {
            self.favorites.insert(key.clone());
            true
        };
        let keys: Vec<String> = self.favorites.iter().cloned().collect();
        let (game_key, game_path) = if key.starts_with("silk:") {
            ("silk", self.silksong_game_path.as_str())
        } else {
            ("hk", self.game_path.as_str())
        };
        if let Err(e) = favorites::save(game_key, game_path, &keys) {
            // 回滚
            if now_favorite {
                self.favorites.remove(&key);
            } else {
                self.favorites.insert(key);
            }
            return Err(e);
        }
        Ok(now_favorite)
    }

    /// 通知中心是否有未读公告（决定顶栏铃铛红点）。
    pub fn has_unread_notice(&self) -> bool {
        self.notices
            .iter()
            .any(|notice| !self.notices_read.contains(&notice.id))
    }

    pub fn unread_notice_count(&self) -> usize {
        self.notices
            .iter()
            .filter(|notice| !self.notices_read.contains(&notice.id))
            .count()
    }

    /// 把当前公告全部标记为已读并写回 config.json；没有新增已读时不写盘。
    pub fn mark_notices_read(&mut self) {
        let mut changed = false;
        for notice in &self.notices {
            if self.notices_read.insert(notice.id.clone()) {
                changed = true;
            }
        }
        if changed {
            let mut ids: Vec<String> = self.notices_read.iter().cloned().collect();
            ids.sort();
            let _ = config::set_notice_read_ids(&ids);
        }
    }

    pub fn load() -> Self {
        let game_path = config::game_path();
        let silksong_game_path = config::silksong_game_path();
        // 旧版散落在 Mods / BepInEx / 方案目录里的配置文件，启动时统一收拢到游戏目录 KMData。
        paths::migrate_game_data_files(Path::new(&game_path));
        paths::migrate_game_data_files(Path::new(&silksong_game_path));
        let version = version::check(&game_path);
        let api_enabled = api::is_enabled(&game_path);
        let local_mods = mods::scan(&game_path);
        let silk_installed = thunderstore::load_installed(&silksong_game_path);
        let saved_hollow = profiles::load_hollow(&game_path);
        let saved_silk = profiles::load_silk(&silksong_game_path);
        // 「已选中」只是界面上的选择，「已应用」才是磁盘上真正生效的那套：
        // 启动时由 profile_store::ensure_layout 按已应用的方案校正联接指向。
        // 老配置里 applied 可能是空的，退回当前选中，避免一启动就没有可用方案。
        let hollow_applied_profile = if saved_hollow.applied.trim().is_empty() {
            saved_hollow.current.clone()
        } else {
            saved_hollow.applied.clone()
        };
        // 丝之歌同样以「已应用」为准；老数据只有 current 时退回 current。
        let silk_applied_profile = if saved_silk.applied.trim().is_empty() {
            saved_silk.current.clone()
        } else {
            saved_silk.applied.clone()
        };

        // 没有首页选游戏页了：启动直接进入上次使用的游戏，默认空洞骑士。
        let last_game = if config::last_game().eq_ignore_ascii_case("silksong") {
            Game::Silksong
        } else {
            Game::Hollow
        };
        let last_mode = match last_game {
            Game::Hollow => Mode::ModdingApi,
            Game::Silksong => Mode::BepInEx,
        };

        let favorites: HashSet<String> = {
            let mut all = favorites::load("hk", &game_path);
            all.extend(favorites::load("silk", &silksong_game_path));
            all.into_iter().collect()
        };

        let mut state = Self {
            game: Some(last_game),
            mode: Some(last_mode),
            page: Page::Home,
            game_path,
            silksong_game_path,
            version,
            api_enabled,
            api_downloading: false,
            api_installing: false,
            api_progress: None,
            api_stage: String::new(),
            api_control: None,
            local_mods,
            local_query: String::new(),
            local_filter: Filter::All,
            local_sort: LocalSort::Name,
            local_sort_open: false,
            profile_modal_open: false,
            online_sort: OnlineSort::Name,
            online_sort_open: false,
            online_install_filter: OnlineInstallFilter::All,
            favorites,
            hollow_profiles: saved_hollow.profiles.clone(),
            silk_profiles: saved_silk.profiles.clone(),
            hollow_current_profile: saved_hollow.current.clone(),
            hollow_applied_profile,
            silk_current_profile: saved_silk.current.clone(),
            silk_applied_profile,
            favorites_only: false,
            silk_install_filter: OnlineInstallFilter::All,
            online_included_tags: Vec::new(),
            online_excluded_tags: Vec::new(),
            online_filter_open: false,
            silk_sort_open: false,
            silk_local_sort_open: false,
            silk_filter_open: false,
            account_open: false,
            dropdown_origin: None,
            online: {
                let mut online = OnlineState::default();
                if let Some(mods) = net::load_cached_modlinks() {
                    online.mods = mods;
                    online.source = "本地缓存".to_string();
                }
                online.sizes = net::load_cached_mod_sizes();
                online
            },
            silk: {
                let cached = thunderstore::load_cache();
                let count = cached.len();
                let meta = thunderstore::load_cache_meta();
                SilkState {
                    mods: cached,
                    total: meta.total.max(count),
                    filters: thunderstore::load_filters_cache(),
                    installed: silk_installed,
                    ..Default::default()
                }
            },
            settings: SettingsState {
                downloads: config::download_dir().to_string_lossy().to_string(),
                silk_downloads: config::silksong_download_dir().to_string_lossy().to_string(),
                quark_logged_in: config::quark_logged_in(),
                silk_detail_auto_translate: config::silk_detail_auto_translate(),
                hollow_detail_auto_translate: config::hollow_detail_auto_translate(),
            },
            log: Vec::new(),
            log_open: false,
            toast: None,
            dialog_seq: 0,
            dialog: None,
            doc: None,
            notices: crate::backend::notices::load_cached(),
            notices_read: config::notice_read_ids().into_iter().collect(),
            notice_open: false,
            notice_expanded: HashSet::new(),
            installed_plugins: Vec::new(),
            plugin_catalog: Vec::new(),
            plugin_tab: PluginTab::Store,
            active_plugin: None,
            plugin_view: None,
            plugin_ops: HashMap::new(),
            note_editor: None,
            quark_account: None,
            login_open: false,
            login_status: LoginStatus::Idle,
            qr_running: false,
            selected_local: None,
            detail_target: None,
            multi_select_mode: false,
            local_selected: Vec::new(),
            local_anchor: None,
            local_dragging: false,
        };
        // 启动时就把安装来源算好，避免首次渲染走无哈希兜底口径。
        state.rebuild_silk_sources();

        // 开发期预览开关：KM_UI_PREVIEW=home|local|online|silk
        if let Ok(page) = std::env::var("KM_UI_PREVIEW") {
            state.game = if page == "silk" {
                Some(Game::Silksong)
            } else {
                Some(Game::Hollow)
            };
            state.mode = Some(if page == "silk" { Mode::BepInEx } else { Mode::ModdingApi });
            state.page = match page.as_str() {
                "local" => Page::Local,
                "online" => Page::Online,
                "silk" => Page::Online,
                "plugins" => Page::Plugins,
                _ => Page::Home,
            };
        }

        state
    }

    pub fn log(&mut self, level: LogLevel, text: impl Into<String>) {
        let text = text.into();
        let level_tag = match level {
            LogLevel::Info => "信息",
            LogLevel::Success => "完成",
            LogLevel::Warning => "提示",
            LogLevel::Error => "失败",
        };
        crate::backend::applog::ui_log(level_tag, &text);
        self.log.push(LogLine {
            time: crate::backend::now_hms(),
            level,
            text,
        });
        if self.log.len() > 200 {
            self.log.remove(0);
        }
    }

    pub fn log_info(&mut self, text: impl Into<String>) {
        self.log(LogLevel::Info, text);
    }

    pub fn log_success(&mut self, text: impl Into<String>) {
        self.log(LogLevel::Success, text);
    }

    pub fn log_warning(&mut self, text: impl Into<String>) {
        self.log(LogLevel::Warning, text);
    }

    pub fn log_error(&mut self, text: impl Into<String>) {
        self.log(LogLevel::Error, text);
    }

    /// 后端 Reporter 的进展消息默认不写日志：Info/Success 太碎，界面会在操作完成时
    /// 自己写 1 条结果；Warning/Error 保留，避免吞掉真正需要注意的问题。
    pub fn push_msg(&mut self, msg: Msg) {
        let level = match msg.level {
            MsgLevel::Warning => LogLevel::Warning,
            MsgLevel::Error => LogLevel::Error,
            MsgLevel::Info | MsgLevel::Success => return,
        };
        self.log(level, msg.text);
    }

    /// 重新读两份路径；空洞骑士要校验版本 / API / 本地 Mod，
    /// 丝之歌只刷新 BepInEx 安装记录，不碰 1.5.78 校验。
    pub fn refresh(&mut self) {
        self.game_path = config::game_path();
        self.silksong_game_path = config::silksong_game_path();
        self.refresh_plugins();
        if self.is_silksong() {
            self.refresh_silk_installed();
            return;
        }
        self.version = version::check(&self.game_path);
        let api_enabled = api::is_enabled(&self.game_path);
        self.set_api_enabled(api_enabled);
        self.refresh_mods();
    }

    /// 重新扫描 KnightModder.exe 所在目录下的 Plugins，插件与游戏目录无关。
    pub fn refresh_plugins(&mut self) {
        let game = if self.is_silksong() { "ss" } else { "hk" };
        self.installed_plugins = plugins::load_installed(game);
        self.plugin_catalog = plugins::load_catalog();
    }

    pub fn refresh_silk_installed(&mut self) {
        self.set_silk_installed(thunderstore::load_installed(&self.silksong_game_path));
    }

    /// 统一入口：替换已安装快照并同步重建来源缓存。
    /// 哈希只在快照变化时算一次，渲染路径只读缓存，避免每帧重复读盘。
    pub fn set_silk_installed(&mut self, installed: Vec<thunderstore::InstalledRecord>) {
        self.silk.installed = installed;
        self.rebuild_silk_sources();
        if self
            .silk
            .installed_selected
            .as_ref()
            .map_or(false, |key| !self.silk.installed.iter().any(|r| &r.key == key))
        {
            self.silk.installed_selected = None;
        }
        self.silk
            .local_selected
            .retain(|key| self.silk.installed.iter().any(|record| &record.key == key));
        // 后台刷新丝之歌插件不能顺手关掉空洞骑士详情；只有当前详情项确实消失时才收起。
        if let Some(DetailTarget::SilkLocal(key)) = self.detail_target.clone() {
            if !self.silk.installed.iter().any(|record| record.key == key) {
                self.detail_target = None;
            }
        }
    }

    /// 批量启用/停用丝之歌插件：逐项处理，单项失败不中断其余项。
    pub fn batch_set_silk_enabled(&mut self, keys: &[String], enabled: bool) {
        if keys.is_empty() {
            return;
        }
        let path = self.silksong_game_path.clone();
        let mut changed = Vec::new();
        let mut errors = Vec::new();
        for key in keys {
            match thunderstore::set_mod_enabled(&path, key, enabled) {
                Ok(()) => changed.push(key.clone()),
                Err(e) => errors.push(format!("{key}：{e}")),
            }
        }
        self.silk.mark_installed_enabled(&changed, enabled);
        let ok = changed.len();
        self.log_info(format!(
            "批量{} {ok} 个，失败 {} 个",
            if enabled { "启用" } else { "停用" },
            errors.len()
        ));
        for error in errors {
            self.log_error(error);
        }
    }

    /// 当前所在的空洞骑士方案；方案列表永远非空（加载时会补「默认方案」）。
    pub fn current_hollow_profile(&self) -> Option<&profiles::Profile> {
        self.hollow_profiles
            .iter()
            .find(|p| p.name == self.hollow_current_profile)
    }

    /// 已落盘的空洞骑士方案；applied 为空或指向已删除方案时返回 None。
    pub fn applied_hollow_profile(&self) -> Option<&profiles::Profile> {
        if self.hollow_applied_profile.trim().is_empty() {
            return None;
        }
        self.hollow_profiles
            .iter()
            .find(|p| p.name == self.hollow_applied_profile)
    }

    /// 当前所在的丝之歌方案。
    pub fn current_silk_profile(&self) -> Option<&profiles::Profile> {
        self.silk_profiles
            .iter()
            .find(|p| p.name == self.silk_current_profile)
    }

    /// 已落盘的丝之歌方案；applied 为空或指向已删除方案时返回 None。
    pub fn applied_silk_profile(&self) -> Option<&profiles::Profile> {
        if self.silk_applied_profile.trim().is_empty() {
            return None;
        }
        self.silk_profiles
            .iter()
            .find(|p| p.name == self.silk_applied_profile)
    }

    /// 目录联接已经是「当前方案独立目录」，扫描结果天然只属于当前方案，
    /// 不再按名单过滤，返回 None 表示全部可见。
    pub fn current_profile_keys(&self) -> Option<std::collections::HashSet<String>> {
        None
    }

    /// 当前方案目录里的本地 Mod，本地页的计数和列表都用它。
    pub fn profile_local_mods(&self) -> Vec<&mods::LocalMod> {
        self.local_mods.iter().collect()
    }

    /// 某个方案目录里实际有多少个 Mod（卡片统计用，不依赖当前扫描结果）。
    pub fn profile_mod_count(&self, name: &str) -> usize {
        if self.game_path.trim().is_empty() {
            return 0;
        }
        profile_store::count_mods(&paths::profile_dir(
            std::path::Path::new(&self.game_path),
            name,
        ))
    }

    /// 丝之歌某个方案目录里的插件数量（方案自己的 `BepInEx/plugins`）。
    pub fn silk_profile_mod_count(&self, name: &str) -> usize {
        if self.silksong_game_path.trim().is_empty() {
            return 0;
        }
        profile_store::count_mods(&paths::silk_profile_plugins_dir(
            std::path::Path::new(&self.silksong_game_path),
            name,
        ))
    }

    /// 把两款游戏的方案分别写回各自游戏目录 `KMData/profiles.json`。
    pub fn save_profiles(&self) -> Result<(), String> {
        profiles::save_hollow(
            &self.game_path,
            &profiles::GameProfiles {
                profiles: self.hollow_profiles.clone(),
                current: self.hollow_current_profile.clone(),
                applied: self.hollow_applied_profile.clone(),
            },
        )?;
        profiles::save_silk(
            &self.silksong_game_path,
            &profiles::GameProfiles {
                profiles: self.silk_profiles.clone(),
                current: self.silk_current_profile.clone(),
                applied: self.silk_applied_profile.clone(),
            },
        )
    }

    /// 进入管理器时确保空洞骑士处于方案模式并启用一套方案：
    /// 列表为空就补「默认方案」接管现有 Mods，之后按已应用方案校正联接。
    /// 不再有普通模式，失败时返回错误由调用方记日志。
    pub fn ensure_hollow_profile_layout(&mut self) -> Result<(), String> {
        if self.game_path.trim().is_empty() {
            return Ok(());
        }
        // 路径不是有效的 1.5.78 游戏目录时绝不创建方案目录，避免在错误路径下留下
        // 空的 hollow_knight_Data/Managed 诱饵，反过来干扰后续版本校验。
        if !version::check(&self.game_path).ok {
            return Ok(());
        }
        if self.hollow_profiles.is_empty() {
            self.hollow_profiles
                .push(profiles::Profile::new(profiles::DEFAULT_PROFILE_NAME, ""));
        }
        let applied = if self
            .hollow_profiles
            .iter()
            .any(|p| p.name == self.hollow_applied_profile)
        {
            self.hollow_applied_profile.clone()
        } else if self
            .hollow_profiles
            .iter()
            .any(|p| p.name == self.hollow_current_profile)
        {
            self.hollow_current_profile.clone()
        } else {
            self.hollow_profiles[0].name.clone()
        };
        let changed = self.hollow_applied_profile != applied
            || self.hollow_current_profile != applied;
        self.hollow_applied_profile = applied.clone();
        self.hollow_current_profile = applied.clone();
        if changed {
            self.save_profiles()?;
        }
        profile_store::ensure_layout(&self.game_path, &applied)
    }

    /// 丝之歌版：进入管理器时自动补「默认方案」并校正整套 BepInEx 的联接指向。
    pub fn ensure_silk_profile_layout(&mut self) -> Result<(), String> {
        if self.silksong_game_path.trim().is_empty() {
            return Ok(());
        }
        if self.silk_profiles.is_empty() {
            self.silk_profiles
                .push(profiles::Profile::new(profiles::DEFAULT_PROFILE_NAME, ""));
        }
        let applied = if self
            .silk_profiles
            .iter()
            .any(|p| p.name == self.silk_applied_profile)
        {
            self.silk_applied_profile.clone()
        } else if self
            .silk_profiles
            .iter()
            .any(|p| p.name == self.silk_current_profile)
        {
            self.silk_current_profile.clone()
        } else {
            self.silk_profiles[0].name.clone()
        };
        let changed = self.silk_applied_profile != applied
            || self.silk_current_profile != applied;
        self.silk_applied_profile = applied.clone();
        self.silk_current_profile = applied.clone();
        if changed {
            self.save_profiles()?;
        }
        profile_store::ensure_silk_layout(&self.silksong_game_path, &applied)
    }

    /// 新装但未归属任何方案的 Mod → 当前方案；每次都重新判定，覆盖所有安装入口。
    fn claim_unowned_mods(&mut self) {
        if self.hollow_profiles.is_empty() {
            return;
        }
        let owned: std::collections::HashSet<String> = self
            .hollow_profiles
            .iter()
            .flat_map(|p| p.mods.iter().map(|n| name_key(n)))
            .collect();
        let newcomers: Vec<String> = self
            .local_mods
            .iter()
            .filter(|m| !owned.contains(&name_key(&m.name)))
            .map(|m| m.name.clone())
            .collect();
        if self.claim_into_current(newcomers) > 0 {
            if let Err(e) = self.save_profiles() {
                self.log_error(format!("保存模组预设方案归属失败：{e}"));
            }
        }
    }

    /// 把给定的 Mod 名补进当前方案（不落盘），返回实际新增的数量。
    fn claim_into_current(&mut self, newcomers: Vec<String>) -> usize {
        if newcomers.is_empty() || self.hollow_profiles.is_empty() {
            return 0;
        }
        let index = self
            .hollow_profiles
            .iter()
            .position(|p| p.name == self.hollow_current_profile)
            .unwrap_or(0);
        let mut added = 0;
        {
            let profile = &mut self.hollow_profiles[index];
            for name in newcomers {
                if !profile.mods.iter().any(|n| name_key(n) == name_key(&name)) {
                    profile.mods.push(name);
                    added += 1;
                }
            }
            profile.mods.sort();
        }
        added
    }

    pub fn refresh_mods(&mut self) {
        let migrated = online_install::migrate_legacy_installs(&self.game_path, &self.online.mods);
        if migrated > 0 {
            self.log_success(format!("已修正 {migrated} 个旧版 Mod 目录名"));
        }
        self.local_mods = mods::scan(&self.game_path);
        // 新装进 Mods 目录、但还不属于任何方案的 Mod，直接归到当前方案：
        // 用户「人站在哪个方案上，装的就属于哪个方案」，不再需要另外保存。
        self.claim_unowned_mods();
        // 列表变了以后保持已有选区有效；启动时绝不能自动造出一个高亮项。
        let keep = self
            .selected_local
            .as_ref()
            .filter(|name| self.local_mods.iter().any(|m| &m.name == *name))
            .cloned();
        // 默认高亮也只能落在当前方案可见的 Mod 上，避免选中被隐藏的行。
        let keys = self.current_profile_keys();
        let visible = |name: &str| {
            keys.as_ref()
                .map_or(true, |k| k.contains(&name_key(name)))
        };
        self.selected_local = keep.or_else(|| {
            self.local_mods
                .iter()
                .find(|m| visible(&m.name))
                .map(|m| m.name.clone())
        });
        self.local_selected
            .retain(|name| self.local_mods.iter().any(|m| &m.name == name) && visible(name));
        if let Some(DetailTarget::HollowLocal(name)) = self.detail_target.clone() {
            if !self.local_mods.iter().any(|m| m.name == name) {
                self.detail_target = None;
            }
        }
    }

    /// 当前正在管理的游戏对应的目录。
    pub fn current_game_path(&self) -> &str {
        if self.is_silksong() {
            &self.silksong_game_path
        } else {
            &self.game_path
        }
    }

    /// 路径选择框写回当前游戏的目录，不覆盖另一款游戏。
    pub fn set_current_game_path(&mut self, path: &str) {
        if self.is_silksong() {
            self.set_silksong_game_path(path);
        } else {
            self.set_game_path(path);
        }
    }

    /// 设置《空洞骑士》目录并落盘（空路径只清空，不写盘）。
    pub fn set_game_path(&mut self, path: &str) {
        let normalized = crate::backend::paths::normalize(path);
        if let Err(e) = config::set_game_path(&normalized) {
            self.log_error(e);
            return;
        }
        self.game_path = normalized;
        paths::migrate_game_data_files(Path::new(&self.game_path));
        // 方案元数据与收藏跟着游戏目录走：切换游戏路径后读取新目录 KMData 下的文件。
        let saved = profiles::load_hollow(&self.game_path);
        self.hollow_applied_profile = if saved.applied.trim().is_empty() {
            saved.current.clone()
        } else {
            saved.applied.clone()
        };
        self.hollow_current_profile = saved.current;
        self.hollow_profiles = saved.profiles;
        self.favorites.retain(|k| !k.starts_with("hk:"));
        self.favorites
            .extend(favorites::load("hk", &self.game_path));
        self.version = version::check(&self.game_path);
        let api_enabled = api::is_enabled(&self.game_path);
        self.set_api_enabled(api_enabled);
        // 进入管理器即启用方案模式：首次自动创建并应用「默认方案」，接管现有 Mods。
        if let Err(e) = self.ensure_hollow_profile_layout() {
            self.log_error(format!("初始化方案目录失败：{e}"));
        }
        self.refresh_mods();
        if self.version.ok {
            self.log_success(format!(
                "空洞骑士路径已更新 · v{} · {} 个 Mod",
                self.version.version,
                self.local_mods.len()
            ));
        } else {
            self.log_error(version::FAIL_LOG);
        }
    }

    /// 设置《丝之歌》目录并落盘；不经过 1.5.78 指纹校验。
    pub fn set_silksong_game_path(&mut self, path: &str) {
        let normalized = crate::backend::paths::normalize(path);
        if let Err(e) = config::set_silksong_game_path(&normalized) {
            self.log_error(e);
            return;
        }
        self.silksong_game_path = normalized;
        paths::migrate_game_data_files(Path::new(&self.silksong_game_path));
        let saved = profiles::load_silk(&self.silksong_game_path);
        self.silk_applied_profile = if saved.applied.trim().is_empty() {
            saved.current.clone()
        } else {
            saved.applied.clone()
        };
        self.silk_current_profile = saved.current;
        self.silk_profiles = saved.profiles;
        self.favorites.retain(|k| !k.starts_with("silk:"));
        self.favorites
            .extend(favorites::load("silk", &self.silksong_game_path));
        // 进入管理器即启用方案模式：首次自动创建并应用「默认方案」，接管现有 BepInEx。
        if let Err(e) = self.ensure_silk_profile_layout() {
            self.log_error(format!("初始化丝之歌方案目录失败：{e}"));
        }
        self.refresh_silk_installed();
        self.log_success(format!(
            "丝之歌路径已更新 · BepInEx · {} 个插件",
            self.silk.installed.len()
        ));
    }

    pub fn enter(&mut self, game: Game, mode: Mode) {
        self.game = Some(game);
        self.mode = Some(mode);
        // 两种模式统一从首页进入，页签结构保持一致。
        self.page = Page::Home;
        // 不要重建 SilkState：在线缓存 / 筛选 / 详情在切换页面、来回进出游戏时都要保留。
        self.refresh();
        self.log_info(format!("进入 {} · {}", game.name(), mode.name()));
        if self.current_game_path().is_empty() {
            self.log_warning("尚未选择该游戏的目录");
        } else if game != Game::Silksong && !self.version.ok {
            self.log_error(version::FAIL_LOG);
        }
    }

    /// 当前是否是丝之歌 BepInEx 模式（界面与 Modding API 共用页签，数据不同）。
    pub fn is_silksong(&self) -> bool {
        self.game == Some(Game::Silksong) && self.mode == Some(Mode::BepInEx)
    }

    /// 封面按钮切换游戏：空洞骑士（Modding API）↔ 丝之歌（BepInEx）。
    /// 页签保持不变——在「在线模组」页切换后仍是「在线模组」，只是换了数据源。
    pub fn switch_game(&mut self, game: Game) {
        if self.game == Some(game) {
            return;
        }
        self.game = Some(game);
        self.mode = Some(match game {
            Game::Hollow => Mode::ModdingApi,
            Game::Silksong => Mode::BepInEx,
        });
        self.close_dropdowns();
        self.close_detail();
        self.refresh();
        self.log_info(format!("切换到 {} · {}", game.name(), self.mode.unwrap().name()));
        if self.current_game_path().is_empty() {
            self.log_warning("尚未选择该游戏的目录");
        } else if game == Game::Hollow && !self.version.ok {
            self.log_error(version::FAIL_LOG);
        }
    }

    pub fn close_dropdowns(&mut self) {
        self.local_sort_open = false;
        self.online_sort_open = false;
        self.online_filter_open = false;
        self.silk_sort_open = false;
        self.silk_local_sort_open = false;
        self.silk_filter_open = false;
        self.account_open = false;
        self.dropdown_origin = None;
    }

    /// 普通单击列表项：点开详情，再点同一项收起；修饰键多选不动抽屉。
    pub fn toggle_detail(&mut self, target: DetailTarget) {
        if self.detail_target.as_ref() == Some(&target) {
            self.detail_target = None;
        } else {
            self.detail_target = Some(target);
        }
    }

    pub fn close_detail(&mut self) {
        self.detail_target = None;
    }

    /// 「多选」复选框切换：进入多选时关掉详情，退出时清掉批量选区。
    pub fn set_multi_select_mode(&mut self, enabled: bool) {
        self.multi_select_mode = enabled;
        self.close_detail();
        if !enabled {
            self.local_selected.clear();
            self.local_anchor = None;
            self.selected_local = None;
            self.silk.local_selected.clear();
            self.silk.local_anchor = None;
            self.silk.installed_selected = None;
        }
    }

    pub fn is_detail_target(&self, target: &DetailTarget) -> bool {
        self.detail_target.as_ref() == Some(target)
    }

    pub fn detail_title(&self) -> String {
        let Some(target) = self.detail_target.as_ref() else {
            return String::new();
        };
        let key = target.key();
        match target {
            DetailTarget::HollowLocal(_) | DetailTarget::HollowOnline(_) => self
                .local_mods
                .iter()
                .find(|m| m.name == key)
                .map(|m| self.local_cn_name(&m.name))
                .filter(|cn| !cn.is_empty())
                .unwrap_or_else(|| key.to_string()),
            DetailTarget::SilkLocal(_) => self
                .silk
                .installed
                .iter()
                .find(|r| r.key == key)
                .map(|r| r.name.clone())
                .unwrap_or_else(|| key.to_string()),
            DetailTarget::SilkOnline(_) => self
                .silk
                .mods
                .iter()
                .find(|m| m.key() == key)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| key.to_string()),
        }
    }

    /// 抽屉里的安装按钮要拿到过滤后列表的下标；行点击时也用同一套顺序。
    pub fn online_filtered_index_of(&self, name: &str) -> Option<usize> {
        self.online_filtered()
            .iter()
            .position(|m| crate::state::name_key(&m.name) == crate::state::name_key(name))
    }

    pub fn local_filtered(&self) -> Vec<&mods::LocalMod> {
        let query = self.local_query.trim().to_lowercase();
        // 本地列表只展示当前方案名下的 Mod：方案之间互不干扰。
        let keys = self.current_profile_keys();
        let mut result: Vec<_> = self
            .local_mods
            .iter()
            .filter(|m| {
                keys.as_ref()
                    .map_or(true, |k| k.contains(&name_key(&m.name)))
            })
            .filter(|m| match self.local_filter {
                Filter::All => true,
                Filter::Enabled => m.enabled,
                Filter::Disabled => !m.enabled,
                Filter::Noted => mods::has_note_data(&self.game_path, &m.name),
                Filter::Outdated => self.online_update_for(&m.name).is_some(),
            })
            .filter(|m| query.is_empty() || m.name.to_lowercase().contains(&query))
            .collect();
        match self.local_sort {
            LocalSort::Name => result
                .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            LocalSort::InstalledAt => {
                let times: std::collections::HashMap<&str, String> = self
                    .local_mods
                    .iter()
                    .filter_map(|m| {
                        mods::metadata_for(&self.game_path, &m.name)
                            .map(|(_, _, at, _)| (m.name.as_str(), at))
                    })
                    .collect();
                result.sort_by(|a, b| {
                    let ta = times.get(a.name.as_str()).map(String::as_str).unwrap_or("");
                    let tb = times.get(b.name.as_str()).map(String::as_str).unwrap_or("");
                    match (ta.is_empty(), tb.is_empty()) {
                        (true, false) => std::cmp::Ordering::Greater,
                        (false, true) => std::cmp::Ordering::Less,
                        _ => tb
                            .cmp(ta)
                            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
                    }
                });
            }
        }
        result
    }

    /// Ctrl+A：全选空洞骑士本地列表当前可见项（与 `local_filtered()` 完全同一批）。
    pub fn select_all_local(&mut self) -> bool {
        let names: Vec<String> = self
            .local_filtered()
            .into_iter()
            .map(|m| m.name.clone())
            .collect();
        if names.is_empty() {
            return false;
        }
        self.local_selected = names.clone();
        self.local_anchor = Some(0);
        self.selected_local = names.first().cloned();
        true
    }

    /// 在线目录里出现过的全部 tag（去重、排序），用于 tag 筛选下拉菜单。
    pub fn online_tags(&self) -> Vec<String> {
        let mut tags = std::collections::BTreeSet::new();
        for m in &self.online.mods {
            for tag in m.tags.split(';') {
                let tag = tag.trim();
                if !tag.is_empty() {
                    tags.insert(tag.to_string());
                }
            }
        }
        tags.into_iter().collect()
    }

    pub fn online_filtered(&self) -> Vec<&net::OnlineMod> {
        let query = self.online.query.trim().to_lowercase();
        let mut result: Vec<_> = self
            .online
            .mods
            .iter()
            .filter(|m| {
                query.is_empty()
                    || m.name.to_lowercase().contains(&query)
                    || m.name_cn.to_lowercase().contains(&query)
                    || m.summary().to_lowercase().contains(&query)
            })
            .collect();
        if !self.online_included_tags.is_empty() {
            result.retain(|m| {
                self.online_included_tags
                    .iter()
                    .any(|tag| m.tags.split(';').any(|t| t.trim() == tag))
            });
        }
        if !self.online_excluded_tags.is_empty() {
            result.retain(|m| {
                !self
                    .online_excluded_tags
                    .iter()
                    .any(|tag| m.tags.split(';').any(|t| t.trim() == tag))
            });
        }
        if self.online_install_filter != OnlineInstallFilter::All {
            let filter = self.online_install_filter;
            result.retain(|m| self.hollow_install_status(&m.name) == filter);
        }
        if self.favorites_only {
            result.retain(|m| self.is_favorite(&Self::hk_favorite_key(&m.name)));
        }
        result.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        result
    }

    /// 空洞骑士在线项的安装状态：有更新优先算作「有更新」，与列表按钮口径一致。
    /// 只读已扫描的本地 Mod，不读 metadata 文件，避免给每项反复做磁盘 IO。
    fn hollow_install_status(&self, name: &str) -> OnlineInstallFilter {
        let Some(local) = self.local_mod(name) else {
            return OnlineInstallFilter::NotInstalled;
        };
        let outdated = self
            .online
            .mods
            .iter()
            .find(|m| name_key(&m.name) == name_key(name))
            .and_then(|m| hollow_update_for(local, &m.version));
        if outdated.is_some() {
            OnlineInstallFilter::Outdated
        } else {
            OnlineInstallFilter::Installed
        }
    }

    /// 顺序固定为 [全部, 已安装, 未安装, 有更新]，与 OnlineInstallFilter::ALL 对齐。
    pub fn online_install_counts(&self) -> [usize; 4] {
        let mut counts = [self.online.mods.len(), 0, 0, 0];
        for m in &self.online.mods {
            match self.hollow_install_status(&m.name) {
                OnlineInstallFilter::Installed => counts[1] += 1,
                OnlineInstallFilter::NotInstalled => counts[2] += 1,
                OnlineInstallFilter::Outdated => counts[3] += 1,
                OnlineInstallFilter::All => {}
            }
        }
        counts
    }

    pub fn online_install_labels(&self) -> [String; 4] {
        install_filter_labels(self.online_install_counts())
    }

    pub fn selected_online(&self) -> Option<&net::OnlineMod> {
        let filtered = self.online_filtered();
        filtered
            .get(self.online.selected.min(filtered.len().saturating_sub(1)))
            .copied()
    }

    fn local_mod(&self, name: &str) -> Option<&mods::LocalMod> {
        let key = name_key(name);
        self.local_mods
            .iter()
            .find(|m| name_key(&m.name) == key)
    }

    /// 下载任务用在线 Mod 名做 key；本地目录名可能只是大小写/空格不同，
    /// 本地行要显示进度时必须按同样的归一化规则查。
    pub fn online_task_for(&self, name: &str) -> Option<&DownloadTask> {
        let key = name_key(name);
        self.online
            .tasks
            .iter()
            .find(|(task_name, _)| name_key(task_name) == key)
            .map(|(_, task)| task)
    }

    /// 当前 Mod 在下载队列里的位置 (第几个, 总数)，用于进度胶囊的 `2/4` 序号。
    pub fn online_task_position(&self, name: &str) -> (usize, usize) {
        let key = name_key(name);
        let ordered: Vec<&String> = self
            .online
            .task_order
            .iter()
            .filter(|k| self.online.tasks.contains_key(*k))
            .collect();
        let total = ordered.len().max(self.online.tasks.len()).max(1);
        let pos = ordered
            .iter()
            .position(|k| name_key(k) == key)
            .map(|i| i + 1)
            .unwrap_or(1);
        (pos, total)
    }

    /// 丝之歌下载任务在队列里的位置 (第几个, 总数)。
    pub fn silk_task_position(&self, key: &str) -> (usize, usize) {
        let target = key.trim().to_ascii_lowercase();
        let ordered: Vec<&String> = self
            .silk
            .task_order
            .iter()
            .filter(|k| self.silk.tasks.contains_key(*k))
            .collect();
        let total = ordered.len().max(self.silk.tasks.len()).max(1);
        let pos = ordered
            .iter()
            .position(|k| k.trim().to_ascii_lowercase() == target)
            .map(|i| i + 1)
            .unwrap_or(1);
        (pos, total)
    }

    /// 本地已装的同名 Mod（忽略大小写/空格/连字符），给「已安装 / 重新安装」用。
    pub fn installed_version(&self, name: &str) -> Option<String> {
        self.local_mod(name).map(|m| m.version.clone())
    }

    /// 丝之歌在线页的“已安装”判定：安装记录 key 就是 `namespace-name`。
    /// 用不区分大小写的完整 key 匹配，避免同名 Mod 或只比名字造成误判。
    pub fn silk_installed_version(&self, key: &str) -> Option<String> {
        let target = key.trim().to_ascii_lowercase();
        self.silk
            .installed
            .iter()
            .find(|record| record.key.trim().eq_ignore_ascii_case(&target))
            .map(|record| record.version.clone())
    }

    /// 丝之歌 Thunderstore 包是否有新版本；返回在线的新版本号。
    /// 一键安装按版本号比较；手动安装的记录按名字匹配到在线包就无条件给更新按钮。
    pub fn silk_update_for(&self, key: &str) -> Option<String> {
        let target = key.trim().to_ascii_lowercase();
        if target.is_empty() {
            return None;
        }
        let online = self
            .silk
            .mods
            .iter()
            .find(|m| m.key().eq_ignore_ascii_case(&target))
            .or_else(|| {
                self.silk
                    .detail
                    .as_ref()
                    .filter(|m| m.key().eq_ignore_ascii_case(&target))
            })?;
        if let Some(record) = self
            .silk
            .installed
            .iter()
            .find(|record| record.key.trim().eq_ignore_ascii_case(&target))
        {
            if self.silk_record_is_manual(record) {
                return Some(online.version.clone());
            }
            return update_version_for(&record.version, "", &online.version, "");
        }
        if self.silk_manual_record(&self.silk.installed, online).is_some() {
            return Some(online.version.clone());
        }
        None
    }

    /// 丝之歌在线项的安装状态，口径与列表上的“更新 / 已安装 / 安装”按钮一致。
    fn silk_install_status(&self, key: &str) -> OnlineInstallFilter {
        let target = key.trim().to_ascii_lowercase();
        let online = self
            .silk
            .mods
            .iter()
            .find(|m| m.key().eq_ignore_ascii_case(&target))
            .or_else(|| {
                self.silk
                    .detail
                    .as_ref()
                    .filter(|m| m.key().eq_ignore_ascii_case(&target))
            });
        let Some(online) = online else {
            // 没有在线包可匹配时，手动安装只能按已安装显示。
            return if self
                .silk
                .installed
                .iter()
                .any(|record| record.key.trim().eq_ignore_ascii_case(&target))
            {
                OnlineInstallFilter::Installed
            } else {
                OnlineInstallFilter::NotInstalled
            };
        };
        if let Some(record) = self
            .silk
            .installed
            .iter()
            .find(|record| record.key.trim().eq_ignore_ascii_case(&target))
        {
            return if self.silk_record_is_manual(record)
                || update_version_for(&record.version, "", &online.version, "").is_some()
            {
                OnlineInstallFilter::Outdated
            } else {
                OnlineInstallFilter::Installed
            };
        }
        if self.silk_manual_record(&self.silk.installed, online).is_some() {
            OnlineInstallFilter::Outdated
        } else {
            OnlineInstallFilter::NotInstalled
        }
    }

    /// 顺序固定为 [全部, 已安装, 未安装, 有更新]，与 OnlineInstallFilter::ALL 对齐。
    pub fn silk_install_counts(&self) -> [usize; 4] {
        let mut counts = [self.silk.mods.len(), 0, 0, 0];
        for m in &self.silk.mods {
            match self.silk_install_status(&m.key()) {
                OnlineInstallFilter::Installed => counts[1] += 1,
                OnlineInstallFilter::NotInstalled => counts[2] += 1,
                OnlineInstallFilter::Outdated => counts[3] += 1,
                OnlineInstallFilter::All => {}
            }
        }
        counts
    }

    pub fn silk_install_labels(&self) -> [String; 4] {
        install_filter_labels(self.silk_install_counts())
    }

    /// 丝之歌列表的搜索 / 分类 / 安装状态总过滤，供页面和虚拟列表共用。
    pub fn silk_filtered(&self) -> Vec<&thunderstore::ThunderMod> {
        let mut result = self.silk.filtered();
        if self.silk_install_filter != OnlineInstallFilter::All {
            let filter = self.silk_install_filter;
            result.retain(|m| self.silk_install_status(&m.key()) == filter);
        }
        if self.favorites_only {
            result.retain(|m| self.is_favorite(&Self::silk_favorite_key(&m.key())));
        }
        result
    }

    /// 安装时写入 metadata 的安装包哈希。更新判定优先看它：
    /// `version` 是按目录当时声明的版本写的，遇到分享包过期时会说谎。
    pub fn installed_package_sha256(&self, name: &str) -> Option<String> {
        if self.game_path.trim().is_empty() {
            return None;
        }
        mods::metadata_for(&self.game_path, name)
            .map(|(_, sha, _, _)| sha)
            .filter(|sha| !sha.trim().is_empty())
    }

    /// 列表第二行用的中文名；没有中文名时留空。
    pub fn local_cn_name(&self, name: &str) -> String {
        let key = name_key(name);
        self.online
            .mods
            .iter()
            .find(|mod_info| name_key(&mod_info.name) == key)
            .map(|mod_info| {
                if mod_info.name_cn.is_empty() || mod_info.name_cn == mod_info.name {
                    String::new()
                } else {
                    mod_info.name_cn.clone()
                }
            })
            .unwrap_or_default()
    }

    /// 本地 Mod 的简介：从在线目录按名字匹配，没收录时留空。
    pub fn local_summary(&self, name: &str) -> String {
        let key = name_key(name);
        self.online
            .mods
            .iter()
            .find(|mod_info| name_key(&mod_info.name) == key)
            .map(|mod_info| mod_info.summary().to_string())
            .unwrap_or_default()
    }

    /// 在线目录里同名 Mod 的仓库地址；本地详情缺 README 时用它兜底拉取 GitHub README。
    pub fn online_repository_for(&self, name: &str) -> String {
        let key = name_key(name);
        self.online
            .mods
            .iter()
            .find(|mod_info| name_key(&mod_info.name) == key)
            .map(|mod_info| mod_info.repository.clone())
            .unwrap_or_default()
    }

    pub fn has_installed(&self, name: &str) -> bool {
        self.local_mod(name).is_some()
    }

    /// 在线目录里同名 Mod 的下标（完整目录，不受搜索词影响）。
    /// 调用方如果要跳过去，记得先清空 `online.query`，因为 `online.selected` 用的是过滤后的下标。
    pub fn online_index_of(&self, name: &str) -> Option<usize> {
        let key = name_key(name);
        self.online
            .mods
            .iter()
            .position(|m| name_key(&m.name) == key)
    }

    /// 本地的 `name` 在在线目录里有更新版本时返回在线版本号。
    /// 手动安装的 Mod 没有版本元数据：只要名字能匹配到在线目录，就无条件给更新按钮。
    /// 目录没拉 / 名字对不上都返回 `None`。
    pub fn online_update_for(&self, name: &str) -> Option<String> {
        let key = name_key(name);
        let online = self
            .online
            .mods
            .iter()
            .find(|m| name_key(&m.name) == key)?;
        let local = self.local_mod(name)?;
        hollow_update_for(local, &online.version)
    }

    pub(crate) fn next_dialog_id(&mut self) -> u64 {
        self.dialog_seq = self.dialog_seq.wrapping_add(1);
        self.dialog_seq
    }

    fn set_dialog(
        &mut self,
        id: u64,
        title: impl Into<String>,
        body: impl Into<String>,
        danger: bool,
        confirm_label: Option<String>,
        action: DialogAction,
    ) {
        self.dialog = Some(Dialog {
            id,
            title: title.into(),
            body: body.into(),
            danger,
            confirm_label,
            action,
            choices: Vec::new(),
        });
    }

    pub fn show_error(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let body = body.into();
        self.log_error(body.clone());
        let id = self.next_dialog_id();
        self.set_dialog(id, title, body, true, None, DialogAction::Dismiss);
    }

    #[allow(dead_code)]
    pub fn show_info(&mut self, title: impl Into<String>, body: impl Into<String>) {
        let id = self.next_dialog_id();
        self.set_dialog(id, title, body, false, None, DialogAction::Dismiss);
    }

    /// 提示框 + 二维码，只有「知道了」关闭按钮（检查更新用）。
    #[allow(dead_code)]
    pub fn show_link(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        url: impl Into<String>,
    ) {
        let id = self.next_dialog_id();
        self.set_dialog(id, title, body, false, None, DialogAction::ShowQr(url.into()));
    }

    /// 点击检查更新时立刻显示的加载弹窗，返回本次弹窗 id。
    pub fn begin_update_check(&mut self) -> u64 {
        let id = self.next_dialog_id();
        self.set_dialog(
            id,
            "检查更新",
            "正在检查更新…",
            false,
            None,
            DialogAction::CheckUpdate,
        );
        id
    }

    /// 异步结果回来时确认弹窗还在；用户已关闭或打开了别的弹窗就不复活。
    pub fn is_update_dialog(&self, id: u64) -> bool {
        self.dialog.as_ref().map_or(false, |dialog| {
            dialog.id == id && matches!(dialog.action, DialogAction::CheckUpdate)
        })
    }

    pub fn finish_update_check_info(&mut self, id: u64, title: impl Into<String>, body: impl Into<String>) {
        if !self.is_update_dialog(id) {
            return;
        }
        self.set_dialog(id, title, body, false, None, DialogAction::Dismiss);
    }

    pub fn finish_update_check_error(&mut self, id: u64, body: impl Into<String>) {
        if !self.is_update_dialog(id) {
            return;
        }
        let body = body.into();
        self.log_error(body.clone());
        self.set_dialog(id, "检查更新失败", body, true, None, DialogAction::Dismiss);
    }

    pub fn finish_update_check_link(
        &mut self,
        id: u64,
        title: impl Into<String>,
        body: impl Into<String>,
        url: impl Into<String>,
    ) {
        if !self.is_update_dialog(id) {
            return;
        }
        self.set_dialog(id, title, body, false, None, DialogAction::ShowQr(url.into()));
    }

    /// 启动静默检查发现新版本时直接打开更新窗口；无版本不调用。
    pub fn show_update_available(&mut self, body: impl Into<String>, url: Option<String>) {
        let id = self.next_dialog_id();
        let action = url
            .filter(|url| !url.trim().is_empty())
            .map(DialogAction::ShowQr)
            .unwrap_or(DialogAction::Dismiss);
        self.set_dialog(id, "发现新版本", body, false, None, action);
    }
}

/// 名字比较键：忽略大小写、空格、连字符、下划线，中文原样保留。
pub fn name_key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 版本号比较：按 `.` 分段数值比大小，缺的段按 0 算。
/// `1.1.1.0 > 1.1.0.0`、`1.5.16.2 > 1.5.9.0`（字符串直接比会把后者判反）。
pub fn version_gt(a: &str, b: &str) -> bool {
    let parse = |text: &str| -> Vec<u64> {
        text.trim()
            .trim_start_matches(['v', 'V'])
            .split(['.', '-', '_'])
            .map(|part| {
                part.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (left, right) = (parse(a), parse(b));
    for i in 0..left.len().max(right.len()) {
        let l = left.get(i).copied().unwrap_or(0);
        let r = right.get(i).copied().unwrap_or(0);
        if l != r {
            return l > r;
        }
    }
    false
}

/// 空洞骑士的更新判定：手动安装没有版本元数据，只要在线目录按名字匹配到，
/// 就无条件返回在线版本，让界面显示「更新」；一键安装仍按版本号比较。
fn hollow_update_for(local: &mods::LocalMod, online_version: &str) -> Option<String> {
    if local.source == mods::ModSource::Manual {
        Some(online_version.to_string())
    } else {
        update_version_for(&local.version, "", online_version, "")
    }
}

impl AppState {
    /// 重建安装来源缓存：只在 installed 快照变化时调用一次。
    /// effective_source 要读文件算 SHA256，放进渲染路径会随每次 cx.notify 触发读盘风暴。
    pub fn rebuild_silk_sources(&mut self) {
        let path = self.silksong_game_path.trim();
        self.silk.source_manual = self
            .silk
            .installed
            .iter()
            .filter(|record| {
                if path.is_empty() {
                    thunderstore::install_source(record) == mods::ModSource::Manual
                } else {
                    thunderstore::effective_source(std::path::Path::new(path), record)
                        == mods::ModSource::Manual
                }
            })
            .map(|record| record.key.trim().to_ascii_lowercase())
            .collect();
    }

    /// 渲染路径专用：只读缓存，绝不读盘算哈希。
    /// 缓存尚未建立时退回不读文件的 key 口径（local-* / 手动安装命名空间）。
    pub fn silk_effective_source(&self, record: &thunderstore::InstalledRecord) -> mods::ModSource {
        if self
            .silk
            .source_manual
            .contains(&record.key.trim().to_ascii_lowercase())
        {
            mods::ModSource::Manual
        } else {
            thunderstore::install_source(record)
        }
    }

    fn silk_record_is_manual(&self, record: &thunderstore::InstalledRecord) -> bool {
        self.silk_effective_source(record) == mods::ModSource::Manual
    }

    /// 丝之歌手动安装的记录 key 是 `local-*` / `local-dir-*` / `local-dll-*`，
    /// 无法和在线的 `namespace-name` 对齐；按名字归一化匹配，供更新按钮使用。
    fn silk_manual_record<'a>(
        &self,
        installed: &'a [thunderstore::InstalledRecord],
        online: &thunderstore::ThunderMod,
    ) -> Option<&'a thunderstore::InstalledRecord> {
        let key = name_key(&online.name);
        installed
            .iter()
            .find(|record| self.silk_record_is_manual(record) && name_key(&record.name) == key)
    }
}

/// 判断在线是否比本地新：只看版本号是否真的变大。
///
/// 以前把「安装包 SHA256 不同」也当成更新，但线上目录换过哈希口径后，
/// 版本明明一样却会全员显示「待更新」。哈希只保留作调试信息，不参与判定；
/// 本地没登记版本时也不能凭空判更新。
pub fn update_version_for(
    local_version: &str,
    _local_sha: &str,
    online_version: &str,
    _online_sha: &str,
) -> Option<String> {
    let local = local_version.trim();
    let online = online_version.trim();
    if local.is_empty() || online.is_empty() {
        return None;
    }
    if version_gt(online, local) {
        Some(online.to_string())
    } else {
        None
    }
}

/// 界面显示用：有更新时写成 `v旧 → v新`，否则只显示本地版本。
pub fn version_transition(local_version: &str, update: Option<&str>) -> String {
    let local = local_version.trim();
    match update.map(str::trim).filter(|v| !v.is_empty()) {
        // 有更新就写成「旧 → 新」；包哈希不符但版本号相同时也保留箭头，
        // 让「装错包/过期包」这件事在界面上可见。
        Some(next) if !local.is_empty() => format!("v{local} → v{next}"),
        Some(next) => format!("v{next}"),
        None if local.is_empty() => "未登记".to_string(),
        None => format!("v{local}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        download_item_name, download_package_start, format_size, install_filter_labels,
        update_version_for, version_gt, version_transition, AppState, DetailTarget, DialogAction,
        DownloadTask, Filter, Game, LocalSort, Mode, OnlineInstallFilter, Page, SilkOrdering,
        SilkState, SilkTranslateField, MODPACKS_SECTION_UUID,
    };
    use crate::backend::mods::LocalMod;
    use crate::backend::profiles;
    use crate::backend::thunderstore::{InstalledFile, InstalledRecord, ThunderMod};

    #[test]
    fn favorite_keys_are_prefixed_and_normalized() {
        assert_eq!(AppState::hk_favorite_key("Some-Mod_Name"), "hk:somemodname");
        assert_eq!(AppState::silk_favorite_key("Team-Arb"), "silk:Team-Arb");
    }

    #[test]
    fn favorites_only_filters_both_games_without_crossing() {
        fn online(name: &str) -> crate::backend::net::OnlineMod {
            crate::backend::net::OnlineMod {
                name: name.into(),
                name_cn: String::new(),
                version: String::new(),
                desc_cn: String::new(),
                desc_en: String::new(),
                tags: String::new(),
                link: String::new(),
                repository: String::new(),
                dependencies: Vec::new(),
                integrations: Vec::new(),
                sha256: String::new(),
                download_name: String::new(),
            }
        }
        let mut state = AppState::load();
        state.online.mods = vec![online("Alpha"), online("Beta")];
        state.favorites.insert(AppState::hk_favorite_key("Alpha"));
        state.favorites_only = true;
        let names: Vec<&str> = state.online_filtered().iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha"]);

        // 同名的丝之歌条目不应被 HK 的收藏带出来。
        state.game = Some(Game::Silksong);
        state.silk.mods = vec![ThunderMod {
            namespace: "Team".into(),
            name: "Alpha".into(),
            ..Default::default()
        }];
        let silk_keys: Vec<String> = state.silk_filtered().iter().map(|m| m.key()).collect();
        assert!(silk_keys.is_empty());
    }

    #[test]
    fn hollow_online_tags_use_include_and_exclude_sets() {
        fn online(name: &str, tags: &str) -> crate::backend::net::OnlineMod {
            crate::backend::net::OnlineMod {
                name: name.into(),
                name_cn: String::new(),
                version: String::new(),
                desc_cn: String::new(),
                desc_en: String::new(),
                tags: tags.into(),
                link: String::new(),
                repository: String::new(),
                dependencies: Vec::new(),
                integrations: Vec::new(),
                sha256: String::new(),
                download_name: String::new(),
            }
        }

        let mut state = AppState::load();
        state.online.mods = vec![
            online("A", "Boss; Tool"),
            online("B", "Tool"),
            online("C", "Cosmetic"),
        ];
        let names = |s: &AppState| {
            let mut names: Vec<String> = s
                .online_filtered()
                .iter()
                .map(|m| m.name.clone())
                .collect();
            names.sort();
            names
        };

        state.online_included_tags = vec!["Tool".into()];
        assert_eq!(names(&state), vec!["A".to_string(), "B".to_string()]);

        // 排除优先：同一 Mod 被排除的标签命中后必须消失。
        state.online_excluded_tags = vec!["Boss".into()];
        assert_eq!(names(&state), vec!["B".to_string()]);

        state.online_included_tags.clear();
        state.online_excluded_tags.clear();
        assert_eq!(names(&state).len(), 3);
    }

    #[test]
    fn version_compare_is_numeric_per_segment() {
        assert!(version_gt("1.1.1.0", "1.1.0.0"));
        // 字符串比较会把 1.5.16 判成小于 1.5.9
        assert!(version_gt("1.5.16.2", "1.5.9.0"));
        assert!(!version_gt("1.5.9.0", "1.5.16.2"));
        assert!(!version_gt("2.0.0.0", "2.0.0.0"));
        assert!(version_gt("v2.0.1", "2.0.0"));
        assert!(version_gt("1.0", ""));
        assert!(!version_gt("", "1.0"));
    }

    #[test]
    fn log_dock_starts_collapsed() {
        let state = AppState::load();
        assert!(!state.log_open, "日志坞必须默认收起，由用户手动展开");
    }

    #[test]
    fn detail_drawer_starts_closed_and_clicking_same_item_closes_it() {
        let mut state = AppState::load();
        assert!(state.detail_target.is_none());

        let alpha = DetailTarget::HollowLocal("Alpha".into());
        state.toggle_detail(alpha.clone());
        assert_eq!(state.detail_target, Some(alpha.clone()));
        assert!(state.is_detail_target(&alpha));

        let beta = DetailTarget::SilkOnline("team-Beta".into());
        state.toggle_detail(beta.clone());
        assert_eq!(state.detail_target, Some(beta.clone()));
        assert!(!state.is_detail_target(&alpha));

        state.toggle_detail(beta.clone());
        assert!(state.detail_target.is_none());

        state.toggle_detail(alpha.clone());
        state.close_detail();
        assert!(state.detail_target.is_none());
    }

    #[test]
    fn background_silk_refresh_keeps_unrelated_detail_open() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-silk-refresh-detail-{}-{nanos}",
            std::process::id()
        ));
        let mut state = AppState::load();
        state.silksong_game_path = root.to_string_lossy().into_owned();
        state.silk.installed.clear();

        for target in [
            DetailTarget::HollowOnline("Dash".into()),
            DetailTarget::HollowLocal("Dash".into()),
            DetailTarget::SilkOnline("team-Dash".into()),
        ] {
            state.detail_target = Some(target.clone());
            state.refresh_silk_installed();
            assert_eq!(
                state.detail_target,
                Some(target),
                "后台刷新丝之歌插件不能关掉其它详情"
            );
        }

        state.detail_target = Some(DetailTarget::SilkLocal("team-missing".into()));
        state.refresh_silk_installed();
        assert!(
            state.detail_target.is_none(),
            "当前丝之歌本地详情对应的插件消失时才应收起"
        );
    }

    #[test]
    fn multi_select_mode_closes_detail_and_clears_selection_on_exit() {
        let mut state = AppState::load();
        state.detail_target = Some(DetailTarget::HollowLocal("Alpha".into()));
        state.local_selected = vec!["Alpha".into()];
        state.silk.local_selected = vec!["team-Alpha".into()];

        state.set_multi_select_mode(true);
        assert!(state.multi_select_mode);
        assert!(state.detail_target.is_none());
        assert_eq!(state.local_selected, vec!["Alpha".to_string()]);

        state.set_multi_select_mode(false);
        assert!(!state.multi_select_mode);
        assert!(state.local_selected.is_empty());
        assert!(state.silk.local_selected.is_empty());
    }

    #[test]
    fn download_pill_counts_dependencies_and_shows_dependency_name() {
        let mut task = DownloadTask {
            label: "Lost Artifacts".into(),
            stage: "下载中".into(),
            current: "Lost Artifacts".into(),
            plan: vec!["Scrimble".into(), "Lost Artifacts".into()],
            plan_index: 0,
            done: 0,
            total: 100,
            paused: false,
            control: Default::default(),
        };
        // 计划送到之前退回队列位置。
        task.plan.clear();
        assert_eq!(task.pill_position((2, 5)), (2, 5));
        // 计划里有前置依赖时，总数把依赖一起算进去；还没开始下载时是第 1 个包。
        task.plan = vec!["Scrimble".into(), "Lost Artifacts".into()];
        assert_eq!(task.pill_position((1, 1)), (1, 2));
        // 依赖开始下载：胶囊里显示依赖名，序号停在依赖上。
        task.note_package_start("Scrimble");
        assert_eq!(task.current_name(), "Scrimble");
        assert_eq!(task.pill_position((1, 1)), (1, 2));
        // 本体开始下载：序号走到最后一个。
        task.note_package_start("Lost Artifacts");
        assert_eq!(task.current_name(), "Lost Artifacts");
        assert_eq!(task.pill_position((1, 1)), (2, 2));
        // 没有包名时退回任务自己的名字。
        task.current = String::new();
        assert_eq!(task.current_name(), "Lost Artifacts");
        // 「正在准备」只是解析阶段，不算某个包开始下载。
        assert_eq!(download_package_start("正在准备 Lost Artifacts…"), None);
        assert_eq!(
            download_package_start("正在下载 Lost Artifacts v1.1.1…"),
            Some("Lost Artifacts".into())
        );
        assert_eq!(
            download_package_start("开始下载 BepInExPack v5.4.1900"),
            Some("BepInExPack".into())
        );
    }

    #[test]
    fn download_task_reports_own_progress_and_size_text() {
        let mut task = DownloadTask {
            label: "Alpha".into(),
            stage: "下载中".into(),
            current: "Alpha".into(),
            plan: Vec::new(),
            plan_index: 0,
            done: 50,
            total: 100,
            paused: false,
            control: Default::default(),
        };
        assert_eq!(task.percent(), 50);
        assert_eq!(task.stage_text(), "下载中");
        assert_eq!(task.progress_text(), "下载中 · Alpha");
        assert_eq!(task.status_text(), "下载中 · 50%");
        assert_eq!(download_item_name("开始下载 BepInExPack v5.4.1900"), Some("BepInExPack".into()));
        assert_eq!(download_item_name("正在下载 Custom Knight v2.3.0…"), Some("Custom Knight".into()));
        assert_eq!(download_item_name("接着安装依赖：BepInExPack"), Some("BepInExPack".into()));

        task.paused = true;
        assert_eq!(task.stage_text(), "已暂停");
        assert_eq!(task.progress_text(), "已暂停 · Alpha");
        assert_eq!(task.status_text(), "已暂停");

        assert_eq!(format_size(0), "未知大小");
        assert_eq!(format_size(2 * 1024), "2 KB");
        assert_eq!(format_size(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn current_game_path_is_selected_per_game() {
        let mut state = AppState::load();
        state.game_path = r"C:\Games\Hollow".to_string();
        state.silksong_game_path = r"D:\Games\Silksong".to_string();

        state.game = Some(Game::Hollow);
        state.mode = Some(Mode::ModdingApi);
        assert_eq!(state.current_game_path(), r"C:\Games\Hollow");

        state.game = Some(Game::Silksong);
        state.mode = Some(Mode::BepInEx);
        assert_eq!(state.current_game_path(), r"D:\Games\Silksong");
    }

    #[test]
    fn switching_game_keeps_page_and_switches_mode() {
        let mut state = AppState::load();
        state.page = Page::Online;

        state.switch_game(Game::Silksong);
        assert_eq!(state.page, Page::Online);
        assert!(state.is_silksong());
        assert_eq!(state.mode, Some(Mode::BepInEx));

        state.switch_game(Game::Hollow);
        assert_eq!(state.page, Page::Online);
        assert!(!state.is_silksong());
        assert_eq!(state.mode, Some(Mode::ModdingApi));
    }

    #[test]
    fn entering_silksong_preserves_cached_online_filters() {
        let mut state = AppState::load();
        let before = state.silk.mods.len();
        state.silk.mods.push(silk_test_mod("cached-mod", |_| {}));
        let with_probe = state.silk.mods.len();
        state.silk.query = "cached".to_string();
        state.enter(Game::Silksong, Mode::BepInEx);
        assert_eq!(state.silk.mods.len(), with_probe);
        assert!(state.silk.mods.len() > before);
        assert_eq!(state.silk.query, "cached");
    }

    #[test]
    fn update_detection_ignores_package_sha256_when_version_unchanged() {
        // 线上目录换过哈希口径：版本相同但哈希不同，不能再全员误报待更新。
        assert_eq!(
            update_version_for(
                "3.42.0.0",
                "C948266DCD1621EE6AC01F14AC22F32ACF8E8F92C6744F232514AA111D316547",
                "3.42.0.0",
                "ebcc591798d10f9a4de941573b2ccd56d3e53a98ed4a023a2bc6d01c6b914cfd",
            ),
            None
        );
        // 只有版本真的变大才提示。
        assert_eq!(
            update_version_for(
                "3.42.0.0",
                "C948266DCD1621EE6AC01F14AC22F32ACF8E8F92C6744F232514AA111D316547",
                "3.43.0.0",
                "ebcc591798d10f9a4de941573b2ccd56d3e53a98ed4a023a2bc6d01c6b914cfd",
            ),
            Some("3.43.0.0".to_string())
        );
    }

    #[test]
    fn update_detection_does_not_guess_when_local_version_missing() {
        assert_eq!(
            update_version_for("2.0.0.0", "", "2.0.1.1", ""),
            Some("2.0.1.1".to_string())
        );
        assert_eq!(update_version_for("2.0.1.1", "", "2.0.1.1", ""), None);
        assert_eq!(update_version_for("", "", "2.0.1.1", ""), None);
    }

    #[test]
    fn online_task_lookup_normalizes_local_folder_names() {
        let mut state = AppState::load();
        state.online.tasks.insert(
            "Pale Court".into(),
            DownloadTask {
                label: "Pale Court".into(),
                stage: "下载中".into(),
                current: "Pale Court".into(),
                plan: Vec::new(),
                plan_index: 0,
                done: 1,
                total: 2,
                paused: false,
                control: Default::default(),
            },
        );
        assert!(state.online_task_for("palecourt").is_some());
        assert!(state.online_task_for("Other-Mod").is_none());
    }

    #[test]
    fn manual_hollow_mod_gets_update_when_online_name_matches() {
        let mut state = AppState::load();
        state.local_mods = vec![LocalMod {
            name: "Alpha".into(),
            enabled: true,
            is_dir: true,
            version: String::new(),
            source: crate::backend::mods::ModSource::Manual,
        }];
        state.online.mods = vec![crate::backend::net::OnlineMod {
            name: "Alpha".into(),
            version: "2.0".into(),
            ..Default::default()
        }];
        assert_eq!(state.online_update_for("Alpha"), Some("2.0".into()));
        assert_eq!(state.online_install_counts()[3], 1);

        state.online.mods[0].name = "Beta".into();
        assert_eq!(state.online_update_for("Alpha"), None);
        assert_eq!(state.online_install_counts()[3], 0);
    }

    #[test]
    fn overwritten_silk_install_gets_update_even_with_same_version() {
        let mut state = AppState::load();
        let root = std::env::temp_dir().join(format!(
            "km-silk-overwritten-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let rel = "BepInEx/plugins/Alpha/main.dll";
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"manual overwrite").unwrap();
        state.silksong_game_path = root.to_string_lossy().to_string();
        state.silk.installed = vec![InstalledRecord {
            key: "team-alpha".into(),
            name: "Alpha".into(),
            namespace: "team".into(),
            version: "1.0".into(),
            files: vec![InstalledFile {
                rel: rel.into(),
                sha256: "NOT-THE-ORIGINAL-HASH".into(),
            }],
            ..Default::default()
        }];
        state.rebuild_silk_sources();
        state.silk.mods = vec![ThunderMod {
            namespace: "team".into(),
            name: "Alpha".into(),
            version: "1.0".into(),
            ..Default::default()
        }];
        assert_eq!(state.silk_update_for("team-alpha"), Some("1.0".into()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn app_state_load_builds_source_cache_once() {
        let src = include_str!("state.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let start = code
            .find("pub fn load() -> Self")
            .expect("应有 AppState::load");
        let end = code.find("pub fn log(").expect("应能定位 load 末尾");
        assert!(
            code[start..end].contains("state.rebuild_silk_sources()"),
            "启动时要算好来源缓存，不能等首次刷新才让徽标/更新按钮变正确"
        );
    }

    #[test]
    fn silk_source_cache_avoids_rehashing_on_render() {
        use sha2::{Digest, Sha256};

        let mut state = AppState::load();
        let root = std::env::temp_dir().join(format!("km-source-cache-{}", std::process::id()));
        let rel = "BepInEx/plugins/Alpha/main.dll";
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"original").unwrap();
        let hash = format!("{:x}", Sha256::digest(b"original"));
        state.silksong_game_path = root.to_string_lossy().to_string();
        state.silk.installed = vec![InstalledRecord {
            key: "team-alpha".into(),
            name: "Alpha".into(),
            files: vec![InstalledFile {
                rel: rel.into(),
                sha256: hash,
            }],
            ..Default::default()
        }];

        // 缓存未建立时按 key 口径兜底，不算手动覆盖。
        assert_eq!(
            state.silk_effective_source(&state.silk.installed[0]),
            crate::backend::mods::ModSource::OneClick
        );
        state.rebuild_silk_sources();
        assert_eq!(
            state.silk_effective_source(&state.silk.installed[0]),
            crate::backend::mods::ModSource::OneClick
        );

        // 文件被手动覆盖后，渲染路径只读缓存，绝不重新读盘算哈希。
        std::fs::write(&path, b"overwritten").unwrap();
        assert_eq!(
            state.silk_effective_source(&state.silk.installed[0]),
            crate::backend::mods::ModSource::OneClick
        );
        // 只有显式刷新快照才反映磁盘变化。
        state.rebuild_silk_sources();
        assert_eq!(
            state.silk_effective_source(&state.silk.installed[0]),
            crate::backend::mods::ModSource::Manual
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manual_silk_mod_gets_update_when_online_name_matches() {
        let mut state = AppState::load();
        state.silk.installed = vec![InstalledRecord {
            key: "local-dir-Alpha".into(),
            name: "Alpha".into(),
            namespace: "手动安装".into(),
            ..Default::default()
        }];
        state.silk.mods = vec![ThunderMod {
            namespace: "Team".into(),
            name: "Alpha".into(),
            version: "2.0".into(),
            ..Default::default()
        }];
        assert_eq!(state.silk_update_for("Team-Alpha"), Some("2.0".into()));
        assert_eq!(state.silk_install_counts()[3], 1);

        state.silk.mods[0].name = "Beta".into();
        assert_eq!(state.silk_update_for("Team-Alpha"), None);
        assert_eq!(state.silk_install_counts()[3], 0);
    }

    #[test]
    fn version_transition_shows_old_and_new() {
        assert_eq!(
            version_transition("0.0.0", Some("0.0.1")),
            "v0.0.0 → v0.0.1"
        );
        assert_eq!(version_transition("", Some("0.0.1")), "v0.0.1");
        assert_eq!(
            version_transition("3.42.0.0", Some("3.42.0.0")),
            "v3.42.0.0 → v3.42.0.0"
        );
        assert_eq!(version_transition("1.0.0", None), "v1.0.0");
        assert_eq!(version_transition("", None), "未登记");
    }

    #[test]
    fn update_check_dialog_is_replaced_in_place() {
        let mut state = AppState::load();
        let id = state.begin_update_check();
        let dialog = state.dialog.as_ref().unwrap();
        assert_eq!(dialog.id, id);
        assert!(matches!(dialog.action, DialogAction::CheckUpdate));
        assert_eq!(dialog.body, "正在检查更新…");

        state.finish_update_check_info(id, "检查更新", "当前已是最新版本 v2.1.2。");
        assert!(!state.is_update_dialog(id));
        let dialog = state.dialog.as_ref().unwrap();
        assert_eq!(dialog.id, id);
        assert_eq!(dialog.body, "当前已是最新版本 v2.1.2。");
        assert!(matches!(dialog.action, DialogAction::Dismiss));
    }

    #[test]
    fn startup_update_window_opens_only_with_available_version() {
        let mut state = AppState::load();
        state.dialog = None;
        state.show_update_available(
            "新版本 v9.9.9",
            Some("https://example.com/KnightModder.exe".into()),
        );
        let dialog = state.dialog.as_ref().unwrap();
        assert_eq!(dialog.title, "发现新版本");
        assert_eq!(dialog.body, "新版本 v9.9.9");
        assert!(matches!(dialog.action, DialogAction::ShowQr(ref url) if url.contains("example.com")));

        state.dialog = None;
        state.show_update_available("新版本 v9.9.9", None);
        assert!(matches!(
            state.dialog.as_ref().unwrap().action,
            DialogAction::Dismiss
        ));
    }

    #[test]
    fn cancelled_update_check_does_not_reopen_dialog() {
        let mut state = AppState::load();
        let id = state.begin_update_check();
        state.dialog = None;
        state.finish_update_check_error(id, "检查更新失败：测试");
        assert!(state.dialog.is_none());
    }

    #[test]
    fn silk_detail_auto_loads_first_mod_without_click() {
        let mut state = SilkState::default();
        assert!(!state.should_auto_load_detail());

        state.mods = vec![silk_test_mod("Alpha", |_| {})];
        assert_eq!(state.auto_detail_key().as_deref(), Some("ns-Alpha"));
        assert!(state.should_auto_load_detail());

        state.detail_loading = true;
        assert!(!state.should_auto_load_detail());
        state.detail_loading = false;

        state.detail = Some(silk_test_mod("Alpha", |_| {}));
        assert!(!state.should_auto_load_detail());
        state.detail = None;

        // 旧选中项已不在列表里时，退回第一项，不能停在“选中但没有详情”。
        state.selected = Some("ns-Gone".into());
        assert_eq!(state.auto_detail_key().as_deref(), Some("ns-Alpha"));
        assert!(state.should_auto_load_detail());
    }

    #[test]
    fn silk_icon_urls_follow_filtered_order_not_raw_prefix() {
        let mut state = SilkState::default();
        state.ordering = SilkOrdering::MostDownloaded;
        let mut mods: Vec<_> = (0..200)
            .map(|i| silk_test_mod(&format!("Mod{i:03}"), |_| {}))
            .collect();
        mods[0] = silk_test_mod("ZzzLast", |_| {});
        mods[199] = silk_test_mod("AaaFirst", |m| {
            m.icon_url = "https://cdn/AaaFirst.png".into();
        });
        state.mods = mods;

        let urls = state.icon_urls(160);
        assert!(
            urls.iter().any(|u| u == "https://cdn/AaaFirst.png"),
            "当前排序下第一项必须被预取，不能只取原始数组前 160 项"
        );
    }

    #[test]
    fn silk_icon_urls_prefetch_all_when_limit_unbounded() {
        let mut state = SilkState::default();
        state.mods = (0..200)
            .map(|i| {
                silk_test_mod(&format!("Mod{i:03}"), |m| {
                    m.icon_url = format!("https://cdn/{i}.png");
                })
            })
            .collect();
        assert_eq!(state.icon_urls(usize::MAX).len(), 200);
    }

    #[test]
    fn silk_icon_urls_respects_prefetch_limit() {
        let mut state = SilkState::default();
        state.mods = (0..200)
            .map(|i| {
                silk_test_mod(&format!("Mod{i:03}"), |m| {
                    m.icon_url = format!("https://cdn/{i}.png");
                })
            })
            .collect();

        let urls = state.icon_urls(8);
        assert!(
            urls.len() <= 16,
            "限量预取不能把整张列表的封面都排进队列"
        );
        assert_eq!(urls.first().map(String::as_str), Some("https://cdn/0.png"));
        assert!(!urls.iter().any(|u| u == "https://cdn/199.png"));
    }

    fn silk_test_mod(name: &str, overrides: impl FnOnce(&mut ThunderMod)) -> ThunderMod {
        let mut m = ThunderMod {
            namespace: "ns".into(),
            name: name.into(),
            description: "普通模组".into(),
            ..Default::default()
        };
        overrides(&mut m);
        m
    }

    #[test]
    fn silk_search_runs_over_loaded_mods_without_network() {
        let mut state = SilkState::default();
        state.mods = vec![
            silk_test_mod("Alpha", |m| m.description = "增加背包格子".into()),
            silk_test_mod("Beta", |m| m.description = "其他功能".into()),
        ];
        state.query = "背包".into();
        let found = state.filtered();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Alpha");
    }

    #[test]
    fn silk_list_translation_pending_includes_names_and_descriptions() {
        let mut state = SilkState::default();
        state.mods = vec![silk_test_mod("Alpha", |m| {
            m.description = "增加背包格子".into()
        })];

        let pending = state.pending_list_translations();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].0, "ns-Alpha");
        assert_eq!(pending[0].1, SilkTranslateField::Name);
        assert_eq!(pending[0].2, "Alpha");
        assert_eq!(pending[1].1, SilkTranslateField::Description);
        assert_eq!(pending[1].2, "增加背包格子");

        state
            .translated_names
            .insert("ns-Alpha".into(), "阿尔法".into());
        let pending = state.pending_list_translations();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].1, SilkTranslateField::Description);
    }

    #[test]
    fn silk_local_filters_and_sort_match_thunderstore_rules() {
        let mut state = SilkState::default();
        state.mods = vec![
            silk_test_mod("Pinned", |m| {
                m.is_pinned = true;
                m.download_count = 1;
            }),
            silk_test_mod("Popular", |m| {
                m.download_count = 999;
                m.category_ids = vec![1683];
            }),
            silk_test_mod("Modpack", |m| m.category_ids = vec![1613]),
            silk_test_mod("Old", |m| m.is_deprecated = true),
            silk_test_mod("Adult", |m| m.nsfw = true),
        ];
        state.ordering = SilkOrdering::MostDownloaded;
        state.deprecated = true;
        state.nsfw = true;

        let names: Vec<_> = state.filtered().iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Pinned", "Popular", "Adult", "Modpack", "Old"]);

        state.included_categories = vec![1683];
        assert_eq!(state.filtered().len(), 1);
        state.included_categories.clear();
        state.excluded_categories = vec![1683];
        assert!(!state.filtered().iter().any(|m| m.name == "Popular"));
        state.excluded_categories.clear();

        state.section = MODPACKS_SECTION_UUID.into();
        assert_eq!(state.filtered().len(), 1);
        assert_eq!(state.filtered()[0].name, "Modpack");
        state.section.clear();

        state.deprecated = false;
        assert!(!state.filtered().iter().any(|m| m.name == "Old"));
        state.deprecated = true;
        assert!(state.filtered().iter().any(|m| m.name == "Old"));

        state.nsfw = false;
        assert!(!state.filtered().iter().any(|m| m.name == "Adult"));
        state.nsfw = true;
        assert!(state.filtered().iter().any(|m| m.name == "Adult"));
    }

    #[test]
    fn silk_local_installed_filter_matches_name_and_enabled_state() {
        let mut state = SilkState::default();
        state.installed = vec![
            InstalledRecord {
                key: "team-Alpha".into(),
                name: "Alpha".into(),
                namespace: "team".into(),
                version: "1.0.0".into(),
                folder: "Alpha".into(),
                installed_at: "2026-12-08".into(),
                framework: false,
                files: vec![],
                description: String::new(),
                readme: String::new(),
                enabled: true,
            },
            InstalledRecord {
                key: "team-BepInExPack".into(),
                name: "BepInExPack".into(),
                namespace: "team".into(),
                version: "5.0.0".into(),
                folder: "".into(),
                installed_at: "2026-12-07".into(),
                framework: true,
                files: vec![],
                description: String::new(),
                readme: String::new(),
                enabled: false,
            },
        ];

        assert_eq!(state.filtered_installed().len(), 2);
        state.local_query = "alpha".into();
        assert_eq!(state.filtered_installed().len(), 1);
        assert_eq!(state.filtered_installed()[0].name, "Alpha");

        state.local_query.clear();
        state.local_kind = 1;
        assert_eq!(state.filtered_installed().len(), 1);
        assert!(state.filtered_installed()[0].enabled);

        state.local_kind = 2;
        assert_eq!(state.filtered_installed().len(), 1);
        assert!(!state.filtered_installed()[0].enabled);
    }

    #[test]
    fn silk_local_sort_matches_hollow_options() {
        let mut state = SilkState::default();
        let record = |key: &str, name: &str, installed_at: &str| InstalledRecord {
            key: key.into(),
            name: name.into(),
            namespace: "team".into(),
            version: "1.0.0".into(),
            folder: name.into(),
            installed_at: installed_at.into(),
            framework: false,
            files: vec![],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        };
        state.installed = vec![
            record("team-Zulu", "Zulu", "2026-12-10"),
            record("team-Alpha", "Alpha", "2026-12-09"),
            record("team-Beta", "Beta", "2026-12-11"),
        ];

        assert_eq!(state.local_sort, LocalSort::Name);
        assert_eq!(
            state
                .filtered_installed()
                .into_iter()
                .map(|r| r.key.clone())
                .collect::<Vec<_>>(),
            ["team-Alpha", "team-Beta", "team-Zulu"]
        );

        state.local_sort = LocalSort::InstalledAt;
        assert_eq!(
            state
                .filtered_installed()
                .into_iter()
                .map(|r| r.key.clone())
                .collect::<Vec<_>>(),
            ["team-Beta", "team-Zulu", "team-Alpha"]
        );
    }

    #[test]
    fn hollow_ctrl_a_selects_only_visible_local_mods() {
        let mut state = AppState::load();
        state.hollow_profiles = vec![profiles::Profile::new("默认方案", "")];
        state.hollow_current_profile = "默认方案".into();
        state.hollow_profiles[0].mods = vec!["Alpha".into(), "Beta".into()];
        state.local_mods = vec![
            LocalMod {
                name: "Alpha".into(),
                enabled: true,
                is_dir: true,
                version: "1.0.0".into(),
                source: crate::backend::mods::ModSource::Manual,
            },
            LocalMod {
                name: "Beta".into(),
                enabled: false,
                is_dir: true,
                version: "2.0.0".into(),
                source: crate::backend::mods::ModSource::OneClick,
            },
        ];
        state.local_query.clear();
        state.local_filter = Filter::All;
        state.local_sort = LocalSort::Name;

        assert!(state.select_all_local());
        assert_eq!(state.local_selected, vec!["Alpha", "Beta"]);
        assert_eq!(state.local_anchor, Some(0));
        assert_eq!(state.selected_local.as_deref(), Some("Alpha"));

        state.local_query = "beta".into();
        assert!(state.select_all_local());
        assert_eq!(state.local_selected, vec!["Beta"]);

        state.local_query.clear();
        state.local_filter = Filter::Disabled;
        assert!(state.select_all_local());
        assert_eq!(state.local_selected, vec!["Beta"]);

        state.local_query = "nothing".into();
        assert!(!state.select_all_local());
    }

    #[test]
    fn local_list_follows_current_profile_and_new_mods_join_it() {
        let mut state = AppState::load();
        state.hollow_profiles = vec![
            profiles::Profile::new("默认方案", ""),
            profiles::Profile::new("纯净档", "不开 Mod"),
        ];
        state.hollow_profiles[0].mods = vec!["Alpha".into()];
        state.hollow_current_profile = "纯净档".into();
        state.hollow_applied_profile = "默认方案".into();
        state.local_mods = vec![
            LocalMod {
                name: "Alpha".into(),
                enabled: true,
                is_dir: true,
                version: "1.0.0".into(),
                source: crate::backend::mods::ModSource::Manual,
            },
            LocalMod {
                name: "Beta".into(),
                enabled: false,
                is_dir: true,
                version: "2.0.0".into(),
                source: crate::backend::mods::ModSource::OneClick,
            },
        ];

        // 新机制：Mods 目录联接只指向当前方案，扫描结果天然只属于当前方案，
        // 列表不再按名单过滤；归属判断也随目录走。
        assert_eq!(state.local_filtered().len(), 2);
        assert_eq!(state.profile_local_mods().len(), 2);

        // 新装的 Mod 仍会去重地补进当前方案名单（保留给旧数据与卡片缓存）。
        assert_eq!(state.claim_into_current(vec!["Beta".into()]), 1);
        assert_eq!(
            state.claim_into_current(vec!["Beta".into()]),
            0,
            "同一个 Mod 不应重复归属"
        );
        assert_eq!(state.hollow_profiles[1].mods, vec!["Beta".to_string()]);
        assert_eq!(
            state.current_hollow_profile().map(|p| p.name.as_str()),
            Some("纯净档")
        );
    }

    #[test]
    fn refresh_mods_does_not_preselect_first_mod() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-hollow-init-selection-{}-{nanos}",
            std::process::id()
        ));
        let mod_dir = root.join("hollow_knight_Data/Managed/Mods/Alpha");
        std::fs::create_dir_all(&mod_dir).unwrap();
        std::fs::write(mod_dir.join("Alpha.dll"), b"dll").unwrap();

        let mut state = AppState::load();
        state.game_path = root.to_string_lossy().into_owned();
        state.local_selected.clear();
        state.selected_local = None;
        state.detail_target = None;

        state.refresh_mods();

        assert_eq!(state.local_mods.len(), 1);
        assert_eq!(state.local_mods[0].name, "Alpha");
        assert!(
            state.local_selected.is_empty(),
            "启动时首项不能被默认选中"
        );
        assert!(state.detail_target.is_none());

        state.local_selected.push("Alpha".into());
        state.refresh_mods();
        assert_eq!(state.local_selected, vec!["Alpha".to_string()]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn silk_ctrl_a_selects_only_visible_installed_mods() {
        let mut state = SilkState::default();
        state.installed = vec![
            InstalledRecord {
                key: "team-Alpha".into(),
                name: "Alpha".into(),
                namespace: "team".into(),
                version: "1.0.0".into(),
                folder: "Alpha".into(),
                installed_at: "2026-12-08".into(),
                framework: false,
                files: vec![],
                description: String::new(),
                readme: String::new(),
                enabled: true,
            },
            InstalledRecord {
                key: "team-Beta".into(),
                name: "Beta".into(),
                namespace: "team".into(),
                version: "1.0.0".into(),
                folder: "Beta".into(),
                installed_at: "2026-12-08".into(),
                framework: false,
                files: vec![],
                description: String::new(),
                readme: String::new(),
                enabled: false,
            },
        ];

        assert!(state.select_all_local());
        assert_eq!(state.local_selected, vec!["team-Alpha", "team-Beta"]);
        assert_eq!(state.local_anchor, Some(0));
        assert_eq!(state.installed_selected.as_deref(), Some("team-Alpha"));

        state.local_query = "beta".into();
        assert!(state.select_all_local());
        assert_eq!(state.local_selected, vec!["team-Beta"]);

        state.local_query.clear();
        state.local_kind = 2;
        assert!(state.select_all_local());
        assert_eq!(state.local_selected, vec!["team-Beta"]);

        state.local_kind = 1;
        state.local_query = "nothing".into();
        assert!(!state.select_all_local());
    }

    #[test]
    fn silk_toggle_keeps_installed_order() {
        let mut state = SilkState::default();
        state.installed = vec![
            InstalledRecord {
                key: "team-Zulu".into(),
                name: "Zulu".into(),
                namespace: "team".into(),
                version: "1.0.0".into(),
                folder: "Zulu".into(),
                installed_at: "2026-12-08".into(),
                framework: false,
                files: vec![],
                description: String::new(),
                readme: String::new(),
                enabled: true,
            },
            InstalledRecord {
                key: "team-Alpha".into(),
                name: "Alpha".into(),
                namespace: "team".into(),
                version: "1.0.0".into(),
                folder: "Alpha".into(),
                installed_at: "2026-12-08".into(),
                framework: false,
                files: vec![],
                description: String::new(),
                readme: String::new(),
                enabled: false,
            },
        ];

        state.mark_installed_enabled(&["team-Alpha".into()], true);

        assert_eq!(
            state.installed.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            vec!["team-Zulu", "team-Alpha"]
        );
        assert!(state.installed[1].enabled);
    }

    #[test]
    fn silk_installed_badge_matches_full_key_not_partial_name() {
        let mut state = AppState::load();
        state.silk.installed = vec![InstalledRecord {
            key: "Team-Alpha".into(),
            name: "Alpha".into(),
            namespace: "Team".into(),
            version: "2.3.4".into(),
            folder: "Alpha".into(),
            installed_at: "2026-12-08".into(),
            framework: false,
            files: vec![],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        }];

        assert_eq!(
            state.silk_installed_version("team-alpha").as_deref(),
            Some("2.3.4")
        );
        assert_eq!(state.silk_installed_version("Alpha"), None);
        assert_eq!(state.silk_installed_version("team-beta"), None);
    }

    #[test]
    fn silk_update_detection_compares_installed_and_online_versions() {
        let mut state = AppState::load();
        state.silk.installed = vec![InstalledRecord {
            key: "Team-Alpha".into(),
            name: "Alpha".into(),
            namespace: "Team".into(),
            version: "1.0.0".into(),
            folder: "Alpha".into(),
            installed_at: "2026-12-08".into(),
            framework: false,
            files: vec![],
            description: String::new(),
            readme: String::new(),
            enabled: true,
        }];
        state.silk.mods = vec![
            ThunderMod {
                namespace: "Team".into(),
                name: "Alpha".into(),
                version: "1.1.0".into(),
                ..Default::default()
            },
            ThunderMod {
                namespace: "Team".into(),
                name: "Beta".into(),
                version: "9.9.9".into(),
                ..Default::default()
            },
        ];

        assert_eq!(state.silk_update_for("team-alpha").as_deref(), Some("1.1.0"));
        assert_eq!(state.silk_update_for("local-manual"), None);

        state.silk.mods[0].version = "1.0.0".into();
        assert_eq!(state.silk_update_for("Team-Alpha"), None);
        state.silk.mods[0].version = "0.9.0".into();
        assert_eq!(state.silk_update_for("Team-Alpha"), None);
    }

    #[test]
    fn online_install_filter_labels_keep_fixed_order() {
        assert_eq!(
            OnlineInstallFilter::ALL.map(|value| value.label()),
            ["全部", "已安装", "未安装", "有更新"]
        );
        assert_eq!(
            install_filter_labels([10, 2, 7, 1]),
            [
                "全部 10".to_string(),
                "已安装 2".to_string(),
                "未安装 7".to_string(),
                "有更新 1".to_string(),
            ]
        );
    }
}
