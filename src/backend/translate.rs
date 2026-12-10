//! README / 长文本翻译：走微软 Edge 的翻译端点。
//!
//! 逻辑移植自 Python 版 `utils/translator.py`：先把代码块、行内代码、图片、
//! 链接地址、HTML 标签、裸 URL 和强调标记换成 `ZX{n}ZX` 占位符再送译，
//! 翻完原样塞回。否则翻译器会把半角括号改全角、把反引号改中文引号，
//! 轻则样式丢失，重则链接和图片全部失效。

use std::collections::HashMap;

use regex::{Captures, Regex};
use serde_json::Value;

const TRANSLATE_URL: &str = "https://edge.microsoft.com/translate/translatetext";
const MAX_CHARS: usize = 4000;
const MAX_BATCH: usize = 20;
const TARGET: &str = "zh-Hans";

/// 翻译 Markdown；失败时返回错误，调用方负责保留原文并提示用户。
pub fn translate_markdown(markdown: &str) -> Result<String, String> {
    if markdown.trim().is_empty() {
        return Ok(markdown.to_string());
    }

    let (protected, store) = protect(markdown);
    let mut lines: Vec<String> = protected.split('\n').map(str::to_string).collect();

    // 整行被强调标记包住的行：剥掉标记单独送译，译完再套回去。
    let mut wraps: HashMap<usize, String> = HashMap::new();
    for (index, line) in lines.iter_mut().enumerate() {
        if let Some(mark) = wrapped_mark(line) {
            wraps.insert(index, mark.to_string());
            *line = line[mark.len()..line.len() - mark.len()].to_string();
        }
    }

    let mut out = Vec::new();
    let mut consumed = 0;
    for chunk in chunk_lines(&lines) {
        let start = consumed;
        consumed += chunk.len();
        if !chunk.iter().any(|line| !line.trim().is_empty()) {
            out.extend(chunk);
            continue;
        }
        let translated = post_batch(&[chunk.join("\n")])?
            .into_iter()
            .next()
            .unwrap_or_default();
        let mut parts: Vec<String> = translated.split('\n').map(str::to_string).collect();
        if parts.len() == chunk.len() {
            for (offset, part) in parts.iter_mut().enumerate() {
                if let Some(mark) = wraps.get(&(start + offset)) {
                    let inner: String = part
                        .chars()
                        .filter(|ch| *ch != '*' && *ch != '_')
                        .collect();
                    let inner = inner.trim();
                    if !inner.is_empty() {
                        *part = format!("{mark}{inner}{mark}");
                    }
                }
            }
        }
        out.extend(parts);
    }

    Ok(repair(&restore(out.join("\n"), &store)))
}

/// 批量翻译短文本（列表简介等）。一次请求送多条，返回顺序与入参一致。
pub fn translate_texts(texts: &[String]) -> Result<Vec<String>, String> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let (prepared, stores) = prepare_batch(texts);
    let translated = post_batch(&prepared)?;
    Ok(translated
        .into_iter()
        .zip(stores)
        .map(|(text, store)| repair(&restore(text, &store)))
        .collect())
}

/// 每条短文本各自占位，避免列表里一个包的代码/链接占位符串到另一个包。
fn prepare_batch(texts: &[String]) -> (Vec<String>, Vec<Vec<String>>) {
    let mut prepared = Vec::with_capacity(texts.len());
    let mut stores = Vec::with_capacity(texts.len());
    for text in texts {
        let (protected, store) = protect(text);
        prepared.push(protected);
        stores.push(store);
    }
    (prepared, stores)
}

fn post_batch(texts: &[String]) -> Result<Vec<String>, String> {
    let url = format!(
        "{TRANSLATE_URL}?from=&to={TARGET}&isEnterpriseClient=false"
    );
    let body = serde_json::to_string(texts).map_err(|e| format!("序列化翻译请求失败：{e}"))?;
    let mut last_error = "翻译失败".to_string();

    for _ in 0..3 {
        let response = crate::backend::net::agent()
            .post(&url)
            .set("Content-Type", "application/json")
            .send_string(&body);
        let text = match response {
            Ok(response) => match response.into_string() {
                Ok(text) => text,
                Err(e) => {
                    last_error = e.to_string();
                    continue;
                }
            },
            Err(e) => {
                last_error = e.to_string();
                continue;
            }
        };
        let data: Value = match serde_json::from_str(&text) {
            Ok(data) => data,
            Err(_) => {
                last_error = "返回内容不是 JSON".to_string();
                continue;
            }
        };
        let Some(items) = data.as_array() else {
            last_error = "返回结构与请求不一致".to_string();
            continue;
        };
        if items.len() != texts.len() {
            last_error = "返回结构与请求不一致".to_string();
            continue;
        }
        let out = items
            .iter()
            .map(|item| {
                item.get("translations")
                    .and_then(Value::as_array)
                    .and_then(|list| list.first())
                    .and_then(|first| first.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        return Ok(out);
    }
    Err(last_error)
}

fn token(index: usize) -> String {
    format!("ZX{index}ZX")
}

fn replace_with_store(
    text: &str,
    pattern: &str,
    keep: impl Fn(&Captures) -> String,
    store: &mut Vec<String>,
) -> String {
    let re = Regex::new(pattern).expect("内置正则必须有效");
    re.replace_all(text, |caps: &Captures| {
        store.push(keep(caps));
        token(store.len() - 1)
    })
    .to_string()
}

fn protect(markdown: &str) -> (String, Vec<String>) {
    let mut store = Vec::new();
    let mut text = markdown.to_string();

    // 顺序有讲究：先护住代码块，HTML 标签排在裸 URL 之前。
    text = replace_with_store(&text, r"(?s)```.*?```", |c| c[0].to_string(), &mut store);
    text = replace_with_store(&text, r"`[^`\n]+`", |c| c[0].to_string(), &mut store);
    text = replace_with_store(
        &text,
        r"!\[[^\]]*\]\([^)]*\)",
        |c| c[0].to_string(),
        &mut store,
    );
    {
        let re = Regex::new(r"\]\([^)]*\)").expect("内置正则必须有效");
        text = re
            .replace_all(&text, |caps: &Captures| {
                store.push(caps[0].to_string()[1..].to_string());
                format!("]{}", token(store.len() - 1))
            })
            .to_string();
    }
    text = replace_with_store(&text, r"<[^>]+>", |c| c[0].to_string(), &mut store);
    text = replace_with_store(
        &text,
        r"https?://[^\s)\]>]+",
        |c| c[0].to_string(),
        &mut store,
    );
    text = protect_emphasis(&text, &mut store);

    // 整行只剩标记和占位符时，原样护住，避免译者把标题的空格吞掉。
    let token_re = Regex::new(r"ZX\d+ZX").expect("内置正则必须有效");
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let bare = token_re.replace_all(line, "");
        if !line.trim().is_empty()
            && !bare.trim().is_empty()
            && !bare.chars().any(char::is_alphabetic)
        {
            store.push(line.to_string());
            lines.push(token(store.len() - 1));
        } else {
            lines.push(line.to_string());
        }
    }
    (lines.join("\n"), store)
}

fn wrapped_mark(line: &str) -> Option<&'static str> {
    for mark in ["***", "**", "*", "___", "__", "_"] {
        if !line.starts_with(mark) || !line.ends_with(mark) || line.len() <= mark.len() * 2 {
            continue;
        }
        let inner = &line[mark.len()..line.len() - mark.len()];
        let first = inner.chars().next();
        let last = inner.chars().last();
        if !inner.contains('*')
            && !inner.contains('_')
            && first.map(|c| !c.is_whitespace()).unwrap_or(false)
            && last.map(|c| !c.is_whitespace()).unwrap_or(false)
        {
            return Some(mark);
        }
    }
    None
}

fn is_bullet(line: &str, m: regex::Match) -> bool {
    if m.as_str() != "*" || !line[..m.start()].trim().is_empty() {
        return false;
    }
    matches!(line[m.end()..].chars().next(), Some(' ' | '\t'))
}

fn clearly_emphasis(line: &str, opener: regex::Match, closer: regex::Match) -> bool {
    let before = line[..opener.start()].chars().last().unwrap_or(' ');
    let after = line[closer.end()..].chars().next().unwrap_or(' ');
    !before.is_alphanumeric() && !after.is_alphanumeric()
}

fn protect_emphasis(markdown: &str, store: &mut Vec<String>) -> String {
    let re = Regex::new(r"\*{1,4}|_{1,4}").expect("内置正则必须有效");
    let mut out = Vec::new();
    for line in markdown.split('\n') {
        if wrapped_mark(line).is_some() {
            out.push(line.to_string());
            continue;
        }
        let runs: Vec<regex::Match> = re
            .find_iter(line)
            .filter(|m| !is_bullet(line, *m))
            .collect();
        if runs.len() < 2 {
            out.push(line.to_string());
            continue;
        }
        let mut buf = String::new();
        let mut pos = 0;
        let mut i = 0;
        while i + 1 < runs.len() {
            let opener = runs[i];
            let closer = runs[i + 1];
            let mut mark = opener.as_str().to_string();
            if mark.starts_with('_') && clearly_emphasis(line, opener, closer) {
                mark = "*".repeat(mark.len());
            }
            buf.push_str(&line[pos..opener.start()]);
            store.push(mark.clone());
            buf.push_str(&token(store.len() - 1));
            buf.push_str(&line[opener.end()..closer.start()]);
            store.push(mark);
            buf.push_str(&token(store.len() - 1));
            pos = closer.end();
            i += 2;
        }
        buf.push_str(&line[pos..]);
        out.push(buf);
    }
    out.join("\n")
}

fn restore(mut text: String, store: &[String]) -> String {
    let re = Regex::new(r"ZX(\d+)ZX").expect("内置正则必须有效");
    for _ in 0..5 {
        let next = re
            .replace_all(&text, |caps: &Captures| {
                caps[1]
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| store.get(index))
                    .cloned()
                    .unwrap_or_else(|| caps[0].to_string())
            })
            .to_string();
        if next == text {
            break;
        }
        text = next;
    }
    text
}

fn repair(text: &str) -> String {
    let re = Regex::new(r"\]\s+\(([^\s)]*[/.][^\s)]*)\)").expect("内置正则必须有效");
    re.replace_all(text, "]($1)").to_string()
}

fn chunk_lines(lines: &[String]) -> Vec<Vec<String>> {
    let mut chunks = Vec::new();
    let mut current = Vec::new();
    let mut length = 0;
    for line in lines {
        let add = line.chars().count() + 1;
        if !current.is_empty() && (length + add > MAX_CHARS || current.len() >= MAX_BATCH) {
            chunks.push(std::mem::take(&mut current));
            length = 0;
        }
        current.push(line.clone());
        length += add;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protect_roundtrip_keeps_code_and_links() {
        let source = "# 标题\n\n`inline code` 和 [链接](https://example.com/a.png)\n\n![图](images/a.png)";
        let (protected, store) = protect(source);
        assert!(!protected.contains("https://example.com"));
        assert!(restore(protected, &store).contains("[链接](https://example.com/a.png)"));
    }

    #[test]
    fn chunks_respect_line_limit() {
        let lines = vec!["行".to_string(); 45];
        let chunks = chunk_lines(&lines);
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|chunk| chunk.len() <= MAX_BATCH));
    }

    #[test]
    fn batch_prepare_keeps_each_description_independent() {
        let texts = vec![
            "`first` 和 [链接](https://example.com/a.png)".to_string(),
            "`second`".to_string(),
        ];
        let (prepared, stores) = prepare_batch(&texts);
        assert_eq!(prepared.len(), texts.len());
        assert_eq!(stores.len(), texts.len());
        assert!(!prepared[0].contains("https://example.com"));
        assert!(!prepared[0].contains("`first`"));
        assert!(!prepared[1].contains("`second`"));
        assert!(restore(prepared[0].clone(), &stores[0]).contains("[链接](https://example.com/a.png)"));
        let second = restore(prepared[1].clone(), &stores[1]);
        assert_eq!(second, "`second`");
    }

    #[test]
    fn translate_texts_empty_is_noop() {
        assert!(translate_texts(&[]).unwrap().is_empty());
    }
}
