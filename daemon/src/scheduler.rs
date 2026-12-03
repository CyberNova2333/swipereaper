//! Zero-polling Condvar-based debounced multi-user force-stop scheduler and executor.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::config::{is_valid_package_name, ConfigStore};
use crate::events::{is_package_playing_audio_for_user, parse_foreground_targets};
use crate::guard::{confirm_dynamic_protection_for_user, evaluate_stop_decision, DynamicProtection, GuardState, StopDecision};
use crate::logger::{append_history, Logger};
use crate::sys::{self, run_command_complete, CmdOutput};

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
    fn confirm_dynamic_protection(&self, cached: &DynamicProtection, user_id: i32) -> Result<DynamicProtection, String>;
    fn query_foreground_packages(&self) -> Result<HashSet<String>, String>;
    fn query_foreground_targets(&self) -> Result<HashSet<(Option<i32>, String)>, String> {
        Ok(self.query_foreground_packages()?
            .into_iter()
            .map(|p| (None, p))
            .collect())
    }
    fn is_playing_audio(&self, pkg: &str) -> Result<bool, String>;
    fn is_playing_audio_for_user(&self, pkg: &str, _user_id: i32) -> Result<bool, String> {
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
    uid_map_stamp: Option<(u64, u64, i64, i64)>,
    uid_to_packages: HashMap<u32, HashSet<String>>,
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

    fn get_audio_and_media(&self) -> Result<(String, String), String> {
        {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = guard.audio_at {
                if at.elapsed() < BATCH_DUMPSYS_TTL {
                    return Ok((guard.audio_raw.clone(), guard.media_raw.clone()));
                }
            }
        }
        let audio = run_command_complete(
            "/system/bin/dumpsys",
            &["audio"],
            Duration::from_secs(2),
            256 * 1024,
        )
        .map(|o| o.stdout)?;

        let media = run_command_complete(
            "/system/bin/dumpsys",
            &["media_session"],
            Duration::from_secs(2),
            256 * 1024,
        )
        .map(|o| o.stdout)?;

        if audio.trim().is_empty() || media.trim().is_empty() {
            return Err("audio protection query returned no data".into());
        }
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.audio_at = Some(Instant::now());
        guard.audio_raw = audio.clone();
        guard.media_raw = media.clone();
        Ok((audio, media))
    }

    fn audio_uid_map(&self, pkg: &str) -> Result<HashMap<u32, HashSet<String>>, String> {
        self.audio_uid_map_at(pkg, Path::new("/data/system/packages.list"), load_uid_to_pkg_map)
    }

    fn audio_uid_map_at(
        &self, pkg: &str, source: &Path,
        load: impl FnOnce() -> Result<HashMap<u32, HashSet<String>>, String>,
    ) -> Result<HashMap<u32, HashSet<String>>, String> {
        let stamp = uid_map_stamp(source);
        {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if stamp.is_some() && stamp == guard.uid_map_stamp
                && guard.uid_map_at.is_some_and(|at| at.elapsed() < UID_MAP_TTL)
                && guard.uid_to_packages.values().any(|packages| packages.contains(pkg)) {
                return Ok(guard.uid_to_packages.clone());
            }
        }
        let map = load()?;
        if stamp != uid_map_stamp(source) {
            return Err("package ownership changed during the audio query".into());
        }
        if !map.values().any(|packages| packages.contains(pkg)) {
            return Err("audio package ownership could not be verified".into());
        }
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.uid_to_packages = map.clone();
        guard.uid_map_at = Some(Instant::now());
        guard.uid_map_stamp = stamp;
        Ok(map)
    }

}

fn uid_map_stamp(path: &Path) -> Option<(u64, u64, i64, i64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

// Package ownership comes from PackageManager, never the process-controlled argv[0].
fn parse_uid_to_pkg_map(content: &str, pm_format: bool) -> HashMap<u32, HashSet<String>> {
    let mut map: HashMap<u32, HashSet<String>> = HashMap::new();
    for line in content.lines() {
        let mut parts = line.trim().strip_prefix("package:").unwrap_or(line.trim()).split_whitespace();
        let Some(pkg) = parts.next() else { continue };
        if !is_valid_package_name(pkg) { continue; }
        let uid = if pm_format {
            parts.find_map(|part| part.strip_prefix("uid:").and_then(|u| u.parse::<u32>().ok()))
        } else {
            parts.next().and_then(|u| u.parse::<u32>().ok())
        };
        if let Some(uid) = uid {
            map.entry(uid % 100_000).or_default().insert(pkg.to_string());
        }
    }
    map
}

fn load_uid_to_pkg_map() -> Result<HashMap<u32, HashSet<String>>, String> {
    if let Ok(content) = fs::read_to_string("/data/system/packages.list") {
        let map = parse_uid_to_pkg_map(&content, false);
        if !map.is_empty() { return Ok(map); }
    }
    let out = run_command_complete(
        "/system/bin/pm", &["list", "packages", "-U"], Duration::from_secs(3), 512 * 1024,
    )?;
    let map = parse_uid_to_pkg_map(&out.stdout, true);
    if map.is_empty() {
        Err("audio UID ownership query returned no packages".into())
    } else {
        Ok(map)
    }
}

fn force_stop_for_user(
    pkg: &str,
    user_id: i32,
    mut runner: impl FnMut(&[&str]) -> Result<CmdOutput, String>,
) -> Result<(), String> {
    if user_id < 0 || !is_valid_package_name(pkg) {
        return Err("force-stop requires a validated package and explicit Android user".into());
    }
    let user = user_id.to_string();
    let output = runner(&["force-stop", "--user", &user, pkg])?;
    if output.exit_code == 0 && !output.stdout_truncated {
        Ok(())
    } else {
        Err(format!("am force-stop exit={}: {}", output.exit_code, output.stderr.trim()))
    }
}

impl ExecutorBackend for AndroidExecutor {
    fn confirm_dynamic_protection(&self, cached: &DynamicProtection, user_id: i32) -> Result<DynamicProtection, String> {
        confirm_dynamic_protection_for_user(cached, user_id)
    }

    fn query_foreground_packages(&self) -> Result<HashSet<String>, String> {
        Ok(self.query_foreground_targets()?
            .into_iter()
            .map(|(_, p)| p)
            .collect())
    }

    fn query_foreground_targets(&self) -> Result<HashSet<(Option<i32>, String)>, String> {
        {
            let guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(at) = guard.fg_at {
                if at.elapsed() < BATCH_DUMPSYS_TTL {
                    return Ok(guard.fg_targets.clone());
                }
            }
        }
        let output = run_command_complete(
            "/system/bin/dumpsys", &["activity", "activities"], Duration::from_secs(3), 512 * 1024,
        )?;
        let targets = parse_foreground_targets(&output.stdout);
        if targets.is_empty() {
            return Err("foreground protection query returned no recognized targets".into());
        }
        let mut guard = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.fg_at = Some(Instant::now());
        guard.fg_targets = targets.clone();
        Ok(targets)
    }

    fn is_playing_audio(&self, pkg: &str) -> Result<bool, String> {
        self.is_playing_audio_for_user(pkg, -1)
    }

    fn is_playing_audio_for_user(&self, pkg: &str, user_id: i32) -> Result<bool, String> {
        let (audio, media) = self.get_audio_and_media()?;
        let uid_map = self.audio_uid_map(pkg)?;
        Ok(is_package_playing_audio_for_user(pkg, user_id, &audio, &media, &|uid, _pid| {
            uid_map.get(&(uid % 100_000))
                .filter(|packages| packages.contains(pkg))
                .map(|_| pkg.to_string())
        }))
    }

    fn force_stop(&self, pkg: &str, user_id: i32) -> Result<(), String> {
        force_stop_for_user(pkg, user_id, |args| {
            run_command_complete("/system/bin/am", args, Duration::from_secs(5), 16 * 1024)
        })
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
        if user_id < 0 || !is_valid_package_name(&package) {
            return;
        }
        let norm_user = user_id;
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
        // Synchronize with the worker's predicate-check-to-wait transition.
        // Shutdown is an atomic flag outside this mutex, so a bare notify can
        // otherwise arrive before the idle worker has registered its wait.
        let _guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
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

    #[cfg(test)]
    pub fn pending_for_test(&self) -> Vec<PendingStop> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).pending.values().cloned().collect()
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
        let is_third_party = dyn_prot.validated
            && guard_state.is_third_party_for_user(&item.package, item.user_id);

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

        // Cached guards may predate a newly selected launcher or enabled keyboard.
        // Reconfirm this user's current protection only when cached policy would allow stopping.
        let confirmed = match backend.confirm_dynamic_protection(&dyn_prot, item.user_id) {
            Ok(protection) => protection,
            Err(error) => {
                record_probe_failure(config_dir, &item, counters, logger, &error, on_state_changed);
                return;
            }
        };
        if let StopDecision::Skip(reason) = evaluate_stop_decision(
            &item.package, &cfg_snap.config, &cfg_snap.whitelist, &cfg_snap.blacklist,
            &confirmed, is_third_party,
        ) {
            counters.skipped_count.fetch_add(1, Ordering::AcqRel);
            append_history(config_dir, now_epoch, &item.package, &item.reason, "skipped", reason.as_str());
            on_state_changed();
            return;
        }

        // Secondary foreground confirmation via lightweight `dumpsys activity activities`
        let fg_targets = match backend.query_foreground_targets() {
            Ok(targets) => targets,
            Err(error) => {
                record_probe_failure(config_dir, &item, counters, logger, &error, on_state_changed);
                return;
            }
        };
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

        let playing_audio = if cfg_snap.config.skip_active_audio {
            match backend.is_playing_audio_for_user(&item.package, item.user_id) {
                Ok(playing) => playing,
                Err(error) => {
                    record_probe_failure(config_dir, &item, counters, logger, &error, on_state_changed);
                    return;
                }
            }
        } else {
            false
        };
        if playing_audio {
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

        // Binder probes can take seconds. Revalidate cancellation and policy at the action boundary.
        let final_reload = config_store.reload_with_logger(config_dir, false, Some(logger));
        let current = config_store.snapshot();
        if self.is_cancelled(&item) || sys::is_shutdown_requested() {
            if reloaded || final_reload { on_state_changed(); }
            return;
        }
        let (fg_user, fg_pkg) = counters.active_fg_target_snapshot();
        let policy_changed = current.config != cfg_snap.config
            || current.whitelist != cfg_snap.whitelist
            || current.blacklist != cfg_snap.blacklist
            || current.paused != cfg_snap.paused;
        let foreground_now = fg_pkg == item.package && (fg_user < 0 || fg_user == item.user_id);
        if policy_changed || current.paused || foreground_now {
            counters.skipped_count.fetch_add(1, Ordering::AcqRel);
            let detail = if foreground_now { "foreground" } else { "policy-changed" };
            append_history(config_dir, now_epoch, &item.package, &item.reason, "skipped", detail);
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

fn record_probe_failure(
    config_dir: &Path, item: &PendingStop, counters: &StopCounters, logger: &Logger,
    error: &str, on_state_changed: &dyn Fn(),
) {
    counters.skipped_count.fetch_add(1, Ordering::AcqRel);
    *counters.last_error.lock().unwrap_or_else(|e| e.into_inner()) = error.to_string();
    logger.warn(&format!("Skipped {}: protection query unavailable: {error}", item.package));
    append_history(config_dir, sys::unix_epoch_secs(), &item.package, &item.reason, "skipped", "protection-unavailable");
    on_state_changed();
}

pub fn make_scheduler_arc() -> Arc<Scheduler> {
    Arc::new(Scheduler::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn wake_all_cannot_pass_an_idle_workers_check_to_wait_window() {
        use std::sync::mpsc;
        let scheduler = Arc::new(Scheduler::new());
        // Hold exactly the mutex that run_worker retains after checking the
        // shutdown predicate and before registering an idle Condvar wait.
        let inner = scheduler.inner.lock().unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (finished_tx, finished_rx) = mpsc::channel();
        let notifier_scheduler = Arc::clone(&scheduler);
        let notifier = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            notifier_scheduler.wake_all();
            finished_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let notified_before_wait = finished_rx.recv_timeout(Duration::from_millis(100)).is_ok();
        let (inner, result) = scheduler.cv.wait_timeout(inner, Duration::from_secs(2)).unwrap();
        drop(inner);
        notifier.join().unwrap();
        assert!(!notified_before_wait, "the wake must wait for the worker to register its idle wait");
        assert!(!result.timed_out(), "an idle worker must receive the wake without a second notification");
    }

    struct MockBackend {
        fg: HashSet<(Option<i32>, String)>,
        audio: HashSet<String>,
        stopped: Mutex<Vec<(String, i32)>>,
    }

    impl ExecutorBackend for MockBackend {
        fn confirm_dynamic_protection(&self, cached: &DynamicProtection, _user_id: i32) -> Result<DynamicProtection, String> {
            Ok(cached.clone())
        }
        fn query_foreground_packages(&self) -> Result<HashSet<String>, String> {
            Ok(self.fg.iter().map(|(_, p)| p.clone()).collect())
        }
        fn query_foreground_targets(&self) -> Result<HashSet<(Option<i32>, String)>, String> {
            Ok(self.fg.clone())
        }
        fn is_playing_audio(&self, pkg: &str) -> Result<bool, String> {
            Ok(self.audio.contains(pkg))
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
    fn force_stop_always_uses_one_explicit_user_and_never_broadens_on_failure() {
        for user in [0, 10] {
            let mut calls = Vec::new();
            force_stop_for_user("com.example.target", user, |args| {
                calls.push(args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
                Ok(CmdOutput { exit_code: 0, stdout: String::new(), stderr: String::new(), stdout_truncated: false })
            }).unwrap();
            assert_eq!(calls, vec![vec!["force-stop".to_string(), "--user".into(), user.to_string(), "com.example.target".into()]]);
        }
        let mut calls = 0;
        let failed = force_stop_for_user("com.example.target", 10, |_| {
            calls += 1;
            Ok(CmdOutput { exit_code: 1, stdout: String::new(), stderr: "unsupported".into(), stdout_truncated: false })
        });
        assert!(failed.is_err());
        assert_eq!(calls, 1, "failure must not retry against all users");
        assert!(force_stop_for_user("com.example.target", -1, |_| panic!("unknown user must never execute")).is_err());
        assert!(force_stop_for_user("not a package", 0, |_| panic!("invalid target must never execute")).is_err());
        let sched = Scheduler::new();
        sched.schedule("com.example.target".into(), 1, -1, "removeTask".into(), Duration::ZERO);
        assert!(sched.inner.lock().unwrap().pending.is_empty());
    }

    #[test]
    fn audio_uid_map_preserves_shared_uid_membership_without_process_names() {
        let map = parse_uid_to_pkg_map("com.example.one 10234 0 /data/user/0/com.example.one\ncom.example.two 10234 0 /data/user/0/com.example.two\n", false);
        assert_eq!(map[&10234].len(), 2);
        assert!(map[&10234].contains("com.example.one"));
        assert!(map[&10234].contains("com.example.two"));
        let from_pm = parse_uid_to_pkg_map("package:com.example.one uid:1010234\npackage:com.example.two uid:1010234\n", true);
        assert_eq!(map, from_pm);
    }

    #[test]
    fn audio_uid_cache_tracks_installs_uid_changes_and_unknown_targets() {
        let dir = std::env::temp_dir().join(format!("sr_uid_cache_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("packages.list");
        fs::write(&source, "com.example.other 10201\n").unwrap();
        let backend = AndroidExecutor::new();
        let load = || Ok(parse_uid_to_pkg_map(&fs::read_to_string(&source).unwrap(), false));
        backend.audio_uid_map_at("com.example.other", &source, load).unwrap();
        assert!(backend.audio_uid_map_at("com.example.new", &source, load).is_err());
        sys::atomic_write(&source, b"com.example.other 10201\ncom.example.new 10200\n", 0o600).unwrap();
        let map = backend.audio_uid_map_at("com.example.new", &source, load).unwrap();
        let audio = "piid: 1 u/pid:10200/777 state:started";
        assert!(is_package_playing_audio_for_user("com.example.new", 0, audio, "", &|uid, _| {
            map.get(&uid).filter(|packages| packages.contains("com.example.new")).map(|_| "com.example.new".into())
        }));
        // Replacement with the same byte length still invalidates via inode/mtime.
        sys::atomic_write(&source, b"com.example.other 10201\ncom.example.new 10299\n", 0o600).unwrap();
        let updated = backend.audio_uid_map_at("com.example.new", &source, load).unwrap();
        assert!(updated[&10299].contains("com.example.new"));
        assert!(!updated.contains_key(&10200));
        fs::remove_file(&source).unwrap();
        assert!(backend.audio_uid_map_at("com.example.new", &source, || Err("query unavailable".into())).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    struct InterleavedBackend<'a> {
        hook: Box<dyn Fn() + Send + Sync + 'a>,
        fail_foreground: bool,
        fail_audio: bool,
        new_ime: bool,
        stopped: AtomicU64,
    }

    impl ExecutorBackend for InterleavedBackend<'_> {
        fn confirm_dynamic_protection(&self, cached: &DynamicProtection, _user_id: i32) -> Result<DynamicProtection, String> {
            let mut current = cached.clone();
            if self.new_ime { current.active_imes.insert("com.example.target".into()); }
            Ok(current)
        }
        fn query_foreground_packages(&self) -> Result<HashSet<String>, String> {
            if self.fail_foreground { Err("foreground unavailable".into()) } else { Ok(HashSet::new()) }
        }
        fn is_playing_audio(&self, _pkg: &str) -> Result<bool, String> {
            (self.hook)();
            if self.fail_audio { Err("audio unavailable".into()) } else { Ok(false) }
        }
        fn force_stop(&self, _pkg: &str, _user_id: i32) -> Result<(), String> {
            self.stopped.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }

    #[test]
    fn slow_probes_cannot_override_cancellation_pause_or_new_policy() {
        for action in ["cancel", "pause", "whitelist", "foreground", "fail-foreground", "fail-audio", "new-ime", "unchanged"] {
            let dir = std::env::temp_dir().join(format!("sr_interleave_{}_{}", sys::current_pid(), action));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("config.conf"), "MODE=blacklist\nALLOW_SYSTEM_APPS=true\nSKIP_ACTIVE_AUDIO=true\n").unwrap();
            fs::write(dir.join("blacklist.txt"), "com.example.target\n").unwrap();
            let cfg = ConfigStore::load_from_dir(&dir);
            let guard = GuardState::new_preloaded_for_test(&["com.example.target"]);
            let counters = StopCounters::new();
            let logger = Logger::new(&dir, crate::config::LogLevel::Debug);
            let sched = Scheduler::new();
            sched.schedule("com.example.target".into(), 1, 0, "removeTask".into(), Duration::ZERO);
            let item = sched.inner.lock().unwrap().pending.remove(&(0, "com.example.target".into())).unwrap();
            sched.inner.lock().unwrap().in_flight = Some((0, "com.example.target".into()));
            let backend = InterleavedBackend {
                hook: Box::new(|| match action {
                    "cancel" => sched.cancel_package_user(0, "com.example.target"),
                    "pause" => fs::write(dir.join("paused"), "1\n").unwrap(),
                    "whitelist" => {
                        fs::write(dir.join("config.conf"), "MODE=whitelist\nSKIP_ACTIVE_AUDIO=true\n").unwrap();
                        fs::write(dir.join("whitelist.txt"), "com.example.target\n").unwrap();
                    }
                    "foreground" => { counters.set_active_fg_user(0, "com.example.target"); }
                    _ => {}
                }),
                fail_foreground: action == "fail-foreground",
                fail_audio: action == "fail-audio",
                new_ime: action == "new-ime",
                stopped: AtomicU64::new(0),
            };
            sched.process_due_item(item, &dir, &cfg, &guard, &counters, &logger, &backend, &|| {});
            assert_eq!(backend.stopped.load(Ordering::Relaxed), u64::from(action == "unchanged"), "action={action}");
            let _ = fs::remove_dir_all(&dir);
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
