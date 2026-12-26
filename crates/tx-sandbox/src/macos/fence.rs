//! Keeps the command off the disk behind the view. The view has another path
//! than the repository, so an absolute path goes around it: an editable Python
//! install, for example, imports the source on disk (ADR-0014).

use std::fmt::Write;
use std::path::Path;

use tx_domain::view::ViewSpec;

/// `cmd` under a `sandbox-exec` profile.
pub(super) fn command(
    root: &Path,
    writable: [&Path; 2],
    spec: &ViewSpec,
    cmd: &[String],
) -> Vec<String> {
    let rules = profile(root, writable, spec);
    // The shell gives 127 for a missing command, `sandbox-exec` gives 71.
    let mut fenced = ["/usr/bin/sandbox-exec", "-p", &rules]
        .into_iter()
        .chain(["/bin/sh", "-c", "exec \"$@\"", "sh"])
        .map(String::from)
        .collect::<Vec<_>>();
    fenced.extend_from_slice(cmd);
    fenced
}

/// The repository on disk is read-only, except the `writable` dirs. A staged
/// or removed file cannot be read there, because the view shows other text.
fn profile(root: &Path, writable: [&Path; 2], spec: &ViewSpec) -> String {
    let mut rules = String::from("(version 1)\n(allow default)\n");
    let _ = writeln!(rules, "(deny file-write* (subpath {}))", quoted(root));
    for dir in writable {
        let _ = writeln!(rules, "(allow file-write* (subpath {}))", quoted(dir));
    }
    let staged = spec.files().iter().map(|(path, _)| path);
    for path in staged.chain(spec.removed()) {
        let disk = quoted(&root.join(path));
        let _ = writeln!(rules, "(deny file-read* (literal {disk}))");
    }
    rules
}

/// A string of the profile language.
fn quoted(path: &Path) -> String {
    let text = path.display().to_string();
    format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_cannot_end_its_string_in_the_profile() {
        assert_eq!(quoted(Path::new(r#"/a "b"\c"#)), r#""/a \"b\"\\c""#);
    }
}
