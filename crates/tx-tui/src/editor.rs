use anyhow::{Result, anyhow};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use tx_domain::protocol::{StagedFile, TxFileDiff};

static PREVIEW_COUNTER: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    Neovim,
    Zed,
    Generic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorSpec {
    pub program: String,
    pub extra_args: Vec<String>,
    pub kind: EditorKind,
}

impl EditorSpec {
    pub fn parse(raw: &str) -> Result<Self> {
        let mut parts = raw.split_whitespace();
        let Some(program) = parts.next() else {
            return Err(anyhow!("editor command cannot be empty"));
        };
        let mut extra_args = Vec::new();
        for part in parts {
            extra_args.push(part.to_string());
        }
        let kind = classify_editor(program);
        Ok(Self {
            program: program.to_string(),
            extra_args,
            kind,
        })
    }

    pub fn resolve(explicit: Option<&str>) -> Result<Self> {
        Self::resolve_with_env(explicit, |name| std::env::var(name).ok())
    }

    pub(crate) fn resolve_with_env<F>(explicit: Option<&str>, get_env: F) -> Result<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        if let Some(raw) = explicit {
            return Self::parse(raw);
        }
        for var_name in ["TX_EDITOR", "VISUAL", "EDITOR"] {
            if let Some(raw) = get_env(var_name)
                && !raw.trim().is_empty()
            {
                return Self::parse(&raw);
            }
        }
        Err(anyhow!(
            "no editor configured; pass --editor or set TX_EDITOR, VISUAL, or EDITOR"
        ))
    }

    pub fn has_wait_flag(&self) -> bool {
        for arg in &self.extra_args {
            if arg == "--wait" || arg == "-w" {
                return true;
            }
        }
        false
    }

    pub fn needs_terminal(&self) -> bool {
        self.kind != EditorKind::Zed
    }

    pub fn should_cleanup_temp(&self) -> bool {
        self.kind != EditorKind::Zed || self.has_wait_flag()
    }

    pub fn display_name(&self) -> &str {
        Path::new(&self.program)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&self.program)
    }
}

fn classify_editor(program: &str) -> EditorKind {
    let base = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program)
        .to_ascii_lowercase();
    match base.as_str() {
        "nvim" | "nvim.exe" => EditorKind::Neovim,
        "zed" | "zed.exe" => EditorKind::Zed,
        _ => EditorKind::Generic,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenOptions {
    pub diff: bool,
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorInvocation {
    pub program: String,
    pub args: Vec<String>,
}

pub fn build_invocation(
    spec: &EditorSpec,
    workspace_file: &Path,
    preview_file: &Path,
    workspace_exists: bool,
    opts: OpenOptions,
) -> Result<EditorInvocation> {
    if opts.line == Some(0) {
        return Err(anyhow!("--line must be >= 1"));
    }
    let mut args = spec.extra_args.clone();
    let use_diff = opts.diff && workspace_exists;
    let preview_str = preview_file.to_string_lossy().into_owned();

    match spec.kind {
        EditorKind::Neovim => {
            if use_diff {
                args.push("-d".into());
                if let Some(line_num) = opts.line {
                    args.push(format!("+{line_num}"));
                }
                args.push(workspace_file.to_string_lossy().into_owned());
                args.push(preview_str);
            } else {
                if let Some(line_num) = opts.line {
                    args.push(format!("+{line_num}"));
                }
                args.push(preview_str);
            }
        }
        EditorKind::Zed => {
            if use_diff {
                args.push("--diff".into());
                args.push(workspace_file.to_string_lossy().into_owned());
                args.push(preview_str);
            } else if let Some(line_num) = opts.line {
                args.push(format!("{preview_str}:{line_num}"));
            } else {
                args.push(preview_str);
            }
        }
        EditorKind::Generic => {
            args.push(preview_str);
        }
    }

    Ok(EditorInvocation {
        program: spec.program.clone(),
        args,
    })
}

fn sanitize_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "file".into()
    } else {
        trimmed.to_string()
    }
}

fn split_stem_and_ext(rel_path: &str) -> (String, Option<&str>) {
    let path = Path::new(rel_path);
    let ext = path
        .extension()
        .and_then(|val| val.to_str())
        .filter(|val| !val.is_empty() && val.chars().all(|ch| ch.is_ascii_alphanumeric()));
    let stem_raw = match ext {
        Some(ext_str) => rel_path
            .strip_suffix(&format!(".{ext_str}"))
            .unwrap_or(rel_path),
        None => rel_path,
    };
    (sanitize_stem(stem_raw), ext)
}

pub fn preview_filename(rel_path: &str, version: u64, pid: u32, seq: usize) -> String {
    let (stem, ext) = split_stem_and_ext(rel_path);
    match ext {
        Some(ext_str) => format!("tx-preview-{stem}-v{version}-{pid}-{seq}.{ext_str}"),
        None => format!("tx-preview-{stem}-v{version}-{pid}-{seq}"),
    }
}

pub fn tx_diff_filename(tx_id: u64, side: &str, rel_path: &str, pid: u32, seq: usize) -> String {
    let (stem, ext) = split_stem_and_ext(rel_path);
    match ext {
        Some(ext_str) => format!("tx{tx_id}-{side}-{stem}-{pid}-{seq}.{ext_str}"),
        None => format!("tx{tx_id}-{side}-{stem}-{pid}-{seq}"),
    }
}

fn write_lines_file(path: &Path, lines: &[String]) -> Result<()> {
    let mut content = lines.join("\n");
    if !lines.is_empty() {
        content.push('\n');
    }
    fs::write(path, content)?;
    Ok(())
}

pub fn write_preview_file(staged: &StagedFile) -> Result<PathBuf> {
    write_preview_file_in(&std::env::temp_dir(), staged)
}

pub(crate) fn write_preview_file_in(dir: &Path, staged: &StagedFile) -> Result<PathBuf> {
    let seq = PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = preview_filename(&staged.path, staged.version, std::process::id(), seq);
    let preview_path = dir.join(name);
    write_lines_file(&preview_path, &staged.lines)?;
    Ok(preview_path)
}

pub fn write_tx_diff_files(diff: &TxFileDiff) -> Result<(PathBuf, PathBuf)> {
    write_tx_diff_files_in(&std::env::temp_dir(), diff)
}

pub(crate) fn write_tx_diff_files_in(dir: &Path, diff: &TxFileDiff) -> Result<(PathBuf, PathBuf)> {
    let seq = PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let before_path = dir.join(tx_diff_filename(diff.tx_id, "before", &diff.path, pid, seq));
    let after_path = dir.join(tx_diff_filename(diff.tx_id, "after", &diff.path, pid, seq));
    write_lines_file(&before_path, &diff.before_lines)?;
    if let Err(err) = write_lines_file(&after_path, &diff.after_lines) {
        cleanup_preview_file(&before_path);
        return Err(err);
    }
    Ok((before_path, after_path))
}

pub fn cleanup_preview_file(path: &Path) {
    let _ = fs::remove_file(path);
}

pub fn cleanup_preview_files(paths: &[PathBuf]) {
    for path in paths {
        cleanup_preview_file(path);
    }
}

pub fn run_blocking(invocation: &EditorInvocation) -> Result<()> {
    let status = Command::new(&invocation.program)
        .args(&invocation.args)
        .status()
        .map_err(|err| anyhow!("failed to launch editor '{}': {err}", invocation.program))?;
    if !status.success() {
        return Err(anyhow!(
            "editor '{}' exited with {status}",
            invocation.program
        ));
    }
    Ok(())
}

pub fn spawn_detached(invocation: &EditorInvocation) -> Result<()> {
    Command::new(&invocation.program)
        .args(&invocation.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| anyhow!("failed to launch editor '{}': {err}", invocation.program))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_prefers_explicit_then_tx_editor_visual_editor() {
        let explicit = EditorSpec::resolve_with_env(Some("nvim"), |_| Some("zed".into()))
            .expect("explicit resolves");
        assert_eq!(explicit.kind, EditorKind::Neovim);
        assert_eq!(explicit.program, "nvim");

        let from_tx = EditorSpec::resolve_with_env(None, |name| match name {
            "TX_EDITOR" => Some("/opt/homebrew/bin/zed --wait".into()),
            "VISUAL" => Some("nvim".into()),
            _ => None,
        })
        .expect("TX_EDITOR resolves");
        assert_eq!(from_tx.kind, EditorKind::Zed);
        assert_eq!(from_tx.program, "/opt/homebrew/bin/zed");
        assert_eq!(from_tx.extra_args, vec!["--wait"]);
        assert!(from_tx.has_wait_flag());
        assert!(from_tx.should_cleanup_temp());

        let from_visual = EditorSpec::resolve_with_env(None, |name| match name {
            "TX_EDITOR" => Some("   ".into()),
            "VISUAL" => Some("nvim".into()),
            "EDITOR" => Some("vi".into()),
            _ => None,
        })
        .expect("VISUAL resolves");
        assert_eq!(from_visual.kind, EditorKind::Neovim);

        let from_editor = EditorSpec::resolve_with_env(None, |name| match name {
            "EDITOR" => Some("hx".into()),
            _ => None,
        })
        .expect("EDITOR resolves");
        assert_eq!(from_editor.kind, EditorKind::Generic);
        assert!(from_editor.needs_terminal());
        assert!(from_editor.should_cleanup_temp());
    }

    #[test]
    fn resolve_rejects_empty_and_missing_editor() {
        assert!(EditorSpec::resolve_with_env(Some(""), |_| Some("nvim".into())).is_err());
        assert!(EditorSpec::resolve_with_env(Some("   "), |_| Some("nvim".into())).is_err());
        assert!(EditorSpec::resolve_with_env(None, |_| None).is_err());
        assert!(EditorSpec::resolve_with_env(None, |_| Some("  ".into())).is_err());
    }

    #[test]
    fn build_invocation_supports_neovim_diff_new_file_line_and_no_diff() {
        let spec = EditorSpec::parse("nvim").expect("parse nvim");
        let ws = Path::new("/repo/src/lib.rs");
        let tmp = Path::new("/tmp/tx-preview-src_lib-v2-1-0.rs");

        let diff_inv = build_invocation(
            &spec,
            ws,
            tmp,
            true,
            OpenOptions {
                diff: true,
                line: None,
            },
        )
        .expect("nvim diff");
        assert_eq!(diff_inv.program, "nvim");
        assert_eq!(
            diff_inv.args,
            vec![
                "-d",
                "/repo/src/lib.rs",
                "/tmp/tx-preview-src_lib-v2-1-0.rs"
            ]
        );

        let diff_line = build_invocation(
            &spec,
            ws,
            tmp,
            true,
            OpenOptions {
                diff: true,
                line: Some(42),
            },
        )
        .expect("nvim diff line");
        assert_eq!(
            diff_line.args,
            vec![
                "-d",
                "+42",
                "/repo/src/lib.rs",
                "/tmp/tx-preview-src_lib-v2-1-0.rs"
            ]
        );
    }

    #[test]
    fn build_invocation_supports_neovim_untracked_and_no_diff() {
        let spec = EditorSpec::parse("nvim").expect("parse nvim");
        let ws = Path::new("/repo/src/lib.rs");
        let tmp = Path::new("/tmp/tx-preview-src_lib-v2-1-0.rs");

        let untracked = build_invocation(
            &spec,
            ws,
            tmp,
            false,
            OpenOptions {
                diff: true,
                line: Some(10),
            },
        )
        .expect("nvim untracked");
        assert_eq!(
            untracked.args,
            vec!["+10", "/tmp/tx-preview-src_lib-v2-1-0.rs"]
        );

        let no_diff = build_invocation(
            &spec,
            ws,
            tmp,
            true,
            OpenOptions {
                diff: false,
                line: Some(7),
            },
        )
        .expect("nvim no-diff");
        assert_eq!(
            no_diff.args,
            vec!["+7", "/tmp/tx-preview-src_lib-v2-1-0.rs"]
        );
    }

    #[test]
    fn build_invocation_supports_zed_diff_new_file_line_and_no_diff() {
        let spec = EditorSpec::parse("zed").expect("parse zed");
        assert!(!spec.needs_terminal());
        assert!(!spec.should_cleanup_temp());

        let ws = Path::new("/repo/src/app.ts");
        let tmp = Path::new("/tmp/tx-preview-src_app-v3-1-0.ts");

        let diff_inv = build_invocation(
            &spec,
            ws,
            tmp,
            true,
            OpenOptions {
                diff: true,
                line: None,
            },
        )
        .expect("zed diff");
        assert_eq!(
            diff_inv.args,
            vec![
                "--diff",
                "/repo/src/app.ts",
                "/tmp/tx-preview-src_app-v3-1-0.ts"
            ]
        );

        let untracked = build_invocation(
            &spec,
            ws,
            tmp,
            false,
            OpenOptions {
                diff: true,
                line: None,
            },
        )
        .expect("zed untracked");
        assert_eq!(untracked.args, vec!["/tmp/tx-preview-src_app-v3-1-0.ts"]);

        let jump = build_invocation(
            &spec,
            ws,
            tmp,
            true,
            OpenOptions {
                diff: false,
                line: Some(15),
            },
        )
        .expect("zed jump");
        assert_eq!(jump.args, vec!["/tmp/tx-preview-src_app-v3-1-0.ts:15"]);
    }

    #[test]
    fn build_invocation_handles_generic_editor_and_rejects_line_zero() {
        let spec = EditorSpec::parse("code --reuse-window").expect("parse generic");
        assert_eq!(spec.kind, EditorKind::Generic);

        let ws = Path::new("/repo/a.py");
        let tmp = Path::new("/tmp/tx-preview-a-v1-1-0.py");
        let inv = build_invocation(
            &spec,
            ws,
            tmp,
            true,
            OpenOptions {
                diff: true,
                line: None,
            },
        )
        .expect("generic inv");
        assert_eq!(inv.program, "code");
        assert_eq!(
            inv.args,
            vec!["--reuse-window", "/tmp/tx-preview-a-v1-1-0.py"]
        );

        let bad_line = build_invocation(
            &spec,
            ws,
            tmp,
            true,
            OpenOptions {
                diff: false,
                line: Some(0),
            },
        );
        assert!(bad_line.is_err());
    }

    #[test]
    fn preview_filename_preserves_extension_and_writes_in_temp_dir() {
        assert_eq!(
            preview_filename("src/lib.rs", 4, 99, 2),
            "tx-preview-src_lib-v4-99-2.rs"
        );
        assert_eq!(
            preview_filename("Makefile", 1, 99, 3),
            "tx-preview-Makefile-v1-99-3"
        );
        assert_eq!(
            preview_filename(".gitignore", 2, 99, 4),
            "tx-preview-gitignore-v2-99-4"
        );

        let staged = StagedFile {
            path: "src/demo.rs".into(),
            version: 5,
            lines: vec!["fn main() {".into(), "}".into()],
            changed_lines: vec![1],
        };
        let written = write_preview_file(&staged).expect("write preview");
        assert!(written.starts_with(std::env::temp_dir()));
        assert_eq!(written.extension().and_then(|ext| ext.to_str()), Some("rs"));
        assert_eq!(
            fs::read_to_string(&written).expect("read preview"),
            "fn main() {\n}\n"
        );
        cleanup_preview_file(&written);
        assert!(!written.exists());
    }

    #[test]
    fn tx_diff_filenames_preserve_extension_and_cleanup_removes_both() {
        assert_eq!(
            tx_diff_filename(12, "before", "src/lib.rs", 99, 2),
            "tx12-before-src_lib-99-2.rs"
        );
        assert_eq!(
            tx_diff_filename(12, "after", "src/lib.rs", 99, 2),
            "tx12-after-src_lib-99-2.rs"
        );
        assert_eq!(
            tx_diff_filename(3, "before", "Makefile", 99, 4),
            "tx3-before-Makefile-99-4"
        );

        let diff = TxFileDiff {
            tx_id: 12,
            path: "src/demo.rs".into(),
            before_lines: vec!["fn old() {}".into()],
            after_lines: vec!["fn new() {}".into(), "fn extra() {}".into()],
        };
        let (before_path, after_path) = write_tx_diff_files(&diff).expect("write tx diff files");
        assert!(before_path.starts_with(std::env::temp_dir()));
        assert!(after_path.starts_with(std::env::temp_dir()));
        assert_eq!(
            before_path.extension().and_then(|ext| ext.to_str()),
            Some("rs")
        );
        assert_eq!(
            after_path.extension().and_then(|ext| ext.to_str()),
            Some("rs")
        );
        assert_eq!(
            fs::read_to_string(&before_path).expect("read before"),
            "fn old() {}\n"
        );
        assert_eq!(
            fs::read_to_string(&after_path).expect("read after"),
            "fn new() {}\nfn extra() {}\n"
        );

        cleanup_preview_files(&[before_path.clone(), after_path.clone()]);
        assert!(!before_path.exists());
        assert!(!after_path.exists());
    }
}
