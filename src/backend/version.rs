//! 游戏版本门禁：只认 `hollow_knight_Data/globalgamemanagers` 的 SHA256。
//!
//! 为什么不是 Assembly-CSharp.dll 的哈希（Python 版踩过的坑，别改回去）：
//!   - hollow_knight.exe 里写的是 Unity 引擎版本，不是游戏版本；
//!   - 目录名（Hollow.Knight.v1.5.78.11833）用户能随便改；
//!   - Steam 的 appmanifest 只有 Steam 版才有；
//!   - 装上 Modding API 后 Assembly-CSharp.dll 就被注入了，拿不到原版哈希。
//!
//! globalgamemanagers 随游戏版本变化，且任何 Mod / API 注入都不会碰它，
//! 所以它是唯一可靠的指纹。

use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::backend::paths::{data_dir, game_exe};

pub const REQUIRED_VERSION: &str = "1.5.78.11833";

pub const FAIL_HINT: &str = "版本校验不通过（当前不是1.5.78.11833版本，请操作：Steam 库右键游戏→ 属性→ 游戏版本及测试版→ 选择1.5.78.11833）";
/// 日志里的简短版本错误；首页红字用 FAIL_HINT，日志不再重复整段操作指引。
pub const FAIL_LOG: &str = "版本校验不通过，当前不是1.5.78.11833版本";

/// {globalgamemanagers 的 sha256 -> 版本名}
const KNOWN_SECONDARY_SHA256: &[(&str, &str)] = &[(
    "57ebbd860f452878d82000ed7caa9d40f22436ffcc1e56088eec28683c486efa",
    REQUIRED_VERSION,
)];

/// 已知原版 dll 指纹。只用于在「还原原版」前核对内置 dll 是否货真价实。
const KNOWN_VANILLA_DLL: &[&str] = &["fcc01e0df1b841a8faf6b5e39f27030f63204ad02f430b3defa262134ae4e8a0"];

#[derive(Clone)]
pub struct Check {
    pub ok: bool,
    pub version: String,
    pub message: String,
    pub detail: String,
}

impl Check {
    fn fail(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { ok: false, version: String::new(), message: message.into(), detail: detail.into() }
    }
}

pub fn sha256_file(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 512 * 1024];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Some(hex(&hasher.finalize()))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// 核对游戏版本。传入空路径时直接给出「未选择游戏路径」。
pub fn check(game_path: &str) -> Check {
    if game_path.trim().is_empty() {
        return Check::fail("未选择游戏路径", "请先选择《空洞骑士》游戏目录。");
    }
    let root = Path::new(game_path);
    if !game_exe(root).is_file() {
        return Check::fail(
            "路径不是游戏目录",
            format!(
                "在 {game_path} 下没找到游戏主程序（hollow_knight.exe 或 Hollow Knight.exe），请选择游戏根目录。"
            ),
        );
    }

    let marker = data_dir(root).join("globalgamemanagers");
    if !marker.is_file() {
        return Check::fail(
            "无法确认游戏版本",
            "未找到 hollow_knight_Data/globalgamemanagers（GOG 版为 Hollow Knight_Data/globalgamemanagers），无法确认游戏版本。请确认游戏路径指向完整的《空洞骑士》安装目录。",
        );
    }

    let Some(hash) = sha256_file(&marker) else {
        return Check::fail("读取游戏文件失败", "读取 globalgamemanagers 失败，可能被其它程序占用。");
    };

    if let Some((_, version)) = KNOWN_SECONDARY_SHA256.iter().find(|(known, _)| *known == hash) {
        return Check {
            ok: true,
            version: (*version).to_string(),
            message: format!("版本校验通过（{version}）"),
            detail: "可以安装 API 与启动游戏".to_string(),
        };
    }

    Check::fail(FAIL_HINT, FAIL_HINT)
}

/// 内置原版 dll 是否确实是 1.5.78 原版（写入游戏目录前必须核对）。
pub fn builtin_vanilla_ok(path: &Path) -> bool {
    match sha256_file(path) {
        Some(hash) => KNOWN_VANILLA_DLL.contains(&hash.as_str()),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_path_is_not_a_version_mismatch() {
        let empty = check("");
        let blank = check("   ");
        for result in [empty, blank] {
            assert!(!result.ok);
            assert_eq!(result.message, "未选择游戏路径");
            assert_ne!(result.message, FAIL_HINT);
            assert_ne!(result.detail, FAIL_HINT);
        }
    }

    #[test]
    fn gog_layout_passes_directory_check() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "km-version-gog-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("Hollow Knight_Data")).unwrap();
        std::fs::write(root.join("Hollow Knight.exe"), b"exe").unwrap();
        std::fs::write(root.join("Hollow Knight_Data/globalgamemanagers"), b"data").unwrap();
        let result = check(&root.to_string_lossy());
        assert_ne!(result.message, "路径不是游戏目录");
        assert!(
            !result.detail.contains("没找到游戏主程序"),
            "GOG 版 Hollow Knight.exe 不能被当成非游戏目录: {}",
            result.detail
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
