//! 预设方案的独立 Mods 目录（参考 r2modman 的隔离方式）。
//!
//! 每套方案拥有自己真实的 `hollow_knight_Data/Managed/KMProfiles/<方案名>/`
//! 目录；游戏实际读取的 `Managed/Mods` 是一个指向「当前方案目录」的目录联接
//! （junction）。切换方案只改联接指向，不搬运、不复制 Mod 文件，所以：
//! - 各方案互不可见，A 里装的 Mod 在 B 里看不到；
//! - 在某个方案里手动启用/停用只改它自己的目录，不会影响别的方案；
//! - 安装、扫描、启停仍旧走原来的 `Managed/Mods` 路径，其余代码无需感知。

use std::path::{Path, PathBuf};

use super::fsutil;
use super::paths;

/// 目标是不是目录联接（junction / 符号链接）。
pub fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

/// 读取联接指向的真实目录。
fn link_target(path: &Path) -> Option<PathBuf> {
    std::fs::read_link(path).ok()
}

/// 两个目录是否同一处（优先用规范化路径，目标还不存在时退回字面比较）。
fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// 目录改名 / 删联接这类操作可能撞上后台本地轮询或资源管理器正开着 `Mods`，
/// 这类占用一般几十毫秒就释放；失败时短暂重试几次，避免偶发「拒绝访问」。
fn retry_fs<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut last = None;
    for attempt in 0..8 {
        match op() {
            Ok(value) => return Ok(value),
            Err(e) => {
                last = Some(e);
                if attempt < 7 {
                    std::thread::sleep(std::time::Duration::from_millis(40));
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("未知错误")))
}

/// 创建目录联接；用 `mklink /J`，普通权限即可，不要求管理员或开发者模式。
#[cfg(windows)]
fn create_link(link: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("cmd");
    cmd.arg("/C");
    cmd.raw_arg(format!(
        "mklink /J \"{}\" \"{}\"",
        link.display(),
        target.display()
    ));
    // GUI 程序里不要让 cmd 自己开控制台窗口，否则可能卡在等待输入。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("无法调用 mklink：{e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let detail = if err.is_empty() { text } else { err };
    Err(format!(
        "创建方案目录联接失败（请先关闭游戏再试）：{detail}"
    ))
}

#[cfg(not(windows))]
fn create_link(link: &Path, target: &Path) -> Result<(), String> {
    std::os::unix::fs::symlink(target, link)
        .map_err(|e| format!("创建方案目录联接失败：{e}"))
}

/// 只删除联接本身，不碰目标目录里的内容。
fn remove_link(link: &Path) -> Result<(), String> {
    retry_fs(|| std::fs::remove_dir(link)).map_err(|e| format!("解除方案目录联接失败：{e}"))
}

/// 丝之歌框架包平铺在游戏根目录的加载器文件；它们也随方案保存，切换时同步到游戏根目录。
pub const SILK_LOADER_FILES: &[&str] = &[
    "winhttp.dll",
    "doorstop_config.ini",
    "doorstop_version",
    "steam_appid.txt",
    "libdoorstop.so",
    "libdoorstop.dylib",
    "run_bepinex.sh",
];

/// 当前生效的丝之歌方案目录：`<游戏目录>/BepInEx` 是指向 `<方案>/BepInEx` 的联接时返回方案目录。
pub fn active_silk_profile_dir(root: &Path) -> Option<PathBuf> {
    let link = paths::silk_bepinex_dir(root);
    if !is_link(&link) {
        return None;
    }
    let target = link_target(&link)?;
    if target
        .file_name()
        .map(|name| name.eq_ignore_ascii_case("BepInEx"))
        .unwrap_or(false)
    {
        target.parent().map(|p| p.to_path_buf())
    } else {
        Some(target)
    }
}

fn files_equal(a: &Path, b: &Path) -> bool {
    match (std::fs::read(a), std::fs::read(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// 用硬链接把方案里的加载器文件挂到游戏根目录；文件系统不支持硬链接时退回复制。
fn link_or_copy_file(src: &Path, dst: &Path) -> Result<(), String> {
    if dst.exists() {
        retry_fs(|| std::fs::remove_file(dst))
            .map_err(|e| format!("替换 {} 失败：{e}", dst.display()))?;
    }
    if std::fs::hard_link(src, dst).is_ok() {
        return Ok(());
    }
    std::fs::copy(src, dst)
        .map(|_| ())
        .map_err(|e| format!("复制 {} 失败：{e}", src.display()))
}

/// 把方案目录里的加载器文件同步到游戏根目录；方案里没有的加载器文件会从根目录移除，
/// 保证不同方案不会共用加载器或 Doorstop 开关。
pub fn sync_root_loader_files(root: &Path, profile_dir: &Path) -> Result<(), String> {
    for name in SILK_LOADER_FILES {
        let src = profile_dir.join(name);
        let dst = root.join(name);
        if src.is_file() {
            if dst.is_file() && files_equal(&src, &dst) {
                continue;
            }
            link_or_copy_file(&src, &dst)?;
        } else if dst.is_file() {
            retry_fs(|| std::fs::remove_file(&dst))
                .map_err(|e| format!("移除旧的加载器文件 {name} 失败：{e}"))?;
        }
    }
    Ok(())
}

/// 方案模式下框架包把根目录加载器文件写到游戏根目录后，吸收进当前方案目录再同步回根目录。
pub fn absorb_root_loader_files(root: &Path) -> Result<(), String> {
    let Some(profile) = active_silk_profile_dir(root) else {
        return Ok(());
    };
    for name in SILK_LOADER_FILES {
        let src = root.join(name);
        let dst = profile.join(name);
        if !src.is_file() {
            continue;
        }
        if dst.is_file() && files_equal(&src, &dst) {
            continue;
        }
        let tmp = dst.with_extension("km-sync.tmp");
        std::fs::copy(&src, &tmp)
            .map_err(|e| format!("同步加载器文件 {name} 失败：{e}"))?;
        if dst.exists() {
            retry_fs(|| std::fs::remove_file(&dst))
                .map_err(|e| format!("同步加载器文件 {name} 失败：{e}"))?;
        }
        retry_fs(|| std::fs::rename(&tmp, &dst))
            .map_err(|e| format!("同步加载器文件 {name} 失败：{e}"))?;
    }
    sync_root_loader_files(root, &profile)
}

fn copy_loader_files_to_profile(root: &Path, profile_dir: &Path) {
    for name in SILK_LOADER_FILES {
        let src = root.join(name);
        let dst = profile_dir.join(name);
        if src.is_file() && !dst.exists() {
            let _ = std::fs::copy(&src, &dst);
        }
    }
}

fn profile_subdirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(paths::silk_profiles_root(root))
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

/// 旧版丝之歌方案目录：插件直接平铺在 `KMProfiles/<方案名>/` 下，没有自己的 `BepInEx` 子目录。
fn is_legacy_profile_dir(dir: &Path) -> bool {
    if dir.join("BepInEx").is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().to_string();
        name != ".km-thunderstore.json"
            && !SILK_LOADER_FILES
                .iter()
                .any(|loader| loader.eq_ignore_ascii_case(&name))
    })
}

/// 把旧方案目录里平铺的插件搬进它自己的 `BepInEx/plugins/`。
fn move_profile_payload_into_plugins(profile_dir: &Path) -> Result<(), String> {
    let plugins = profile_dir.join("BepInEx").join("plugins");
    std::fs::create_dir_all(&plugins).map_err(|e| format!("创建方案插件目录失败：{e}"))?;
    let entries =
        std::fs::read_dir(profile_dir).map_err(|e| format!("读取方案目录失败：{e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "BepInEx"
            || name == ".km-thunderstore.json"
            || SILK_LOADER_FILES
                .iter()
                .any(|loader| loader.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        let to = plugins.join(&name);
        if to.exists() {
            continue;
        }
        fsutil::move_path(&entry.path(), &to)
            .map_err(|e| format!("迁移方案插件 {name} 失败：{e}"))?;
    }
    Ok(())
}

/// 把旧共享 `BepInEx` 里除 plugins 以外的内容复制进每个方案自己的 `BepInEx`。
fn copy_shared_bepinex_into(profile_dir: &Path, old_bepinex: &Path) -> Result<(), String> {
    let dest = profile_dir.join("BepInEx");
    std::fs::create_dir_all(&dest).map_err(|e| format!("创建方案 BepInEx 目录失败：{e}"))?;
    let entries =
        std::fs::read_dir(old_bepinex).map_err(|e| format!("读取 BepInEx 目录失败：{e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().eq_ignore_ascii_case("plugins") {
            continue;
        }
        let path = entry.path();
        let is_link = std::fs::symlink_metadata(&path)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if is_link {
            continue;
        }
        let to = dest.join(&name);
        fsutil::copy_recursive(&path, &to)
            .map_err(|e| format!("迁移 {} 失败：{e}", path.display()))?;
    }
    Ok(())
}

fn is_framework_entry(key: &str, value: &serde_json::Value) -> bool {
    value
        .get("framework")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
        || key.eq_ignore_ascii_case("silksong_modding-BepInExPack_Silksong")
        || key.eq_ignore_ascii_case("BepInEx-BepInExPack")
}

fn read_meta_map(path: &Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

/// 方案目录对应的安装记录文件：方案自己的 `BepInEx/.km-thunderstore.json`（保持老路径）。
fn profile_meta_path(profile_dir: &Path) -> PathBuf {
    paths::thunderstore_profile_meta_file(profile_dir)
}

/// 把旧布局留在方案目录顶层 / plugins 下的安装记录搬进方案自己的 `BepInEx`。
fn migrate_profile_meta(profile_dir: &Path) -> PathBuf {
    let primary = profile_meta_path(profile_dir);
    for legacy in [
        profile_dir.join(".km-thunderstore.json"),
        profile_dir
            .join("BepInEx")
            .join("plugins")
            .join(".km-thunderstore.json"),
    ] {
        if legacy.is_file() && !primary.exists() {
            if let Some(parent) = primary.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if retry_fs(|| std::fs::rename(&legacy, &primary)).is_err() {
                if std::fs::copy(&legacy, &primary).is_ok() {
                    let _ = std::fs::remove_file(&legacy);
                }
            }
        }
    }
    primary
}

fn write_meta_map(
    path: &Path,
    map: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(map.clone()))
        .map_err(|e| format!("写入安装记录失败：{e}"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建数据目录失败：{e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("写入安装记录失败：{e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("保存安装记录失败：{e}"))
}

/// 旧版各方案共用一份框架，安装记录里可能同时留着旧包和新包两条框架记录。
/// 迁移时统一成一条当前社区的框架记录并补到每个方案，避免列表按随机顺序二选一。
fn normalize_silk_framework_records(
    profile_dirs: &[PathBuf],
    legacy_bepinex: bool,
) -> Result<(), String> {
    let mut canonical: Option<serde_json::Value> = None;
    let mut preferred = false;
    for dir in profile_dirs {
        let map = read_meta_map(&migrate_profile_meta(dir));
        for (key, value) in &map {
            if !is_framework_entry(key, value) {
                continue;
            }
            let is_preferred = key.eq_ignore_ascii_case("silksong_modding-BepInExPack_Silksong");
            if canonical.is_none() || (is_preferred && !preferred) {
                canonical = Some(value.clone());
                preferred = is_preferred;
            }
        }
    }
    let mut framework = match canonical {
        Some(value) => value,
        None => {
            if !legacy_bepinex {
                return Ok(());
            }
            let mut obj = serde_json::Map::new();
            obj.insert(
                "key".into(),
                serde_json::Value::String("silksong_modding-BepInExPack_Silksong".into()),
            );
            obj.insert(
                "name".into(),
                serde_json::Value::String("BepInExPack_Silksong".into()),
            );
            obj.insert(
                "namespace".into(),
                serde_json::Value::String("silksong_modding".into()),
            );
            obj.insert("version".into(), serde_json::Value::String(String::new()));
            obj.insert(
                "folder".into(),
                serde_json::Value::String("BepInExPack".into()),
            );
            obj.insert(
                "installed_at".into(),
                serde_json::Value::String(String::new()),
            );
            obj.insert("framework".into(), serde_json::Value::Bool(true));
            obj.insert("files".into(), serde_json::Value::Array(Vec::new()));
            obj.insert(
                "description".into(),
                serde_json::Value::String(
                    "BepInEx modloader, preconfigured and ready to use for Silksong".into(),
                ),
            );
            obj.insert("readme".into(), serde_json::Value::String(String::new()));
            obj.insert("enabled".into(), serde_json::Value::Bool(true));
            serde_json::Value::Object(obj)
        }
    };
    let key = framework
        .get("key")
        .and_then(serde_json::Value::as_str)
        .filter(|key| !key.trim().is_empty())
        .unwrap_or("silksong_modding-BepInExPack_Silksong")
        .to_string();
    if let serde_json::Value::Object(obj) = &mut framework {
        obj.insert("key".into(), serde_json::Value::String(key.clone()));
    }
    for dir in profile_dirs {
        let path = profile_meta_path(dir);
        let mut map = read_meta_map(&path);
        let had_framework = map.iter().any(|(k, v)| is_framework_entry(k, v));
        map.retain(|k, v| !is_framework_entry(k, v));
        map.insert(key.clone(), framework.clone());
        if !had_framework || path.is_file() || !map.is_empty() {
            write_meta_map(&path, &map)?;
        }
    }
    Ok(())
}

/// 把旧版「共享 BepInEx + 各方案只存 plugins」迁移成 r2modman 式独立方案：
/// 每个方案都有完整的 `KMProfiles/<方案名>/BepInEx/` 和根目录加载器文件。
fn migrate_legacy_silk_layout(root: &Path) -> Result<(), String> {
    paths::migrate_game_data_files(root);
    let bepinex = paths::silk_bepinex_dir(root);
    let legacy_bepinex = !is_link(&bepinex) && bepinex.is_dir();
    let profile_dirs = profile_subdirs(root);
    let legacy_profiles = profile_dirs.iter().any(|dir| is_legacy_profile_dir(dir));
    if !legacy_bepinex && !legacy_profiles {
        return Ok(());
    }
    if profile_dirs.is_empty() {
        // 还没有方案目录：由 enter_silk_profile_mode / ensure_silk_layout 整体搬进当前方案。
        return Ok(());
    }
    let old_plugins = bepinex.join("plugins");
    let old_plugins_is_link = is_link(&old_plugins);
    let old_plugins_is_dir = old_plugins.is_dir() && !old_plugins_is_link;
    let plain_plugin_entries: Vec<PathBuf> = if legacy_bepinex && old_plugins_is_dir {
        std::fs::read_dir(&old_plugins)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    for dir in &profile_dirs {
        let profile_bepinex = dir.join("BepInEx");
        let already_new = profile_bepinex.is_dir();
        if !already_new {
            std::fs::create_dir_all(&profile_bepinex)
                .map_err(|e| format!("创建方案 BepInEx 目录失败：{e}"))?;
            if legacy_bepinex {
                copy_shared_bepinex_into(dir, &bepinex)?;
            }
        }
        if legacy_bepinex || !already_new {
            move_profile_payload_into_plugins(dir)?;
        }
        if legacy_bepinex {
            copy_loader_files_to_profile(root, dir);
            for entry in &plain_plugin_entries {
                let Some(name) = entry.file_name() else {
                    continue;
                };
                let to = profile_bepinex.join("plugins").join(name);
                if !to.exists() {
                    let _ = fsutil::copy_recursive(entry, &to);
                }
            }
        }
    }
    if legacy_bepinex {
        if old_plugins_is_link {
            remove_link(&old_plugins)?;
        }
        if bepinex.exists() {
            fsutil::remove_path(&bepinex).map_err(|e| format!("移除旧 BepInEx 目录失败：{e}"))?;
        }
    }
    normalize_silk_framework_records(&profile_dirs, legacy_bepinex)?;
    Ok(())
}

/// 把普通模式下的整个 `BepInEx`、安装记录和根目录加载器文件搬进第一个方案。
fn move_plain_bepinex_into_profile(root: &Path, profile_dir: &Path) -> Result<(), String> {
    let bepinex = paths::silk_bepinex_dir(root);
    let dest = profile_dir.join("BepInEx");
    if dest.exists() {
        return Err(format!("方案目录已存在 BepInEx：{}", dest.display()));
    }
    retry_fs(|| std::fs::rename(&bepinex, &dest))
        .map_err(|e| format!("迁移 BepInEx 目录失败：{e}"))?;
    // 安装记录跟着 BepInEx 目录一起搬；顺带把旧版 plugins 下的记录挪回 BepInEx 根。
    migrate_profile_meta(profile_dir);
    for name in SILK_LOADER_FILES {
        let src = root.join(name);
        let dst = profile_dir.join(name);
        if src.is_file() && !dst.exists() {
            if retry_fs(|| std::fs::rename(&src, &dst)).is_err() {
                std::fs::copy(&src, &dst)
                    .map_err(|e| format!("迁移加载器文件 {name} 失败：{e}"))?;
                let _ = std::fs::remove_file(&src);
            }
        }
    }
    Ok(())
}

/// 把 `src` 下的每一项搬到 `dst`（目标已有同名项就跳过，不覆盖）。
fn merge_into(src: &Path, dst: &Path) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(src) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if to.exists() {
            continue;
        }
        fsutil::move_path(&from, &to)
            .map_err(|e| format!("迁移 {} 失败：{e}", from.display()))?;
    }
    Ok(())
}

/// 启动时确保布局正确：把旧的真实 `Mods` 目录迁进当前方案，再建立联接。
///
/// 只在 `Mods` 还不是联接时做迁移；一但迁移完成，之后启动只是核对指向。
pub fn ensure_layout(game: &str, current: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let mods = paths::mods_dir(root);
    let wanted = paths::profile_dir(root, current);
    std::fs::create_dir_all(paths::profiles_root(root))
        .map_err(|e| format!("创建方案目录失败：{e}"))?;

    if is_link(&mods) {
        if !wanted.exists() {
            std::fs::create_dir_all(&wanted).map_err(|e| format!("创建方案目录失败：{e}"))?;
        }
        if link_target(&mods)
            .map(|t| same_dir(&t, &wanted))
            .unwrap_or(false)
        {
            return Ok(());
        }
        remove_link(&mods)?;
        return create_link(&mods, &wanted);
    }
    if mods.exists() {
        if wanted.exists() {
            // 上次迁移只做了一半：补齐剩余，再删掉旧目录。
            merge_into(&mods, &wanted)?;
            std::fs::remove_dir_all(&mods).map_err(|e| format!("迁移 Mods 目录失败：{e}"))?;
        } else {
            // 整个目录改名是瞬间操作，避免逐项搬几百 MB 卡住界面。
            retry_fs(|| std::fs::rename(&mods, &wanted))
                .map_err(|e| format!("迁移 Mods 目录失败：{e}"))?;
        }
    } else {
        std::fs::create_dir_all(&wanted).map_err(|e| format!("创建方案目录失败：{e}"))?;
    }
    create_link(&mods, &wanted)
}

/// 用户创建第一个方案时调用：从常规 Mod 加载切到独立目录模式。
/// 把普通的 `Managed/Mods` 整个改名成 `<方案名>` 的独立目录，再建联接指向它，
/// 所以原有 Mod 一个不少地落到这套新方案里；`Mods` 本来不存在就只需建目录和联接。
/// 改名是瞬间操作，不复制 Mod；中途建联接失败会尽量把目录改回原样。
pub fn enter_profile_mode(game: &str, first: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let mods = paths::mods_dir(root);
    let wanted = paths::profile_dir(root, first);
    std::fs::create_dir_all(paths::profiles_root(root))
        .map_err(|e| format!("创建方案目录失败：{e}"))?;
    if is_link(&mods) {
        // 已经是联接（例如上次只删了 profiles.json）：直接改指向。
        return switch_to(game, first);
    }
    let mut moved = false;
    if mods.exists() {
        if wanted.exists() {
            // 残留的同名方案目录：并进去再删掉旧 Mods，避免覆盖或丢文件。
            merge_into(&mods, &wanted)?;
            std::fs::remove_dir_all(&mods).map_err(|e| format!("迁移 Mods 目录失败：{e}"))?;
        } else {
            retry_fs(|| std::fs::rename(&mods, &wanted))
                .map_err(|e| format!("迁移 Mods 目录失败：{e}"))?;
            moved = true;
        }
    } else {
        std::fs::create_dir_all(&wanted).map_err(|e| format!("创建方案目录失败：{e}"))?;
    }
    if let Err(e) = create_link(&mods, &wanted) {
        if moved && !mods.exists() {
            let _ = std::fs::rename(&wanted, &mods);
        }
        return Err(e);
    }
    Ok(())
}

/// 删光所有方案（或没建过方案却有残留联接）时调用：回到常规 Mod 加载。
/// 联接指向的那套方案目录整个改回普通 `Mods` 文件夹，Mod 都还在；
/// 已经不是联接就什么都不做。
pub fn restore_plain_mods(game: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let mods = paths::mods_dir(root);
    if !is_link(&mods) {
        return Ok(());
    }
    let target = link_target(&mods);
    remove_link(&mods)?;
    match target {
        Some(dir) if dir.exists() => {
            retry_fs(|| std::fs::rename(&dir, &mods))
                .map_err(|e| format!("恢复普通 Mods 目录失败：{e}"))?;
        }
        _ => {
            std::fs::create_dir_all(&mods).map_err(|e| format!("创建 Mods 目录失败：{e}"))?;
        }
    }
    // 只删空的 KMProfiles 根目录；还留着别的方案就保持原样。
    let _ = std::fs::remove_dir(paths::profiles_root(root));
    Ok(())
}

/// 若 `KMProfiles` 根目录已经空了就顺手删掉，不留空壳文件夹。
fn cleanup_profiles_root(root: &Path) {
    let _ = std::fs::remove_dir(paths::profiles_root(root));
}

/// 切换到某个方案：让 `Mods` 指向该方案的独立目录。
pub fn switch_to(game: &str, target: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let mods = paths::mods_dir(root);
    let wanted = paths::profile_dir(root, target);
    std::fs::create_dir_all(paths::profiles_root(root))
        .map_err(|e| format!("创建方案目录失败：{e}"))?;
    std::fs::create_dir_all(&wanted).map_err(|e| format!("创建方案目录失败：{e}"))?;

    if is_link(&mods) {
        if link_target(&mods)
            .map(|t| same_dir(&t, &wanted))
            .unwrap_or(false)
        {
            return Ok(());
        }
        remove_link(&mods)?;
    } else if mods.exists() {
        // 还没初始化成目录联接：绝不能在这里逐项搬 Mod，会把界面卡死。
        // 交给启动时的 ensure_layout 一次性改名迁移，重启即可。
        return Err(
            "方案目录还没初始化完成，请先关闭软件再重新打开，让它完成一次性迁移".to_string(),
        );
    }
    create_link(&mods, &wanted)
}

/// 新建方案时先把它的独立目录建出来（空目录 = 一套还没装 Mod 的方案）。
pub fn create_profile_dir(game: &str, name: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let dir = paths::profile_dir(Path::new(game), name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建方案目录失败：{e}"))
}

/// 复制方案时把源方案的整个独立目录（含其中所有 Mod 文件）复制成新方案目录。
/// 源目录不存在（比如记录有但文件夹被删了）时创建一个空目录，保证副本仍可用。
pub fn duplicate_profile_dir(game: &str, from: &str, to: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let src = paths::profile_dir(root, from);
    let dst = paths::profile_dir(root, to);
    if dst.exists() {
        return Err(format!("方案目录已存在：{}", dst.display()));
    }
    if !src.exists() {
        return std::fs::create_dir_all(&dst).map_err(|e| format!("创建方案目录失败：{e}"));
    }
    if let Err(e) = fsutil::copy_recursive(&src, &dst) {
        let _ = std::fs::remove_dir_all(&dst);
        return Err(format!("复制方案目录失败：{e}"));
    }
    Ok(())
}

/// 方案改名时同步改目录名；若联接正指向它，先把联接挪到新目录。
pub fn rename_profile_dir(game: &str, old: &str, new: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let from = paths::profile_dir(root, old);
    let to = paths::profile_dir(root, new);
    if !from.exists() || same_dir(&from, &to) {
        return Ok(());
    }
    if to.exists() {
        return Err(format!("方案目录已存在：{}", to.display()));
    }
    let mods = paths::mods_dir(root);
    let linked =
        is_link(&mods) && link_target(&mods).map(|t| same_dir(&t, &from)).unwrap_or(false);
    if linked {
        remove_link(&mods)?;
    }
    retry_fs(|| std::fs::rename(&from, &to)).map_err(|e| format!("重命名方案目录失败：{e}"))?;
    if linked {
        create_link(&mods, &to)?;
    }
    Ok(())
}

/// 删除方案时连同它的独立目录一起删掉（目录里的 Mod 也随之删除）。
pub fn remove_profile_dir(game: &str, name: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let dir = paths::profile_dir(root, name);
    let mods = paths::mods_dir(root);
    if is_link(&mods) && link_target(&mods).map(|t| same_dir(&t, &dir)).unwrap_or(false) {
        return Err("这是当前正在使用的方案，请先切换到别的方案再删除".to_string());
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("删除方案目录失败：{e}"))?;
    }
    cleanup_profiles_root(root);
    Ok(())
}

/// 丝之歌启动时确保布局：旧版共享布局先迁移成每个方案独立的完整 `BepInEx`，
/// 再把游戏根目录的 `BepInEx` 建成指向当前方案 `BepInEx` 的联接，并同步根目录加载器文件。
pub fn ensure_silk_layout(game: &str, current: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    paths::migrate_game_data_files(root);
    let link = paths::silk_bepinex_dir(root);
    let profile_dir = paths::silk_profile_dir(root, current);
    let wanted = profile_dir.join("BepInEx");
    std::fs::create_dir_all(paths::silk_profiles_root(root))
        .map_err(|e| format!("创建方案目录失败：{e}"))?;

    if !is_link(&link) && link.is_dir() {
        if profile_subdirs(root).is_empty() {
            // 方案记录还在、目录全被删了：把普通 BepInEx 整体搬进当前方案。
            std::fs::create_dir_all(&profile_dir)
                .map_err(|e| format!("创建方案目录失败：{e}"))?;
            move_plain_bepinex_into_profile(root, &profile_dir)?;
            create_link(&link, &wanted)?;
            normalize_silk_framework_records(std::slice::from_ref(&profile_dir), true)?;
            sync_root_loader_files(root, &profile_dir)?;
            return Ok(());
        }
        migrate_legacy_silk_layout(root)?;
    }

    std::fs::create_dir_all(&profile_dir).map_err(|e| format!("创建方案目录失败：{e}"))?;
    std::fs::create_dir_all(&wanted).map_err(|e| format!("创建方案目录失败：{e}"))?;
    if is_link(&link) {
        if !link_target(&link)
            .map(|t| same_dir(&t, &wanted))
            .unwrap_or(false)
        {
            remove_link(&link)?;
            create_link(&link, &wanted)?;
        }
    } else if link.exists() {
        return Err(format!(
            "无法初始化方案目录：{} 仍是普通文件夹，请先关闭游戏再重新打开",
            link.display()
        ));
    } else {
        create_link(&link, &wanted)?;
    }
    sync_root_loader_files(root, &profile_dir)
}

/// 丝之歌创建第一个方案：把现有的整个 `BepInEx` 和根目录加载器文件搬进第一个方案目录，
/// 再建联接；原有插件、配置、核心文件一个不少地落到这套新方案里。
pub fn enter_silk_profile_mode(game: &str, first: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    paths::migrate_game_data_files(root);
    let link = paths::silk_bepinex_dir(root);
    std::fs::create_dir_all(paths::silk_profiles_root(root))
        .map_err(|e| format!("创建方案目录失败：{e}"))?;
    if is_link(&link) {
        return switch_silk_to(game, first);
    }
    let existing = profile_subdirs(root);
    if !existing.is_empty() {
        if link.is_dir() {
            migrate_legacy_silk_layout(root)?;
        }
        return switch_silk_to(game, first);
    }
    let profile_dir = paths::silk_profile_dir(root, first);
    let wanted = profile_dir.join("BepInEx");
    std::fs::create_dir_all(&profile_dir).map_err(|e| format!("创建方案目录失败：{e}"))?;
    let moved = if link.is_dir() {
        move_plain_bepinex_into_profile(root, &profile_dir)?;
        true
    } else {
        std::fs::create_dir_all(&wanted).map_err(|e| format!("创建方案目录失败：{e}"))?;
        false
    };
    if let Err(e) = create_link(&link, &wanted) {
        if moved && !link.exists() {
            let _ = std::fs::rename(&wanted, &link);
        }
        return Err(e);
    }
    if moved {
        normalize_silk_framework_records(std::slice::from_ref(&profile_dir), true)?;
    }
    sync_root_loader_files(root, &profile_dir)
}

/// 丝之歌删光所有方案时恢复普通加载：当前方案的整套 `BepInEx` 搬回游戏根目录，
/// 安装记录挪回 `KMData/thunderstore.json`，加载器文件回到根目录。
pub fn restore_silk_plain_mods(game: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    paths::migrate_game_data_files(root);
    let plain_meta = paths::thunderstore_meta_file(root);
    let link = paths::silk_bepinex_dir(root);
    if is_link(&link) {
        let target = link_target(&link);
        let profile_dir = target
            .as_ref()
            .and_then(|dir| dir.parent().map(|p| p.to_path_buf()));
        remove_link(&link)?;
        match target {
            Some(dir) if dir.exists() => {
                retry_fs(|| std::fs::rename(&dir, &link))
                    .map_err(|e| format!("恢复普通 BepInEx 目录失败：{e}"))?;
                if let Some(profile) = &profile_dir {
                    for name in SILK_LOADER_FILES {
                        let src = profile.join(name);
                        let dst = root.join(name);
                        if src.is_file() {
                            let _ = retry_fs(|| std::fs::remove_file(&dst));
                            if retry_fs(|| std::fs::rename(&src, &dst)).is_err() {
                                let _ = std::fs::copy(&src, &dst);
                                let _ = std::fs::remove_file(&src);
                            }
                        } else if dst.is_file() {
                            let _ = std::fs::remove_file(&dst);
                        }
                    }
                    let _ = std::fs::remove_dir(profile);
                }
            }
            _ => {
                // 方案目录已被外部删除：不能留下指向空处的加载器文件。
                for name in SILK_LOADER_FILES {
                    let dst = root.join(name);
                    if dst.is_file() {
                        let _ = std::fs::remove_file(&dst);
                    }
                }
                std::fs::create_dir_all(&link)
                    .map_err(|e| format!("创建 BepInEx 目录失败：{e}"))?;
            }
        }
        let _ = std::fs::remove_dir(paths::silk_profiles_root(root));
        return Ok(());
    }
    // 兼容旧版只联接 BepInEx/plugins 的布局。
    let plugins = link.join("plugins");
    if is_link(&plugins) {
        let target = link_target(&plugins);
        remove_link(&plugins)?;
        match target {
            Some(dir) if dir.exists() => {
                retry_fs(|| std::fs::rename(&dir, &plugins))
                    .map_err(|e| format!("恢复普通 BepInEx/plugins 目录失败：{e}"))?;
                // 旧布局下安装记录可能就在方案目录顶层，搬到老位置 `BepInEx/.km-thunderstore.json`。
                let old_meta = plugins.join(".km-thunderstore.json");
                if old_meta.is_file() {
                    if let Some(parent) = plain_meta.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::remove_file(&plain_meta);
                    let _ = retry_fs(|| std::fs::rename(&old_meta, &plain_meta));
                }
            }
            _ => {
                std::fs::create_dir_all(&plugins)
                    .map_err(|e| format!("创建 BepInEx/plugins 目录失败：{e}"))?;
            }
        }
        let _ = std::fs::remove_dir(paths::silk_profiles_root(root));
    }
    Ok(())
}

/// 丝之歌切换到某个方案：让游戏根目录的 `BepInEx` 指向该方案的完整 `BepInEx`，
/// 并把该方案自己的加载器文件同步到游戏根目录；切换只改联接，不搬运 Mod。
pub fn switch_silk_to(game: &str, target: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let link = paths::silk_bepinex_dir(root);
    let profile_dir = paths::silk_profile_dir(root, target);
    let wanted = profile_dir.join("BepInEx");
    std::fs::create_dir_all(paths::silk_profiles_root(root))
        .map_err(|e| format!("创建方案目录失败：{e}"))?;
    std::fs::create_dir_all(&profile_dir).map_err(|e| format!("创建方案目录失败：{e}"))?;
    std::fs::create_dir_all(&wanted).map_err(|e| format!("创建方案目录失败：{e}"))?;

    let previous = if is_link(&link) {
        let current = link_target(&link);
        if current
            .as_ref()
            .map(|t| same_dir(t, &wanted))
            .unwrap_or(false)
        {
            sync_root_loader_files(root, &profile_dir)?;
            return Ok(());
        }
        remove_link(&link)?;
        current
    } else if link.exists() {
        return Err(
            "方案目录还没初始化完成，请先关闭软件再重新打开，让它完成一次性迁移".to_string(),
        );
    } else {
        None
    };
    create_link(&link, &wanted)?;
    if let Err(e) = sync_root_loader_files(root, &profile_dir) {
        let _ = remove_link(&link);
        if let Some(prev) = previous {
            let _ = create_link(&link, &prev);
        }
        return Err(e);
    }
    Ok(())
}

/// 丝之歌新建方案时先建它的独立方案目录；新方案像 r2modman 一样从空开始，不带加载器。
pub fn create_silk_profile_dir(game: &str, name: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let dir = paths::silk_profile_dir(Path::new(game), name);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建方案目录失败：{e}"))
}

/// 复制丝之歌方案：把源方案整套 `KMProfiles/<方案名>`（含 BepInEx、插件和加载器文件）
/// 整份复制成新方案目录；源目录不存在时创建空目录。
pub fn duplicate_silk_profile_dir(game: &str, from: &str, to: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let src = paths::silk_profile_dir(root, from);
    let dst = paths::silk_profile_dir(root, to);
    if dst.exists() {
        return Err(format!("方案目录已存在：{}", dst.display()));
    }
    if !src.exists() {
        return std::fs::create_dir_all(&dst).map_err(|e| format!("创建方案目录失败：{e}"));
    }
    if let Err(e) = fsutil::copy_recursive(&src, &dst) {
        let _ = std::fs::remove_dir_all(&dst);
        return Err(format!("复制方案目录失败：{e}"));
    }
    Ok(())
}

/// 丝之歌方案改名时同步改目录名；若联接正指向它，先把联接挪到新目录并重新同步加载器文件。
pub fn rename_silk_profile_dir(game: &str, old: &str, new: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let from = paths::silk_profile_dir(root, old);
    let to = paths::silk_profile_dir(root, new);
    if !from.exists() || same_dir(&from, &to) {
        return Ok(());
    }
    if to.exists() {
        return Err(format!("方案目录已存在：{}", to.display()));
    }
    let link = paths::silk_bepinex_dir(root);
    let linked = is_link(&link)
        && link_target(&link)
            .map(|t| same_dir(&t, &from.join("BepInEx")))
            .unwrap_or(false);
    if linked {
        remove_link(&link)?;
    }
    if let Err(e) = retry_fs(|| std::fs::rename(&from, &to)) {
        if linked {
            let _ = create_link(&link, &from.join("BepInEx"));
        }
        return Err(format!("重命名方案目录失败：{e}"));
    }
    if linked {
        create_link(&link, &to.join("BepInEx"))?;
        sync_root_loader_files(root, &to)?;
    }
    Ok(())
}

/// 丝之歌删除方案时连同它的整套 `BepInEx` 目录一起删掉。
pub fn remove_silk_profile_dir(game: &str, name: &str) -> Result<(), String> {
    if game.trim().is_empty() {
        return Ok(());
    }
    let root = Path::new(game);
    let dir = paths::silk_profile_dir(root, name);
    let link = paths::silk_bepinex_dir(root);
    if is_link(&link)
        && link_target(&link)
            .map(|t| same_dir(&t, &dir.join("BepInEx")))
            .unwrap_or(false)
    {
        return Err("这是当前正在使用的方案，请先切换到别的方案再删除".to_string());
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("删除方案目录失败：{e}"))?;
    }
    let _ = std::fs::remove_dir(paths::silk_profiles_root(root));
    Ok(())
}

/// 数一个方案目录里有多少个 Mod（子文件夹含 dll 或散装 dll，跳过 Disabled）。
pub fn count_mods(dir: &Path) -> usize {    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "Disabled" || name.starts_with('.') {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if has_dll(&entry.path()) {
                total += 1;
            }
        } else if name.to_ascii_lowercase().ends_with(".dll") {
            total += 1;
        }
    }
    total
}

fn has_dll(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.file_type().map(|t| t.is_file()).unwrap_or(false)
            && entry
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .ends_with(".dll")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn junction_is_detected_and_removable_without_touching_target() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-junction-{}-{nanos}",
            std::process::id()
        ));
        let target = root.join("target");
        let link = root.join("link");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep.dll"), b"x").unwrap();

        create_link(&link, &target).expect("创建目录联接应成功");
        assert!(is_link(&link), "junction 必须被识别为链接，否则会误走搬文件路径");
        assert!(same_dir(&link, &target), "联接应指向目标目录");

        remove_link(&link).expect("删除联接应成功");
        assert!(!link.exists(), "联接本身应被删除");
        assert!(
            target.join("keep.dll").exists(),
            "删除联接不能动目标目录里的内容"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn enter_profile_mode_moves_plain_mods_and_restore_puts_them_back() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-plain-mode-{}-{nanos}",
            std::process::id()
        ));
        let game = root.join("game");
        let mods = paths::mods_dir(&game);
        std::fs::create_dir_all(mods.join("Known")).unwrap();
        std::fs::write(mods.join("Known/known.dll"), b"x").unwrap();
        let game_str = game.to_string_lossy().to_string();

        // 创建第一个方案：普通 Mods 整个搬进方案目录，Mods 变成指向它的联接。
        enter_profile_mode(&game_str, "第一套").expect("进入方案模式应成功");
        assert!(is_link(&mods), "进入方案模式后 Mods 应为联接");
        let profile_dir = paths::profile_dir(&game, "第一套");
        assert!(
            profile_dir.join("Known/known.dll").exists(),
            "原有 Mod 应原样落到第一套方案目录里"
        );
        assert!(
            mods.join("Known/known.dll").exists(),
            "通过联接仍应能看到原有 Mod"
        );

        // 删光方案：方案目录搬回普通 Mods，联接消失，Mod 都还在。
        restore_plain_mods(&game_str).expect("恢复常规加载应成功");
        assert!(!is_link(&mods), "恢复后 Mods 应为普通文件夹");
        assert!(
            mods.join("Known/known.dll").exists(),
            "恢复后原有 Mod 应还在普通 Mods 目录里"
        );
        assert!(!profile_dir.exists(), "恢复后方案目录应已搬走");
        assert!(
            !paths::profiles_root(&game).exists(),
            "方案目录搬空后 KMProfiles 文件夹也不该留着"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn silk_profiles_isolate_whole_bepinex_with_junction() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-silk-profiles-{}-{nanos}",
            std::process::id()
        ));
        let game = root.join("game");
        let bepinex = game.join("BepInEx");
        std::fs::create_dir_all(bepinex.join("config")).unwrap();
        std::fs::create_dir_all(bepinex.join("core")).unwrap();
        std::fs::create_dir_all(bepinex.join("plugins/Known")).unwrap();
        std::fs::write(bepinex.join("config/BepInEx.cfg"), b"cfg").unwrap();
        std::fs::write(bepinex.join("core/BepInEx.dll"), b"core").unwrap();
        std::fs::write(bepinex.join("plugins/Known/known.dll"), b"x").unwrap();
        for name in SILK_LOADER_FILES {
            std::fs::write(game.join(name), name.as_bytes()).unwrap();
        }
        let plain_meta = game.join("BepInEx/.km-thunderstore.json");
        std::fs::write(&plain_meta, b"{\"team-Known\":{\"key\":\"team-Known\"}}").unwrap();
        let game_str = game.to_string_lossy().to_string();

        // 创建第一个方案：整个 BepInEx、安装记录和根加载器文件一起搬进方案目录。
        enter_silk_profile_mode(&game_str, "原版体验").expect("进入丝之歌方案模式应成功");
        assert!(is_link(&bepinex), "游戏根目录 BepInEx 应变成目录联接");
        let first = paths::silk_profile_dir(&game, "原版体验");
        assert!(first.join("BepInEx/core/BepInEx.dll").is_file());
        assert!(first.join("BepInEx/config/BepInEx.cfg").is_file());
        assert!(first.join("BepInEx/plugins/Known/known.dll").is_file());
        assert!(first.join("winhttp.dll").is_file(), "加载器文件应随方案保存");
        assert!(game.join("winhttp.dll").is_file(), "根目录仍应有加载器文件");
        assert!(
            paths::thunderstore_profile_meta_file(&first).is_file(),
            "安装记录应随方案隔离并存进方案自己的 BepInEx"
        );
        assert!(plain_meta.is_file(), "根目录联接下仍可读到当前方案的安装记录");
        assert_eq!(count_mods(&paths::silk_profile_plugins_dir(&game, "原版体验")), 1);
        assert!(same_dir(&active_silk_profile_dir(&game).unwrap(), &first));

        // 第二套方案完全独立：没有自己的 BepInEx 和加载器，切换后根目录也不再带加载器。
        create_silk_profile_dir(&game_str, "纯净档").unwrap();
        switch_silk_to(&game_str, "纯净档").expect("切换方案应成功");
        let second = paths::silk_profile_dir(&game, "纯净档");
        assert!(same_dir(&bepinex, &second.join("BepInEx")));
        assert!(!bepinex.join("core/BepInEx.dll").exists(), "不同方案的核心文件互不可见");
        assert!(!bepinex.join("plugins/Known/known.dll").exists(), "不同方案互不可见");
        assert!(!game.join("winhttp.dll").exists(), "空方案不应借用别的方案的加载器");
        assert_eq!(count_mods(&paths::silk_profile_plugins_dir(&game, "纯净档")), 0);

        // 当前联接指向的方案改名，联接要跟着走。
        rename_silk_profile_dir(&game_str, "纯净档", "无插件").expect("方案改名应成功");
        let renamed = paths::silk_profile_dir(&game, "无插件");
        assert!(same_dir(&bepinex, &renamed.join("BepInEx")));
        assert!(!second.exists());

        // 切回第一套：核心、配置、加载器都随方案恢复。
        switch_silk_to(&game_str, "原版体验").expect("切回原方案应成功");
        assert!(same_dir(&bepinex, &first.join("BepInEx")));
        assert!(game.join("winhttp.dll").is_file());
        assert!(bepinex.join("core/BepInEx.dll").is_file());

        // 删掉非当前方案目录：只删它自己，不影响联接指向。
        remove_silk_profile_dir(&game_str, "无插件").expect("删除非当前方案应成功");
        assert!(!renamed.exists());
        assert!(same_dir(&bepinex, &first.join("BepInEx")));
        assert!(remove_silk_profile_dir(&game_str, "原版体验").is_err(), "当前方案不能直接删");

        // 删光方案：整套 BepInEx、安装记录和加载器搬回游戏根目录（记录回到老位置）。
        restore_silk_plain_mods(&game_str).expect("恢复普通加载应成功");
        assert!(!is_link(&bepinex), "恢复后 BepInEx 应为普通文件夹");
        assert!(!first.exists());
        assert!(!paths::silk_profiles_root(&game).exists());
        assert!(paths::thunderstore_meta_file(&game).is_file());
        assert!(plain_meta.is_file());
        assert!(bepinex.join("core/BepInEx.dll").is_file());
        assert!(bepinex.join("plugins/Known/known.dll").is_file());
        assert!(game.join("winhttp.dll").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn silk_legacy_shared_layout_migrates_to_full_bepinex_per_profile() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-silk-migrate-{}-{nanos}",
            std::process::id()
        ));
        let game = root.join("game");
        let bepinex = game.join("BepInEx");
        std::fs::create_dir_all(bepinex.join("config")).unwrap();
        std::fs::create_dir_all(bepinex.join("core")).unwrap();
        std::fs::write(bepinex.join("config/BepInEx.cfg"), b"cfg").unwrap();
        std::fs::write(bepinex.join("core/BepInEx.dll"), b"core").unwrap();
        for name in SILK_LOADER_FILES {
            std::fs::write(game.join(name), name.as_bytes()).unwrap();
        }
        let profiles = paths::silk_profiles_root(&game);
        std::fs::create_dir_all(profiles.join("A/Known")).unwrap();
        std::fs::write(profiles.join("A/Known/known.dll"), b"x").unwrap();
        std::fs::write(
            profiles.join("A/.km-thunderstore.json"),
            br#"{
  "team-Known": {"key":"team-Known","name":"Known","namespace":"team","version":"1.0","folder":"Known","installed_at":"2026-12-15","framework":false,"files":[],"enabled":true},
  "BepInEx-BepInExPack_Silksong": {"key":"BepInEx-BepInExPack_Silksong","name":"BepInExPack_Silksong","namespace":"BepInEx","version":"5.4.75304","folder":"BepInExPack","installed_at":"2026-12-15","framework":true,"files":[],"enabled":true},
  "silksong_modding-BepInExPack_Silksong": {"key":"silksong_modding-BepInExPack_Silksong","name":"BepInExPack_Silksong","namespace":"silksong_modding","version":"1.0.3","folder":"BepInExPack","installed_at":"2026-12-15","framework":true,"files":[],"enabled":true}
}"#,
        )
        .unwrap();
        std::fs::create_dir_all(profiles.join("B/Beta")).unwrap();
        std::fs::write(profiles.join("B/Beta/beta.dll"), b"y").unwrap();
        std::fs::write(
            profiles.join("B/.km-thunderstore.json"),
            br#"{
  "team-Beta": {"key":"team-Beta","name":"Beta","namespace":"team","version":"1.0","folder":"Beta","installed_at":"2026-12-15","framework":false,"files":[],"enabled":true}
}"#,
        )
        .unwrap();
        create_link(&bepinex.join("plugins"), &profiles.join("A")).unwrap();
        let game_str = game.to_string_lossy().to_string();

        ensure_silk_layout(&game_str, "B").expect("旧布局迁移应成功");
        assert!(is_link(&bepinex), "迁移后根 BepInEx 应变成联接");
        let a = paths::silk_profile_dir(&game, "A");
        let b = paths::silk_profile_dir(&game, "B");
        assert!(a.join("BepInEx/core/BepInEx.dll").is_file());
        assert!(a.join("BepInEx/config/BepInEx.cfg").is_file());
        assert!(a.join("BepInEx/plugins/Known/known.dll").is_file());
        assert!(a.join("winhttp.dll").is_file());
        assert!(b.join("BepInEx/core/BepInEx.dll").is_file());
        assert!(b.join("BepInEx/plugins/Beta/beta.dll").is_file());
        assert!(b.join("winhttp.dll").is_file());
        assert!(same_dir(&bepinex, &b.join("BepInEx")));
        assert!(game.join("winhttp.dll").is_file());
        assert!(bepinex.join("plugins/Beta/beta.dll").is_file());
        assert!(!bepinex.join("plugins/Known/known.dll").exists());

        // 旧版两条框架记录归一成一条当前包记录，并补到每个方案里（统一存进方案自己的 BepInEx）。
        let meta_a = read_meta_map(&paths::thunderstore_profile_meta_file(&a));
        let meta_b = read_meta_map(&paths::thunderstore_profile_meta_file(&b));
        for meta in [&meta_a, &meta_b] {
            assert!(meta.contains_key("silksong_modding-BepInExPack_Silksong"));
            assert!(!meta.contains_key("BepInEx-BepInExPack_Silksong"));
        }
        assert!(meta_a.contains_key("team-Known"));
        assert!(meta_b.contains_key("team-Beta"));
        assert!(!a.join(".km-thunderstore.json").exists(), "旧方案目录里的记录应已迁走");
        assert!(!b.join(".km-thunderstore.json").exists());

        switch_silk_to(&game_str, "A").expect("切回 A 应成功");
        assert!(bepinex.join("plugins/Known/known.dll").is_file());
        assert!(!bepinex.join("plugins/Beta/beta.dll").exists());
        remove_silk_profile_dir(&game_str, "B").expect("删除非当前方案应成功");
        assert!(!paths::thunderstore_profile_meta_file(&b).exists());
        restore_silk_plain_mods(&game_str).expect("恢复普通加载应成功");
        assert!(!is_link(&bepinex));
        assert!(bepinex.join("plugins/Known/known.dll").is_file());
        assert!(paths::thunderstore_meta_file(&game).is_file());
        assert!(bepinex.join(".km-thunderstore.json").is_file());
        assert!(game.join("winhttp.dll").is_file());
        assert!(!profiles.exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
