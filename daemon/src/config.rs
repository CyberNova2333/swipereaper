//! Configuration and package list parser with locked inotify/fingerprint hot-reload support.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::{Mutex, RwLock};
use std::time::UNIX_EPOCH;

use crate::logger::Logger;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkMode {
    Whitelist,
    Blacklist,
}

impl WorkMode {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkMode::Whitelist => "whitelist",
            WorkMode::Blacklist => "blacklist",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Warn = 1,
    Info = 2,
    Debug = 3,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            LogLevel::Warn => "warn",
            LogLevel::Info => "info",
            LogLevel::Debug => "debug",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub mode: WorkMode,
    pub delay_ms: u64,
    pub skip_active_audio: bool,
    pub allow_system_apps: bool,
    pub log_level: LogLevel,
    pub purge_on_uninstall: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: WorkMode::Whitelist,
            delay_ms: 800,
            skip_active_audio: true,
            allow_system_apps: false,
            log_level: LogLevel::Info,
            purge_on_uninstall: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct FileStamp {
    exists: bool,
    file_type: Option<fs::FileType>,
    inode: u64,
    len: u64,
    mtime_nanos: u128,
    ctime: (i64, i64),
}

impl FileStamp {
    fn of(path: &Path) -> Self {
        // A replacement can preserve size and mtime. Do not follow links or
        // let that fast path hide a changed file type or filesystem identity.
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                let mtime_nanos = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                Self {
                    exists: true,
                    file_type: Some(meta.file_type()),
                    inode: meta.ino(),
                    len: meta.len(),
                    mtime_nanos,
                    ctime: (meta.ctime(), meta.ctime_nsec()),
                }
            }
            Err(_) => Self::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfigState {
    pub config: Config,
    pub whitelist: HashSet<String>,
    pub blacklist: HashSet<String>,
    pub paused: bool,
    conf_stamp: FileStamp,
    white_stamp: FileStamp,
    black_stamp: FileStamp,
    paused_exists: bool,
    pending_stamp: FileStamp,
    policy_unavailable: bool,
}

impl Default for ConfigState {
    fn default() -> Self {
        Self {
            config: Config::default(),
            whitelist: HashSet::new(),
            blacklist: HashSet::new(),
            paused: false,
            conf_stamp: FileStamp::default(),
            white_stamp: FileStamp::default(),
            black_stamp: FileStamp::default(),
            paused_exists: false,
            pending_stamp: FileStamp::default(),
            policy_unavailable: false,
        }
    }
}

fn lock_lists_snapshot(dir: &Path) -> io::Result<fs::File> {
    let path = dir.join(".lists.lock");
    match fs::symlink_metadata(&path) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid list lock"));
        }
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    let file = crate::sys::acquire_advisory_flock_blocking(&path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid list lock"));
    }
    Ok(file)
}

fn read_policy_text(path: &Path) -> io::Result<String> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid policy file"));
    }
    let source = fs::read_to_string(path)?;
    if source.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "damaged policy file"));
    }
    Ok(source)
}

fn read_policy_list(path: &Path) -> io::Result<HashSet<String>> {
    Ok(parse_package_list_str(&read_policy_text(path)?))
}

pub struct ConfigStore {
    inner: RwLock<ConfigState>,
    update_lock: Mutex<()>,
}

impl ConfigStore {
    pub fn load_from_dir(dir: &Path) -> Self {
        let store = Self {
            inner: RwLock::new(ConfigState::default()),
            update_lock: Mutex::new(()),
        };
        let _ = store.reload_if_changed(dir, true);
        store
    }

    pub fn snapshot(&self) -> ConfigState {
        self.inner
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Serializes external `paused` file synchronization and in-memory pause state under `update_lock`.
    pub fn toggle_pause_with_disk<F>(&self, dir: &Path, sync_fn: F) -> io::Result<bool>
    where
        F: FnOnce(&Path, bool) -> io::Result<()>,
    {
        let _upd = self.update_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.reload_locked(dir, false, None);
        if self.inner.read().unwrap_or_else(|e| e.into_inner()).policy_unavailable {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "configuration/list policy unavailable"));
        }
        let cur_paused = dir.join("paused").exists();
        let next_paused = !cur_paused;
        sync_fn(dir, next_paused)?;
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        guard.paused = next_paused;
        guard.paused_exists = next_paused;
        Ok(next_paused)
    }

    /// Returns true if any config file or paused flag changed and was reloaded.
    pub fn reload_if_changed(&self, dir: &Path, force: bool) -> bool {
        self.reload_with_logger(dir, force, None)
    }

    pub fn reload_with_logger(
        &self,
        dir: &Path,
        force: bool,
        logger: Option<&Logger>,
    ) -> bool {
        let _upd = self.update_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.reload_locked(dir, force, logger)
    }

    fn block_unavailable_policy(&self, logger: Option<&Logger>) -> bool {
        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        let changed = !guard.policy_unavailable || !guard.paused;
        guard.policy_unavailable = true;
        guard.paused = true;
        drop(guard);
        if changed {
            if let Some(log) = logger {
                log.warn("Configuration/list policy unavailable; keeping prior policy and pausing enforcement");
            }
        }
        changed
    }

    fn reload_locked(&self, dir: &Path, force: bool, logger: Option<&Logger>) -> bool {
        // Only short list transactions hold this lock. The daemon must never
        // wait on .ctl.lock, which lifecycle commands hold while stopping it.
        let Ok(_lists_lock) = lock_lists_snapshot(dir) else {
            return self.block_unavailable_policy(logger);
        };
        let pending_path = dir.join(".lists.pending");
        let pending = match fs::symlink_metadata(&pending_path) {
            Ok(meta) if meta.file_type().is_dir() => true,
            Ok(_) => return self.block_unavailable_policy(logger),
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(_) => return self.block_unavailable_policy(logger),
        };
        let pending_stamp = FileStamp::of(&pending_path);
        let conf_path = dir.join("config.conf");
        let lists_dir = if pending { &pending_path } else { dir };
        let white_path = lists_dir.join("whitelist.txt");
        let black_path = lists_dir.join("blacklist.txt");
        let paused_path = dir.join("paused");

        let conf_stamp = FileStamp::of(&conf_path);
        let white_stamp = FileStamp::of(&white_path);
        let black_stamp = FileStamp::of(&black_path);
        let paused_exists = paused_path.exists();

        let prev = self.inner.read().unwrap_or_else(|e| e.into_inner()).clone();
        if !force
            && !prev.policy_unavailable
            && prev.pending_stamp == pending_stamp
            && prev.conf_stamp == conf_stamp
            && prev.white_stamp == white_stamp
            && prev.black_stamp == black_stamp
            && prev.paused_exists == paused_exists
        {
            return false;
        }

        let (new_config, next_conf_stamp) = match read_policy_text(&conf_path) {
            Ok(s) if !s.is_empty() => (parse_config_str(&s), conf_stamp),
            Ok(_) => {
                // Keep prior config across transient 0-byte truncation (e.g. non-atomic editor).
                (prev.config.clone(), prev.conf_stamp.clone())
            }
            // Compatibility: missing/empty config keeps the last good config,
            // or defaults on first load. Explicit damage blocks the whole policy.
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                (prev.config.clone(), prev.conf_stamp.clone())
            }
            Err(_) => return self.block_unavailable_policy(logger),
        };

        let (new_whitelist, next_white_stamp, new_blacklist, next_black_stamp) = if pending {
            // A crashed writer may have replaced either live file. The journal
            // remains the sole committed pair until recovery or atomic commit.
            let Ok(white) = read_policy_list(&white_path) else {
                return self.block_unavailable_policy(logger);
            };
            let Ok(black) = read_policy_list(&black_path) else {
                return self.block_unavailable_policy(logger);
            };
            (white, white_stamp, black, black_stamp)
        } else {
            // Publish only after both files have been decoded and validated.
            // A damaged live file must not combine the other file's new policy
            // with stale state, or turn an unreadable first-load list into empty.
            // Compatibility: only NotFound retains that list's last good value
            // (empty on first load); an explicit empty file still clears it.
            let (white, ws) = match read_policy_list(&white_path) {
                Ok(list) => (list, white_stamp),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    (prev.whitelist.clone(), prev.white_stamp.clone())
                }
                Err(_) => return self.block_unavailable_policy(logger),
            };
            let (black, bs) = match read_policy_list(&black_path) {
                Ok(list) => (list, black_stamp),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    (prev.blacklist.clone(), prev.black_stamp.clone())
                }
                Err(_) => return self.block_unavailable_policy(logger),
            };
            (white, ws, black, bs)
        };

        let mut guard = self.inner.write().unwrap_or_else(|e| e.into_inner());
        guard.config = new_config.clone();
        guard.whitelist = new_whitelist.clone();
        guard.blacklist = new_blacklist.clone();
        guard.paused = paused_exists;
        guard.conf_stamp = next_conf_stamp;
        guard.white_stamp = next_white_stamp;
        guard.black_stamp = next_black_stamp;
        guard.paused_exists = paused_exists;
        guard.pending_stamp = pending_stamp;
        guard.policy_unavailable = false;
        drop(guard);

        if let Some(log) = logger {
            log.set_level(new_config.log_level);
            log.info(&format!(
                "Reloaded config (mode={}, delay_ms={}, skip_audio={}, allow_system={}, whitelist={}, blacklist={}, paused={})",
                new_config.mode.as_str(),
                new_config.delay_ms,
                new_config.skip_active_audio,
                new_config.allow_system_apps,
                new_whitelist.len(),
                new_blacklist.len(),
                paused_exists
            ));
        }

        true
    }
}

fn unquote(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 {
        let bytes = trimmed.as_bytes();
        if (bytes[0] == b'"' && bytes[trimmed.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[trimmed.len() - 1] == b'\'')
        {
            return &trimmed[1..trimmed.len() - 1];
        }
    }
    trimmed
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_config_str(input: &str) -> Config {
    let mut cfg = Config::default();
    for raw_line in input.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = unquote(v);
        match key {
            "MODE" => match val.to_ascii_lowercase().as_str() {
                "whitelist" => cfg.mode = WorkMode::Whitelist,
                "blacklist" => cfg.mode = WorkMode::Blacklist,
                _ => {}
            },
            "DELAY_MS" => {
                if let Ok(ms) = val.parse::<u64>() {
                    cfg.delay_ms = ms.clamp(100, 30_000);
                }
            }
            "SKIP_ACTIVE_AUDIO" => {
                if let Some(b) = parse_bool(val) {
                    cfg.skip_active_audio = b;
                }
            }
            "ALLOW_SYSTEM_APPS" => {
                if let Some(b) = parse_bool(val) {
                    cfg.allow_system_apps = b;
                }
            }
            "LOG_LEVEL" => match val.to_ascii_lowercase().as_str() {
                "warn" | "warning" => cfg.log_level = LogLevel::Warn,
                "info" => cfg.log_level = LogLevel::Info,
                "debug" => cfg.log_level = LogLevel::Debug,
                _ => {}
            },
            "PURGE_ON_UNINSTALL" => {
                if let Some(b) = parse_bool(val) {
                    cfg.purge_on_uninstall = b;
                }
            }
            _ => {}
        }
    }
    cfg
}

pub fn is_valid_package_name(pkg: &str) -> bool {
    if pkg.is_empty() || pkg.len() > 255 {
        return false;
    }
    let mut seg_count = 0usize;
    for seg in pkg.split('.') {
        if seg.is_empty() {
            return false;
        }
        let bytes = seg.as_bytes();
        if !bytes[0].is_ascii_alphabetic() {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return false;
        }
        seg_count += 1;
    }
    seg_count >= 2
}

pub fn parse_package_list_str(input: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for raw_line in input.lines() {
        let without_comment = raw_line.split('#').next().unwrap_or("");
        let pkg = without_comment.trim();
        if is_valid_package_name(pkg) {
            set.insert(pkg.to_string());
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn parse_config_handles_quotes_comments_and_clamping() {
        let raw = r#"
# SwipeReaper config
MODE="blacklist"
DELAY_MS=50
SKIP_ACTIVE_AUDIO=false
ALLOW_SYSTEM_APPS='true'
LOG_LEVEL=debug
PURGE_ON_UNINSTALL=yes
UNKNOWN_KEY=ignored
"#;
        let cfg = parse_config_str(raw);
        assert_eq!(cfg.mode, WorkMode::Blacklist);
        assert_eq!(cfg.delay_ms, 100); // clamped minimum
        assert!(!cfg.skip_active_audio);
        assert!(cfg.allow_system_apps);
        assert_eq!(cfg.log_level, LogLevel::Debug);
        assert!(cfg.purge_on_uninstall);
    }

    #[test]
    fn package_list_parser_validates_and_strips_comments() {
        let raw = r#"
# Protected IM
com.tencent.mm # WeChat
  com.tencent.mobileqq
invalid_single_segment
com.bad..pkg
com.123bad.app
com.eg.valid_pkg2
"#;
        let pkgs = parse_package_list_str(raw);
        assert!(pkgs.contains("com.tencent.mm"));
        assert!(pkgs.contains("com.tencent.mobileqq"));
        assert!(pkgs.contains("com.eg.valid_pkg2"));
        assert_eq!(pkgs.len(), 3);
    }

    #[test]
    fn config_store_hot_reloads_when_files_change() {
        let dir = std::env::temp_dir().join(format!("sr_cfg_test_{}", crate::sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.conf"), "MODE=whitelist\nDELAY_MS=800\n").unwrap();
        fs::write(dir.join("whitelist.txt"), "com.tencent.mm\n").unwrap();

        let store = ConfigStore::load_from_dir(&dir);
        assert_eq!(store.snapshot().config.mode, WorkMode::Whitelist);
        assert!(store.snapshot().whitelist.contains("com.tencent.mm"));
        assert!(!store.reload_if_changed(&dir, false));

        fs::write(dir.join("config.conf"), "MODE=blacklist\nDELAY_MS=1200\n").unwrap();
        fs::write(dir.join("paused"), "").unwrap();
        assert!(store.reload_if_changed(&dir, false));
        let snap = store.snapshot();
        assert_eq!(snap.config.mode, WorkMode::Blacklist);
        assert_eq!(snap.config.delay_ms, 1200);
        assert!(snap.paused);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn temporarily_missing_policy_files_preserve_last_successful_state() {
        let dir = std::env::temp_dir().join(format!("sr_cfg_missing_{}", crate::sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = ConfigStore::load_from_dir(&dir);
        let initial = store.snapshot();
        assert_eq!(initial.config, Config::default());
        assert!(initial.whitelist.is_empty() && initial.blacklist.is_empty());
        assert!(!initial.paused, "first-load NotFound keeps the existing empty-list compatibility rule");
        fs::write(dir.join("config.conf"), "MODE=blacklist\n").unwrap();
        fs::write(dir.join("whitelist.txt"), "com.example.keep\n").unwrap();
        fs::write(dir.join("blacklist.txt"), "com.example.target\n").unwrap();
        assert!(store.reload_if_changed(&dir, false));
        for name in ["config.conf", "whitelist.txt", "blacklist.txt"] { fs::remove_file(dir.join(name)).unwrap(); }
        store.reload_if_changed(&dir, true);
        let snap = store.snapshot();
        assert_eq!(snap.config.mode, WorkMode::Blacklist);
        assert!(snap.whitelist.contains("com.example.keep"));
        assert!(snap.blacklist.contains("com.example.target"));
        assert!(!snap.paused, "temporarily missing files preserve prior state without pausing");
        fs::write(dir.join("whitelist.txt"), "").unwrap();
        store.reload_if_changed(&dir, true);
        assert!(store.snapshot().whitelist.is_empty(), "an explicit empty list still clears the policy");
        assert!(store.snapshot().blacklist.contains("com.example.target"));
        let _ = fs::remove_dir_all(&dir);
    }

    fn damage_policy_file(path: &Path, problem: &str) {
        match problem {
            "nul" => fs::write(path, b"com.example.target\0\n").unwrap(),
            "utf8" => fs::write(path, [0xff]).unwrap(),
            "directory" => {
                fs::remove_file(path).unwrap();
                fs::create_dir(path).unwrap();
            }
            "symlink" => {
                fs::remove_file(path).unwrap();
                std::os::unix::fs::symlink("missing-list-source", path).unwrap();
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn damaged_live_list_preserves_whole_pair_and_independent_user_pause() {
        for bad_name in ["whitelist.txt", "blacklist.txt"] {
            for problem in ["nul", "utf8", "directory", "symlink"] {
                for user_paused in [false, true] {
                    let dir = std::env::temp_dir().join(format!(
                        "sr_cfg_live_damage_{}_{}_{}_{}", crate::sys::current_pid(), bad_name, problem, user_paused
                    ));
                    let _ = fs::remove_dir_all(&dir);
                    fs::create_dir_all(&dir).unwrap();
                    fs::write(dir.join("config.conf"), "MODE=whitelist\n").unwrap();
                    fs::write(dir.join("whitelist.txt"), "com.example.oldwhite\n").unwrap();
                    fs::write(dir.join("blacklist.txt"), "com.example.oldblack\n").unwrap();
                    if user_paused { fs::write(dir.join("paused"), "1\n").unwrap(); }
                    let store = ConfigStore::load_from_dir(&dir);
                    // The healthy member changes at the same reload as a read
                    // failure in its partner. Neither new member may publish.
                    fs::write(dir.join("whitelist.txt"), "com.example.newwhite\n").unwrap();
                    fs::write(dir.join("blacklist.txt"), "com.example.newblack\n").unwrap();
                    let bad_path = dir.join(bad_name);
                    damage_policy_file(&bad_path, problem);
                    assert!(store.reload_if_changed(&dir, true));
                    let blocked = store.snapshot();
                    assert!(blocked.paused && blocked.policy_unavailable);
                    assert_eq!(blocked.whitelist, HashSet::from(["com.example.oldwhite".to_string()]));
                    assert_eq!(blocked.blacklist, HashSet::from(["com.example.oldblack".to_string()]));
                    assert_eq!(dir.join("paused").exists(), user_paused);
                    let mut toggled = false;
                    assert!(store.toggle_pause_with_disk(&dir, |_, _| { toggled = true; Ok(()) }).is_err());
                    assert!(!toggled, "an unavailable policy cannot be resumed by a pause toggle");

                    if problem == "directory" { fs::remove_dir(&bad_path).unwrap(); }
                    else { fs::remove_file(&bad_path).unwrap(); }
                    let repaired = if bad_name == "whitelist.txt" { "com.example.newwhite\n" }
                        else { "com.example.newblack\n" };
                    fs::write(&bad_path, repaired).unwrap();
                    assert!(store.reload_if_changed(&dir, false));
                    let recovered = store.snapshot();
                    assert!(!recovered.policy_unavailable);
                    assert_eq!(recovered.paused, user_paused);
                    assert_eq!(recovered.whitelist, HashSet::from(["com.example.newwhite".to_string()]));
                    assert_eq!(recovered.blacklist, HashSet::from(["com.example.newblack".to_string()]));
                    assert_eq!(dir.join("paused").exists(), user_paused);
                    let _ = fs::remove_dir_all(&dir);
                }
            }
        }
    }

    #[test]
    fn damaged_live_list_on_first_load_blocks_empty_default_policy() {
        for bad_name in ["whitelist.txt", "blacklist.txt"] {
            for problem in ["nul", "utf8", "directory", "symlink"] {
                let dir = std::env::temp_dir().join(format!(
                    "sr_cfg_live_initial_{}_{}_{}", crate::sys::current_pid(), bad_name, problem
                ));
                let _ = fs::remove_dir_all(&dir);
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join("config.conf"), "MODE=whitelist\n").unwrap();
                fs::write(dir.join("whitelist.txt"), "com.example.keep\n").unwrap();
                fs::write(dir.join("blacklist.txt"), "com.example.target\n").unwrap();
                damage_policy_file(&dir.join(bad_name), problem);
                let store = ConfigStore::load_from_dir(&dir);
                let blocked = store.snapshot();
                assert!(blocked.paused && blocked.policy_unavailable, "{bad_name}/{problem}");
                assert!(blocked.whitelist.is_empty() && blocked.blacklist.is_empty());
                assert!(!dir.join("paused").exists());
                let _ = fs::remove_dir_all(&dir);
            }
        }
    }

    #[test]
    fn existing_target_symlink_is_detected_without_forced_reload() {
        let dir = std::env::temp_dir().join(format!("sr_cfg_live_symlink_stamp_{}", crate::sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.conf"), "MODE=whitelist\n").unwrap();
        fs::write(dir.join("whitelist.txt"), "com.example.keep\n").unwrap();
        fs::write(dir.join("blacklist.txt"), "com.example.target\n").unwrap();
        let store = ConfigStore::load_from_dir(&dir);
        assert!(!store.reload_if_changed(&dir, false));

        // The target is the original inode with exactly its original contents
        // and mtime. A followed-metadata stamp would miss this type change.
        fs::rename(dir.join("whitelist.txt"), dir.join("original-white.txt")).unwrap();
        std::os::unix::fs::symlink("original-white.txt", dir.join("whitelist.txt")).unwrap();
        assert!(store.reload_if_changed(&dir, false));
        let blocked = store.snapshot();
        assert!(blocked.paused && blocked.policy_unavailable);
        assert_eq!(blocked.whitelist, HashSet::from(["com.example.keep".to_string()]));
        assert_eq!(blocked.blacklist, HashSet::from(["com.example.target".to_string()]));
        assert!(!dir.join("paused").exists());

        fs::remove_file(dir.join("whitelist.txt")).unwrap();
        fs::rename(dir.join("original-white.txt"), dir.join("whitelist.txt")).unwrap();
        assert!(store.reload_if_changed(&dir, false));
        let recovered = store.snapshot();
        assert!(!recovered.paused && !recovered.policy_unavailable);
        assert_eq!(recovered.whitelist, blocked.whitelist);
        assert_eq!(recovered.blacklist, blocked.blacklist);
        assert!(!dir.join("paused").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_config_preserves_whole_policy_and_recovers_independent_user_pause() {
        for first_load in [false, true] {
            for problem in ["nul", "utf8", "directory", "symlink"] {
                for user_paused in [false, true] {
                    let dir = std::env::temp_dir().join(format!(
                        "sr_cfg_config_damage_{}_{}_{}_{}", crate::sys::current_pid(), first_load, problem, user_paused
                    ));
                    let _ = fs::remove_dir_all(&dir);
                    fs::create_dir_all(&dir).unwrap();
                    fs::write(dir.join("config.conf"), "MODE=blacklist\nDELAY_MS=900\n").unwrap();
                    fs::write(dir.join("whitelist.txt"), "com.example.oldwhite\n").unwrap();
                    fs::write(dir.join("blacklist.txt"), "com.example.oldblack\n").unwrap();
                    if user_paused { fs::write(dir.join("paused"), "1\n").unwrap(); }
                    let prior = if first_load { None } else { Some(ConfigStore::load_from_dir(&dir)) };
                    fs::write(dir.join("whitelist.txt"), "com.example.newwhite\n").unwrap();
                    fs::write(dir.join("blacklist.txt"), "com.example.newblack\n").unwrap();
                    let config_path = dir.join("config.conf");
                    damage_policy_file(&config_path, problem);
                    if problem == "nul" { fs::write(&config_path, b"MODE=blacklist\0\n").unwrap(); }
                    let store = if let Some(store) = prior {
                        assert!(store.reload_if_changed(&dir, false));
                        store
                    } else {
                        ConfigStore::load_from_dir(&dir)
                    };
                    let blocked = store.snapshot();
                    assert!(blocked.paused && blocked.policy_unavailable);
                    if first_load {
                        assert_eq!(blocked.config, Config::default());
                        assert!(blocked.whitelist.is_empty() && blocked.blacklist.is_empty());
                    } else {
                        assert_eq!(blocked.config.mode, WorkMode::Blacklist);
                        assert_eq!(blocked.config.delay_ms, 900);
                        assert_eq!(blocked.whitelist, HashSet::from(["com.example.oldwhite".to_string()]));
                        assert_eq!(blocked.blacklist, HashSet::from(["com.example.oldblack".to_string()]));
                    }
                    assert_eq!(dir.join("paused").exists(), user_paused);
                    let mut toggled = false;
                    assert!(store.toggle_pause_with_disk(&dir, |_, _| { toggled = true; Ok(()) }).is_err());
                    assert!(!toggled);

                    if problem == "directory" { fs::remove_dir(&config_path).unwrap(); }
                    else { fs::remove_file(&config_path).unwrap(); }
                    fs::write(&config_path, "# repaired\nMODE='blacklist'\nDELAY_MS=1200\nSKIP_ACTIVE_AUDIO=no\n").unwrap();
                    assert!(store.reload_if_changed(&dir, false));
                    let recovered = store.snapshot();
                    assert!(!recovered.policy_unavailable);
                    assert_eq!(recovered.paused, user_paused);
                    assert_eq!(recovered.config.mode, WorkMode::Blacklist);
                    assert_eq!(recovered.config.delay_ms, 1200);
                    assert!(!recovered.config.skip_active_audio);
                    assert_eq!(recovered.whitelist, HashSet::from(["com.example.newwhite".to_string()]));
                    assert_eq!(recovered.blacklist, HashSet::from(["com.example.newblack".to_string()]));
                    assert_eq!(dir.join("paused").exists(), user_paused);
                    let _ = fs::remove_dir_all(&dir);
                }
            }
        }
    }

    #[test]
    fn pending_list_transaction_uses_old_pair_on_first_load() {
        let dir = std::env::temp_dir().join(format!("sr_cfg_journal_{}", crate::sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        let pending = dir.join(".lists.pending");
        fs::create_dir_all(&pending).unwrap();
        fs::write(dir.join("config.conf"), "MODE=whitelist\n").unwrap();
        fs::write(pending.join("whitelist.txt"), "# committed old white\ncom.example.oldwhite\n").unwrap();
        fs::write(pending.join("blacklist.txt"), "com.example.oldblack\n").unwrap();
        fs::write(dir.join("whitelist.txt"), "com.example.newwhite\n").unwrap();
        fs::write(dir.join("blacklist.txt"), "com.example.newblack\n").unwrap();
        let store = ConfigStore::load_from_dir(&dir);
        let old = store.snapshot();
        assert!(old.whitelist.contains("com.example.oldwhite"));
        assert!(old.blacklist.contains("com.example.oldblack"));
        assert!(!old.paused);
        fs::rename(&pending, dir.join(".lists.committed")).unwrap();
        assert!(store.reload_if_changed(&dir, false));
        let new = store.snapshot();
        assert!(new.whitelist.contains("com.example.newwhite"));
        assert!(new.blacklist.contains("com.example.newblack"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_reader_waits_for_pair_commit_without_lifecycle_lock_cycle() {
        use std::sync::{mpsc, Arc};
        use std::time::Duration;
        let dir = std::env::temp_dir().join(format!("sr_cfg_pair_lock_{}", crate::sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.conf"), "MODE=whitelist\n").unwrap();
        fs::write(dir.join("whitelist.txt"), "com.example.oldwhite\n").unwrap();
        fs::write(dir.join("blacklist.txt"), "com.example.oldblack\n").unwrap();
        let store = Arc::new(ConfigStore::load_from_dir(&dir));

        // Lifecycle stop/restart may retain .ctl.lock while joining readers.
        // A reader must complete without needing that lock.
        let ctl = crate::sys::acquire_advisory_flock_blocking(&dir.join(".ctl.lock.flock")).unwrap();
        let (tx, rx) = mpsc::channel();
        let s = Arc::clone(&store);
        let d = dir.clone();
        let reader = std::thread::spawn(move || {
            s.reload_if_changed(&d, true);
            tx.send(s.snapshot()).unwrap();
        });
        let ready = rx.recv_timeout(Duration::from_secs(2));
        drop(ctl);
        reader.join().unwrap();
        assert!(ready.is_ok(), "reader must not wait on lifecycle .ctl.lock");

        let writer = crate::sys::acquire_advisory_flock_blocking(&dir.join(".lists.lock")).unwrap();
        let pending = dir.join(".lists.pending");
        fs::create_dir(&pending).unwrap();
        fs::copy(dir.join("whitelist.txt"), pending.join("whitelist.txt")).unwrap();
        fs::copy(dir.join("blacklist.txt"), pending.join("blacklist.txt")).unwrap();
        fs::write(dir.join("whitelist.txt"), "com.example.newwhite\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let (started_tx, started_rx) = mpsc::channel();
        let s = Arc::clone(&store);
        let d = dir.clone();
        let reader = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            s.reload_if_changed(&d, true);
            tx.send(s.snapshot()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(60)).is_err(),
            "half-written list pair must not be visible");
        fs::write(dir.join("blacklist.txt"), "com.example.newblack\n").unwrap();
        fs::rename(&pending, dir.join(".lists.committed")).unwrap();
        drop(writer);
        let snap = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        reader.join().unwrap();
        assert_eq!(snap.whitelist, HashSet::from(["com.example.newwhite".to_string()]));
        assert_eq!(snap.blacklist, HashSet::from(["com.example.newblack".to_string()]));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_transaction_or_lock_fails_closed_without_changing_pause_file() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("sr_cfg_bad_journal_{}", crate::sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.conf"), "MODE=whitelist\n").unwrap();
        fs::write(dir.join("whitelist.txt"), "com.example.keep\n").unwrap();
        fs::write(dir.join("blacklist.txt"), "com.example.target\n").unwrap();
        let pending = dir.join(".lists.pending");
        for problem in ["missing", "nul", "utf8", "symlink", "lock"] {
            fs::create_dir(&pending).unwrap();
            fs::write(pending.join("whitelist.txt"), "com.example.keep\n").unwrap();
            if problem != "missing" {
                fs::write(pending.join("blacklist.txt"), "com.example.target\n").unwrap();
            }
            match problem {
                "nul" => fs::write(pending.join("blacklist.txt"), b"com.example.target\0\n").unwrap(),
                "utf8" => fs::write(pending.join("blacklist.txt"), [0xff]).unwrap(),
                "symlink" => {
                    fs::remove_file(pending.join("whitelist.txt")).unwrap();
                    symlink(dir.join("whitelist.txt"), pending.join("whitelist.txt")).unwrap();
                }
                "lock" => {
                    let _ = fs::remove_file(dir.join(".lists.lock"));
                    symlink(dir.join("whitelist.txt"), dir.join(".lists.lock")).unwrap();
                }
                _ => {}
            }
            let store = ConfigStore::load_from_dir(&dir);
            assert!(store.snapshot().paused, "{problem} must fail closed on first load");
            assert!(!dir.join("paused").exists());
            let mut toggled = false;
            assert!(store.toggle_pause_with_disk(&dir, |_, _| { toggled = true; Ok(()) }).is_err());
            assert!(!toggled, "SIGUSR1 must not bypass unavailable list protection");
            fs::remove_dir_all(&pending).unwrap();
            if problem == "lock" { fs::remove_file(dir.join(".lists.lock")).unwrap(); }
            assert!(store.reload_if_changed(&dir, false));
            let snap = store.snapshot();
            assert!(!snap.paused);
            assert!(snap.whitelist.contains("com.example.keep"));
            assert!(!dir.join("paused").exists());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn transient_empty_config_and_failed_pause_sync_preserve_state() {
        let dir = std::env::temp_dir().join(format!("sr_cfg_preserve_{}", crate::sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.conf"), "").unwrap();
        let store = ConfigStore::load_from_dir(&dir);
        assert_eq!(store.snapshot().config, Config::default());
        assert!(!store.snapshot().paused, "first-load empty config keeps default compatibility");
        fs::write(dir.join("config.conf"), "MODE=blacklist\nDELAY_MS=900\n").unwrap();
        fs::write(dir.join("blacklist.txt"), "com.example.target\n").unwrap();
        assert!(store.reload_if_changed(&dir, false));
        assert_eq!(store.snapshot().config.mode, WorkMode::Blacklist);

        // Simulate transient 0-byte truncation during external edit -> must NOT revert to whitelist.
        fs::write(dir.join("config.conf"), "").unwrap();
        store.reload_if_changed(&dir, true);
        assert_eq!(store.snapshot().config.mode, WorkMode::Blacklist);

        // Simulate failed sync_paused_file -> in-memory paused state must remain unchanged.
        let err = store.toggle_pause_with_disk(&dir, |_, _| {
            Err(io::Error::new(io::ErrorKind::Other, "disk error"))
        });
        assert!(err.is_err());
        assert!(!store.snapshot().paused);

        // Successful toggle persists & updates in-memory state.
        let ok = store
            .toggle_pause_with_disk(&dir, |d, p| {
                if p {
                    fs::write(d.join("paused"), "1\n")
                } else {
                    fs::remove_file(d.join("paused"))
                }
            })
            .unwrap();
        assert!(ok);
        assert!(store.snapshot().paused);

        // Permission check cleanup on unreadable file (non-root only)
        let _ = fs::set_permissions(dir.join("blacklist.txt"), fs::Permissions::from_mode(0o600));
        let _ = fs::remove_dir_all(&dir);
    }
}
