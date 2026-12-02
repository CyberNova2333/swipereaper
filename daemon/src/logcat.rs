//! Blocking `logcat -b events -v threadtime,uid -s ...` reader with exponential-backoff reconnection.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::ConfigStore;
use crate::events::{
    is_user_task_removal_reason, parse_dumpsys_recents, parse_event_line_with_meta,
    parse_trusted_event_line, AndroidEvent, RecentTaskEntry,
};
use crate::logger::Logger;
use crate::scheduler::{Scheduler, StopCounters};
use crate::sys::{self, run_command_timeout};
use crate::task_map::TaskMap;

const STABLE_SESSION_THRESHOLD: Duration = Duration::from_secs(60);
const BACKOFF_STEPS_SECS: &[u64] = &[1, 2, 4, 8, 15, 30];
const RECENTS_FALLBACK_COOLDOWN: Duration = Duration::from_secs(2);

static LAST_RECENTS_FALLBACK: Mutex<Option<Instant>> = Mutex::new(None);

const LOGCAT_WATCHED_TAGS: &[&str] = &[
    "wm_task_removed",
    "am_remove_task",
    "wm_task_created",
    "am_create_task",
    "wm_create_activity",
    "am_create_activity",
    "wm_restart_activity",
    "am_restart_activity",
    "wm_new_intent",
    "am_new_intent",
    "wm_task_to_front",
    "am_task_to_front",
    "wm_resumed",
    "wm_resume_activity",
    "wm_set_resumed_activity",
    "am_resume_activity",
];

pub struct LogcatController {
    child_pid: Mutex<Option<i32>>,
}

impl LogcatController {
    pub fn new() -> Self {
        Self {
            child_pid: Mutex::new(None),
        }
    }

    fn set_child(&self, pid: Option<i32>) {
        let mut guard = self.child_pid.lock().unwrap_or_else(|e| e.into_inner());
        *guard = pid;
    }

    pub fn terminate_child(&self) {
        let guard = self.child_pid.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pid) = *guard {
            if pid > 0 {
                let _ = sys::send_signal(pid, sys::SIGTERM);
                for _ in 0..5 {
                    if !sys::is_pid_alive(pid) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = sys::send_signal(pid, sys::SIGKILL);
            }
        }
    }
}

pub fn seed_task_map(task_map: &Arc<Mutex<TaskMap>>, logger: &Logger) {
    match run_command_timeout(
        "/system/bin/dumpsys",
        &["activity", "recents"],
        Duration::from_secs(5),
        2 * 1024 * 1024,
    ) {
        Ok(out) => {
            let entries = parse_dumpsys_recents(&out.stdout);
            let count = entries.len();
            let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
            map.seed_from_entries(entries);
            logger.info(&format!(
                "Seeded TaskMap with {count} recent entries (total={})",
                map.len()
            ));
        }
        Err(err) => {
            logger.warn(&format!("Failed to seed TaskMap from dumpsys recents: {err}"));
        }
    }
}

fn lookup_evicted_task_in_recents(
    task_id: i32,
    task_map: &Arc<Mutex<TaskMap>>,
    logger: &Logger,
) -> Option<RecentTaskEntry> {
    {
        let mut last = LAST_RECENTS_FALLBACK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = *last {
            if at.elapsed() < RECENTS_FALLBACK_COOLDOWN {
                return None;
            }
        }
        *last = Some(Instant::now());
    }
    let out = run_command_timeout(
        "/system/bin/dumpsys",
        &["activity", "recents"],
        Duration::from_secs(3),
        2 * 1024 * 1024,
    )
    .ok()?;
    let entries = parse_dumpsys_recents(&out.stdout);
    let mut found = None;
    let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
    for item in entries {
        if item.task_id == task_id && found.is_none() {
            found = Some(item);
        } else {
            map.upsert(item.task_id, item.package, item.component, item.user_id);
        }
    }
    if found.is_some() {
        logger.debug(&format!(
            "Recovered evicted task #{task_id} via dumpsys activity recents fallback"
        ));
    }
    found
}

fn build_logcat_args(use_uid_format: bool) -> Vec<&'static str> {
    let mut args = vec![
        "-b",
        "events",
        "-v",
        if use_uid_format {
            "threadtime,uid"
        } else {
            "threadtime"
        },
        "-T",
        "1",
        "-s",
    ];
    args.extend_from_slice(LOGCAT_WATCHED_TAGS);
    args
}

pub fn is_historical_replay(
    ev_ts: Option<(u32, u32, u32, u32, u32)>,
    attach_ts: Option<(u32, u32, u32, u32, u32)>,
) -> bool {
    let (Some((em, ed, eh, emn, es)), Some((am, ad, ah, amn, as_))) = (ev_ts, attach_ts) else {
        return false;
    };
    let ev_sec_of_day = eh * 3600 + emn * 60 + es;
    let at_sec_of_day = ah * 3600 + amn * 60 + as_;
    if (em, ed) == (am, ad) {
        // Allow 1 second clock/logd jitter for live events.
        return ev_sec_of_day + 1 < at_sec_of_day;
    }
    // Different calendar date: treat as historical unless midnight just rolled over (23:59:59 -> 00:00:00).
    let midnight_rollover = at_sec_of_day <= 2 && ev_sec_of_day >= 86_398;
    !midnight_rollover
}

pub fn run_event_loop(
    controller: &LogcatController,
    task_map: &Arc<Mutex<TaskMap>>,
    config_store: &ConfigStore,
    scheduler: &Scheduler,
    counters: &StopCounters,
    logger: &Logger,
    on_state_changed: &dyn Fn(),
) {
    let mut backoff_idx = 0usize;
    let mut first_connect = true;
    let mut use_uid_format = true;

    while !sys::is_shutdown_requested() {
        if !first_connect {
            seed_task_map(task_map, logger);
        }
        first_connect = false;

        let connected_at = Instant::now();
        let attach_wall = sys::current_local_mmdd_hhmmss();
        let args = build_logcat_args(use_uid_format);
        let mut child = match Command::new("/system/bin/logcat")
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(err) => {
                logger.warn(&format!("Failed to spawn logcat: {err}"));
                sleep_interruptible(Duration::from_secs(BACKOFF_STEPS_SECS[backoff_idx]));
                backoff_idx = (backoff_idx + 1).min(BACKOFF_STEPS_SECS.len() - 1);
                continue;
            }
        };

        let pid = child.id() as i32;
        controller.set_child(Some(pid));
        logger.info(&format!(
            "Attached to Android events log buffer (logcat pid={pid}, uid_filter={use_uid_format})"
        ));

        let mut lines_read = 0usize;
        let mut replay_gate_active = true;
        if let Some(stdout) = child.stdout.take() {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                if sys::is_shutdown_requested() {
                    break;
                }
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) => {
                        // EOF: logd restarted or logcat terminated
                        break;
                    }
                    Ok(_) => {
                        lines_read += 1;
                        handle_log_line_checked(
                            &line,
                            use_uid_format,
                            &mut replay_gate_active,
                            attach_wall,
                            task_map,
                            config_store,
                            scheduler,
                            counters,
                            logger,
                            on_state_changed,
                        );
                    }
                    Err(err) => {
                        if err.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        logger.warn(&format!("logcat read error: {err}"));
                        break;
                    }
                }
            }
        }

        let _ = child.kill();
        let status = child.wait();
        controller.set_child(None);

        if sys::is_shutdown_requested() {
            break;
        }

        // Fall back to `-v threadtime` only if legacy logcat immediately rejected `-v threadtime,uid`.
        if use_uid_format
            && lines_read == 0
            && connected_at.elapsed() < Duration::from_secs(2)
            && status.map(|s| !s.success()).unwrap_or(false)
        {
            logger.warn("logcat rejected -v threadtime,uid; falling back to -v threadtime");
            use_uid_format = false;
            continue;
        }

        if connected_at.elapsed() >= STABLE_SESSION_THRESHOLD {
            backoff_idx = 0;
        }
        let delay_secs = BACKOFF_STEPS_SECS[backoff_idx];
        backoff_idx = (backoff_idx + 1).min(BACKOFF_STEPS_SECS.len() - 1);
        logger.warn(&format!(
            "logcat stream disconnected; reconnecting in {delay_secs}s"
        ));
        sleep_interruptible(Duration::from_secs(delay_secs));
    }
}

fn sleep_interruptible(duration: Duration) {
    let step = Duration::from_millis(100);
    let mut elapsed = Duration::ZERO;
    while elapsed < duration && !sys::is_shutdown_requested() {
        let chunk = (duration - elapsed).min(step);
        std::thread::sleep(chunk);
        elapsed += chunk;
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub fn handle_log_line(
    line: &str,
    within_startup_grace: bool,
    task_map: &Arc<Mutex<TaskMap>>,
    config_store: &ConfigStore,
    scheduler: &Scheduler,
    counters: &StopCounters,
    logger: &Logger,
    on_state_changed: &dyn Fn(),
) {
    let mut gate = within_startup_grace;
    handle_log_line_inner(
        line,
        false,
        &mut gate,
        None,
        task_map,
        config_store,
        scheduler,
        counters,
        logger,
        on_state_changed,
    );
}

#[allow(clippy::too_many_arguments)]
fn handle_log_line_checked(
    line: &str,
    require_system_uid: bool,
    replay_gate_active: &mut bool,
    attach_wall: Option<(u32, u32, u32, u32, u32)>,
    task_map: &Arc<Mutex<TaskMap>>,
    config_store: &ConfigStore,
    scheduler: &Scheduler,
    counters: &StopCounters,
    logger: &Logger,
    on_state_changed: &dyn Fn(),
) {
    handle_log_line_inner(
        line,
        require_system_uid,
        replay_gate_active,
        attach_wall,
        task_map,
        config_store,
        scheduler,
        counters,
        logger,
        on_state_changed,
    );
}

#[allow(clippy::too_many_arguments)]
fn handle_log_line_inner(
    line: &str,
    require_system_uid: bool,
    replay_gate_active: &mut bool,
    attach_wall: Option<(u32, u32, u32, u32, u32)>,
    task_map: &Arc<Mutex<TaskMap>>,
    config_store: &ConfigStore,
    scheduler: &Scheduler,
    counters: &StopCounters,
    logger: &Logger,
    on_state_changed: &dyn Fn(),
) {
    let parsed = if require_system_uid {
        parse_trusted_event_line(line)
    } else {
        parse_event_line_with_meta(line)
    };
    let Some((ev, meta)) = parsed else {
        return;
    };

    let is_replay = if *replay_gate_active {
        if attach_wall.is_some() {
            if is_historical_replay(meta.timestamp, attach_wall) {
                true
            } else {
                *replay_gate_active = false;
                false
            }
        } else {
            *replay_gate_active = false;
            true
        }
    } else {
        false
    };

    match ev {
        AndroidEvent::TaskCreated {
            task_id,
            package,
            user_id,
        } => {
            if let Some(pkg) = package {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                map.upsert(task_id, pkg.clone(), pkg, user_id);
            } else {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                map.touch(task_id, user_id);
            }
        }
        AndroidEvent::ActivityBound {
            task_id,
            package,
            component,
            user_id,
        } => {
            scheduler.cancel_package_user(user_id, &package);
            let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
            map.upsert(task_id, package, component, user_id);
        }
        AndroidEvent::TaskToFront { task_id, user_id } => {
            let entry_opt = {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                map.touch(task_id, user_id);
                map.get(task_id).map(|e| (e.user_id, e.package.clone()))
            };
            if let Some((mapped_user, pkg)) = entry_opt {
                let resolved_user = if user_id >= 0 { user_id } else { mapped_user };
                scheduler.cancel_package_user(resolved_user, &pkg);
                if counters.set_active_fg_user(resolved_user, &pkg) {
                    on_state_changed();
                }
            }
        }
        AndroidEvent::ActivityResumed {
            task_id,
            package,
            component,
            user_id,
        } => {
            scheduler.cancel_package_user(user_id, &package);
            let fg_changed = counters.set_active_fg_user(user_id, &package);
            {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(tid) = task_id {
                    map.upsert(tid, package, component, user_id);
                } else {
                    map.touch_package(&package, user_id);
                }
            }
            if fg_changed {
                on_state_changed();
            }
        }
        AndroidEvent::TaskRemoved {
            task_id,
            user_id,
            reason,
            has_reason,
            is_legacy,
        } => {
            if is_replay {
                logger.debug(&format!(
                    "Ignoring historical -T 1 replay wm_task_removed for task #{task_id}"
                ));
                return;
            }
            if !is_user_task_removal_reason(&reason, has_reason, is_legacy) {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                map.remove(task_id);
                logger.debug(&format!(
                    "Ignoring non-swipe task removal task #{task_id} reason={reason}"
                ));
                return;
            }
            let entry_opt = {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                map.remove(task_id).map(|e| (e.package, e.user_id))
            }
            .or_else(|| {
                if require_system_uid {
                    lookup_evicted_task_in_recents(task_id, task_map, logger)
                        .map(|r| (r.package, r.user_id.max(0)))
                } else {
                    None
                }
            });
            let Some((entry_pkg, entry_user)) = entry_opt else {
                logger.debug(&format!(
                    "Task #{task_id} removed (reason={reason}) but no package mapped"
                ));
                return;
            };
            let cfg = config_store.snapshot();
            if cfg.paused {
                logger.debug(&format!(
                    "Paused; ignoring swipe removal for {} (task #{task_id})",
                    entry_pkg
                ));
                return;
            }
            let resolved_user = user_id.unwrap_or(entry_user);
            let delay = Duration::from_millis(cfg.config.delay_ms);
            let reason_label = if reason.is_empty() {
                "am_remove_task".to_string()
            } else {
                reason
            };
            counters
                .last_event_at
                .store(sys::unix_epoch_secs(), std::sync::atomic::Ordering::Release);
            logger.debug(&format!(
                "Scheduled force-stop for {} (task #{}, user {}, delay={}ms, reason={})",
                entry_pkg, task_id, resolved_user, cfg.config.delay_ms, reason_label
            ));
            scheduler.schedule(entry_pkg, task_id, resolved_user, reason_label, delay);
            on_state_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use crate::config::LogLevel;

    #[test]
    fn historical_replay_check_preserves_live_swipes_and_task_map() {
        assert!(is_historical_replay(
            Some((12, 2, 18, 29, 0)),
            Some((12, 2, 18, 30, 0))
        ));
        assert!(!is_historical_replay(
            Some((12, 2, 18, 30, 0)),
            Some((12, 2, 18, 30, 0))
        ));
        // Midnight rollover
        assert!(!is_historical_replay(
            Some((12, 2, 23, 59, 59)),
            Some((12, 3, 0, 0, 1))
        ));

        let dir = std::env::temp_dir().join(format!("sr_logcat_test_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg = ConfigStore::load_from_dir(&dir);
        let task_map = Arc::new(Mutex::new(TaskMap::new(32)));
        task_map.lock().unwrap().upsert(142, "com.eg.app".into(), "com.eg.app/.Main".into(), 0);
        let sched = Scheduler::new();
        let counters = StopCounters::new();
        let logger = Logger::new(&dir, LogLevel::Debug);

        // Header banners ("--------- beginning of events") and blank lines must NOT burn replay gating.
        let mut gate = true;
        let attach = Some((12, 2, 18, 30, 0));
        for banner in ["--------- beginning of events\n", "\n"] {
            handle_log_line_checked(
                banner,
                true,
                &mut gate,
                attach,
                &task_map,
                &cfg,
                &sched,
                &counters,
                &logger,
                &|| {},
            );
            assert!(gate, "banner/blank line must preserve replay gate");
        }

        // Replayed -T 1 line must NOT remove task #142 from TaskMap.
        let replay = "12-02 18:20:00.000  1000  1234  5678 I wm_task_removed: [142,99,0,removeTask]";
        handle_log_line_checked(
            replay,
            true,
            &mut gate,
            attach,
            &task_map,
            &cfg,
            &sched,
            &counters,
            &logger,
            &|| {},
        );
        assert!(task_map.lock().unwrap().get(142).is_some());

        // Spoofed app UID (10234) must NOT cancel, schedule, or disarm replay gate.
        let spoof = "12-02 18:30:01.000 10234  2222  2223 I wm_task_removed: [142,99,0,removeTask]";
        handle_log_line_checked(
            spoof,
            true,
            &mut gate,
            attach,
            &task_map,
            &cfg,
            &sched,
            &counters,
            &logger,
            &|| {},
        );
        assert!(task_map.lock().unwrap().get(142).is_some());
        assert!(gate);

        // Live event at/after attach_wall disarms replay gate and schedules force-stop.
        let live = "12-02 18:30:01.000  1000  1234  5678 I wm_task_removed: [142,99,0,removeTask]";
        handle_log_line_checked(
            live,
            true,
            &mut gate,
            attach,
            &task_map,
            &cfg,
            &sched,
            &counters,
            &logger,
            &|| {},
        );
        assert!(!gate);
        assert!(task_map.lock().unwrap().get(142).is_none());

        let args = build_logcat_args(true);
        assert!(args.windows(2).any(|w| w == ["-v", "threadtime,uid"]));
        assert!(args.contains(&"-s"));
        assert!(args.contains(&"wm_task_removed"));
        assert!(args.contains(&"wm_resume_activity"));

        let _ = fs::remove_dir_all(&dir);
    }
}
