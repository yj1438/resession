//! Antigravity CLI (`agy`) executable discovery and native command construction.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use crate::ir::SessionMeta;
use crate::provider::{ResumeSpec, ScanError};

fn override_path() -> &'static Mutex<Option<PathBuf>> {
    static OVERRIDE: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    OVERRIDE.get_or_init(|| Mutex::new(None))
}

pub fn set_override(path: Option<String>) {
    *override_path().lock().unwrap() = path.map(PathBuf::from);
}

fn lookup_binary() -> Option<PathBuf> {
    let (tool, name) = if cfg!(windows) {
        ("where", "agy")
    } else {
        ("which", "agy")
    };
    let output = Command::new(tool).arg(name).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let lines: Vec<&str> = std::str::from_utf8(&output.stdout)
        .ok()?
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if !cfg!(windows) {
        return lines.first().map(PathBuf::from);
    }
    let lower = |l: &str| l.to_ascii_lowercase();
    lines
        .iter()
        .find(|l| lower(l).ends_with(".exe"))
        .or_else(|| {
            lines
                .iter()
                .find(|l| lower(l).ends_with(".cmd") || lower(l).ends_with(".bat"))
        })
        .or_else(|| lines.first())
        .map(PathBuf::from)
}

pub fn find_binary() -> Option<PathBuf> {
    if let Some(path) = override_path().lock().unwrap().clone() {
        return Some(path);
    }
    if let Some(path) = lookup_binary() {
        return Some(path);
    }
    let exe = if cfg!(windows) { "agy.exe" } else { "agy" };
    for dir in crate::platform::login_shell_path_dirs() {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    let mut candidates = vec![
        home.join(".local").join("bin").join(exe),
        home.join(".gemini")
            .join("antigravity-cli")
            .join("bin")
            .join(exe),
        home.join(".antigravity").join("bin").join(exe),
    ];
    if cfg!(target_os = "macos") {
        for apps_dir in [PathBuf::from("/Applications"), home.join("Applications")] {
            let resources = apps_dir
                .join("Antigravity.app")
                .join("Contents")
                .join("Resources");
            candidates.push(resources.join("app").join("bin").join("agy"));
            candidates.push(resources.join("bin").join("agy"));
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        candidates.push(PathBuf::from(appdata).join("npm").join("agy.cmd"));
    }
    if let Some(local_appdata) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local_appdata)
                .join("Programs")
                .join("Antigravity")
                .join("bin")
                .join("agy.exe"),
        );
    }
    for dir in crate::platform::extra_bin_dirs() {
        candidates.push(dir.join(exe));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn spawn_wrapping(binary: PathBuf) -> (String, Vec<String>) {
    let extension = binary
        .extension()
        .and_then(|part| part.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if cfg!(windows) && (extension == "cmd" || extension == "bat") {
        (
            "cmd".into(),
            vec!["/C".into(), binary.display().to_string()],
        )
    } else {
        (binary.display().to_string(), Vec::new())
    }
}

fn executable() -> Result<(String, Vec<String>), ScanError> {
    let binary = find_binary().ok_or_else(|| {
        ScanError::RootMissing(
            "agy binary not found (PATH / common locations); 请先安装 Antigravity CLI (agy) 或在设置页手动指定路径"
                .into(),
        )
    })?;
    Ok(spawn_wrapping(binary))
}

pub fn build_resume_spec(meta: &SessionMeta) -> Result<ResumeSpec, ScanError> {
    let (program, mut args) = executable()?;
    args.extend(["--conversation".into(), meta.id.clone()]);
    let cwd = meta
        .cwd
        .as_deref()
        .map(Path::new)
        .filter(|path| path.is_dir())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    Ok(ResumeSpec { program, args, cwd })
}

pub fn build_new_session_spec(cwd: PathBuf) -> Result<ResumeSpec, ScanError> {
    let (program, args) = executable()?;
    Ok(ResumeSpec { program, args, cwd })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_override_builds_resume_command() {
        set_override(Some("/fake/agy".into()));
        let meta = SessionMeta {
            provider: "antigravity".into(),
            id: "c0f38550-6dc9-48ae-bf6c-6214896d9cdf".into(),
            cwd: None,
            project_dir: "Antigravity".into(),
            title: None,
            created_at: None,
            modified_at: None,
            git_branch: None,
            message_count: 0,
            source_file: PathBuf::from("transcript_full.jsonl"),
        };
        let spec = build_resume_spec(&meta).unwrap();
        set_override(None);
        assert_eq!(spec.program, "/fake/agy");
        assert_eq!(
            spec.args,
            vec!["--conversation".to_string(), meta.id.clone()]
        );
        assert_eq!(spec.cwd, PathBuf::from("."));
    }
}
