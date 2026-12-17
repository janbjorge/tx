//! Operating system adapters for `tx run` (ADR-0013). They implement the
//! `ViewHost` and `Tracked` ports of `tx-app`.

pub mod gc;
mod git;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod process;
#[cfg(target_os = "macos")]
mod safefs;
#[cfg(target_os = "macos")]
mod state;
#[cfg(target_os = "macos")]
mod sync;

pub use git::GitTracked;
#[cfg(target_os = "macos")]
pub use mac::MacViewHost;
#[cfg(target_os = "macos")]
pub use process::{Running, Start};
