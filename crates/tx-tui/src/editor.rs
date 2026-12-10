use anyhow::{Result, anyhow};
use std::fs;
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use tx_domain::protocol::{StagedFile, TxFileDiff};

static PREVIEW_COUNTER: AtomicUsize = AtomicUsize::new(0);
const MAX_STEM_LEN: usize = 64;
const MAX_EXT_LEN: usize = 16;
const MAX_TEMP_CREATE_ATTEMPTS: usize = 64;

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
        let tokens = tokenize_command(raw)?;
        let mut iter = tokens.into_iter();
        let Some(program) = iter.next().filter(|value| !value.is_empty()) else {
            return Err(anyhow!("editor command cannot be empty"));
        };
        let extra_args: Vec<String> = iter.collect();
        let kind = classify_editor(&program);
        Ok(Self {
            program,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuoteState {
    None,
    Single,
    Double,
}

fn push_double_quoted_escape(chars: &mut std::str::Chars<'_>, current: &mut String) -> Result<()> {
    let Some(escaped) = chars.next() else {
        return Err(anyhow!("unclosed double quote in editor command"));
    };
    if !matches!(escaped, '"' | '\\' | '$' | '`') {
        current.push('\\');
    }
    current.push(escaped);
    Ok(())
}

fn tokenize_command(raw: &str) -> Result<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote = QuoteState::None;
    let mut chars = raw.chars();

    while let Some(ch) = chars.next() {
        match quote {
            QuoteState::None => match ch {
                '\'' => {
                    quote = QuoteState::Single;
                    in_token = true;
                }
                '"' => {
                    quote = QuoteState::Double;
                    in_token = true;
                }
                '\\' => {
                    let Some(escaped) = chars.next() else {
                        return Err(anyhow!("trailing backslash in editor command"));
                    };
                    current.push(escaped);
                    in_token = true;
                }
                other if other.is_whitespace() => {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                other => {
                    current.push(other);
                    in_token = true;
                }
            },
            QuoteState::Single if ch == '\'' => quote = QuoteState::None,
            QuoteState::Double if ch == '"' => quote = QuoteState::None,
            QuoteState::Double if ch == '\\' => {
                push_double_quoted_escape(&mut chars, &mut current)?;
            }
            QuoteState::Single | QuoteState::Double => current.push(ch),
        }
    }

    match quote {
        QuoteState::Single => return Err(anyhow!("unclosed single quote in editor command")),
        QuoteState::Double => return Err(anyhow!("unclosed double quote in editor command")),
        QuoteState::None => {}
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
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

fn safe_path_arg(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    if path.is_relative() && (raw.starts_with('-') || raw.starts_with('+')) {
        return format!("./{raw}");
    }
    raw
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
    let preview_str = safe_path_arg(preview_file);

    match spec.kind {
        EditorKind::Neovim => {
            if use_diff {
                args.push("-d".into());
                if let Some(line_num) = opts.line {
                    args.push(format!("+{line_num}"));
                }
                args.push("--".into());
                args.push(safe_path_arg(workspace_file));
                args.push(preview_str);
            } else {
                if let Some(line_num) = opts.line {
                    args.push(format!("+{line_num}"));
                }
                args.push("--".into());
                args.push(preview_str);
            }
        }
        EditorKind::Zed => {
            if use_diff {
                args.push("--diff".into());
                args.push(safe_path_arg(workspace_file));
                args.push(preview_str);
            } else if let Some(line_num) = opts.line {
                args.push("--".into());
                args.push(format!("{preview_str}:{line_num}"));
            } else {
                args.push("--".into());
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
    let bounded = if trimmed.len() > MAX_STEM_LEN {
        trimmed[..MAX_STEM_LEN].trim_end_matches('_')
    } else {
        trimmed
    };
    if bounded.is_empty() {
        "file".into()
    } else {
        bounded.to_string()
    }
}

fn split_stem_and_ext(rel_path: &str) -> (String, Option<&str>) {
    let path = Path::new(rel_path);
    let ext = path.extension().and_then(|val| val.to_str()).filter(|val| {
        !val.is_empty()
            && val.len() <= MAX_EXT_LEN
            && val.chars().all(|ch| ch.is_ascii_alphanumeric())
    });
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

fn write_lines_file(
    path: &Path,
    lines: &[String],
    trailing_newline: bool,
    crlf: bool,
    bom: bool,
) -> io::Result<()> {
    let line_ending = if crlf { "\r\n" } else { "\n" };
    let mut content = String::from(if bom { "\u{FEFF}" } else { "" });
    content.push_str(&lines.join(line_ending));
    if trailing_newline && !lines.is_empty() {
        content.push_str(line_ending);
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())?;
    Ok(())
}

pub fn write_preview_file(staged: &StagedFile) -> Result<PathBuf> {
    write_preview_file_in(&std::env::temp_dir(), staged)
}

pub(crate) fn write_preview_file_in(dir: &Path, staged: &StagedFile) -> Result<PathBuf> {
    let pid = std::process::id();
    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        let seq = PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = preview_filename(&staged.path, staged.version, pid, seq);
        let preview_path = dir.join(name);
        match write_lines_file(
            &preview_path,
            &staged.lines,
            staged.trailing_newline,
            staged.crlf,
            staged.bom,
        ) {
            Ok(()) => return Ok(preview_path),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
    }
    Err(anyhow!(
        "failed to create unique preview file after {MAX_TEMP_CREATE_ATTEMPTS} attempts"
    ))
}

pub fn write_tx_diff_files(diff: &TxFileDiff) -> Result<(PathBuf, PathBuf)> {
    write_tx_diff_files_in(&std::env::temp_dir(), diff)
}

pub(crate) fn write_tx_diff_files_in(dir: &Path, diff: &TxFileDiff) -> Result<(PathBuf, PathBuf)> {
    let pid = std::process::id();
    for _ in 0..MAX_TEMP_CREATE_ATTEMPTS {
        let seq = PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed);
        let before_path = dir.join(tx_diff_filename(diff.tx_id, "before", &diff.path, pid, seq));
        let after_path = dir.join(tx_diff_filename(diff.tx_id, "after", &diff.path, pid, seq));
        match write_lines_file(&before_path, &diff.before_lines, true, false, false) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
        match write_lines_file(&after_path, &diff.after_lines, true, false, false) {
            Ok(()) => return Ok((before_path, after_path)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                cleanup_preview_file(&before_path);
            }
            Err(err) => {
                cleanup_preview_file(&before_path);
                return Err(err.into());
            }
        }
    }
    Err(anyhow!(
        "failed to create unique tx diff files after {MAX_TEMP_CREATE_ATTEMPTS} attempts"
    ))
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

pub fn spawn_detached_with_cleanup(
    invocation: &EditorInvocation,
    cleanup_paths: Vec<PathBuf>,
) -> Result<()> {
    let mut child = Command::new(&invocation.program)
        .args(&invocation.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| anyhow!("failed to launch editor '{}': {err}", invocation.program))?;
    // Reap the detached editor process so it never becomes a zombie, then
    // remove temporary preview files once the editor exits.
    std::thread::spawn(move || {
        let _ = child.wait();
        cleanup_preview_files(&cleanup_paths);
    });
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
                "--",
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
                "--",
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
            vec!["+10", "--", "/tmp/tx-preview-src_lib-v2-1-0.rs"]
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
            vec!["+7", "--", "/tmp/tx-preview-src_lib-v2-1-0.rs"]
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
        assert_eq!(
            untracked.args,
            vec!["--", "/tmp/tx-preview-src_app-v3-1-0.ts"]
        );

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
        assert_eq!(
            jump.args,
            vec!["--", "/tmp/tx-preview-src_app-v3-1-0.ts:15"]
        );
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
            trailing_newline: true,
            crlf: false,
            bom: false,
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

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).expect("metadata").permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn write_preview_and_tx_diff_refuse_symlinks_and_set_mode_0600() {
        use std::os::unix::fs::symlink;
        let test_dir = std::env::temp_dir().join(format!(
            "tx-editor-symlink-test-{}-{}",
            std::process::id(),
            PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&test_dir).expect("create temp test dir");
        let victim = test_dir.join("victim.txt");
        fs::write(&victim, "original-secret\n").expect("write victim");
        let pid = std::process::id();
        let staged = StagedFile {
            path: "src/secret.rs".into(),
            version: 1,
            lines: vec!["staged-content".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: false,
            bom: false,
        };
        let next_seq = PREVIEW_COUNTER.load(Ordering::Relaxed);
        for seq in next_seq..next_seq + 16 {
            let link_path = test_dir.join(preview_filename(&staged.path, staged.version, pid, seq));
            symlink(&victim, &link_path).expect("create preview symlink");
        }

        let written = write_preview_file_in(&test_dir, &staged).expect("write preview safely");
        assert_eq!(
            fs::read_to_string(&victim).expect("read victim"),
            "original-secret\n",
            "symlink target must never be overwritten"
        );
        let mode = mode_of(&written);
        assert_eq!(mode, 0o600, "preview file must be mode 0600");

        let diff = TxFileDiff {
            tx_id: 9,
            path: "src/secret.rs".into(),
            before_lines: vec!["old".into()],
            after_lines: vec!["new".into()],
        };
        let diff_seq = PREVIEW_COUNTER.load(Ordering::Relaxed);
        for seq in diff_seq..diff_seq + 16 {
            let before_link =
                test_dir.join(tx_diff_filename(diff.tx_id, "before", &diff.path, pid, seq));
            let after_link =
                test_dir.join(tx_diff_filename(diff.tx_id, "after", &diff.path, pid, seq));
            symlink(&victim, &before_link).expect("create before symlink");
            symlink(&victim, &after_link).expect("create after symlink");
        }
        let (before_path, after_path) =
            write_tx_diff_files_in(&test_dir, &diff).expect("write tx diff safely");
        assert_eq!(
            fs::read_to_string(&victim).expect("read victim after diff"),
            "original-secret\n",
            "symlink target must never be overwritten by tx diff"
        );
        let before_mode = mode_of(&before_path);
        let after_mode = mode_of(&after_path);
        assert_eq!(before_mode, 0o600, "before diff file must be mode 0600");
        assert_eq!(after_mode, 0o600, "after diff file must be mode 0600");

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn deep_relative_paths_stay_within_filename_limit() {
        let test_dir = std::env::temp_dir().join(format!(
            "tx-editor-deep-test-{}-{}",
            std::process::id(),
            PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&test_dir).expect("create temp test dir");
        let deep_path = format!("{}file.rs", "a/".repeat(120));

        let staged = StagedFile {
            path: deep_path.clone(),
            version: 1,
            lines: vec!["fn deep() {}".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: false,
            bom: false,
        };
        let preview_path = write_preview_file_in(&test_dir, &staged).expect("write deep preview");
        let preview_name = preview_path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("preview filename");
        assert!(preview_name.len() < 255);
        assert_eq!(
            preview_path.extension().and_then(|ext| ext.to_str()),
            Some("rs")
        );

        let diff = TxFileDiff {
            tx_id: 7,
            path: deep_path,
            before_lines: vec!["old".into()],
            after_lines: vec!["new".into()],
        };
        let (before_path, after_path) =
            write_tx_diff_files_in(&test_dir, &diff).expect("write deep tx diff");
        let before_name = before_path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("before filename");
        let after_name = after_path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("after filename");
        assert!(before_name.len() < 255);
        assert!(after_name.len() < 255);

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn build_invocation_neutralizes_option_and_plus_command_injection() {
        let nvim = EditorSpec::parse("nvim").expect("parse nvim");
        let zed = EditorSpec::parse("zed").expect("parse zed");
        let generic = EditorSpec::parse("hx").expect("parse generic");
        let plus_ws = Path::new("+!id");
        let flag_ws = Path::new("-u");
        let tmp = Path::new("/tmp/tx-preview-file-v1-1-0.rs");

        let nvim_diff = build_invocation(
            &nvim,
            plus_ws,
            tmp,
            true,
            OpenOptions {
                diff: true,
                line: Some(5),
            },
        )
        .expect("nvim diff with +cmd path");
        assert_eq!(
            nvim_diff.args,
            vec!["-d", "+5", "--", "./+!id", "/tmp/tx-preview-file-v1-1-0.rs"]
        );

        let nvim_flag = build_invocation(
            &nvim,
            flag_ws,
            tmp,
            true,
            OpenOptions {
                diff: true,
                line: None,
            },
        )
        .expect("nvim diff with -flag path");
        assert_eq!(
            nvim_flag.args,
            vec!["-d", "--", "./-u", "/tmp/tx-preview-file-v1-1-0.rs"]
        );

        let zed_diff = build_invocation(
            &zed,
            flag_ws,
            tmp,
            true,
            OpenOptions {
                diff: true,
                line: None,
            },
        )
        .expect("zed diff with -flag path");
        assert_eq!(
            zed_diff.args,
            vec!["--diff", "./-u", "/tmp/tx-preview-file-v1-1-0.rs"]
        );

        let generic_flag = build_invocation(
            &generic,
            plus_ws,
            Path::new("-preview.rs"),
            true,
            OpenOptions {
                diff: false,
                line: None,
            },
        )
        .expect("generic with -flag preview");
        assert_eq!(generic_flag.args, vec!["./-preview.rs"]);
    }

    #[test]
    fn parse_handles_quoted_paths_and_arguments_and_rejects_unclosed_quotes() {
        let vscode = EditorSpec::parse("\"/Applications/Visual Studio Code.app/code\" --wait")
            .expect("parse quoted path");
        assert_eq!(vscode.program, "/Applications/Visual Studio Code.app/code");
        assert_eq!(vscode.extra_args, vec!["--wait"]);
        assert!(vscode.has_wait_flag());

        let nvim_cmd = EditorSpec::parse("nvim -c 'set ro'").expect("parse single-quoted arg");
        assert_eq!(nvim_cmd.program, "nvim");
        assert_eq!(nvim_cmd.extra_args, vec!["-c", "set ro"]);
        assert_eq!(nvim_cmd.kind, EditorKind::Neovim);

        let escaped = EditorSpec::parse("/opt/my\\ editor/zed --wait").expect("parse escaped");
        assert_eq!(escaped.program, "/opt/my editor/zed");
        assert_eq!(escaped.extra_args, vec!["--wait"]);
        assert_eq!(escaped.kind, EditorKind::Zed);

        assert!(EditorSpec::parse("nvim -c 'unclosed").is_err());
        assert!(EditorSpec::parse("\"/Applications/Code").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn spawn_detached_with_cleanup_deletes_temp_files_after_exit() {
        let test_dir = std::env::temp_dir().join(format!(
            "tx-editor-cleanup-test-{}-{}",
            std::process::id(),
            PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&test_dir).expect("create temp test dir");
        let temp_file = test_dir.join("preview.rs");
        fs::write(&temp_file, "fn main() {}\n").expect("write temp file");

        let invocation = EditorInvocation {
            program: "true".into(),
            args: Vec::new(),
        };
        spawn_detached_with_cleanup(&invocation, vec![temp_file.clone()])
            .expect("spawn detached with cleanup");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while temp_file.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let still_exists = temp_file.exists();
        let _ = fs::remove_dir_all(&test_dir);
        assert!(
            !still_exists,
            "temp file should be cleaned up after detached child exits"
        );
    }

    #[test]
    fn write_preview_file_preserves_crlf_and_trailing_newline() {
        let test_dir = std::env::temp_dir().join(format!(
            "tx-editor-eol-test-{}-{}",
            std::process::id(),
            PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&test_dir).expect("create temp test dir");

        let crlf_no_nl = StagedFile {
            path: "win.txt".into(),
            version: 1,
            lines: vec!["alpha".into(), "beta".into()],
            changed_lines: vec![1],
            trailing_newline: false,
            crlf: true,
            bom: false,
        };
        let path_crlf_no_nl =
            write_preview_file_in(&test_dir, &crlf_no_nl).expect("write crlf no nl");
        assert_eq!(
            fs::read_to_string(&path_crlf_no_nl).expect("read crlf no nl"),
            "alpha\r\nbeta"
        );

        let crlf_nl = StagedFile {
            path: "win_nl.txt".into(),
            version: 1,
            lines: vec!["alpha".into(), "beta".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: true,
            bom: false,
        };
        let path_crlf_nl = write_preview_file_in(&test_dir, &crlf_nl).expect("write crlf nl");
        assert_eq!(
            fs::read_to_string(&path_crlf_nl).expect("read crlf nl"),
            "alpha\r\nbeta\r\n"
        );

        let lf_no_nl = StagedFile {
            path: "unix_no_nl.txt".into(),
            version: 1,
            lines: vec!["alpha".into(), "beta".into()],
            changed_lines: vec![1],
            trailing_newline: false,
            crlf: false,
            bom: false,
        };
        let path_lf_no_nl = write_preview_file_in(&test_dir, &lf_no_nl).expect("write lf no nl");
        assert_eq!(
            fs::read_to_string(&path_lf_no_nl).expect("read lf no nl"),
            "alpha\nbeta"
        );

        let _ = fs::remove_dir_all(&test_dir);
    }

    #[test]
    fn write_preview_file_keeps_the_byte_order_mark() {
        let test_dir = std::env::temp_dir().join(format!(
            "tx-editor-bom-test-{}-{}",
            std::process::id(),
            PREVIEW_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&test_dir).expect("create temp test dir");
        let staged = StagedFile {
            path: "bom.txt".into(),
            version: 1,
            lines: vec!["alpha".into()],
            changed_lines: vec![1],
            trailing_newline: true,
            crlf: false,
            bom: true,
        };
        let path = write_preview_file_in(&test_dir, &staged).expect("write bom preview");
        assert_eq!(
            fs::read(&path).expect("read bom preview"),
            b"\xEF\xBB\xBFalpha\n"
        );
        let _ = fs::remove_dir_all(&test_dir);
    }
}
