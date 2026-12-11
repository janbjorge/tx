mod local;
mod root;

pub use local::{events_after_local, send_local};
pub use root::{STATE_DIR, init_workspace, resolve_root};
