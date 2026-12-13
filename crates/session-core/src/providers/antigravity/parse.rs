//! Read Antigravity transcript JSONL without modifying native session data.
//! Format notes: docs/data-formats.md section 4.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::Value;

use crate::ir::{Block, Event, Role, SessionMeta};
use crate::provider::SearchHit;

#[derive(Deserialize)]
struct RawLine {
    #[serde(default)]
    source: Value,
    #[serde(rename = "type", default)]
    kind: Value,
    #[serde(default)]
    created_at: Value,
    content: Option<Value>,
    error: Option<Value>,
    #[serde(default)]
    tool_calls: Value,
}

/// 搜索专用行结构：与 `RawLine` 保持完全一致的反序列化宽容度（任意合法 JSON 对象均不会因字段类型异常被单侧丢弃），
/// 同时跳过 `created_at` / `error` 字符串分配以保证 `SearchHit.event_index` 与 `load_events` 严格对齐。
#[derive(Deserialize)]
struct SearchRawLine {
    #[serde(default)]
    source: Value,
    #[serde(rename = "type", default)]
    kind: Value,
    content: Option<Value>,
    error: Option<IgnoredAny>,
    #[serde(default)]
    tool_calls: Value,
}

const MAX_BRIEF: usize = 200;
const SNIPPET_CHARS: usize = 60;
const MAX_META_BYTES: usize = 2_000_000;

fn truncate(value: &str) -> String {
    let clean: String = value.chars().filter(|c| !c.is_control()).collect();
    if clean.chars().count() <= MAX_BRIEF {
        clean
    } else {
        format!("{}…", clean.chars().take(MAX_BRIEF).collect::<String>())
    }
}

fn brief(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => truncate(text),
        Some(other) => truncate(&other.to_string()),
        None => String::new(),
    }
}

/// 剥离 Antigravity 在 USER_INPUT 外层注入的 `<USER_REQUEST>...</USER_REQUEST>` 与附加元数据标签。
pub(crate) fn extract_user_request(content: &str) -> String {
    const OPEN: &str = "<USER_REQUEST>";
    const CLOSE: &str = "</USER_REQUEST>";
    if let Some(start) = content.find(OPEN) {
        let rest = &content[start + OPEN.len()..];
        if let Some(end) = rest.rfind(CLOSE) {
            return rest[..end].trim().to_string();
        }
    }
    content.trim().to_string()
}

/// 剥离 `GENERIC` 工具输出头部的 `Created At: ...` / `Completed At: ...` 时间戳行。
fn strip_generic_header(content: &str) -> &str {
    let mut rest = content;
    for prefix in ["Created At:", "Completed At:"] {
        if rest.starts_with(prefix) {
            rest = match rest.find('\n') {
                Some(nl) => &rest[nl + 1..],
                None => "",
            };
        }
    }
    rest.trim_matches(['\r', '\n'])
}

fn lines(path: &Path) -> std::io::Result<impl Iterator<Item = RawLine>> {
    let reader = BufReader::new(File::open(path)?);
    // 按字节切分换行，单行非法 UTF-8 或坏 JSON 不截断后续合法记录
    Ok(reader
        .split(b'\n')
        .filter_map(Result::ok)
        .filter_map(|line| serde_json::from_slice(&line).ok()))
}

fn event_from_line(line: RawLine) -> Option<Event> {
    let timestamp = line.created_at.as_str().map(str::to_string);
    match line.kind.as_str() {
        Some("USER_INPUT") => {
            let raw_text = line.content.as_ref().and_then(Value::as_str)?;
            let text = extract_user_request(raw_text);
            if text.is_empty() {
                return None;
            }
            Some(Event {
                role: Role::User,
                timestamp,
                blocks: vec![Block::Text { text }],
                sidechain: false,
            })
        }
        Some("PLANNER_RESPONSE") => {
            let mut blocks = Vec::new();
            if let Some(text) = line.content.as_ref().and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    blocks.push(Block::Text {
                        text: text.to_string(),
                    });
                }
            }
            if let Some(calls) = line.tool_calls.as_array() {
                for call in calls {
                    blocks.push(Block::ToolUse {
                        name: call
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool")
                            .into(),
                        brief: brief(call.get("args")),
                    });
                }
            }
            if blocks.is_empty() {
                return None;
            }
            Some(Event {
                role: Role::Assistant,
                timestamp,
                blocks,
                sidechain: false,
            })
        }
        Some("GENERIC") if line.source.as_str() == Some("MODEL") => {
            if line.content.is_none() && line.error.is_none() {
                return None;
            }
            let summary = match line.content.as_ref() {
                Some(Value::String(s)) => {
                    let body = strip_generic_header(s);
                    if body.is_empty() && line.error.is_some() {
                        brief(line.error.as_ref())
                    } else {
                        truncate(body)
                    }
                }
                Some(other) => truncate(&other.to_string()),
                None => brief(line.error.as_ref()),
            };
            Some(Event {
                role: Role::Assistant,
                timestamp,
                blocks: vec![Block::ToolResult { brief: summary }],
                sidechain: false,
            })
        }
        _ => None,
    }
}

pub(crate) fn project_dir(cwd: Option<&str>) -> String {
    let Some(path) = cwd else {
        return "Antigravity".into();
    };
    let normalized = path.replace('\\', "/");
    normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .last()
        .unwrap_or("Antigravity")
        .into()
}

struct CachedMeta {
    mtime: SystemTime,
    len: u64,
    meta: SessionMeta,
}

fn meta_cache() -> &'static Mutex<HashMap<PathBuf, CachedMeta>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedMeta>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn scan_file(path: &Path, id: &str) -> std::io::Result<SessionMeta> {
    let metadata = std::fs::metadata(path)?;
    let mtime = metadata.modified()?;
    let len = metadata.len();
    let cached = {
        let cache = meta_cache().lock().unwrap();
        cache
            .get(path)
            .filter(|hit| hit.mtime == mtime && hit.len == len)
            .map(|hit| hit.meta.clone())
    };
    if let Some(meta) = cached {
        return Ok(meta);
    }

    let mut created_at: Option<String> = None;
    let mut first_user: Option<String> = None;
    let mut message_count = 0usize;
    let mut reader = BufReader::new(File::open(path)?);
    let mut source_line = Vec::new();
    let mut scanned_bytes = 0usize;
    let large = len > MAX_META_BYTES as u64;

    loop {
        source_line.clear();
        let bytes = reader.read_until(b'\n', &mut source_line)?;
        if bytes == 0 {
            break;
        }
        scanned_bytes += bytes;
        let Ok(line) = serde_json::from_slice::<RawLine>(&source_line) else {
            continue;
        };
        if created_at.is_none() {
            created_at = line.created_at.as_str().map(str::to_string);
        }
        match line.kind.as_str() {
            Some("USER_INPUT") => {
                if let Some(raw_text) = line.content.as_ref().and_then(Value::as_str) {
                    let clean = extract_user_request(raw_text);
                    if !clean.is_empty() {
                        message_count += 1;
                        if first_user.is_none() {
                            first_user = Some(truncate(&clean));
                        }
                    }
                }
            }
            Some("PLANNER_RESPONSE") => {
                let has_text = line
                    .content
                    .as_ref()
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                let has_tools = line.tool_calls.as_array().is_some_and(|c| !c.is_empty());
                if has_text || has_tools {
                    message_count += 1;
                }
            }
            _ => {}
        }
        if large && created_at.is_some() && (first_user.is_some() || scanned_bytes >= MAX_META_BYTES)
        {
            break;
        }
    }

    let meta = SessionMeta {
        provider: "antigravity".into(),
        id: id.to_string(),
        cwd: None,
        project_dir: project_dir(None),
        title: first_user,
        created_at: created_at.clone(),
        modified_at: mtime
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|duration| format_secs(duration.as_secs()))
            .or(created_at),
        git_branch: None,
        message_count: if large { 0 } else { message_count },
        source_file: path.to_path_buf(),
    };
    meta_cache().lock().unwrap().insert(
        path.to_path_buf(),
        CachedMeta {
            mtime,
            len,
            meta: meta.clone(),
        },
    );
    Ok(meta)
}

fn format_secs(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn load_events(path: &Path) -> std::io::Result<Vec<Event>> {
    Ok(lines(path)?.filter_map(event_from_line).collect())
}

#[derive(Clone)]
struct SearchLine {
    index: usize,
    role: Role,
    text: String,
}

struct CachedText {
    mtime: SystemTime,
    len: u64,
    lines: Vec<SearchLine>,
}

fn text_cache() -> &'static Mutex<HashMap<PathBuf, CachedText>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedText>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn searchable_lines(path: &Path) -> std::io::Result<Vec<SearchLine>> {
    let mut lines_with_text = Vec::new();
    let mut event_count = 0usize;
    for line in BufReader::new(File::open(path)?)
        .split(b'\n')
        .filter_map(Result::ok)
    {
        let Ok(raw) = serde_json::from_slice::<SearchRawLine>(&line) else {
            continue;
        };
        match raw.kind.as_str() {
            Some("USER_INPUT") => {
                let Some(raw_text) = raw.content.as_ref().and_then(Value::as_str) else {
                    continue;
                };
                let text = extract_user_request(raw_text);
                if text.is_empty() {
                    continue;
                }
                let index = event_count;
                event_count += 1;
                lines_with_text.push(SearchLine {
                    index,
                    role: Role::User,
                    text,
                });
            }
            Some("PLANNER_RESPONSE") => {
                let text = raw
                    .content
                    .as_ref()
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_string);
                let has_tools = raw.tool_calls.as_array().is_some_and(|c| !c.is_empty());
                if text.is_none() && !has_tools {
                    continue;
                }
                let index = event_count;
                event_count += 1;
                if let Some(text) = text {
                    lines_with_text.push(SearchLine {
                        index,
                        role: Role::Assistant,
                        text,
                    });
                }
            }
            Some("GENERIC") if raw.source.as_str() == Some("MODEL") => {
                if raw.content.is_some() || raw.error.is_some() {
                    event_count += 1;
                }
            }
            _ => {}
        }
    }
    Ok(lines_with_text)
}

pub fn search_file(meta: &SessionMeta, query: &str) -> Vec<SearchHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let Ok(metadata) = std::fs::metadata(&meta.source_file) else {
        return Vec::new();
    };
    let Ok(mtime) = metadata.modified() else {
        return Vec::new();
    };
    let len = metadata.len();
    let mut cache = text_cache().lock().unwrap();
    let needs_refresh = !matches!(
        cache.get(&meta.source_file),
        Some(hit) if hit.mtime == mtime && hit.len == len
    );
    if needs_refresh {
        let Ok(lines) = searchable_lines(&meta.source_file) else {
            return Vec::new();
        };
        cache.insert(
            meta.source_file.clone(),
            CachedText { mtime, len, lines },
        );
    }
    let entry = cache
        .get(&meta.source_file)
        .expect("search cache populated");
    entry
        .lines
        .iter()
        .filter_map(|line| {
            let lower = line.text.to_lowercase();
            let pos = lower.find(&q)?;
            let start = lower[..pos].chars().count();
            let chars: Vec<char> = line.text.chars().collect();
            let from = start.saturating_sub(SNIPPET_CHARS).min(chars.len());
            let to = (start + q.chars().count() + SNIPPET_CHARS)
                .min(chars.len())
                .max(from);
            let mut snippet = String::new();
            if from > 0 {
                snippet.push('…');
            }
            snippet.extend(&chars[from..to]);
            if to < chars.len() {
                snippet.push('…');
            }
            Some(SearchHit {
                session: meta.clone(),
                event_index: line.index,
                role: line.role,
                sidechain: false,
                snippet,
            })
        })
        .collect()
}
