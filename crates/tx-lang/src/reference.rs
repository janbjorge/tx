//! The help text of the notation: the page of `tx exec --help`, and one page for
//! each call. The texts are measured with agents, so change one only with a reason.

/// The short page, as `tx exec --help` shows it.
pub fn reference() -> &'static str {
    include_str!("help/exec.txt")
}

/// The detail page of one call, or `None` when no call has this name.
pub fn call_page(name: &str) -> Option<&'static str> {
    Some(match name {
        "replace" => include_str!("help/replace.txt"),
        "delete" => include_str!("help/delete.txt"),
        "insert" => include_str!("help/insert.txt"),
        "move" => include_str!("help/move.txt"),
        "create" => include_str!("help/create.txt"),
        "delete_file" => include_str!("help/delete_file.txt"),
        "rename_file" => include_str!("help/rename_file.txt"),
        _ => return None,
    })
}
