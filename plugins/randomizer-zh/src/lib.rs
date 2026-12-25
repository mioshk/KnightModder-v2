//! Randomizer 4 汉化 —— 插件包 DLL（cdylib）+ 自带 WebView2 界面。
//!
//! 把内嵌的中文汉化 `language.json` 安装到
//! `<游戏目录>/hollow_knight_Data/Managed/Mods/Randomizer 4/language.json`。
//! RandomizerMod 4 启动时在 `LocalizationData.Load()` 读取该文件（键为英文原文，
//! 值为中文），所以安装/恢复后需要重启游戏才会生效。
//!
//! 插件包 = 单个 plugin.dll（内嵌界面资源与汉化文件），界面由插件自己的
//! HTML/CSS/JS 在宿主内嵌的 WebView2 里渲染，通过 km.invoke 调 DLL 的
//! km_plugin_action；DLL 与宿主约定 km_plugin_info / km_plugin_view /
//! km_plugin_action / km_plugin_free / km_plugin_ui 导出。

use serde::Deserialize;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const PLUGIN_ID: &str = "randomizer-zh";
const PLUGIN_NAME: &str = "Randomizer 4 汉化";
const PLUGIN_VERSION: &str = "1.0.0";

/// 内嵌的中文汉化文件（标准 JSON，UTF-8 无 BOM）。
const LANGUAGE_JSON: &str = include_str!("../language.json");
/// RandomizerMod 的安装目录名（csproj CopyMod 目标固定为 Mods\Randomizer 4）。
const MOD_FOLDER: &str = "Randomizer 4";
/// 覆盖前把用户原来的 language.json 备份到这里（只备份第一次遇到的原文件）。
const BACKUP_FILE: &str = "language.json.km-bak";

// ---------- 传给 DLL 的 JSON ----------

#[derive(Deserialize, Default)]
struct Context {
    #[serde(default)]
    game_path: String,
}

#[derive(Deserialize, Default)]
struct Request {
    #[serde(default)]
    action: String,
    #[serde(default)]
    game_path: String,
}

// ---------- 路径与状态 ----------

fn mods_root(game_path: &str) -> Result<PathBuf, String> {
    if game_path.trim().is_empty() {
        return Err("宿主没有传入游戏路径，请先在 KnightModder 里选择空洞骑士目录。".to_string());
    }
    Ok(Path::new(game_path)
        .join("hollow_knight_Data")
        .join("Managed")
        .join("Mods"))
}

fn mod_dir(game_path: &str) -> Result<PathBuf, String> {
    Ok(mods_root(game_path)?.join(MOD_FOLDER))
}

fn entry_count() -> usize {
    static COUNT: OnceLock<usize> = OnceLock::new();
    *COUNT.get_or_init(|| {
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(LANGUAGE_JSON)
            .map(|map| map.len())
            .unwrap_or(0)
    })
}

#[derive(Debug)]
struct StateInfo {
    mod_dir: PathBuf,
    /// Mods/Randomizer 4/RandomizerMod.dll 存在才算装了 Randomizer 4。
    mod_found: bool,
    /// language.json 存在。
    language_exists: bool,
    /// language.json 内容与本插件内嵌汉化完全一致。
    installed: bool,
    /// 存在语言文件，但不是本插件写入的（其它汉化/自定义）。
    other_language: bool,
    /// 存在原版备份额文件 language.json.km-bak。
    backup_exists: bool,
}

fn inspect(game_path: &str) -> Result<StateInfo, String> {
    let dir = mod_dir(game_path)?;
    let mod_found = dir.join("RandomizerMod.dll").is_file();
    let target = dir.join("language.json");
    let backup = dir.join(BACKUP_FILE);
    let language_exists = target.is_file();
    let installed = language_exists
        && fs::read(&target)
            .map(|bytes| bytes == LANGUAGE_JSON.as_bytes())
            .unwrap_or(false);
    Ok(StateInfo {
        backup_exists: backup.is_file(),
        mod_found,
        language_exists,
        installed,
        other_language: language_exists && !installed,
        mod_dir: dir,
    })
}

fn describe(info: &StateInfo) -> (&'static str, &'static str, String) {
    if !info.mod_found {
        (
            "未检测到 Randomizer 4",
            "warning",
            format!(
                "没有找到 hollow_knight_Data\\Managed\\Mods\\{MOD_FOLDER}\\RandomizerMod.dll，请先安装 Randomizer 4 模组"
            ),
        )
    } else if info.installed {
        (
            "已安装汉化",
            "success",
            "重启游戏后进入 Randomizer 4 菜单即可看到中文界面".to_string(),
        )
    } else if info.other_language {
        (
            "已有其它语言文件",
            "warning",
            "安装汉化前会自动把现有的 language.json 备份为 language.json.km-bak".to_string(),
        )
    } else if info.backup_exists {
        (
            "未安装汉化",
            "warning",
            "检测到原版备份 language.json.km-bak，可重新安装汉化".to_string(),
        )
    } else {
        (
            "英文原版",
            "default",
            "尚未安装汉化，点击「安装汉化」写入中文语言文件".to_string(),
        )
    }
}

// ---------- 业务逻辑 ----------

fn install_language(game_path: &str) -> Result<String, String> {
    let info = inspect(game_path)?;
    if !info.mod_found {
        return Err(format!(
            "未检测到 Randomizer 4 模组，请先安装 Randomizer 4（需要 Mods\\{MOD_FOLDER}\\RandomizerMod.dll）。"
        ));
    }
    if info.installed {
        return Ok("汉化已是最新版本，无需重复安装。".to_string());
    }
    let target = info.mod_dir.join("language.json");
    let backup = info.mod_dir.join(BACKUP_FILE);
    let mut backed_up = false;
    if info.language_exists {
        let existing = fs::read(&target).map_err(|e| format!("读取现有 language.json 失败：{e}"))?;
        // 只保留最早那份原版备份；重复安装/更新不覆盖它。
        if !backup.exists() {
            fs::write(&backup, &existing).map_err(|e| format!("备份原 language.json 失败：{e}"))?;
            backed_up = true;
        }
    }
    fs::write(&target, LANGUAGE_JSON.as_bytes())
        .map_err(|e| format!("写入 language.json 失败：{e}"))?;
    if backed_up {
        Ok("中文汉化已安装，原 language.json 已备份为 language.json.km-bak。重启游戏后生效。".to_string())
    } else {
        Ok("中文汉化已安装！请重启游戏，再打开 Randomizer 4 菜单即可看到中文。".to_string())
    }
}

fn restore_english(game_path: &str) -> Result<String, String> {
    let info = inspect(game_path)?;
    if !info.mod_found {
        return Err(format!(
            "未检测到 Randomizer 4 模组（需要 Mods\\{MOD_FOLDER}\\RandomizerMod.dll）。"
        ));
    }
    let target = info.mod_dir.join("language.json");
    let backup = info.mod_dir.join(BACKUP_FILE);
    if backup.is_file() {
        let original = fs::read(&backup).map_err(|e| format!("读取原版备份失败：{e}"))?;
        fs::write(&target, &original).map_err(|e| format!("恢复 language.json 失败：{e}"))?;
        fs::remove_file(&backup).map_err(|e| format!("清理备份文件失败：{e}"))?;
        return Ok("已恢复原来的 language.json，重启游戏后生效。".to_string());
    }
    if target.is_file() {
        fs::remove_file(&target).map_err(|e| format!("删除 language.json 失败：{e}"))?;
        return Ok("已删除汉化文件，重启游戏后恢复英文。".to_string());
    }
    Ok("当前没有安装汉化，无需恢复。".to_string())
}

fn open_mod_folder(game_path: &str) -> Result<(), String> {
    let dir = mod_dir(game_path)?;
    if !dir.is_dir() {
        return Err(format!("找不到 Randomizer 4 模组目录：{}", dir.display()));
    }
    std::process::Command::new("explorer")
        .arg(&dir)
        .spawn()
        .map_err(|e| format!("打开文件夹失败：{e}"))?;
    Ok(())
}

// ---------- JSON 输出 ----------

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn build_action_result(message: &str, refresh: bool, error: &str) -> String {
    format!(
        r#"{{"message":{},"refresh":{},"error":{}}}"#,
        json_str(message),
        if refresh { "true" } else { "false" },
        json_str(error)
    )
}

fn build_web_state(game_path: &str) -> String {
    let entries = entry_count();
    match inspect(game_path) {
        Err(err) => format!(
            r#"{{"mod_found":false,"installed":false,"language_exists":false,"other_language":false,"backup_exists":false,"status":"未选择游戏目录","tone":"warning","subtitle":{},"mod_dir":"","entries":{},"version":{}}}"#,
            json_str(&err),
            entries,
            json_str(PLUGIN_VERSION)
        ),
        Ok(info) => {
            let (status, tone, subtitle) = describe(&info);
            format!(
                r#"{{"mod_found":{},"installed":{},"language_exists":{},"other_language":{},"backup_exists":{},"status":{},"tone":{},"subtitle":{},"mod_dir":{},"entries":{},"version":{}}}"#,
                info.mod_found,
                info.installed,
                info.language_exists,
                info.other_language,
                info.backup_exists,
                json_str(status),
                json_str(tone),
                json_str(&subtitle),
                json_str(&info.mod_dir.to_string_lossy()),
                entries,
                json_str(PLUGIN_VERSION)
            )
        }
    }
}

fn build_view(ctx: &Context) -> String {
    let (status, tone, subtitle, installed, backup_exists) = match inspect(&ctx.game_path) {
        Ok(info) => {
            let (status, tone, subtitle) = describe(&info);
            (
                status.to_string(),
                tone.to_string(),
                subtitle,
                info.installed,
                info.backup_exists,
            )
        }
        Err(err) => (
            "未选择游戏目录".to_string(),
            "warning".to_string(),
            err,
            false,
            false,
        ),
    };
    let primary_label = if installed { "重新安装汉化" } else { "安装汉化" };
    let restore_btn = if installed || backup_exists {
        r#"{"label":"恢复英文","action":"restore","arg":"","file_picker":false,"icon":"refresh"}"#
    } else {
        "null"
    };
    let action_subtitle = format!("写入 Mods\\{MOD_FOLDER}\\language.json");
    format!(
        r#"{{"title":{},"sections":[
            {{"type":"hero","title":{},"subtitle":{},"status":{},"tone":{},"status_action":null}},
            {{"type":"action_row","title":"安装中文汉化","subtitle":{},"action":"install","label":{},"file_picker":false,"arg":"","icon":"download","prompt":"","extra_button":{}}}
        ]}}"#,
        json_str(PLUGIN_NAME),
        json_str(PLUGIN_NAME),
        json_str(&subtitle),
        json_str(&status),
        json_str(&tone),
        json_str(&action_subtitle),
        json_str(primary_label),
        restore_btn
    )
}

// ---------- C ABI 导出 ----------

/// 分配一个 C 字符串给宿主；宿主用完必须调用 km_plugin_free 释放。
fn into_c(json: String) -> *mut c_char {
    match CString::new(json) {
        Ok(s) => s.into_raw(),
        Err(_) => CString::new("{}").unwrap().into_raw(),
    }
}

unsafe fn read_json(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

/// 内嵌在 DLL 里的 WebView 界面资源：分发时只需一个 plugin.dll。
const UI_FILES: &[(&str, &[u8])] = &[
    ("index.html", include_bytes!("../ui/index.html")),
    ("style.css", include_bytes!("../ui/style.css")),
    ("app.js", include_bytes!("../ui/app.js")),
];

/// 宿主通过自定义协议向 DLL 请求界面资源。
/// `name` 为相对 UI 根目录的路径，返回静态数据指针并写入长度；找不到返回空指针。
#[no_mangle]
pub unsafe extern "C" fn km_plugin_ui(name: *const c_char, out_len: *mut usize) -> *const u8 {
    if !out_len.is_null() {
        *out_len = 0;
    }
    let raw = read_json(name);
    let rel = raw.trim().trim_start_matches('/');
    let rel = rel.strip_prefix("./").unwrap_or(rel);
    let rel = if rel.is_empty() { "index.html" } else { rel };
    if rel.contains("..") || rel.contains('\\') {
        return std::ptr::null();
    }
    for (path, bytes) in UI_FILES {
        if *path == rel {
            if !out_len.is_null() {
                *out_len = bytes.len();
            }
            return bytes.as_ptr();
        }
    }
    std::ptr::null()
}

#[no_mangle]
pub extern "C" fn km_plugin_info() -> *mut c_char {
    into_c(format!(
        r#"{{"id":{},"name":{},"version":{},"game":"hk","description":"为空洞骑士 Randomizer 4 模组安装中文汉化，让游戏内的随机设置菜单与提示显示中文；界面在 KnightModder 内显示。"}}"#,
        json_str(PLUGIN_ID),
        json_str(PLUGIN_NAME),
        json_str(PLUGIN_VERSION)
    ))
}

#[no_mangle]
pub extern "C" fn km_plugin_view(ctx_json: *const c_char) -> *mut c_char {
    let json = unsafe { read_json(ctx_json) };
    let ctx: Context = serde_json::from_str(&json).unwrap_or_default();
    into_c(build_view(&ctx))
}

#[no_mangle]
pub extern "C" fn km_plugin_action(req_json: *const c_char) -> *mut c_char {
    let json = unsafe { read_json(req_json) };
    let req: Request = serde_json::from_str(&json).unwrap_or_default();
    let result = match req.action.as_str() {
        "install" => match install_language(&req.game_path) {
            Ok(message) => build_action_result(&message, true, ""),
            Err(error) => build_action_result("", false, &error),
        },
        "restore" => match restore_english(&req.game_path) {
            Ok(message) => build_action_result(&message, true, ""),
            Err(error) => build_action_result("", false, &error),
        },
        "open_folder" => match open_mod_folder(&req.game_path) {
            Ok(()) => build_action_result("", false, ""),
            Err(error) => build_action_result("", false, &error),
        },
        "refresh" => build_action_result("", true, ""),
        "state" => format!(
            r#"{{"message":"","refresh":false,"error":"","data":{}}}"#,
            build_web_state(&req.game_path)
        ),
        other => build_action_result("", false, &format!("未知动作：{other}")),
    };
    into_c(result)
}

/// 释放由本 DLL 分配的字符串（跨模块必须用同一分配器）。
#[no_mangle]
pub unsafe extern "C" fn km_plugin_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempGame {
        root: PathBuf,
    }

    impl TempGame {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir().join(format!(
                "randomizer-zh-test-{}-{}-{}",
                tag,
                std::process::id(),
                nanos
            ));
            fs::create_dir_all(&root).unwrap();
            TempGame { root }
        }

        fn game(&self) -> String {
            self.root.to_string_lossy().into_owned()
        }

        fn mod_dir(&self) -> PathBuf {
            self.root
                .join("hollow_knight_Data")
                .join("Managed")
                .join("Mods")
                .join(MOD_FOLDER)
        }

        fn with_mod(&self) -> &Self {
            let dir = self.mod_dir();
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("RandomizerMod.dll"), b"fake dll").unwrap();
            self
        }
    }

    impl Drop for TempGame {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn call_action(req: &str) -> serde_json::Value {
        let ptr = km_plugin_action(CString::new(req).unwrap().as_ptr());
        let text = unsafe { read_json(ptr) };
        unsafe { km_plugin_free(ptr) };
        serde_json::from_str(&text).unwrap()
    }

    fn req_path(path: &str, action: &str) -> String {
        format!(r#"{{"action":"{}","game_path":{}}}"#, action, json_str(path))
    }

    #[test]
    fn info_is_valid_json() {
        let ptr = km_plugin_info();
        let text = unsafe { read_json(ptr) };
        unsafe { km_plugin_free(ptr) };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["id"], "randomizer-zh");
        assert_eq!(value["version"], "1.0.0");
        assert_eq!(value["game"], "hk");
        assert!(value["description"].as_str().unwrap().contains("Randomizer 4"));
    }

    #[test]
    fn embedded_language_is_valid_and_complete() {
        let map: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(LANGUAGE_JSON).expect("language.json 必须是合法 JSON");
        assert!(map.len() > 1200, "词条数过少: {}", map.len());
        for key in [
            "Randomizer",
            "Randomizer 4",
            "Begin Randomization",
            "Required Skips",
            "Randomized Items",
            "Start Location",
            "Start Items",
            "Miscellaneous",
            "Curse Options",
            "Transition Randomizer",
            "Duplicate Items",
            "Split Group Randomizer",
            "Mask Shards: Four Shards Per Mask",
            "Fireball Upgrade: Normal",
            "Profile",
            "Time Randomizing",
        ] {
            assert!(map.contains_key(key), "缺少词条: {key}");
        }
        // 拼接用空值必须保持空串，否则说明拼接会被插进多余文字
        assert_eq!(map.get("The ability to ").unwrap(), "");
        assert_eq!(map.get("The abilities to ").unwrap(), "");
        // 只有两个拼接前缀允许为空
        for (k, v) in &map {
            if v.as_str() == Some("") {
                assert!(
                    k == "The ability to " || k == "The abilities to ",
                    "空译文词条: {k}"
                );
            }
        }
    }

    #[test]
    fn ui_resources_are_embedded() {
        let names = ["index.html", "style.css", "app.js", ""];
        for name in names {
            let c = CString::new(name).unwrap();
            let mut len = 0usize;
            let ptr = unsafe { km_plugin_ui(c.as_ptr(), &mut len) };
            assert!(!ptr.is_null(), "缺少内嵌资源: {name}");
            assert!(len > 0);
        }
        let bad = CString::new("../language.json").unwrap();
        let mut len = 0usize;
        assert!(unsafe { km_plugin_ui(bad.as_ptr(), &mut len) }.is_null());
        assert_eq!(len, 0);
    }

    #[test]
    fn state_without_game_path_reports_missing_dir() {
        let res = call_action(r#"{"action":"state"}"#);
        assert_eq!(res["error"], "");
        let data = &res["data"];
        assert_eq!(data["mod_found"], false);
        assert_eq!(data["installed"], false);
        assert_eq!(data["status"], "未选择游戏目录");
        assert_eq!(data["entries"], entry_count());
        assert_eq!(data["version"], PLUGIN_VERSION);
    }

    #[test]
    fn install_then_restore_roundtrip() {
        let game = TempGame::new("roundtrip");
        game.with_mod();
        let path = game.game();

        let res = call_action(&req_path(&path, "state"));
        assert_eq!(res["data"]["mod_found"], true);
        assert_eq!(res["data"]["installed"], false);
        assert_eq!(res["data"]["language_exists"], false);
        assert_eq!(res["data"]["status"], "英文原版");

        let res = call_action(&req_path(&path, "install"));
        assert_eq!(res["error"], "");
        assert_eq!(res["refresh"], true);
        assert!(res["message"].as_str().unwrap().contains("已安装"));
        assert_eq!(
            fs::read_to_string(game.mod_dir().join("language.json")).unwrap(),
            LANGUAGE_JSON
        );
        assert!(!game.mod_dir().join(BACKUP_FILE).exists());

        let res = call_action(&req_path(&path, "state"));
        assert_eq!(res["data"]["installed"], true);
        assert_eq!(res["data"]["status"], "已安装汉化");

        // 重复安装不报错也不重复提示
        let res = call_action(&req_path(&path, "install"));
        assert_eq!(res["error"], "");
        assert!(res["message"].as_str().unwrap().contains("最新"));

        let res = call_action(&req_path(&path, "restore"));
        assert_eq!(res["error"], "");
        assert_eq!(
            fs::read_to_string(game.mod_dir().join("language.json")).ok(),
            None
        );
        let res = call_action(&req_path(&path, "state"));
        assert_eq!(res["data"]["installed"], false);
        assert_eq!(res["data"]["language_exists"], false);
        assert_eq!(res["data"]["status"], "英文原版");

        // 没有汉化时再点恢复：不报错，提示无需恢复
        let res = call_action(&req_path(&path, "restore"));
        assert_eq!(res["error"], "");
        assert!(res["message"].as_str().unwrap().contains("无需恢复"));
    }

    #[test]
    fn install_backs_up_existing_language_and_restore_returns_it() {
        let game = TempGame::new("backup");
        game.with_mod();
        let path = game.game();
        let original = r#"{"Randomizer":"My Custom"}"#;
        let target = game.mod_dir().join("language.json");
        let backup = game.mod_dir().join(BACKUP_FILE);
        fs::write(&target, original).unwrap();

        let res = call_action(&req_path(&path, "state"));
        assert_eq!(res["data"]["other_language"], true);
        assert_eq!(res["data"]["status"], "已有其它语言文件");

        let res = call_action(&req_path(&path, "install"));
        assert_eq!(res["error"], "");
        assert!(res["message"].as_str().unwrap().contains("备份"));
        assert_eq!(fs::read_to_string(&target).unwrap(), LANGUAGE_JSON);
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);

        // 再次安装（模拟更新）不能覆盖最早的原版备份
        fs::write(&target, "{\"Randomizer\":\"broken\"}").unwrap();
        let res = call_action(&req_path(&path, "install"));
        assert_eq!(res["error"], "");
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        assert_eq!(fs::read_to_string(&target).unwrap(), LANGUAGE_JSON);

        let res = call_action(&req_path(&path, "restore"));
        assert_eq!(res["error"], "");
        assert_eq!(fs::read_to_string(&target).unwrap(), original);
        assert!(!backup.exists());
    }

    #[test]
    fn restore_without_backup_removes_generated_file() {
        let game = TempGame::new("restore-delete");
        game.with_mod();
        let path = game.game();
        fs::write(game.mod_dir().join("language.json"), LANGUAGE_JSON).unwrap();
        let res = call_action(&req_path(&path, "restore"));
        assert_eq!(res["error"], "");
        assert!(!game.mod_dir().join("language.json").exists());
    }

    #[test]
    fn install_requires_randomizer_installed() {
        let game = TempGame::new("no-mod");
        let path = game.game();
        let res = call_action(&req_path(&path, "state"));
        assert_eq!(res["data"]["mod_found"], false);
        assert_eq!(res["data"]["status"], "未检测到 Randomizer 4");

        let res = call_action(&req_path(&path, "install"));
        assert!(res["error"].as_str().unwrap().contains("未检测到 Randomizer 4"));
        assert_eq!(res["refresh"], false);
        assert!(!game.mod_dir().join("language.json").exists());

        let res = call_action(&req_path(&path, "restore"));
        assert!(res["error"].as_str().unwrap().contains("未检测到 Randomizer 4"));
    }

    #[test]
    fn empty_game_path_is_rejected() {
        let res = call_action(&req_path("", "install"));
        assert!(res["error"].as_str().unwrap().contains("游戏路径"));
        let res = call_action(&req_path("", "state"));
        assert_eq!(res["data"]["mod_found"], false);
    }

    #[test]
    fn unknown_action_returns_error() {
        let res = call_action(r#"{"action":"nope"}"#);
        assert!(res["error"].as_str().unwrap().contains("未知动作"));
    }

    #[test]
    fn view_describes_installed_and_original_states() {
        let game = TempGame::new("view");
        game.with_mod();
        let ctx = format!(r#"{{"game_path":{}}}"#, json_str(&game.game()));
        let c = CString::new(ctx).unwrap();
        let ptr = km_plugin_view(c.as_ptr());
        let text = unsafe { read_json(ptr) };
        unsafe { km_plugin_free(ptr) };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["title"], "Randomizer 4 汉化");
        assert_eq!(value["sections"][0]["status"], "英文原版");
        assert_eq!(value["sections"][1]["action"], "install");

        let res = call_action(&req_path(&game.game(), "install"));
        assert_eq!(res["error"], "");
        let c = CString::new(format!(r#"{{"game_path":{}}}"#, json_str(&game.game()))).unwrap();
        let ptr = km_plugin_view(c.as_ptr());
        let text = unsafe { read_json(ptr) };
        unsafe { km_plugin_free(ptr) };
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["sections"][0]["status"], "已安装汉化");
        assert_eq!(value["sections"][1]["label"], "重新安装汉化");
        assert_eq!(value["sections"][1]["extra_button"]["action"], "restore");
    }
}
