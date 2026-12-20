//! `mount_nfs` and `umount` as subprocesses. The workspace forbids `unsafe`, so
//! the mount syscalls are out of reach.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

const MOUNT_NFS: &str = "/sbin/mount_nfs";
const MOUNT: &str = "/sbin/mount";
const UMOUNT: &str = "/sbin/umount";

/// ADR-0014 D7. `locallocks`: rustc needs flock. `soft,nobrowse`: no dialog when
/// the server dies. `deadtimeout=2`: macOS drops a dead mount in about 8 s.
/// `actimeo=1`: stale data lasts at most one second.
pub(super) fn mount_options(port: u16) -> String {
    format!(
        "locallocks,vers=3,tcp,soft,nobrowse,deadtimeout=2,actimeo=1,rsize=131072,port={port},mountport={port}"
    )
}

/// A dead mount that was just removed can refuse a new mount for a moment, so
/// a failure is tried again a few times.
pub(super) fn mount(port: u16, dir: &Path) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..5 {
        match mount_once(port, dir) {
            Ok(()) => return Ok(()),
            Err(error) => last = error,
        }
        thread::sleep(Duration::from_millis(500));
    }
    Err(last)
}

fn mount_once(port: u16, dir: &Path) -> Result<(), String> {
    let output = Command::new(MOUNT_NFS)
        .arg("-o")
        .arg(mount_options(port))
        .arg("localhost:/")
        .arg(dir)
        .output()
        .map_err(|error| format!("cannot run {MOUNT_NFS}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "mount_nfs failed for {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

/// The mount points of NFS mounts in the output of `mount`.
pub(super) fn parse_mounts(listing: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for line in listing.lines() {
        let Some(rest) = line.strip_prefix("localhost:/ on ") else {
            continue;
        };
        let Some((dir, _options)) = rest.rsplit_once(" (") else {
            continue;
        };
        found.push(PathBuf::from(dir));
    }
    found
}

pub(super) fn mounted() -> Vec<PathBuf> {
    match Command::new(MOUNT).output() {
        Ok(output) => parse_mounts(&String::from_utf8_lossy(&output.stdout)),
        Err(_) => Vec::new(),
    }
}

/// Unmounts `dir`: a plain `umount`, then `umount -f`. True when no mount is left.
pub(super) fn unmount(dir: &Path) -> bool {
    for flags in [&[][..], &["-f"][..]] {
        if !mounted().iter().any(|found| found == dir) {
            return true;
        }
        // A failure shows in the next check; the output carries nothing more.
        let _ = Command::new(UMOUNT).args(flags).arg(dir).output();
    }
    !mounted().iter().any(|found| found == dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mount_options_are_the_adr_line_exactly() {
        assert_eq!(
            mount_options(4711),
            "locallocks,vers=3,tcp,soft,nobrowse,deadtimeout=2,actimeo=1,rsize=131072,port=4711,mountport=4711"
        );
    }

    #[test]
    fn only_loopback_nfs_mounts_are_listed() {
        let listing = "\
/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)
localhost:/ on /Users/a b/repo/.tx/run/w4/view (nfs, nodev, nosuid, mounted by jb)
map auto_home on /System/Volumes/Data/home (autofs, automounted, nobrowse)
localhost:/ on /tmp/other (nfs)
";
        assert_eq!(
            parse_mounts(listing),
            [
                PathBuf::from("/Users/a b/repo/.tx/run/w4/view"),
                PathBuf::from("/tmp/other"),
            ]
        );
    }
}
