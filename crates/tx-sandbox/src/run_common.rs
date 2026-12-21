//! Setup that both backends share: the agent name, the lock of one run per
//! agent, and the build cache.

use std::ffi::OsString;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// The agent name becomes a path part, so it must stay one.
pub(crate) fn check_agent(agent: &str) -> Result<(), String> {
    let plain =
        !agent.is_empty() && agent != "." && agent != ".." && !agent.contains(['/', '\\', '\0']);
    if plain {
        Ok(())
    } else {
        Err(format!("agent name {agent:?} is not usable in a path"))
    }
}

/// ADR-0014 D5: one run for each agent. The OS drops the lock when the
/// process dies, so a crash cannot leave a stuck lock.
pub(crate) fn acquire_lock(path: &Path, agent: &str) -> Result<File, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(format!(
            "agent {agent} already has a run in progress ({})",
            path.display()
        )),
        Err(TryLockError::Error(error)) => Err(format!("cannot lock {}: {error}", path.display())),
    }
}

/// The build cache dir that the caller chose: the last `CARGO_TARGET_DIR`
/// in the given env, as the command sees it, else the `inherited` one. An
/// empty value chooses no dir.
pub(crate) fn chosen_target(
    env: &[(String, String)],
    inherited: Option<OsString>,
) -> Option<PathBuf> {
    let mut chosen = inherited;
    for (key, value) in env {
        if key == "CARGO_TARGET_DIR" {
            chosen = Some(OsString::from(value));
        }
    }
    chosen.filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// ADR-0014 D4: the build cache is on disk, per agent, unless the caller chose
/// one in the given env or in the process env (`inherited`).
pub(crate) fn target_env(
    env: &[(String, String)],
    cache: &Path,
    inherited: Option<OsString>,
) -> Vec<(String, String)> {
    let mut full = env.to_vec();
    if chosen_target(env, inherited).is_none() {
        full.push(("CARGO_TARGET_DIR".into(), cache.display().to_string()));
    }
    full
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tx-common-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_agent_name_must_stay_one_path_part() {
        assert!(check_agent("w4").is_ok());
        assert!(check_agent("agent-1.x").is_ok());
        for bad in ["", ".", "..", "a/b", "../x", "a\\b", "a\0b"] {
            assert!(check_agent(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_cache_dir_is_the_default_unless_the_caller_chose_one() {
        let cache = Path::new("/repo/.tx/cache/w4/target");
        let want = (
            "CARGO_TARGET_DIR".to_string(),
            "/repo/.tx/cache/w4/target".to_string(),
        );
        assert_eq!(target_env(&[], cache, None), std::slice::from_ref(&want));
        let own = ("CARGO_TARGET_DIR".to_string(), "/mine".to_string());
        assert_eq!(target_env(std::slice::from_ref(&own), cache, None), [own]);
        let inherited = Some(OsString::from("/x"));
        let none: Vec<(String, String)> = Vec::new();
        assert_eq!(target_env(&[], cache, inherited), none);
        let empty = ("CARGO_TARGET_DIR".to_string(), String::new());
        assert_eq!(
            target_env(std::slice::from_ref(&empty), cache, None),
            [empty, want.clone()]
        );
        let other = ("A".to_string(), "b".to_string());
        assert_eq!(
            target_env(std::slice::from_ref(&other), cache, None),
            [other, want]
        );
    }

    #[test]
    fn the_chosen_target_is_the_last_one_in_the_env_else_the_inherited_one() {
        let pair = |value: &str| ("CARGO_TARGET_DIR".to_string(), value.to_string());
        let inherited = || Some(OsString::from("/c"));
        let both = [pair("/a"), pair("/b")];
        assert_eq!(chosen_target(&both, inherited()), Some(PathBuf::from("/b")));
        assert_eq!(chosen_target(&[], inherited()), Some(PathBuf::from("/c")));
        assert_eq!(chosen_target(&[], None), None);
        assert_eq!(chosen_target(&[pair("")], inherited()), None);
        assert_eq!(chosen_target(&[], Some(OsString::new())), None);
    }

    #[test]
    fn a_second_lock_of_the_same_agent_is_refused_at_once() {
        let dir = scratch("lock");
        let path = dir.join("w4.lock");
        let first = acquire_lock(&path, "w4").unwrap();
        let error = acquire_lock(&path, "w4").unwrap_err();
        assert!(error.contains("already has a run in progress"), "{error}");
        drop(first);
        assert!(acquire_lock(&path, "w4").is_ok());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn locks_of_different_agents_do_not_clash() {
        let dir = scratch("locks");
        let _first = acquire_lock(&dir.join("a.lock"), "a").unwrap();
        assert!(acquire_lock(&dir.join("b.lock"), "b").is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
}
