//! Zero-polling Condvar-based debounced multi-user force-stop scheduler and executor.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::config::{is_valid_package_name, ConfigStore};
use crate::events::{is_package_playing_audio_for_user, parse_foreground_targets};
use crate::guard::{evaluate_stop_decision, GuardState, StopDecision};
use crate::logger::{append_history, Logger};
use crate::sys::{self, run_command_timeout};

const BATCH_DUMPSYS_TTL: Duration = Duration::from_millis(300);
const UID_MAP_TTL: Duration = Duration::from_secs(60);
const MAX_CANCEL_GEN_CACHE: usize = 512;

#[derive(Debug, Clone)]
pub struct PendingStop {
    pub package: String,
    pub task_id: i32,
    pub user_id: i32,
    pub reason: String,
    pub deadline: Instant,
    pub generation: u64,
}

struct SchedulerInner {
    pending: HashMap<(i32, String), PendingStop>,
    cancel_gen: HashMap<(i32, String), u64>,
    in_flight: Option<(i32, String)>,
}

pub struct StopCounters {
    pub stop_count: AtomicU64,
    pub skipped_count: AtomicU64,
    pub last_event_at: AtomicU64,
    pub last_stopped_pkg: Mutex<String>,
    pub last_error: Mutex<String>,
    pub active_fg: Mutex<(i32, String)>,
    pub state_dirty: AtomicBool,
}

impl StopCounters {
    pub fn new() -> Self {
        Self {
            stop_count: AtomicU64::new(0),
            skipped_count: AtomicU64::new(0),
            last_event_at: AtomicU64::new(0),
            last_stopped_pkg: Mutex::new(String::new()),
            last_error: Mutex::new(String::new()),
            active_fg: Mutex::new((-1, String::new())),
            state_dirty: AtomicBool::new(true),
        }
    }

    pub fn set_active_fg_user(&self, user_id: i32, pkg: &str) -> bool {
        let mut fg = self.active_fg.lock().unwrap_or_else(|e| e.into_inner());
        let norm_user = if user_id >= 0 { user_id } else { -1 };
        if fg.0 != norm_user || fg.1 != pkg {
            *fg = (norm_user, pkg.to_string());
            self.state_dirty.store(true, Ordering::Release);
            return true;
        }
        false
    }

    #[allow(dead_code)]
    pub fn set_active_fg(&self, pkg: &str) {
        let _ = self.set_active_fg_user(-1, pkg);
    }

    pub fn active_fg_snapshot(&self) -> String {
        self.active_fg
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .1
            .clone()
    }

    pub fn active_fg_target_snapshot(&self) -> (i32, String) {
        self.active_fg
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn take_state_dirty(&self) -> bool {
        self.state_dirty.swap(false, Ordering::AcqRel)
    }
}

pub trait ExecutorBackend: Send + Sync {
    fn query_foreground_packages(&self) -> HashSet<String>;
    fn query_foreground_targets(&self) -> HashSet<(Option<i32>, String)> {
        self.query_foreground_packages()
            .into_iter()
            .map(|p| (None, p))
            .collect()
    }
    fn is_playing_audio(&self, pkg: &str) -> bool;
    fn is_playing_audio_for_user(&self, pkg: &str, _user_id: i32) -> bool {
        self.is_playing_audio(pkg)
    }
    fn force_stop(&self, pkg: &str, user_id: i32) -> Result<(), String>;
}

#[derive(Default)]
struct DumpsysBatchCache {
    fg_at: Option<Instant>,
    fg_targets: HashSet<(Option<i32>, String)>,
    audio_at: Option<Instant>,
    audio_raw: String,
    media_raw: String,
    uid_map_at: Option<Instant>,
    uid_to_pkg: HashMap<u32, String>,
}

pub struct AndroidExecutor {
    cache: Mutex<DumpsysBatchCache>,
}

impl AndroidExecutor {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(DumpsysBatchCache::default()),
        }
    }

    fn get_audio_and_media(&self) -> (String, String) {
        {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = guard.audio_at {
                if at.elapsed() < BATCH_DUMPSYS_TTL {
                    return (guard.audio_raw.clone(), guard.media_raw.clone());
                }
            }
        }
        let audio = run_command_timeout(
            "/system/bin/dumpsys",
            &["audio"],
            Duration::from_secs(2),
            256 * 1024,
        )
        .map(|o| o.stdout)
        .unwrap_or_default();

        let media = run_command_timeout(
            "/system/bin/dumpsys",
            &["media_session"],
            Duration::from_secs(2),
            256 * 1024,
        )
        .map(|o| o.stdout)
        .unwrap_or_default();

        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.audio_at = Some(Instant::now());
        guard.audio_raw = audio.clone();
        guard.media_raw = media.clone();
        (audio, media)
    }

    fn resolve_uid_pid(&self, uid: u32, pid: u32) -> Option<String> {
        if pid > 0 {
            if let Ok(bytes) = fs::read(format!("/proc/{pid}/cmdline")) {
                let first = bytes.split(|&b| b == 0).next().unwrap_or(&[]);
                if let Ok(s) = std::str::from_utf8(first) {
                    let pkg = s.split(':').next().unwrap_or("").trim();
                    if is_valid_package_name(pkg) {
                        return Some(pkg.to_string());
                    }
                }
            }
        }
        let app_id = uid % 100_000;
        let stale = {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .uid_map_at
                .map(|t| t.elapsed() >= UID_MAP_TTL)
                .unwrap_or(true)
        };
        if stale {
            let map = load_uid_to_pkg_map();
            let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if !map.is_empty() {
                guard.uid_to_pkg = map;
            }
            guard.uid_map_at = Some(Instant::now());
        }
        let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .uid_to_pkg
            .get(&app_id)
            .or_else(|| guard.uid_to_pkg.get(&uid))
            .cloned()
    }
}

fn load_uid_to_pkg_map() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    if let Ok(content) = fs::read_to_string("/data/system/packages.list") {
        for line in content.lines() {
            let mut parts = line.split_whitespace();
            let Some(pkg) = parts.next() else { continue };
            let Some(uid_str) = parts.next() else { continue };
            if is_valid_package_name(pkg) {
                if let Ok(uid) = uid_str.parse::<u32>() {
                    map.entry(uid % 100_000)
                        .or_insert_with(|| pkg.to_string());
                }
            }
        }
        if !map.is_empty() {
            return map;
        }
    }
    if let Ok(out) = run_command_timeout(
        "/system/bin/pm",
        &["list", "packages", "-U"],
        Duration::from_secs(3),
        512 * 1024,
    ) {
        for line in out.stdout.lines() {
            // format: package:com.example.app uid:10234
            let trimmed = line.trim();
            let rest = trimmed.strip_prefix("package:").unwrap_or(trimmed);
            let mut parts = rest.split_whitespace();
            let Some(pkg) = parts.next() else { continue };
            for tok in parts {
                if let Some(u) = tok.strip_prefix("uid:") {
                    if let Ok(uid) = u.parse::<u32>() {
                        if is_valid_package_name(pkg) {
                            map.entry(uid % 100_000)
                                .or_insert_with(|| pkg.to_string());
                        }
                    }
                }
            }
        }
    }
    map
}

impl ExecutorBackend for AndroidExecutor {
    fn query_foreground_packages(&self) -> HashSet<String> {
        self.query_foreground_targets()
            .into_iter()
            .map(|(_, p)| p)
            .collect()
    }

    fn query_foreground_targets(&self) -> HashSet<(Option<i32>, String)> {
        {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = guard.fg_at {
                if at.elapsed() < BATCH_DUMPSYS_TTL {
                    return guard.fg_targets.clone();
                }
            }
        }
        let targets = match run_command_timeout(
            "/system/bin/dumpsys",
            &["activity", "activities"],
            Duration::from_secs(3),
            512 * 1024,
        ) {
            Ok(out) => parse_foreground_targets(&out.stdout),
            Err(_) => HashSet::new(),
        };
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.fg_at = Some(Instant::now());
        guard.fg_targets = targets.clone();
        targets
    }

    fn is_playing_audio(&self, pkg: &str) -> bool {
        self.is_playing_audio_for_user(pkg, -1)
    }

    fn is_playing_audio_for_user(&self, pkg: &str, user_id: i32) -> bool {
        let (audio, media) = self.get_audio_and_media();
        is_package_playing_audio_for_user(pkg, user_id, &audio, &media, &|uid, pid| {
            self.resolve_uid_pid(uid, pid)
        })
    }

    fn force_stop(&self, pkg: &str, user_id: i32) -> Result<(), String> {
        let user_str = user_id.to_string();
        let args: Vec<&str> = if user_id > 0 {
            vec!["force-stop", "--user", &user_str, pkg]
        } else {
            vec!["force-stop", pkg]
        };
        let out = run_command_timeout("/system/bin/am", &args, Duration::from_secs(5), 16 * 1024)?;
        if out.exit_code == 0 {
            return Ok(());
        }
        // Fallback if OEM/older ROM rejects `--user` on `am force-stop`
        if user_id > 0 {
            let fallback = run_command_timeout(
                "/system/bin/am",
                &["force-stop", pkg],
                Duration::from_secs(5),
                16 * 1024,
            )?;
            if fallback.exit_code == 0 {
                return Ok(());
            }
            return Err(format!(
                "am force-stop exit={} {}",
                fallback.exit_code,
                fallback.stderr.trim()
            ));
        }
        Err(format!(
            "am force-stop exit={} {}",
            out.exit_code,
            out.stderr.trim()
        ))
    }
}

pub struct Scheduler {
    inner: Mutex<SchedulerInner>,
    cv: Condvar,
}

impl Scheduler {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SchedulerInner {
                pending: HashMap::new(),
                cancel_gen: HashMap::new(),
                in_flight: None,
            }),
            cv: Condvar::new(),
        }
    }

    fn prune_cancel_gen_if_needed(inner: &mut SchedulerInner) {
        if inner.cancel_gen.len() <= MAX_CANCEL_GEN_CACHE {
            return;
        }
        let pending = &inner.pending;
        let in_flight = &inner.in_flight;
        inner
            .cancel_gen
            .retain(|k, _| pending.contains_key(k) || in_flight.as_ref() == Some(k));
    }

    pub fn schedule(
        &self,
        package: String,
        task_id: i32,
        user_id: i32,
        reason: String,
        delay: Duration,
    ) {
        let norm_user = user_id.max(0);
        let key = (norm_user, package.clone());
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_cancel_gen_if_needed(&mut inner);
        let next_gen = inner
            .cancel_gen
            .get(&key)
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        inner.cancel_gen.insert(key.clone(), next_gen);
        inner.pending.insert(
            key,
            PendingStop {
                package,
                task_id,
                user_id: norm_user,
                reason,
                deadline: Instant::now() + delay,
                generation: next_gen,
            },
        );
        self.cv.notify_all();
    }

    pub fn cancel_package_user(&self, user_id: i32, package: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut woke = false;
        if user_id >= 0 {
            let key = (user_id, package.to_string());
            let next_gen = inner
                .cancel_gen
                .get(&key)
                .copied()
                .unwrap_or(0)
                .saturating_add(1);
            inner.cancel_gen.insert(key.clone(), next_gen);
            if inner.pending.remove(&key).is_some() {
                woke = true;
            }
        } else {
            let matching_keys: Vec<(i32, String)> = inner
                .pending
                .keys()
                .chain(inner.in_flight.iter())
                .filter(|(_, p)| p == package)
                .cloned()
                .collect();
            for key in matching_keys {
                let next_gen = inner
                    .cancel_gen
                    .get(&key)
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(1);
                inner.cancel_gen.insert(key.clone(), next_gen);
                if inner.pending.remove(&key).is_some() {
                    woke = true;
                }
            }
        }
        Self::prune_cancel_gen_if_needed(&mut inner);
        if woke {
            self.cv.notify_all();
        }
    }

    #[allow(dead_code)]
    pub fn cancel_package(&self, package: &str) {
        self.cancel_package_user(-1, package);
    }

    pub fn wake_all(&self) {
        self.cv.notify_all();
    }

    pub fn run_worker(
        &self,
        config_dir: &Path,
        config_store: &ConfigStore,
        guard_state: &GuardState,
        counters: &StopCounters,
        logger: &Logger,
        backend: &dyn ExecutorBackend,
        on_state_changed: &dyn Fn(),
    ) {
        loop {
            let item = {
                let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if sys::is_shutdown_requested() {
                        return;
                    }
                    let next_key = inner
                        .pending
                        .iter()
                        .min_by_key(|(_, entry)| entry.deadline)
                        .map(|(k, _)| k.clone());

                    let Some(key) = next_key else {
                        inner = self.cv.wait(inner).unwrap_or_else(|e| e.into_inner());
                        continue;
                    };

                    let now = Instant::now();
                    let deadline = inner.pending[&key].deadline;
                    if deadline <= now {
                        let popped = inner.pending.remove(&key).unwrap();
                        inner.in_flight = Some(key);
                        break popped;
                    }
                    let wait_dur = deadline.saturating_duration_since(now);
                    let (new_guard, _) = self
                        .cv
                        .wait_timeout(inner, wait_dur)
                        .unwrap_or_else(|e| e.into_inner());
                    inner = new_guard;
                }
            };

            self.process_due_item(
                item,
                config_dir,
                config_store,
                guard_state,
                counters,
                logger,
                backend,
                on_state_changed,
            );
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.in_flight = None;
            Self::prune_cancel_gen_if_needed(&mut inner);
        }
    }

    fn is_cancelled(&self, item: &PendingStop) -> bool {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .cancel_gen
            .get(&(item.user_id, item.package.clone()))
            .copied()
            .unwrap_or(0)
            != item.generation
    }

    #[allow(clippy::too_many_arguments)]
    pub fn process_due_item(
        &self,
        item: PendingStop,
        config_dir: &Path,
        config_store: &ConfigStore,
        guard_state: &GuardState,
        counters: &StopCounters,
        logger: &Logger,
        backend: &dyn ExecutorBackend,
        on_state_changed: &dyn Fn(),
    ) {
        let reloaded = config_store.reload_with_logger(config_dir, false, Some(logger));
        if self.is_cancelled(&item) {
            if reloaded {
                on_state_changed();
            }
            logger.debug(&format!(
                "Cancelled pending stop for {} (task #{}, user {})",
                item.package, item.task_id, item.user_id
            ));
            return;
        }

        let cfg_snap = config_store.snapshot();
        logger.set_level(cfg_snap.config.log_level);

        let now_epoch = sys::unix_epoch_secs();
        counters.last_event_at.store(now_epoch, Ordering::Release);

        if cfg_snap.paused {
            counters.skipped_count.fetch_add(1, Ordering::AcqRel);
            logger.debug(&format!("Skipped {} because daemon is paused", item.package));
            append_history(config_dir, now_epoch, &item.package, &item.reason, "skipped", "paused");
            on_state_changed();
            return;
        }

        // Fast in-memory multi-user foreground check
        let (fg_user, fg_pkg) = counters.active_fg_target_snapshot();
        if fg_pkg == item.package && (fg_user < 0 || fg_user == item.user_id) {
            counters.skipped_count.fetch_add(1, Ordering::AcqRel);
            logger.info(&format!(
                "Skipped {} (task #{}, user {}): resumed in foreground (tracked)",
                item.package, item.task_id, item.user_id
            ));
            append_history(
                config_dir,
                now_epoch,
                &item.package,
                &item.reason,
                "skipped",
                "foreground",
            );
            on_state_changed();
            return;
        }

        // Refresh dynamic protection cache lazily if older than 15 seconds
        guard_state.refresh_dynamic_if_stale(Duration::from_secs(15));
        let dyn_prot = guard_state.snapshot_dynamic();
        let is_third_party = guard_state.is_third_party_for_user(&item.package, item.user_id);

        match evaluate_stop_decision(
            &item.package,
            &cfg_snap.config,
            &cfg_snap.whitelist,
            &cfg_snap.blacklist,
            &dyn_prot,
            is_third_party,
        ) {
            StopDecision::Skip(reason) => {
                counters.skipped_count.fetch_add(1, Ordering::AcqRel);
                logger.debug(&format!(
                    "Skipped {} (task #{}, user {}): {}",
                    item.package,
                    item.task_id,
                    item.user_id,
                    reason.as_str()
                ));
                append_history(
                    config_dir,
                    now_epoch,
                    &item.package,
                    &item.reason,
                    "skipped",
                    reason.as_str(),
                );
                on_state_changed();
                return;
            }
            StopDecision::Allow => {}
        }

        // Secondary foreground confirmation via lightweight `dumpsys activity activities`
        let fg_targets = backend.query_foreground_targets();
        if fg_targets.iter().any(|(u, p)| {
            p == &item.package && (u.is_none() || *u == Some(item.user_id))
        }) {
            counters.skipped_count.fetch_add(1, Ordering::AcqRel);
            logger.info(&format!(
                "Skipped {} (task #{}, user {}): active in foreground (dumpsys)",
                item.package, item.task_id, item.user_id
            ));
            append_history(
                config_dir,
                now_epoch,
                &item.package,
                &item.reason,
                "skipped",
                "foreground-dumpsys",
            );
            on_state_changed();
            return;
        }

        // Re-check cancellation after dumpsys I/O
        if self.is_cancelled(&item) {
            if reloaded {
                on_state_changed();
            }
            return;
        }

        if cfg_snap.config.skip_active_audio
            && backend.is_playing_audio_for_user(&item.package, item.user_id)
        {
            counters.skipped_count.fetch_add(1, Ordering::AcqRel);
            logger.info(&format!(
                "Skipped {} (task #{}, user {}): active audio playback",
                item.package, item.task_id, item.user_id
            ));
            append_history(
                config_dir,
                now_epoch,
                &item.package,
                &item.reason,
                "skipped",
                "active-audio",
            );
            on_state_changed();
            return;
        }

        match backend.force_stop(&item.package, item.user_id) {
            Ok(()) => {
                counters.stop_count.fetch_add(1, Ordering::AcqRel);
                *counters
                    .last_stopped_pkg
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = item.package.clone();
                *counters
                    .last_error
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = String::new();
                logger.info(&format!(
                    "Force-stopped {} (task #{}, user {}, reason={})",
                    item.package, item.task_id, item.user_id, item.reason
                ));
                append_history(
                    config_dir,
                    now_epoch,
                    &item.package,
                    &item.reason,
                    "stopped",
                    "ok",
                );
            }
            Err(err) => {
                *counters
                    .last_error
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = err.clone();
                logger.warn(&format!(
                    "Failed to force-stop {} (task #{}, user {}): {}",
                    item.package, item.task_id, item.user_id, err
                ));
                append_history(
                    config_dir,
                    now_epoch,
                    &item.package,
                    &item.reason,
                    "error",
                    &err,
                );
            }
        }
        on_state_changed();
    }
}

pub fn make_scheduler_arc() -> Arc<Scheduler> {
    Arc::new(Scheduler::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct MockBackend {
        fg: HashSet<(Option<i32>, String)>,
        audio: HashSet<String>,
        stopped: Mutex<Vec<(String, i32)>>,
    }

    impl ExecutorBackend for MockBackend {
        fn query_foreground_packages(&self) -> HashSet<String> {
            self.fg.iter().map(|(_, p)| p.clone()).collect()
        }
        fn query_foreground_targets(&self) -> HashSet<(Option<i32>, String)> {
            self.fg.clone()
        }
        fn is_playing_audio(&self, pkg: &str) -> bool {
            self.audio.contains(pkg)
        }
        fn force_stop(&self, pkg: &str, user_id: i32) -> Result<(), String> {
            self.stopped
                .lock()
                .unwrap()
                .push((pkg.to_string(), user_id));
            Ok(())
        }
    }

    #[test]
    fn cancel_package_prevents_scheduled_force_stop_per_user() {
        let sched = Scheduler::new();
        sched.schedule(
            "com.example.app".into(),
            10,
            0,
            "removeTask".into(),
            Duration::from_millis(20),
        );
        sched.schedule(
            "com.example.app".into(),
            20,
            10,
            "removeTask".into(),
            Duration::from_millis(20),
        );
        let item_u0 = sched
            .inner
            .lock()
            .unwrap()
            .pending
            .get(&(0, "com.example.app".to_string()))
            .unwrap()
            .clone();
        let item_u10 = sched
            .inner
            .lock()
            .unwrap()
            .pending
            .get(&(10, "com.example.app".to_string()))
            .unwrap()
            .clone();

        // Resuming user 0 cancels user 0 ONLY, preserving work-profile user 10.
        sched.cancel_package_user(0, "com.example.app");
        assert!(sched.is_cancelled(&item_u0));
        assert!(!sched.is_cancelled(&item_u10));
    }

    #[test]
    fn process_due_item_skips_audio_and_foreground_and_stops_eligible() {
        let dir = std::env::temp_dir().join(format!("sr_sched_test_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("config.conf"),
            "MODE=blacklist\nALLOW_SYSTEM_APPS=true\nSKIP_ACTIVE_AUDIO=true\n",
        )
        .unwrap();
        fs::write(
            dir.join("blacklist.txt"),
            "com.example.kill\ncom.example.fg\ncom.example.audio\n",
        )
        .unwrap();

        let cfg = ConfigStore::load_from_dir(&dir);
        let guard = GuardState::new_preloaded_for_test(&[
            "com.example.kill",
            "com.example.fg",
            "com.example.audio",
        ]);
        let counters = StopCounters::new();
        let logger = Logger::new(&dir, crate::config::LogLevel::Debug);

        let mut fg = HashSet::new();
        fg.insert((Some(0), "com.example.fg".to_string()));
        let mut audio = HashSet::new();
        audio.insert("com.example.audio".to_string());

        let backend = MockBackend {
            fg,
            audio,
            stopped: Mutex::new(Vec::new()),
        };
        let sched = Scheduler::new();

        for (tid, user, pkg) in [
            (1, 0, "com.example.fg"),
            (2, 0, "com.example.audio"),
            (3, 0, "com.example.kill"),
            (4, 10, "com.example.fg"), // User 10 not foreground even though user 0 is!
        ] {
            sched.schedule(pkg.into(), tid, user, "removeTask".into(), Duration::ZERO);
            let item = sched
                .inner
                .lock()
                .unwrap()
                .pending
                .remove(&(user, pkg.to_string()))
                .unwrap();
            sched.process_due_item(item, &dir, &cfg, &guard, &counters, &logger, &backend, &|| {});
        }

        let stopped = backend.stopped.lock().unwrap();
        assert_eq!(
            stopped.as_slice(),
            &[
                ("com.example.kill".to_string(), 0),
                ("com.example.fg".to_string(), 10)
            ]
        );
        assert_eq!(counters.stop_count.load(Ordering::Relaxed), 2);
        assert_eq!(counters.skipped_count.load(Ordering::Relaxed), 2);

        // Verify cancel_gen is bounded when hundreds of packages cycle through.
        for i in 0..700 {
            sched.cancel_package_user(0, &format!("com.churn.app{i}"));
        }
        assert!(sched.inner.lock().unwrap().cancel_gen.len() <= MAX_CANCEL_GEN_CACHE);

        // Verify config reload triggers on_state_changed even when due item was cancelled.
        fs::write(dir.join("config.conf"), "MODE=whitelist\nDELAY_MS=500\n").unwrap();
        sched.schedule("com.cancelled.pkg".into(), 99, 0, "removeTask".into(), Duration::ZERO);
        let cancelled_item = sched
            .inner
            .lock()
            .unwrap()
            .pending
            .remove(&(0, "com.cancelled.pkg".to_string()))
            .unwrap();
        sched.cancel_package_user(0, "com.cancelled.pkg");
        let state_flushed = std::sync::atomic::AtomicBool::new(false);
        sched.process_due_item(
            cancelled_item,
            &dir,
            &cfg,
            &guard,
            &counters,
            &logger,
            &backend,
            &|| {
                state_flushed.store(true, Ordering::SeqCst);
            },
        );
        assert!(state_flushed.load(Ordering::SeqCst));
        let _ = fs::remove_dir_all(&dir);
    }
}
