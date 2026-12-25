//! 模组预设方案分享码：把方案名称、说明和 Mod 列表压成一段可复制的文本。
//!
//! 分享码格式固定为 `KM1-<Base64URL(无填充) < deflate(zip(JSON)) >>`：
//! 不落地任何 JSON 文件，复制整串发送即可；解码时容忍换行、空格和前后附带聊天文字。
//! 分享码只带 Mod 标识（空洞骑士是 Mod 原名，丝之歌是 `命名空间/包名`），
//! 导入后由界面按当前游戏的在线目录逐个重新下载安装。

use std::collections::HashSet;
use std::io::{Cursor, Read, Write};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

pub const SHARE_PREFIX: &str = "KM1-";
pub const MAX_SHARE_NAME_CHARS: usize = 24;
pub const MAX_SHARE_DESC_CHARS: usize = 233;
pub const MAX_SHARE_MODS: usize = 400;
pub const MAX_SHARE_MOD_CHARS: usize = 120;
const MAX_CODE_CHARS: usize = 64 * 1024;
const MAX_PACKED_BYTES: usize = 48 * 1024;
const MAX_JSON_BYTES: usize = 64 * 1024;

/// 分享码解出来的方案内容，已经过清洗与去重。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedProfile {
    #[serde(rename = "v")]
    pub version: u8,
    /// `hk` = 空洞骑士，`ss` = 空洞骑士：丝之歌。
    #[serde(rename = "g")]
    pub game: String,
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "d", default)]
    pub description: String,
    #[serde(rename = "m", default)]
    pub mods: Vec<String>,
}

pub fn game_label(code: &str) -> &'static str {
    match code {
        "hk" => "空洞骑士",
        "ss" => "空洞骑士：丝之歌",
        _ => "未知游戏",
    }
}

fn clean_name(raw: &str) -> String {
    let name: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_SHARE_NAME_CHARS)
        .collect();
    let name = name.trim().to_string();
    if name.is_empty() {
        "导入的方案".to_string()
    } else {
        name
    }
}

fn clean_description(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(MAX_SHARE_DESC_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

fn clean_mods(game: &str, mods: &[String]) -> Result<Vec<String>, String> {
    if mods.len() > MAX_SHARE_MODS {
        return Err(format!("方案里的 Mod 数量超过上限（{MAX_SHARE_MODS} 个）"));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in mods {
        let item = raw.trim();
        if item.is_empty() {
            continue;
        }
        if item.chars().count() > MAX_SHARE_MOD_CHARS {
            return Err(format!(
                "方案里的 Mod 标识过长（超过 {MAX_SHARE_MOD_CHARS} 个字符）：{}…",
                item.chars().take(24).collect::<String>()
            ));
        }
        if game == "ss" {
            let Some((namespace, name)) = item.split_once('/') else {
                return Err(format!(
                    "分享码里的丝之歌 Mod 标识格式不正确（应为 命名空间/包名）：{item}"
                ));
            };
            if namespace.trim().is_empty()
                || name.trim().is_empty()
                || name.contains('/')
                || namespace != namespace.trim()
                || name != name.trim()
            {
                return Err(format!(
                    "分享码里的丝之歌 Mod 标识格式不正确（应为 命名空间/包名）：{item}"
                ));
            }
        }
        let key = item.to_lowercase();
        if seen.insert(key) {
            out.push(item.to_string());
        }
    }
    if out.len() > MAX_SHARE_MODS {
        return Err(format!("方案里的 Mod 数量超过上限（{MAX_SHARE_MODS} 个）"));
    }
    out.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    Ok(out)
}

/// 把一套方案编码成可直接复制的分享码。
pub fn encode_share_code(
    game: &str,
    name: &str,
    description: &str,
    mods: &[String],
) -> Result<String, String> {
    if game != "hk" && game != "ss" {
        return Err("未知的游戏类型，无法生成分享码".to_string());
    }
    let payload = SharedProfile {
        version: 1,
        game: game.to_string(),
        name: clean_name(name),
        description: clean_description(description),
        mods: clean_mods(game, mods)?,
    };
    let json = serde_json::to_vec(&payload)
        .map_err(|e| format!("生成方案分享码失败：{e}"))?;
    let cursor = Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(cursor);
    let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    writer
        .start_file("p", options)
        .map_err(|e| format!("压缩方案分享码失败：{e}"))?;
    writer
        .write_all(&json)
        .map_err(|e| format!("压缩方案分享码失败：{e}"))?;
    let cursor = writer
        .finish()
        .map_err(|e| format!("压缩方案分享码失败：{e}"))?;
    let packed = cursor.into_inner();
    if packed.len() > MAX_PACKED_BYTES {
        return Err("方案内容太多，生成的分享码超出长度上限".to_string());
    }
    Ok(format!("{SHARE_PREFIX}{}", URL_SAFE_NO_PAD.encode(packed)))
}

/// 解析分享码。允许用户粘贴时带换行、空格或前后聊天文字，只提取 `KM1-` 后的
/// Base64URL 片段再解压校验。
pub fn decode_share_code(input: &str) -> Result<SharedProfile, String> {
    let compact: String = input
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}'
                )
        })
        .collect();
    let Some(start) = compact.find(SHARE_PREFIX) else {
        return Err("分享码格式不正确：应以 KM1- 开头".to_string());
    };
    let rest = &compact[start + SHARE_PREFIX.len()..];
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if token.is_empty() {
        return Err("分享码内容为空".to_string());
    }
    if token.len() > MAX_CODE_CHARS {
        return Err("分享码内容过长，不是有效的方案分享码".to_string());
    }
    let packed = URL_SAFE_NO_PAD
        .decode(token.as_bytes())
        .map_err(|_| "分享码已损坏或不是有效的方案分享码".to_string())?;
    if packed.is_empty() || packed.len() > MAX_PACKED_BYTES {
        return Err("分享码已损坏或不是有效的方案分享码".to_string());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(packed))
        .map_err(|_| "分享码已损坏或不是有效的方案分享码".to_string())?;
    if archive.len() != 1 {
        return Err("分享码内容结构不正确".to_string());
    }
    let file = archive
        .by_index(0)
        .map_err(|_| "分享码内容结构不正确".to_string())?;
    if file.size() > MAX_JSON_BYTES as u64 {
        return Err("分享码内容过大，不是有效的方案分享码".to_string());
    }
    let mut text = String::new();
    file.take(MAX_JSON_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| "分享码内容不是有效的方案数据".to_string())?;
    if text.len() > MAX_JSON_BYTES {
        return Err("分享码内容过大，不是有效的方案分享码".to_string());
    }
    let raw: SharedProfile =
        serde_json::from_str(&text).map_err(|_| "分享码内容已损坏或不是方案分享码".to_string())?;
    if raw.version != 1 {
        return Err("这个分享码来自更新的 KnightModder 版本，请先更新软件".to_string());
    }
    if raw.game != "hk" && raw.game != "ss" {
        return Err("分享码里的游戏类型无法识别".to_string());
    }
    Ok(SharedProfile {
        version: raw.version,
        game: raw.game.clone(),
        name: clean_name(&raw.name),
        description: clean_description(&raw.description),
        mods: clean_mods(&raw.game, &raw.mods)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_code_roundtrips_hollow_profile() {
        let mods = vec![
            "Benchwarp".to_string(),
            "Pale Court".to_string(),
            "Benchwarp".to_string(),
        ];
        let code = encode_share_code("hk", " 我的通关档 ", " 稳定帧数 ", &mods).unwrap();
        assert!(code.starts_with(SHARE_PREFIX));
        let decoded = decode_share_code(&code).unwrap();
        assert_eq!(decoded.version, 1);
        assert_eq!(decoded.game, "hk");
        assert_eq!(decoded.name, "我的通关档");
        assert_eq!(decoded.description, "稳定帧数");
        assert_eq!(
            decoded.mods,
            vec!["Benchwarp".to_string(), "Pale Court".to_string()]
        );
    }

    #[test]
    fn share_code_roundtrips_silk_profile_with_chat_text_and_newlines() {
        let mods = vec![
            "Owner-Mod".to_string(),
            "team/Hooks".to_string(),
        ];
        let code = encode_share_code("ss", "丝之歌稳定档", "", &["Claw/Hooks".to_string()]).unwrap();
        let wrapped = format!("快用这个：\n{}\n 谢谢！", code);
        let decoded = decode_share_code(&wrapped).unwrap();
        assert_eq!(decoded.game, "ss");
        assert_eq!(decoded.mods, vec!["Claw/Hooks".to_string()]);

        let error = encode_share_code("ss", "x", "", &mods).unwrap_err();
        assert!(error.contains("命名空间/包名"), "丝之歌标识必须带命名空间分隔符: {error}");
    }

    #[test]
    fn share_code_rejects_garbage_and_broken_codes() {
        for bad in [
            "",
            "hello",
            "KM1-",
            "KM1-@@@@",
            "KM1-AAAA",
            "KM1-UEsDBBQAAAAIAA==",
        ] {
            assert!(decode_share_code(bad).is_err(), "坏分享码应被拒绝: {bad}");
        }
        let code = encode_share_code("hk", "A", "", &["B".to_string()]).unwrap();
        let broken = format!("{}x", &code[..code.len() - 1]);
        assert!(decode_share_code(&broken).is_err(), "缺字符的分享码应被拒绝");
    }

    #[test]
    fn share_code_cleans_limits_and_dedups_mods() {
        let long_name = "这是一个非常非常非常非常非常非常非常非常非常长的方案名称";
        let too_long = "超长".repeat(150);
        let code = encode_share_code(
            "hk",
            long_name,
            &too_long,
            &[" ".to_string(), " A ".to_string(), "a".to_string(), "B".to_string()],
        )
        .unwrap();
        let decoded = decode_share_code(&code).unwrap();
        assert_eq!(decoded.name.chars().count(), MAX_SHARE_NAME_CHARS);
        assert_eq!(decoded.description.chars().count(), MAX_SHARE_DESC_CHARS);
        assert_eq!(decoded.mods, vec!["A".to_string(), "B".to_string()]);
    }
}
