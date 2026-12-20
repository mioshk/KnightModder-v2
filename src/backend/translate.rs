//! README / 长文本翻译：走微软 Edge 的翻译端点。
//!
//! 逻辑移植自 Python 版 `utils/translator.py`：先把代码块、行内代码、图片、
//! 链接地址、HTML 标签、裸 URL 和强调标记换成 `ZX{n}ZX` 占位符再送译，
//! 翻完原样塞回。否则翻译器会把半角括号改全角、把反引号改中文引号，
//! 轻则样式丢失，重则链接和图片全部失效。

use std::collections::HashMap;
use std::io::Read;

use regex::{Captures, Regex};
use serde_json::Value;

const TRANSLATE_URL: &str = "https://edge.microsoft.com/translate/translatetext";
const MAX_CHARS: usize = 4000;
const MAX_BATCH: usize = 20;
/// Edge 翻译接口单次请求总字符上限约 5 万，超出直接返回 400
/// （Request exceeds the maximum allowed translation size）。
/// 这里按 2 万字符 / 50 条分段，给占位符和 JSON 留足余量。
const MAX_REQUEST_CHARS: usize = 20_000;
const MAX_REQUEST_ITEMS: usize = 50;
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

    let chunks = chunk_lines(&lines);
    let mut starts = Vec::with_capacity(chunks.len());
    let mut consumed = 0;
    for chunk in &chunks {
        starts.push(consumed);
        consumed += chunk.len();
    }
    let chunk_results = if chunks.len() <= 1 {
        chunks
            .iter()
            .enumerate()
            .map(|(index, chunk)| translate_markdown_chunk(chunk, starts[index], &wraps))
            .collect::<Vec<_>>()
    } else {
        translate_chunks_parallel(&chunks, &starts, &wraps)
    };
    let mut out = Vec::new();
    for part in chunk_results {
        out.extend(part?);
    }
    Ok(finalize_translation(out.join("\n"), &store))
}

/// 把一个 Markdown 行块送译并还原整行强调标记。
fn translate_markdown_chunk(
    chunk: &[String],
    start: usize,
    wraps: &HashMap<usize, String>,
) -> Result<Vec<String>, String> {
    if !chunk.iter().any(|line| !line.trim().is_empty()) {
        return Ok(chunk.to_vec());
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
    Ok(parts)
}

/// 长文分段并发请求（最多 4 路），按原顺序拼回，比逐段串行快数倍。
fn translate_chunks_parallel(
    chunks: &[Vec<String>],
    starts: &[usize],
    wraps: &HashMap<usize, String>,
) -> Vec<Result<Vec<String>, String>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    const WORKERS: usize = 4;
    let next = AtomicUsize::new(0);
    let results: Vec<Result<Vec<String>, String>> = std::thread::scope(|scope| {
        let workers = chunks.len().min(WORKERS);
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(scope.spawn(|| {
                let mut local = Vec::new();
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    if index >= chunks.len() {
                        break;
                    }
                    let result =
                        translate_markdown_chunk(&chunks[index], starts[index], wraps);
                    local.push((index, result));
                }
                local
            }));
        }
        let mut ordered: Vec<Option<Result<Vec<String>, String>>> =
            (0..chunks.len()).map(|_| None).collect();
        for handle in handles {
            if let Ok(items) = handle.join() {
                for (index, result) in items {
                    ordered[index] = Some(result);
                }
            }
        }
        ordered
            .into_iter()
            .map(|item| item.unwrap_or_else(|| Err("翻译线程异常退出".to_string())))
            .collect()
    });
    results
}

/// 带本地缓存的 Markdown 翻译：相同原文命中缓存时直接返回，翻译成功后落盘。
pub fn translate_markdown_cached(markdown: &str) -> Result<String, String> {
    if markdown.trim().is_empty() {
        return Ok(markdown.to_string());
    }
    if let Some(cached) = crate::backend::translate_cache::cached_markdown(markdown) {
        return Ok(cached);
    }
    let translated = translate_markdown(markdown)?;
    crate::backend::translate_cache::store_markdown(markdown, &translated);
    Ok(translated)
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
        .map(|(text, store)| finalize_translation(text, &store))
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

fn split_long_text(text: &str, max_chars: usize) -> (&str, &str) {
    let mut split = text.len();
    for (count, (index, _)) in text.char_indices().enumerate() {
        if count >= max_chars {
            split = index;
            break;
        }
    }
    if split < text.len() {
        let window = max_chars / 5;
        let window_start = text[..split]
            .char_indices()
            .rev()
            .take(window)
            .last()
            .map(|(index, _)| index)
            .unwrap_or(0);
        if let Some(offset) = text[window_start..split].rfind(['\n', ' ']) {
            split = window_start + offset + 1;
        }
    }
    (&text[..split], &text[split..])
}

fn post_batch(texts: &[String]) -> Result<Vec<String>, String> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let total_chars: usize = texts.iter().map(|text| text.chars().count()).sum();
    if total_chars > MAX_REQUEST_CHARS || texts.len() > MAX_REQUEST_ITEMS {
        if texts.len() == 1 {
            let (head, tail) = split_long_text(&texts[0], MAX_REQUEST_CHARS);
            if !head.is_empty() && !tail.is_empty() {
                let first = post_batch(&[head.to_string()])?.into_iter().next().unwrap_or_default();
                let rest = post_batch(&[tail.to_string()])?.into_iter().next().unwrap_or_default();
                return Ok(vec![format!("{first}{rest}")]);
            }
        } else {
            let mid = texts.len() / 2;
            let mut out = post_batch(&texts[..mid])?;
            out.extend(post_batch(&texts[mid..])?);
            return Ok(out);
        }
    }
    post_batch_once(texts)
}

fn post_batch_once(texts: &[String]) -> Result<Vec<String>, String> {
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
            Err(ureq::Error::Status(code, response)) => {
                let mut detail = String::new();
                let _ = response.into_reader().take(256).read_to_string(&mut detail);
                let detail = detail.trim();
                let message = if detail.is_empty() {
                    format!("翻译接口返回 HTTP {code}")
                } else {
                    format!("翻译接口返回 HTTP {code}：{detail}")
                };
                // 400 是请求本身被拒（例如内容过长），重试没有意义，直接报出服务端原因。
                if code == 400 || code == 413 {
                    return Err(message);
                }
                last_error = message;
                continue;
            }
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

/// 译者有时会把链接地址的占位符挪到 `[显示文字]` 前面（长句尤其常见），
/// 例如 `ZX0ZX 有 46 种[可用效果]`，还原后就变成 `(#anchor) 有 46 种[可用效果]`。
/// 还原前把这类游离的链接后缀挪回最近的方括号后面，保证 Markdown 链接结构不散。
fn relink_translated_links(text: &str, store: &[String]) -> String {
    let token_re = Regex::new(r"ZX(\d+)ZX").expect("内置正则必须有效");
    let spaced_re = Regex::new(r"\]\s+(ZX\d+ZX)").expect("内置正则必须有效");
    text.split('\n')
        .map(|line| {
            let mut line = spaced_re
                .replace_all(line, |caps: &Captures| format!("]{}", &caps[1]))
                .to_string();
            loop {
                let orphan = token_re.find_iter(&line).find_map(|m| {
                    let index = m.as_str()[2..m.as_str().len() - 2].parse::<usize>().ok()?;
                    if !store.get(index).is_some_and(|item| item.starts_with('('))
                        || line[..m.start()].ends_with(']')
                    {
                        return None;
                    }
                    Some((m.start(), m.end(), index))
                });
                let Some((start, end, index)) = orphan else { break };
                let Some(close) = nearest_label_close(&line, start) else { break };

                // 译者偶尔会给挪动的占位符补上括号，挪走时一并清掉，避免留下空括号。
                let mut from = start;
                let mut to = end;
                if from == 0 && line[to..].starts_with(' ') {
                    to += 1;
                }
                if line[..start].ends_with('（') && line[end..].starts_with('）') {
                    from -= '（'.len_utf8();
                    to += '）'.len_utf8();
                } else if line[..start].ends_with('(') && line[end..].starts_with(')') {
                    from -= 1;
                    to += 1;
                }
                let removed = to - from;
                line.replace_range(from..to, "");
                let insert_at = if close >= end {
                    close - removed + 1
                } else {
                    close + 1
                };
                line.insert_str(insert_at, &store[index]);
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn nearest_label_close(line: &str, token_start: usize) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None;
    let mut rest = line;
    let mut offset = 0;
    while let Some(open) = rest.find('[') {
        let absolute_open = offset + open;
        if absolute_open == 0 || !line.as_bytes()[absolute_open - 1..].starts_with(b"![") {
            let after_open = &rest[open + 1..];
            if let Some(close) = after_open.find(']') {
                let absolute_close = offset + open + 1 + close;
                let after = &line[absolute_close + 1..];
                // 已经有链接后缀的方括号不再接收第二个链接。
                if !after.starts_with('(')
                    && !after.starts_with("ZX")
                {
                    let distance = absolute_close.abs_diff(token_start);
                    if best.map_or(true, |(current, _)| distance < current) {
                        best = Some((distance, absolute_close));
                    }
                }
                let consumed = open + 1 + close + 1;
                rest = &rest[consumed..];
                offset += consumed;
                continue;
            }
        }
        let consumed = open + 1;
        rest = &rest[consumed..];
        offset += consumed;
    }
    best.map(|(_, close)| close)
}

fn finalize_translation(text: String, store: &[String]) -> String {
    repair(&restore(relink_translated_links(&text, store), store))
}

fn looks_like_link_target(target: &str) -> bool {
    target.starts_with('#')
        || target.starts_with('/')
        || target.starts_with("./")
        || target.starts_with("../")
        || target.contains("://")
        || target.contains('/')
        || target.contains('.')
}

fn repair(text: &str) -> String {
    // 译者也会把半角括号改成全角；#anchor 这类链接此前因不含 / 或 . 修不回来。
    let re = Regex::new(r"\]\s*[（(]\s*([^\s)）]+)\s*[)）]").expect("内置正则必须有效");
    re.replace_all(text, |caps: &Captures| {
        let target = caps[1].trim();
        if looks_like_link_target(target) {
            format!("]({target})")
        } else {
            caps[0].to_string()
        }
    })
    .to_string()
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

    #[test]
    fn long_text_splits_within_character_budget() {
        let text = "word ".repeat(MAX_REQUEST_CHARS / 4);
        let (head, tail) = split_long_text(&text, MAX_REQUEST_CHARS);
        assert!(!head.is_empty() && !tail.is_empty());
        assert!(head.chars().count() <= MAX_REQUEST_CHARS);
        assert_eq!(format!("{head}{tail}"), text);
    }

    #[test]
    fn long_chinese_text_splits_on_char_boundary() {
        let text = "好".repeat(MAX_REQUEST_CHARS + 123);
        let (head, tail) = split_long_text(&text, MAX_REQUEST_CHARS);
        assert!(head.chars().count() <= MAX_REQUEST_CHARS);
        assert_eq!(head.chars().count() + tail.chars().count(), text.chars().count());
        assert_eq!(format!("{head}{tail}"), text);
    }

    #[test]
    fn translated_anchor_link_token_moves_back_to_its_label() {
        let store = vec!["(#available-effects)".to_string()];
        let translated = "ZX0ZX 有 46 种[可用效果]，每个都可以在模组菜单中单独启用。";
        assert_eq!(
            finalize_translation(translated.to_string(), &store),
            "有 46 种[可用效果](#available-effects)，每个都可以在模组菜单中单独启用。"
        );
    }

    #[test]
    fn translated_link_token_with_fullwidth_parens_is_relinked() {
        let store = vec!["(#chaos-mode)".to_string()];
        let translated = "还有一个（ZX0ZX）[混沌模式]，会随机选择效果。";
        assert_eq!(
            finalize_translation(translated.to_string(), &store),
            "还有一个[混沌模式](#chaos-mode)，会随机选择效果。"
        );
    }

    #[test]
    fn translated_link_token_with_space_is_relinked() {
        let store = vec!["(docs/more.md)".to_string()];
        let translated = "[更多信息] ZX0ZX，请查看文档。";
        assert_eq!(
            finalize_translation(translated.to_string(), &store),
            "[更多信息](docs/more.md)，请查看文档。"
        );
    }

    #[test]
    fn repair_accepts_anchor_links_and_ignores_plain_parentheses() {
        assert_eq!(repair("[效果] （#available-effects）"), "[效果](#available-effects)");
        assert_eq!(repair("[链接] (docs/a.md)"), "[链接](docs/a.md)");
        assert_eq!(repair("说明] （补充）"), "说明] （补充）");
    }

    #[test]
    fn protect_roundtrip_keeps_anchor_links() {
        let source = "There are 46 [available effects](#available-effects) here.";
        let (protected, store) = protect(source);
        assert_eq!(restore(protected, &store), source);
    }
}
