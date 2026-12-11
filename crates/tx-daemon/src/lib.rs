mod client;
mod framing;
mod handlers;
mod local;
mod server;
mod socket;
#[cfg(test)]
mod tests;

pub use client::{
    connect_or_spawn, connect_or_spawn_blocking, send_request, send_request_blocking,
};
pub use local::{events_after_local, has_state, root_with_state, send_local};
pub use server::run_daemon;
pub use socket::{db_path_for_root, root_with_daemon, socket_path_for_root};
