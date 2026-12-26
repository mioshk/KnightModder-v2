//! 在线 Mod 的下载与安装。
//!
//! 流程：
//! 1. 先算安装计划：目标 Mod + 它缺的在线依赖，依赖排在前面；
//! 2. 每个包先看本地 downloads/ 有没有可复用的缓存（sha 或文件名匹配），命中就不联网；
//! 3. 没缓存就下载目录里的 Link（GitHub release / raw 等自动走国内代理），不再走夸克；
//! 4. 下载完做 sha 校验（XML 里有 `<Sha256>` 时），再解压进 Mods 并写元数据。

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::backend::config;
use crate::backend::mods::{self, LocalMod};
use crate::backend::net::{self, DownloadControl, OnlineMod};
use crate::backend::{Msg, Reporter};

pub struct Installed {
    pub name: String,
    pub version: String,
}

/// 安装计划：依赖在前，目标 Mod 在最后。
pub fn plan(
    all: &[OnlineMod],
    target: &OnlineMod,
    installed: &[LocalMod],
    force_target: bool,
) -> Vec<OnlineMod> {
    let mut tasks: Vec<OnlineMod> = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    fn find<'a>(all: &'a [OnlineMod], name: &str) -> Option<&'a OnlineMod> {
        let key = key_of(name);
        all.iter().find(|m| key_of(&m.name) == key)
    }

    fn already(installed: &[LocalMod], name: &str) -> bool {
        let key = key_of(name);
        installed.iter().any(|m| key_of(&m.name) == key)
    }

    fn dfs(
        all: &[OnlineMod],
        name: &str,
        installed: &[LocalMod],
        force: bool,
        is_target: bool,
        tasks: &mut Vec<OnlineMod>,
        seen: &mut Vec<String>,
    ) {
        let key = key_of(name);
        if seen.iter().any(|s| s == &key) {
            return;
        }
        // 已安装的依赖不再重装；目标 Mod 由调用方决定是否强制
        if already(installed, name) && !(is_target && force) {
            return;
        }
        seen.push(key);
        let Some(info) = find(all, name) else {
            return; // 不在在线目录里（离线依赖），跳过
        };
        for dep in info.dependencies.clone() {
            dfs(all, &dep, installed, false, false, tasks, seen);
        }
        tasks.push(info.clone());
    }

    dfs(all, &target.name, installed, force_target, true, &mut tasks, &mut seen);
    if tasks.is_empty() {
        tasks.push(target.clone());
    }
    tasks
}

pub fn install(
    game_path: &str,
    all: &[OnlineMod],
    target: &OnlineMod,
    force: bool,
    report: Reporter<'_>,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
    on_plan: &mut dyn FnMut(Vec<String>),
) -> Result<Installed, String> {
    if control.is_canceled() {
        return Err(net::CANCELLED.to_string());
    }
    if game_path.trim().is_empty() {
        return Err("还没有选择游戏目录".to_string());
    }
    // 安装 Mod 不依赖 Modding API 是否已装；目录不存在就按约定建好。
    let mods_dir = ensure_mods_dir(game_path)?;
    let installed_now = mods::scan(game_path);
    if !force {
        if let Some(local) = installed_now
            .iter()
            .find(|m| key_of(&m.name) == key_of(&target.name))
        {
            if !target.version.is_empty() && versions_equal(&local.version, &target.version) {
                return Ok(Installed {
                    name: local.name.clone(),
                    version: local.version.clone(),
                });
            }
        }
    }

    let tasks = plan(all, target, &installed_now, force);
    // 安装计划（前置依赖在前、本体在后）交给界面，进度胶囊按它显示「第几个 / 共几个」。
    // 下载进度统一用英文原名，和实测安装目录/包名一致，也和丝之歌保持同一口径。
    on_plan(tasks.iter().map(|t| t.name.clone()).collect());
    report(Msg::info(format!(
        "安装计划：{}",
        tasks
            .iter()
            .map(|t| t.name.clone())
            .collect::<Vec<_>>()
            .join(" → ")
    )));

    let mut last = Installed { name: target.name.clone(), version: target.version.clone() };

    for (index, task) in tasks.iter().enumerate() {
        if control.is_canceled() {
            return Err(net::CANCELLED.to_string());
        }
        if index > 0 {
            report(Msg::info(format!("接着安装依赖：{}", task.name)));
        }
        report(Msg::info(format!(
            "正在下载 {} v{}…",
            task.name,
            task.version
        )));
        if migrate_legacy_install(game_path, task, &mods_dir) {
            report(Msg::success(format!(
                "已把旧安装目录 {} 改名为 {}，无需重新下载",
                legacy_folder_name(&task.link),
                task.name
            )));
            last = Installed { name: task.name.clone(), version: task.version.clone() };
            continue;
        }
        let package = match find_cached(task)? {
            Some(path) => {
                report(Msg::success(format!("命中本地下载缓存：{}", file_name(&path))));
                // 命中缓存也要推一次进度到 100%，否则更新/重装时进度条一直停在 0%，
                // 和丝之歌「命中缓存即报满进度」的行为保持一致。
                let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                progress(len, len);
                path
            }
            None => download_package(task, &mut *report, &mut *progress, control)?,
        };

        let package_sha = sha256_of(&package)?;
        if !sha256_matches(task, &package_sha) {
            report(Msg::warning(format!(
                "{} 的安装包 sha256 与目录里的记录不一致，仍继续安装；本地会标记为待更新",
                task.name
            )));
        }

        // 更新时直接解压覆盖同名文件，保留用户在 Mod 文件夹里自己新建的文件和目录，
        // 不要整目录删除（否则更新一次就把用户的额外文件误删光）。
        mods::install_files(game_path, std::slice::from_ref(&package), report)?;
        mods::record_install(
            game_path,
            &task.name,
            &task.version,
            &package_sha,
            &task.repository,
        );
        last = Installed { name: task.name.clone(), version: task.version.clone() };
    }

    Ok(last)
}

/// Mod 目录随第一次安装自动创建，但前提是目标确实是游戏目录。
/// 否则旧配置里的残留路径会被 `create_dir_all` 重新变成 fake game root，之后再也被扫描认出来。
fn ensure_mods_dir(game_path: &str) -> Result<PathBuf, String> {
    let root = Path::new(game_path);
    if !crate::backend::steam::is_hollow_root(root) {
        return Err(format!(
            "游戏目录无效：没有找到 hollow_knight.exe / Hollow Knight.exe（{}）。请重新选择《空洞骑士》根目录。",
            root.display()
        ));
    }
    let dir = crate::backend::paths::mods_dir(root);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 Mods 目录失败：{e}"))?;
    Ok(dir)
}

/// 旧安装目录叫 `PaleCourt-Win`，元数据却登记为 `Pale Court`，界面因此认不出已安装。
/// 版本和包哈希都对得上时，直接把旧目录改成 Mod 原名并复用，不重新下载。
fn migrate_legacy_install(game_path: &str, online: &OnlineMod, mods_dir: &Path) -> bool {
    let legacy = legacy_folder_name(&online.link);
    let wanted = safe_component(&online.name);
    if legacy.is_empty() || wanted.is_empty() || legacy == wanted {
        return false;
    }
    let from = mods_dir.join(&legacy);
    let to = mods_dir.join(&wanted);
    if !from.is_dir() || to.exists() {
        return false;
    }
    let Some((version, sha, _, _)) = mods::metadata_for(game_path, &online.name) else {
        return false;
    };
    if !versions_equal(&version, &online.version) || !sha256_matches(online, &sha) {
        return false;
    }
    crate::backend::fsutil::move_path(&from, &to).is_ok()
}

/// 启动时按在线目录批量修正旧目录名，让「已安装」状态立刻恢复，不用再点一次安装。
pub fn migrate_legacy_installs(game_path: &str, online_mods: &[OnlineMod]) -> usize {
    if game_path.trim().is_empty() {
        return 0;
    }
    let Ok(mods_dir) = ensure_mods_dir(game_path) else {
        return 0;
    };
    online_mods
        .iter()
        .filter(|online| migrate_legacy_install(game_path, online, &mods_dir))
        .count()
}

/// 从目录登记的 Link 下载（GitHub 地址自动走代理候选），带进度回调，落盘前用 `.part` 避免半包。
fn download_package(
    online: &OnlineMod,
    _report: Reporter<'_>,
    progress: &mut dyn FnMut(u64, u64),
    control: &DownloadControl,
) -> Result<PathBuf, String> {
    let link = online.link.trim();
    if link.is_empty() {
        return Err(format!("{} 没有配置下载链接", online.name));
    }
    let name = download_file_name(link, online);
    let dir = config::download_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建下载目录失败：{e}"))?;
    let dest = dir.join(&name);
    let part = dir.join(format!("{name}.part"));

    let bytes = match net::fetch_bytes_with_progress_control(link, progress, control) {
        Ok(bytes) => bytes,
        Err(e) if net::is_cancelled(&e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        Err(e) => return Err(format!("下载 {} 失败：{e}", online.name)),
    };
    std::fs::write(&part, &bytes).map_err(|e| format!("写入下载文件失败：{e}"))?;
    std::fs::rename(&part, &dest).map_err(|e| format!("保存下载文件失败：{e}"))?;
    Ok(dest)
}

/// 清洗成合法的 Windows 文件名/目录名；保留空格和中文，去掉路径分隔符与保留字符。
fn safe_component(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect();
    cleaned.trim().trim_matches('.').to_string()
}

fn url_file_name(link: &str) -> String {
    let without_query = link.split(['?', '#']).next().unwrap_or(link);
    if without_query.ends_with('/') {
        String::new()
    } else {
        Path::new(without_query)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    }
}

fn url_stem(link: &str) -> String {
    let raw = url_file_name(link);
    safe_component(raw.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(&raw))
}

fn url_extension(link: &str) -> String {
    let raw = url_file_name(link);
    raw.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .filter(|ext| matches!(ext.as_str(), "zip" | "dll"))
        .unwrap_or_else(|| "zip".to_string())
}

/// 缓存包和最终安装目录都用 Mod 原名，不跟 URL 里的平台后缀（Win/Mac/Linux）。
fn download_file_name(link: &str, online: &OnlineMod) -> String {
    let stem = safe_component(&online.name);
    let stem = if stem.is_empty() { url_stem(link) } else { stem };
    let stem = if stem.is_empty() { "mod".to_string() } else { stem };
    format!("{stem}.{}", url_extension(link))
}

/// 旧版按 URL 末段建的目录名，仅用于迁移已经装过的用户。
fn legacy_folder_name(link: &str) -> String {
    url_stem(link)
}

fn sha256_matches(online: &OnlineMod, actual: &str) -> bool {
    let expected = online.sha256.trim();
    expected.is_empty() || actual.eq_ignore_ascii_case(expected)
}

/// 在 downloads/ 里找可复用的安装包：sha 对得上最稳，没有 sha 就按文件名匹配。
fn find_cached(online: &OnlineMod) -> Result<Option<PathBuf>, String> {
    let dir = config::download_dir();
    if !dir.is_dir() {
        return Ok(None);
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    collect_packages(&dir, 0, &mut candidates);
    let want = key_of(&online.name);
    let mut name_hit: Option<PathBuf> = None;
    for path in candidates {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if !online.sha256.trim().is_empty() {
            if let Ok(actual) = sha256_of(&path) {
                if actual.eq_ignore_ascii_case(online.sha256.trim()) {
                    return Ok(Some(path));
                }
            }
            continue;
        }
        let key = key_of(&stem);
        if !want.is_empty() && (key == want || key.starts_with(&want) || key.contains(&want)) {
            name_hit = Some(path);
        }
    }
    Ok(name_hit)
}

fn collect_packages(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_packages(&path, depth + 1, out);
            continue;
        }
        let lower = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        if lower.ends_with(".zip") || lower.ends_with(".dll") {
            out.push(path);
        }
    }
}

fn sha256_of(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败：{e}"))?;
    let digest = Sha256::digest(&bytes);
    Ok(digest.iter().map(|b| format!("{b:02X}")).collect())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// 比较两边的“名字键”：忽略大小写、空格、连字符、下划线。
fn key_of(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn versions_equal(a: &str, b: &str) -> bool {
    let norm = |v: &str| v.trim().trim_start_matches(['v', 'V']).to_string();
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{download_file_name, ensure_mods_dir, migrate_legacy_install, plan, sha256_matches};
    use crate::backend::mods;
    use crate::backend::mods::LocalMod;
    use crate::backend::net::OnlineMod;

    fn online(name: &str, version: &str, deps: &[&str]) -> OnlineMod {
        OnlineMod {
            name: name.to_string(),
            name_cn: String::new(),
            version: version.to_string(),
            desc_cn: String::new(),
            desc_en: String::new(),
            tags: String::new(),
            link: String::new(),
            repository: String::new(),
            dependencies: deps.iter().map(|d| d.to_string()).collect(),
            integrations: Vec::new(),
            sha256: String::new(),
            download_name: String::new(),
        }
    }

    fn local(name: &str, version: &str) -> LocalMod {
        LocalMod {
            name: name.to_string(),
            enabled: true,
            is_dir: true,
            version: version.to_string(),
            source: crate::backend::mods::ModSource::Manual,
        }
    }

    #[test]
    fn deps_come_first_and_target_last() {
        let all = vec![
            online("Target", "1.0.0.0", &["DepA"]),
            online("DepA", "1.0.0.0", &["DepB"]),
            online("DepB", "1.0.0.0", &[]),
        ];
        let tasks = plan(&all, &all[0], &[], false);
        let names: Vec<&str> = tasks.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["DepB", "DepA", "Target"]);
    }

    #[test]
    fn installed_deps_are_skipped() {
        let all = vec![
            online("Target", "1.0.0.0", &["DepA"]),
            online("DepA", "1.0.0.0", &[]),
        ];
        let installed = vec![local("DepA", "1.0.0.0")];
        let tasks = plan(&all, &all[0], &installed, false);
        let names: Vec<&str> = tasks.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Target"]);
    }

    /// 目标已装、且调用方没要求强制时，连它的依赖一起跳过（只留目标占位，
    /// 是否真的重装由 `install` 里「版本相同就直接返回」决定）。
    #[test]
    fn unforced_installed_target_skips_deps() {
        let all = vec![
            online("Target", "2.0.0.0", &["DepA"]),
            online("DepA", "1.0.0.0", &[]),
        ];
        let installed = vec![local("Target", "1.0.0.0")];
        let planned = plan(&all, &all[0], &installed, false);
        let names: Vec<&str> = planned.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Target"]);

        // 强制重装（界面上「更新 / 重新安装」走这条）：缺的依赖要补回来
        let planned = plan(&all, &all[0], &installed, true);
        let names: Vec<&str> = planned.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["DepA", "Target"]);
    }

    #[test]
    fn sha256_check_handles_missing_and_mismatched_hashes() {
        let mut mod_info = online("Target", "1.0.0.0", &[]);
        assert!(sha256_matches(&mod_info, "anything"));
        mod_info.sha256 = "ABC123".to_string();
        assert!(sha256_matches(&mod_info, "abc123"));
        assert!(!sha256_matches(&mod_info, "different"));
    }

    #[test]
    fn mods_dir_is_created_on_demand() {
        let game = std::env::temp_dir().join(format!(
            "km-mods-dir-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("hollow_knight.exe"), b"exe").unwrap();
        let expected = game.join("hollow_knight_Data").join("Managed").join("Mods");
        let actual = ensure_mods_dir(game.to_string_lossy().as_ref()).unwrap();
        assert_eq!(actual, expected);
        assert!(expected.is_dir());
        let _ = std::fs::remove_dir_all(&game);
    }

    #[test]
    fn stale_game_dir_is_not_recreated_on_mod_install() {
        let game = std::env::temp_dir().join(format!(
            "km-stale-mods-dir-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let err = ensure_mods_dir(game.to_string_lossy().as_ref()).unwrap_err();
        assert!(err.contains("hollow_knight.exe"));
        assert!(!game.exists(), "无效路径不能被安装流程凭空创建成游戏目录");
    }

    #[test]
    fn download_name_uses_mod_name_without_platform_suffix() {
        let mod_info = online("My Mod", "1.0.0.0", &[]);
        assert_eq!(
            download_file_name(
                "https://github.com/o/r/releases/download/v1/My_Mod.zip?x=1",
                &mod_info
            ),
            "My Mod.zip"
        );
        assert_eq!(
            download_file_name("https://example.com/a/b/", &mod_info),
            "My Mod.zip"
        );

        let pale = online("Pale Court", "1.1.1.7", &[]);
        assert_eq!(
            download_file_name(
                "https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Win.zip",
                &pale
            ),
            "Pale Court.zip"
        );
    }

    #[test]
    fn legacy_platform_named_folder_is_renamed_and_reused() {
        let game = std::env::temp_dir().join(format!(
            "km-legacy-folder-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let mods_dir = crate::backend::paths::mods_dir(Path::new(&game));
        let legacy = mods_dir.join("PaleCourt-Win");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("PaleCourt.dll"), b"dll").unwrap();
        mods::record_install(
            game.to_string_lossy().as_ref(),
            "Pale Court",
            "1.1.1.7",
            "ABC123",
            "repo",
        );

        let mut task = online("Pale Court", "1.1.1.7", &[]);
        task.link = "https://github.com/PaleCourt/PaleCourt/releases/download/1.1.1.7/PaleCourt-Win.zip".to_string();
        task.sha256 = "abc123".to_string();

        assert!(migrate_legacy_install(
            game.to_string_lossy().as_ref(),
            &task,
            &mods_dir
        ));
        assert!(mods_dir.join("Pale Court").join("PaleCourt.dll").is_file());
        assert!(!legacy.exists());
        let _ = std::fs::remove_dir_all(&game);
    }
}
