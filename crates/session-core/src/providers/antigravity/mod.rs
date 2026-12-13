//! Antigravity local conversation adapter.
//! Reads `~/.gemini/antigravity/` (and `~/.gemini/antigravity-cli/`) native transcripts
//! and `agyhub_summaries_proto.pb` metadata without modifying native files.

mod binary;
mod parse;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

use crate::ir::{Event, SessionMeta};
use crate::provider::{ResumeSpec, ScanError, SearchHit, SessionProvider};

#[derive(Default)]
pub struct AntigravityProvider {
    roots: Option<Vec<PathBuf>>,
}

impl AntigravityProvider {
    pub fn with_root(root: PathBuf) -> Self {
        Self {
            roots: Some(vec![root]),
        }
    }

    pub fn with_roots(roots: Vec<PathBuf>) -> Self {
        Self { roots: Some(roots) }
    }

    fn data_roots(&self) -> Result<Vec<PathBuf>, ScanError> {
        if let Some(roots) = &self.roots {
            let existing: Vec<PathBuf> = roots.iter().filter(|p| p.is_dir()).cloned().collect();
            if existing.is_empty() {
                let joined = roots
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(ScanError::RootMissing(joined));
            }
            return Ok(existing);
        }
        if let Some(custom) = std::env::var_os("ANTIGRAVITY_HOME") {
            let root = PathBuf::from(custom);
            if !root.is_dir() {
                return Err(ScanError::RootMissing(root.display().to_string()));
            }
            return Ok(vec![root]);
        }
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .ok_or_else(|| {
                ScanError::RootMissing("neither ANTIGRAVITY_HOME nor home is set".into())
            })?;
        let gemini = PathBuf::from(home).join(".gemini");
        let candidates = [gemini.join("antigravity"), gemini.join("antigravity-cli")];
        let existing: Vec<PathBuf> = candidates.into_iter().filter(|p| p.is_dir()).collect();
        if existing.is_empty() {
            return Err(ScanError::RootMissing(
                gemini.join("antigravity").display().to_string(),
            ));
        }
        Ok(existing)
    }

    fn collect_sessions(&self) -> Result<Vec<SessionMeta>, ScanError> {
        let roots = self.data_roots()?;
        let mut by_id: HashMap<String, SessionMeta> = HashMap::new();

        for app_dir in roots {
            let brain_dir = app_dir.join("brain");
            let Ok(entries) = fs::read_dir(&brain_dir) else {
                continue;
            };
            let summaries = load_proto_summaries(&app_dir);

            for entry in entries.flatten() {
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if !file_type.is_dir() {
                    continue;
                }
                let id = entry.file_name().to_string_lossy().to_string();
                if id.is_empty() || id.starts_with('.') {
                    continue;
                }
                let summary = summaries.get(&id);
                if summary.is_some_and(|s| s.is_subagent) {
                    continue;
                }
                let logs_dir = entry.path().join(".system_generated").join("logs");
                let full_path = logs_dir.join("transcript_full.jsonl");
                let compact_path = logs_dir.join("transcript.jsonl");
                let transcript_path = if full_path.is_file() {
                    full_path
                } else if compact_path.is_file() {
                    compact_path
                } else {
                    continue;
                };

                let mut meta = match parse::scan_file(&transcript_path, &id) {
                    Ok(meta) => meta,
                    Err(error) => {
                        eprintln!(
                            "[antigravity-provider] skip {}: {error}",
                            transcript_path.display()
                        );
                        continue;
                    }
                };

                if let Some(s) = summary {
                    if let Some(cwd) = &s.cwd {
                        meta.project_dir = parse::project_dir(Some(cwd));
                        meta.cwd = Some(cwd.clone());
                    }
                    if let Some(branch) = &s.git_branch {
                        meta.git_branch = Some(branch.clone());
                    }
                    if let Some(pb_title) = &s.title {
                        meta.title = Some(pb_title.clone());
                    }
                }
                if meta.title.is_none() || summary.is_none_or(|s| s.title.is_none()) {
                    let pbtxt = app_dir.join("annotations").join(format!("{id}.pbtxt"));
                    if let Some(ann_title) = read_pbtxt_title(&pbtxt) {
                        meta.title = Some(ann_title);
                    }
                }

                match by_id.get(&id) {
                    Some(existing) if existing.modified_at >= meta.modified_at => {}
                    _ => {
                        by_id.insert(id, meta);
                    }
                }
            }
        }

        let mut sessions: Vec<SessionMeta> = by_id.into_values().collect();
        sessions.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
        Ok(sessions)
    }
}

#[derive(Clone, Default)]
struct ProtoSummary {
    title: Option<String>,
    cwd: Option<String>,
    git_branch: Option<String>,
    is_subagent: bool,
}

struct CachedProto {
    mtime: Option<SystemTime>,
    len: u64,
    rows: HashMap<String, ProtoSummary>,
}

fn proto_cache() -> &'static Mutex<HashMap<PathBuf, CachedProto>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedProto>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_proto_summaries(app_dir: &Path) -> HashMap<String, ProtoSummary> {
    let pb_path = app_dir.join("agyhub_summaries_proto.pb");
    let Ok(md) = fs::metadata(&pb_path) else {
        return HashMap::new();
    };
    let mtime = md.modified().ok();
    let len = md.len();
    {
        let cache = proto_cache().lock().unwrap();
        if let Some(hit) = cache.get(&pb_path) {
            if hit.mtime == mtime && hit.len == len {
                return hit.rows.clone();
            }
        }
    }
    let Ok(bytes) = fs::read(&pb_path) else {
        return HashMap::new();
    };
    let rows = parse_summaries_proto(&bytes, cfg!(windows));
    proto_cache().lock().unwrap().insert(
        pb_path,
        CachedProto {
            mtime,
            len,
            rows: rows.clone(),
        },
    );
    rows
}

enum WireValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed64,
    Fixed32,
}

struct ProtoIter<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ProtoIter<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_varint(&mut self) -> Option<u64> {
        let mut result = 0u64;
        let mut shift = 0u32;
        while shift < 64 {
            let b = *self.buf.get(self.pos)?;
            self.pos += 1;
            result |= ((b & 0x7f) as u64) << shift;
            if b & 0x80 == 0 {
                return Some(result);
            }
            shift += 7;
        }
        None
    }
}

impl<'a> Iterator for ProtoIter<'a> {
    type Item = (u32, WireValue<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.buf.len() {
            return None;
        }
        let tag = self.read_varint()?;
        let field_number = u32::try_from(tag >> 3).ok()?;
        if field_number == 0 {
            return None;
        }
        let value = match tag & 0x07 {
            0 => WireValue::Varint(self.read_varint()?),
            1 => {
                let end = self.pos.checked_add(8)?;
                if end > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                self.pos = end;
                WireValue::Fixed64
            }
            2 => {
                let len = usize::try_from(self.read_varint()?).ok()?;
                let end = self.pos.checked_add(len)?;
                if end > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                let slice = &self.buf[self.pos..end];
                self.pos = end;
                WireValue::Bytes(slice)
            }
            5 => {
                let end = self.pos.checked_add(4)?;
                if end > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                self.pos = end;
                WireValue::Fixed32
            }
            _ => {
                self.pos = self.buf.len();
                return None;
            }
        };
        Some((field_number, value))
    }
}

fn non_empty_utf8(bytes: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(bytes).ok()?.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// 解析 `agyhub_summaries_proto.pb`（实测字段映射见 docs/data-formats.md 第 4.1 节）。
fn parse_summaries_proto(data: &[u8], windows_separators: bool) -> HashMap<String, ProtoSummary> {
    let mut out = HashMap::new();
    for (field, value) in ProtoIter::new(data) {
        let (1, WireValue::Bytes(entry_bytes)) = (field, value) else {
            continue;
        };
        let mut id: Option<String> = None;
        let mut summary_bytes: Option<&[u8]> = None;
        for (ef, ev) in ProtoIter::new(entry_bytes) {
            match (ef, ev) {
                (1, WireValue::Bytes(b)) => id = non_empty_utf8(b),
                (2, WireValue::Bytes(b)) => summary_bytes = Some(b),
                _ => {}
            }
        }
        let (Some(id), Some(body)) = (id, summary_bytes) else {
            continue;
        };

        let mut auto_title: Option<String> = None;
        let mut user_title: Option<String> = None;
        let mut cwd: Option<String> = None;
        let mut git_branch: Option<String> = None;
        let mut is_subagent = false;

        for (sf, sv) in ProtoIter::new(body) {
            match (sf, sv) {
                (1, WireValue::Bytes(b)) => auto_title = non_empty_utf8(b),
                (9, WireValue::Bytes(ws)) => {
                    for (wf, wv) in ProtoIter::new(ws) {
                        match (wf, wv) {
                            (1, WireValue::Bytes(b)) if cwd.is_none() => {
                                if let Ok(uri) = std::str::from_utf8(b) {
                                    cwd = decode_file_uri(uri, windows_separators);
                                }
                            }
                            (4, WireValue::Bytes(b)) if git_branch.is_none() => {
                                git_branch = non_empty_utf8(b);
                            }
                            _ => {}
                        }
                    }
                }
                (15, WireValue::Bytes(ann)) => {
                    for (af, av) in ProtoIter::new(ann) {
                        if let (1, WireValue::Bytes(b)) = (af, av) {
                            if let Some(t) = non_empty_utf8(b) {
                                user_title = Some(t);
                            }
                        }
                    }
                }
                (17, WireValue::Bytes(meta)) => {
                    for (mf, mv) in ProtoIter::new(meta) {
                        match (mf, mv) {
                            (5, WireValue::Bytes(b)) if non_empty_utf8(b).is_some() => {
                                is_subagent = true;
                            }
                            (17, WireValue::Varint(depth)) if depth > 0 => {
                                is_subagent = true;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }

        out.insert(
            id,
            ProtoSummary {
                title: user_title.or(auto_title),
                cwd,
                git_branch,
                is_subagent,
            },
        );
    }
    out
}

fn decode_file_uri(uri: &str, windows_separators: bool) -> Option<String> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (raw_path, is_unc) = match trimmed.strip_prefix("file://") {
        Some(rest) => {
            if rest.is_empty() {
                return None;
            } else if rest.starts_with('/') {
                (rest, false)
            } else if rest.starts_with("localhost/") {
                (&rest["localhost".len()..], false)
            } else {
                // file://server/share/dir → Windows UNC 路径；非 Windows 不视作本地目录
                if !windows_separators {
                    return None;
                }
                (rest, true)
            }
        }
        None => {
            // 拒绝 vscode-remote:// 等非本地 URI，避免污染本地项目树与新建目录候选
            if trimmed.contains("://") {
                return None;
            }
            (trimmed, false)
        }
    };
    let decoded = percent_decode(raw_path)?;
    if is_unc {
        let unc = decoded.trim_start_matches('/').replace('/', "\\");
        return (!unc.is_empty()).then(|| format!(r"\\{unc}"));
    }
    let bytes = decoded.as_bytes();
    // Windows 的 file:///C:/foo 解码后为 /C:/foo，剥掉前导 '/'
    let normalized = if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
    {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    if normalized.is_empty() {
        return None;
    }
    if windows_separators {
        Some(normalized.replace('/', "\\"))
    } else {
        Some(normalized.to_string())
    }
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 从 `annotations/<id>.pbtxt` 读取顶层 `title:"..."`（含 protobuf 八进制/十六进制 UTF-8 转义解码）。
fn read_pbtxt_title(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    parse_pbtxt_title(&text)
}

fn parse_pbtxt_title(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut brace_depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => {
                brace_depth += 1;
                i += 1;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                i += 1;
            }
            quote @ (b'"' | b'\'') => {
                let (_, next) = unescape_pbtxt_string(bytes, i + 1, quote);
                i = next;
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if brace_depth == 0 && &bytes[start..i] == b"title" {
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                            let quote = bytes[j];
                            let (decoded, next) = unescape_pbtxt_string(bytes, j + 1, quote);
                            i = next;
                            if let Some(title) = decoded {
                                return Some(title);
                            }
                        }
                    }
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

fn unescape_pbtxt_string(bytes: &[u8], start: usize, quote: u8) -> (Option<String>, usize) {
    let mut out = Vec::new();
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == quote {
            let decoded = String::from_utf8(out)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            return (decoded, i + 1);
        }
        if b == b'\\' && i + 1 < bytes.len() {
            i += 1;
            match bytes[i] {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'\\' => out.push(b'\\'),
                b'"' => out.push(b'"'),
                b'\'' => out.push(b'\''),
                b'0'..=b'7' => {
                    let mut val = (bytes[i] - b'0') as u16;
                    let mut count = 1;
                    while count < 3 && i + 1 < bytes.len() && (b'0'..=b'7').contains(&bytes[i + 1])
                    {
                        i += 1;
                        val = val * 8 + (bytes[i] - b'0') as u16;
                        count += 1;
                    }
                    out.push(val as u8);
                }
                b'x' if i + 2 < bytes.len() => {
                    if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                        out.push((hi << 4) | lo);
                        i += 2;
                    } else {
                        out.push(b'x');
                    }
                }
                other => out.push(other),
            }
        } else {
            out.push(b);
        }
        i += 1;
    }
    (None, bytes.len())
}

impl SessionProvider for AntigravityProvider {
    fn name(&self) -> &'static str {
        "antigravity"
    }

    fn scan(&self) -> Result<Vec<SessionMeta>, ScanError> {
        self.collect_sessions()
    }

    fn load_transcript(&self, meta: &SessionMeta) -> Result<Vec<Event>, ScanError> {
        parse::load_events(&meta.source_file).map_err(ScanError::Io)
    }

    fn resume_command(&self, meta: &SessionMeta) -> Result<ResumeSpec, ScanError> {
        binary::build_resume_spec(meta)
    }

    fn new_session_command(&self, cwd: PathBuf) -> Result<ResumeSpec, ScanError> {
        binary::build_new_session_spec(cwd)
    }

    fn search(&self, query: &str) -> Result<Vec<SearchHit>, ScanError> {
        let mut hits = Vec::new();
        for meta in self.collect_sessions()? {
            hits.extend(parse::search_file(&meta, query));
        }
        Ok(hits)
    }
}

pub fn set_binary_override(path: Option<String>) {
    binary::set_override(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{Block, Role};
    use serde_json::{Value, json};

    const MAIN_ID: &str = "c0f38550-6dc9-48ae-bf6c-6214896d9cdf";
    const SUB_ID: &str = "3783db96-489e-4a00-9afe-d6ba33bd5df9";
    const COMPACT_ID: &str = "67c74a06-4125-4de9-bceb-04253e192fb7";

    fn jsonl(rows: &[Value]) -> String {
        format!(
            "{}\n",
            rows.iter()
                .map(|row| row.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        )
    }

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn pb_varint(field: u32, val: u64) -> Vec<u8> {
        let mut out = Vec::new();
        push_varint(&mut out, ((field as u64) << 3) | 0);
        push_varint(&mut out, val);
        out
    }

    fn pb_bytes(field: u32, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        push_varint(&mut out, ((field as u64) << 3) | 2);
        push_varint(&mut out, bytes.len() as u64);
        out.extend_from_slice(bytes);
        out
    }

    fn build_summary_entry(
        id: &str,
        auto_title: &str,
        user_title: Option<&str>,
        uri: &str,
        branch: &str,
        parent_id: &str,
        depth: u64,
    ) -> Vec<u8> {
        let mut ws = Vec::new();
        ws.extend(pb_bytes(1, uri.as_bytes()));
        if !branch.is_empty() {
            ws.extend(pb_bytes(4, branch.as_bytes()));
        }

        let mut meta = Vec::new();
        if !parent_id.is_empty() {
            meta.extend(pb_bytes(5, parent_id.as_bytes()));
        }
        if depth > 0 {
            meta.extend(pb_varint(17, depth));
        }

        let mut summary = Vec::new();
        if !auto_title.is_empty() {
            summary.extend(pb_bytes(1, auto_title.as_bytes()));
        }
        summary.extend(pb_bytes(9, &ws));
        if let Some(ut) = user_title {
            let ann = pb_bytes(1, ut.as_bytes());
            summary.extend(pb_bytes(15, &ann));
        }
        summary.extend(pb_bytes(17, &meta));

        let mut entry = Vec::new();
        entry.extend(pb_bytes(1, id.as_bytes()));
        entry.extend(pb_bytes(2, &summary));
        pb_bytes(1, &entry)
    }

    #[test]
    fn scans_loads_searches_and_filters_subagents() {
        let base =
            std::env::temp_dir().join(format!("resession-agy-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let mut pb = Vec::new();
        pb.extend(build_summary_entry(
            MAIN_ID,
            "Auto Title",
            Some("Antigravity Provider 接入"),
            "file:///tmp/my%20project",
            "feat/antigravity-provider",
            "",
            0,
        ));
        pb.extend(build_summary_entry(
            SUB_ID,
            "Subagent research",
            None,
            "file:///tmp/my%20project",
            "feat/antigravity-provider",
            MAIN_ID,
            1,
        ));
        fs::write(base.join("agyhub_summaries_proto.pb"), pb).unwrap();

        // 主会话同时存在 transcript.jsonl（截断）与 transcript_full.jsonl（完整），应优先读 full
        let main_logs = base
            .join("brain")
            .join(MAIN_ID)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&main_logs).unwrap();
        fs::write(
            main_logs.join("transcript.jsonl"),
            jsonl(&[json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "created_at": "2026-12-13T03:20:00Z",
                "content": "<USER_REQUEST>\ntruncated compact\n</USER_REQUEST>"
            })]),
        )
        .unwrap();

        let full_content = jsonl(&[
            json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "created_at": "2026-12-13T03:20:00Z",
                "content": "<USER_REQUEST>\n帮我查找 needle 关键字\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>"
            }),
            // 纯 thinking 的规划步不应产生空 Event，也不得导致搜索下标偏移
            json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "created_at": "2026-12-13T03:20:01Z",
                "thinking": "internal thought containing needle"
            }),
            json!({
                "step_index": 2,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "created_at": 12345,
                "tool_calls": [
                    {"name": "read_file", "args": {"Path": "/tmp/a.rs"}},
                    {"name": 999}
                ]
            }),
            json!({
                "step_index": 3,
                "source": "MODEL",
                "type": "GENERIC",
                "created_at": "2026-12-13T03:20:03Z",
                "content": "Created At: 2026-12-13T11:20:02+08:00\nCompleted At: 2026-12-13T11:20:03+08:00\nfile body with needle inside tool output"
            }),
            json!({
                "step_index": 4,
                "source": "SYSTEM",
                "type": "SYSTEM_MESSAGE",
                "created_at": "2026-12-13T03:20:04Z",
                "content": "The following is a <SYSTEM_MESSAGE> with needle"
            }),
            json!({
                "step_index": 5,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "created_at": "2026-12-13T03:20:05Z",
                "content": "已经在配置里找到了 NEEDLE 的定义。"
            }),
        ]);
        let mut raw_bytes = b"corrupt \xff binary line\n".to_vec();
        raw_bytes.extend_from_slice(full_content.as_bytes());
        raw_bytes.extend_from_slice(b"{broken json\n");
        fs::write(main_logs.join("transcript_full.jsonl"), raw_bytes).unwrap();

        // Subagent 会话：即使有 transcript_full.jsonl 也应被过滤
        let sub_logs = base
            .join("brain")
            .join(SUB_ID)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&sub_logs).unwrap();
        fs::write(
            sub_logs.join("transcript_full.jsonl"),
            jsonl(&[json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "created_at": "2026-12-13T03:21:00Z",
                "content": "<USER_REQUEST>subagent needle</USER_REQUEST>"
            })]),
        )
        .unwrap();

        // 仅有 transcript.jsonl + annotations/<id>.pbtxt（无 proto 索引记录）时的降级兜底
        let compact_logs = base
            .join("brain")
            .join(COMPACT_ID)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&compact_logs).unwrap();
        fs::write(
            compact_logs.join("transcript.jsonl"),
            jsonl(&[json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "created_at": "2026-12-12T01:00:00Z",
                "content": "plain prompt without tags"
            })]),
        )
        .unwrap();
        fs::create_dir_all(base.join("annotations")).unwrap();
        // 八进制转义的 UTF-8 中文 "测试" = \346\265\213\350\257\225
        fs::write(
            base.join("annotations").join(format!("{COMPACT_ID}.pbtxt")),
            r#"title:"\346\265\213\350\257\225 Fallback"  permission_preset:TURBO"#,
        )
        .unwrap();

        let provider = AntigravityProvider::with_root(base.clone());
        let sessions = provider.scan().unwrap();
        assert_eq!(sessions.len(), 2);

        let main_meta = sessions.iter().find(|s| s.id == MAIN_ID).unwrap();
        assert_eq!(main_meta.title.as_deref(), Some("Antigravity Provider 接入"));
        let expected_cwd = if cfg!(windows) {
            r"\tmp\my project"
        } else {
            "/tmp/my project"
        };
        assert_eq!(main_meta.cwd.as_deref(), Some(expected_cwd));
        assert_eq!(main_meta.project_dir, "my project");
        assert_eq!(
            main_meta.git_branch.as_deref(),
            Some("feat/antigravity-provider")
        );
        assert_eq!(main_meta.message_count, 3);
        assert!(main_meta.source_file.ends_with("transcript_full.jsonl"));

        let compact_meta = sessions.iter().find(|s| s.id == COMPACT_ID).unwrap();
        assert_eq!(compact_meta.title.as_deref(), Some("测试 Fallback"));

        let events = provider.load_transcript(main_meta).unwrap();
        // 0: User, 1: ToolUse, 2: ToolResult, 3: Assistant Text
        assert_eq!(events.len(), 4);
        assert_eq!(events[0].role, Role::User);
        assert_eq!(
            events[0].blocks,
            vec![Block::Text {
                text: "帮我查找 needle 关键字".into()
            }]
        );
        assert_eq!(
            events[2].blocks,
            vec![Block::ToolResult {
                brief: "file body with needle inside tool output".into()
            }]
        );

        // 搜索只命中 user/assistant 正文（忽略 thinking、工具输出、SYSTEM_MESSAGE 与 subagent），
        // 且 event_index 必须与 load_transcript 返回的下标严格一致
        let hits = provider.search("needle").unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].event_index, 0);
        assert_eq!(hits[0].role, Role::User);
        assert_eq!(hits[1].event_index, 3);
        assert_eq!(hits[1].role, Role::Assistant);

        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn decodes_unix_and_windows_file_uris() {
        assert_eq!(
            decode_file_uri("file:///Users/me/my%20repo", false).as_deref(),
            Some("/Users/me/my repo")
        );
        assert_eq!(
            decode_file_uri("file://localhost/Users/me/repo", false).as_deref(),
            Some("/Users/me/repo")
        );
        assert_eq!(
            decode_file_uri("file:///C:/Users/me/code", true).as_deref(),
            Some(r"C:\Users\me\code")
        );
        assert_eq!(
            decode_file_uri("file:///d%3A/work/%E4%B8%AD%E6%96%87", true).as_deref(),
            Some(r"d:\work\中文")
        );
        assert_eq!(
            decode_file_uri("file://server/share/dir", true).as_deref(),
            Some(r"\\server\share\dir")
        );
        assert_eq!(decode_file_uri("file://server/share/dir", false), None);
        assert_eq!(
            decode_file_uri("vscode-remote://ssh-remote+box/home/me/repo", false),
            None
        );
        assert_eq!(
            decode_file_uri("vscode-remote://wsl+Ubuntu/home/me/repo", true),
            None
        );
    }

    #[test]
    fn pbtxt_title_respects_field_boundaries_and_nested_blocks() {
        let sample = r#"
            subtitle:"wrong"
            note:"contains title:\"fake\" inside quotes"
            nested { title:"nested-wrong" }
            title: "Real Title"
        "#;
        assert_eq!(parse_pbtxt_title(sample).as_deref(), Some("Real Title"));
    }

    #[test]
    fn corrupt_proto_bytes_degrade_gracefully_without_panic() {
        assert!(parse_summaries_proto(b"\x0a\xff\xff\xff", false).is_empty());
        assert!(parse_summaries_proto(b"\x00\x01\x02", false).is_empty());
    }

    #[test]
    fn search_snippet_clamped_when_case_expansion_inflates_start() {
        let base =
            std::env::temp_dir().join(format!("resession-agy-clamp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let logs = base
            .join("brain")
            .join(MAIN_ID)
            .join(".system_generated")
            .join("logs");
        fs::create_dir_all(&logs).unwrap();
        let inflated = "İ".repeat(80);
        fs::write(
            logs.join("transcript_full.jsonl"),
            jsonl(&[json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "created_at": "2026-12-13T00:00:00Z",
                "content": format!("<USER_REQUEST>{inflated} find me here</USER_REQUEST>")
            })]),
        )
        .unwrap();

        let provider = AntigravityProvider::with_root(base.clone());
        let hits = provider.search("find").unwrap();
        assert_eq!(hits.len(), 1);
        fs::remove_dir_all(base).unwrap();
    }
}
