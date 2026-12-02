//! Blocking `logcat -b events -v threadtime,uid -s ...` reader with exponential-backoff reconnection.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::ConfigStore;
use crate::events::{
    is_user_task_removal_reason, parse_dumpsys_recents,
    parse_trusted_event_line, AndroidEvent, RecentTaskEntry,
};
use crate::logger::Logger;
use crate::scheduler::{Scheduler, StopCounters};
use crate::sys::{self, run_command_complete};
use crate::task_map::TaskMap;

const STABLE_SESSION_THRESHOLD: Duration = Duration::from_secs(60);
const BACKOFF_STEPS_SECS: &[u64] = &[1, 2, 4, 8, 15, 30];
const RECENTS_FALLBACK_COOLDOWN: Duration = Duration::from_secs(2);

static LAST_RECENTS_FALLBACK: Mutex<Option<Instant>> = Mutex::new(None);

const LOGCAT_WATCHED_TAGS: &[&str] = &[
    "wm_task_removed",
    "am_remove_task",
    "wm_task_created",
    "wm_create_task",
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
    "wm_finish_activity",
    "am_finish_activity",
    "wm_destroy_activity",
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
    match run_command_complete(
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
    let out = run_command_complete(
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

fn build_logcat_args() -> Vec<&'static str> {
    let mut args = vec![
        "-b",
        "events",
        "-v",
        "threadtime,uid",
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

    while !sys::is_shutdown_requested() {
        if !first_connect {
            seed_task_map(task_map, logger);
        }
        first_connect = false;

        let connected_at = Instant::now();
        let attach_wall = sys::current_local_mmdd_hhmmss();
        let args = build_logcat_args();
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
            "Attached to Android events log buffer (logcat pid={pid}, uid_filter=true)"
        ));

        // A shutdown can race with spawn after the controller thread has already
        // checked the previous empty child slot. Do not start a blocking read then.
        if sys::is_shutdown_requested() {
            controller.set_child(None);
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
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
                        handle_log_line_checked(
                            &line,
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

        controller.set_child(None);
        let _ = child.kill();
        let _ = child.wait();

        if sys::is_shutdown_requested() {
            break;
        }

        // UID authentication is mandatory. An unsupported format or any other
        // short-lived failure must never downgrade to unauthenticated events.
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
fn handle_log_line_checked(
    line: &str,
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
    replay_gate_active: &mut bool,
    attach_wall: Option<(u32, u32, u32, u32, u32)>,
    task_map: &Arc<Mutex<TaskMap>>,
    config_store: &ConfigStore,
    scheduler: &Scheduler,
    counters: &StopCounters,
    logger: &Logger,
    on_state_changed: &dyn Fn(),
) {
    let parsed = parse_trusted_event_line(line);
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

    if is_replay {
        // The complete Recents snapshot is newer than replayed log entries.
        // Replayed activity events must not overwrite ownership or cancel work.
        return;
    }

    let (entry_pkg, task_id, resolved_user, reason_label) = match ev {
        AndroidEvent::TaskCreated {
            task_id,
            package,
            user_id,
        } => {
            let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
            map.begin_task(task_id, user_id);
            if let Some(pkg) = package {
                map.bind_activity(task_id, pkg.clone(), pkg, user_id);
            }
            return;
        }
        AndroidEvent::ActivityBound {
            task_id,
            package,
            component,
            user_id,
        } => {
            scheduler.cancel_package_user(user_id, &package);
            let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
            map.bind_activity(task_id, package, component, user_id);
            return;
        }
        AndroidEvent::TaskToFront { task_id, user_id } => {
            let entry_opt = {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                map.touch(task_id, user_id);
                map.get(task_id).filter(|e| !e.package.is_empty()).map(|e| (e.user_id, e.package.clone()))
            };
            if let Some((mapped_user, pkg)) = entry_opt {
                let resolved_user = if user_id >= 0 { user_id } else { mapped_user };
                scheduler.cancel_package_user(resolved_user, &pkg);
                if counters.set_active_fg_user(resolved_user, &pkg) {
                    on_state_changed();
                }
            }
            return;
        }
        AndroidEvent::ActivityResumed {
            task_id,
            package,
            component,
            user_id,
        } => {
            scheduler.cancel_package_user(user_id, &package);
            let fg_changed = counters.set_active_fg_user(user_id, &package);
            let owner_to_cancel = {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(tid) = task_id {
                    let owner = map.get(tid)
                        .filter(|entry| user_id >= 0 && entry.user_id == user_id
                            && !entry.package.is_empty() && entry.package != package)
                        .map(|entry| (entry.user_id, entry.package.clone()));
                    map.bind_activity(tid, package, component, user_id);
                    owner
                } else {
                    map.touch_package(&package, user_id);
                    None
                }
            };
            // Resuming an embedded/cross-app activity also resumes its known
            // task. Cancel the original owner for this same Android user.
            if let Some((owner_user, owner_pkg)) = owner_to_cancel {
                scheduler.cancel_package_user(owner_user, &owner_pkg);
            }
            if fg_changed {
                on_state_changed();
            }
            return;
        }
        AndroidEvent::TaskRemovalRequested { task_id, user_id, reason } => {
            let entry = {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                let Some(entry) = map.get(task_id)
                    .filter(|entry| !entry.package.is_empty() && entry.user_id == user_id)
                    .cloned()
                else {
                    logger.debug(&format!("Ignoring removal request task #{task_id}: no matching owner for user {user_id}"));
                    return;
                };
                if !map.mark_removal_requested(task_id) {
                    return;
                }
                // Keep the original owner until TaskRemoved: a later TaskToFront
                // must still cancel it even if another app supplied the activity.
                entry
            };
            (entry.package, task_id, entry.user_id, reason)
        }
        AndroidEvent::TaskRemoved {
            task_id,
            user_id,
            reason,
            has_reason,
            is_legacy,
        } => {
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
                let entry = map.remove(task_id);
                if map.removal_requested(task_id) {
                    // Never rebuild a consumed owner from Recents after a late
                    // TaskRemoved, including when a resume cancelled its work.
                    return;
                }
                entry.map(|e| (e.package, e.user_id))
            }
            .filter(|(pkg, user)| !pkg.is_empty() && *user >= 0)
            .or_else(|| {
                lookup_evicted_task_in_recents(task_id, task_map, logger)
                    .filter(|r| r.user_id >= 0)
                    .map(|r| (r.package, r.user_id))
            });
            let Some((entry_pkg, entry_user)) = entry_opt else {
                logger.debug(&format!(
                    "Task #{task_id} removed (reason={reason}) but no package mapped"
                ));
                return;
            };
            if user_id.is_some_and(|user| user != entry_user) {
                return;
            }
            {
                let mut map = task_map.lock().unwrap_or_else(|e| e.into_inner());
                if !map.mark_removal_requested(task_id) {
                    return;
                }
                // The fallback may have refreshed a snapshot containing this
                // task; its actual removal still consumes that mapping.
                map.remove(task_id);
            }
            (entry_pkg, task_id, entry_user, reason)
        }
    };

    // Consume the lifecycle request even while paused. Resuming the module must
    // not turn the tail of that old finish/destroy/remove chain into new work.
    let cfg = config_store.snapshot();
    if cfg.paused {
        logger.debug(&format!(
            "Paused; ignoring removal request for {} (task #{task_id})",
            entry_pkg
        ));
        return;
    }
    let delay = Duration::from_millis(cfg.config.delay_ms);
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
        let replay = "12-02 18:20:00.000  1000  1234  5678 I wm_task_removed: [142,99,0,remove-task]";
        handle_log_line_checked(
            replay,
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
        let spoof = "12-02 18:30:01.000 10234  2222  2223 I wm_task_removed: [142,99,0,remove-task]";
        handle_log_line_checked(
            spoof,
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
        let live = "12-02 18:30:01.000  1000  1234  5678 I wm_task_removed: [142,99,0,remove-task]";
        handle_log_line_checked(
            live,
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

        let args = build_logcat_args();
        assert!(args.windows(2).any(|w| w == ["-v", "threadtime,uid"]));
        assert!(args.contains(&"-s"));
        assert!(args.contains(&"wm_task_removed"));
        assert!(args.contains(&"wm_resume_activity"));
        assert!(args.contains(&"wm_finish_activity"));
        assert!(args.contains(&"am_finish_activity"));
        assert!(args.contains(&"wm_destroy_activity"));

        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    use crate::config::LogLevel;
    use std::fs;

    #[test]
    fn trusted_removal_requests_keep_owner_and_do_not_revive_cancelled_work() {
        for (tag, reason) in [
            ("wm_finish_activity", "remove-task"),
            ("am_finish_activity", "remove-task"),
            ("wm_destroy_activity", "finish-imm:remove-task"),
        ] {
            let dir = std::env::temp_dir().join(format!("sr_logcat_request_{}_{}", sys::current_pid(), tag));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let cfg = ConfigStore::load_from_dir(&dir);
            let map = Arc::new(Mutex::new(TaskMap::new(32)));
            let scheduler = Scheduler::new();
            let counters = StopCounters::new();
            let logger = Logger::new(&dir, LogLevel::Debug);
            let mut gate = false;
            let mut feed = |uid: i32, event: &str| {
                handle_log_line_checked(&format!("12-02 21:01:00.000 {uid} 100 101 I {event}"),
                    &mut gate, None, &map, &cfg, &scheduler, &counters, &logger, &|| {});
            };
            let request = format!("{tag}: [10,-123,2000142,com.example.viewer/.Document,{reason}]");
            feed(1000, "wm_create_task: [10,2000142,2000142,0]");
            feed(1000, "wm_create_activity: [10,1122,2000142,com.example.owner/.Main]");
            feed(1000, "wm_create_activity: [10,2233,2000142,com.example.viewer/.Document]");
            for event in [
                "wm_pause_activity: [10,1122,com.example.owner/.Main,userLeaving=true]",
                "wm_resume_activity: [10,3344,1,com.android.launcher3/.Launcher]",
                "wm_finish_activity: [10,1122,2000142,com.example.owner/.Main,app-request]",
                "am_finish_activity: [10,1122,2000142,com.example.owner/.Main,finishActivity]",
                "wm_destroy_activity: [10,1122,2000142,com.example.owner/.Main,finish-imm:app-request]",
                "wm_finish_activity: [0,1122,2000142,com.example.owner/.Main,remove-task]",
                "wm_finish_activity: [10,1122,999,com.example.owner/.Main,remove-task]",
            ] {
                feed(1000, event);
                assert!(scheduler.pending_for_test().is_empty(), "{event}");
                assert!(!map.lock().unwrap().removal_requested(2000142), "{event}");
            }
            feed(10200, &request);
            assert!(scheduler.pending_for_test().is_empty());
            assert!(!map.lock().unwrap().removal_requested(2000142));
            assert!(map.lock().unwrap().get(999).is_none());

            feed(1000, &request);
            let pending = scheduler.pending_for_test();
            assert_eq!(pending.len(), 1, "{tag}");
            assert_eq!(pending[0].package, "com.example.owner");
            assert_eq!(pending[0].user_id, 10);
            let first_deadline = pending[0].deadline;
            assert_eq!(map.lock().unwrap().get(2000142).unwrap().package, "com.example.owner");
            for event in [
                "wm_finish_activity: [10,9988,2000142,com.example.owner/.Other,remove-task]",
                "am_finish_activity: [10,8877,2000142,com.example.viewer/.Other,remove-task]",
                "wm_destroy_activity: [10,7766,2000142,com.example.viewer/.Document,finish-imm:remove-task]",
            ] {
                feed(1000, event);
                assert_eq!(scheduler.pending_for_test()[0].deadline, first_deadline, "duplicate reset the deadline: {event}");
            }
            // Real AOSP activity teardown can lose the original reason. Its
            // generic task-removal tail must preserve the already arranged stop.
            let generic_removal = if tag == "am_finish_activity" {
                "am_remove_task: [2000142,3]"
            } else {
                "wm_task_removed: [2000142,2000142,-1,removeChild:removeChild]"
            };
            feed(1000, generic_removal);
            assert!(map.lock().unwrap().get(2000142).is_none());
            assert!(map.lock().unwrap().removal_requested(2000142));
            assert_eq!(scheduler.pending_for_test()[0].deadline, first_deadline);

            // A new observed lifecycle can be removed again. Returning to its
            // foreground cancels the stop, and late cleanup cannot revive it.
            for foreground in [
                "wm_task_to_front: [10,2000142]",
                "wm_resume_activity: [10,1122,2000142,com.example.owner/.Main]",
                "wm_resume_activity: [10,2233,2000142,com.example.viewer/.Document]",
            ] {
                feed(1000, "wm_create_task: [10,2000142,2000142,0]");
                feed(1000, "wm_create_activity: [10,1122,2000142,com.example.owner/.Main]");
                assert!(scheduler.pending_for_test().is_empty());
                feed(1000, &request);
                assert_eq!(scheduler.pending_for_test().len(), 1);
                feed(1000, "wm_resume_activity: [10,2000142,com.example.viewer/.Document]");
                assert_eq!(scheduler.pending_for_test().len(), 1, "a token without an explicit task must not cancel the owner");
                {
                    let mut tasks = map.lock().unwrap();
                    tasks.begin_task(143, -1);
                    tasks.bind_activity(143, "com.example.owner".into(), "com.example.owner/.Main".into(), -1);
                }
                feed(1000, "wm_resume_activity: [-1,2233,143,com.example.viewer/.Document]");
                assert_eq!(scheduler.pending_for_test().len(), 1, "unknown users must not expand owner cancellation");
                feed(1000, "wm_resume_activity: [0,2233,2000142,com.example.viewer/.Document]");
                assert_eq!(scheduler.pending_for_test().len(), 1, "another user must not cancel the task owner");
                feed(1000, foreground);
                assert!(scheduler.pending_for_test().is_empty());
                feed(1000, &request);
                feed(1000, "wm_destroy_activity: [10,7766,2000142,com.example.viewer/.Document,finish-imm:remove-task]");
                assert!(scheduler.pending_for_test().is_empty());
                feed(1000, generic_removal);
                feed(1000, "wm_task_removed: [2000142,2000142,-1,remove-task]");
                assert!(scheduler.pending_for_test().is_empty());

                // A Recents refresh is not evidence of a new lifecycle and
                // cannot re-target a consumed request to a different owner.
                map.lock().unwrap().seed_from_entries(vec![RecentTaskEntry {
                    task_id: 2000142, user_id: 10, package: "com.example.replacement".into(),
                    component: "com.example.replacement/.Main".into(),
                }]);
                feed(1000, &request);
                feed(1000, "wm_task_removed: [2000142,2000142,-1,remove-task]");
                assert!(scheduler.pending_for_test().is_empty());
                assert!(map.lock().unwrap().removal_requested(2000142));
            }

            // A request seen while paused is still consumed. Unpausing must
            // not turn its remaining cleanup events into a fresh request.
            feed(1000, "wm_create_task: [10,2000142,2000142,0]");
            feed(1000, "wm_create_activity: [10,1122,2000142,com.example.owner/.Main]");
            fs::write(dir.join("paused"), "1\n").unwrap();
            cfg.reload_if_changed(&dir, true);
            feed(1000, &request);
            assert!(scheduler.pending_for_test().is_empty());
            assert!(map.lock().unwrap().removal_requested(2000142));
            fs::remove_file(dir.join("paused")).unwrap();
            cfg.reload_if_changed(&dir, true);
            feed(1000, &request);
            feed(1000, "wm_destroy_activity: [10,7766,2000142,com.example.viewer/.Document,finish-imm:remove-task]");
            feed(1000, "wm_task_removed: [2000142,2000142,-1,remove-task]");
            assert!(scheduler.pending_for_test().is_empty());
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn authentic_event_sequence_keeps_task_owner_and_android_user() {
        let dir = std::env::temp_dir().join(format!("sr_logcat_owner_test_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg = ConfigStore::load_from_dir(&dir);
        let map = Arc::new(Mutex::new(TaskMap::new(32)));
        let scheduler = Scheduler::new();
        let counters = StopCounters::new();
        let logger = Logger::new(&dir, LogLevel::Debug);
        let mut gate = false;
        let events = [
            "wm_task_created: 142",
            "wm_create_task: [10,142,142,0]",
            "wm_create_activity: [10,1122,142,com.example.owner/.Main]",
            "wm_create_activity: [10,2233,142,com.example.viewer/.Document]",
            "wm_task_to_front: [10,142]",
            "wm_resume_activity: [10,1122,142,com.example.owner/.Main]",
            "wm_pause_activity: [10,1122,com.example.owner/.Main,userLeaving=true]",
            "wm_resume_activity: [10,3344,1,com.android.launcher3/.Launcher]",
            "wm_stop_activity: [10,1122,com.example.owner/.Main]",
            "wm_resume_activity: [10,2233,142,com.example.viewer/.Document]",
        ];
        for event in events {
            handle_log_line_checked(&format!("12-02 21:01:00.000 1000 100 101 I {event}"), &mut gate, None,
                &map, &cfg, &scheduler, &counters, &logger, &|| {});
            assert!(scheduler.pending_for_test().is_empty(), "foreground/background event scheduled work: {event}");
        }
        assert_eq!(map.lock().unwrap().get(142).unwrap().package, "com.example.owner");

        // A trusted task-removal tag alone is insufficient. Stack migration,
        // automatic trimming and generic lifecycle cleanup are not card removal.
        for event in [
            "am_remove_task: [142,3]",
            "wm_task_removed: [142,142,0]",
            "wm_task_removed: [142,142,0,removeTask]",
            "wm_task_removed: [142,142,0,removeChild:finishActivity]",
            "wm_task_removed: [142,142,0,reParentTask:remove-task]",
            "wm_task_removed: [142,142,0,dismiss:pip]",
            "wm_task_removed: [142,142,0,recent-task-trimmed]",
        ] {
            map.lock().unwrap().upsert(142, "com.example.owner".into(), "com.example.owner/.Main".into(), 10);
            handle_log_line_checked(&format!("12-02 21:01:00.000 1000 100 101 I {event}"), &mut gate, None,
                &map, &cfg, &scheduler, &counters, &logger, &|| {});
            assert!(scheduler.pending_for_test().is_empty(), "ambiguous/internal removal scheduled work: {event}");
        }

        for event in [
            "wm_task_removed: [142,142,0,remove-task]",
            "wm_task_removed: [142,removeChild:remove-task last r=ActivityRecord{123 u10 com.example.viewer/.Document} in t=Task{abc #142}]",
            "wm_task_removed: [142,142,0,remove-task, last child = ActivityRecord{123 u10 com.example.viewer/.Document} in Task{abc #142}]",
        ] {
            scheduler.cancel_package_user(10, "com.example.owner");
            {
                let mut tasks = map.lock().unwrap();
                tasks.begin_task(142, 10);
                tasks.bind_activity(142, "com.example.owner".into(), "com.example.owner/.Main".into(), 10);
            }
            handle_log_line_checked(&format!("12-02 21:01:00.000 1000 100 101 I {event}"), &mut gate, None,
                &map, &cfg, &scheduler, &counters, &logger, &|| {});
            let pending = scheduler.pending_for_test();
            assert_eq!(pending.len(), 1, "verified removal did not schedule: {event}");
            assert_eq!(pending[0].package, "com.example.owner");
            assert_eq!(pending[0].user_id, 10);
        }
        assert_eq!(counters.active_fg_target_snapshot(), (10, "com.example.viewer".into()));
        // The event bridge must keep rejecting unauthenticated events after live traffic.
        handle_log_line_checked("12-02 21:01:01.000 10200 100 101 I wm_resume_activity: [10,1122,142,com.example.owner/.Main]",
            &mut gate, None, &map, &cfg, &scheduler, &counters, &logger, &|| {});
        assert_eq!(scheduler.pending_for_test().len(), 1);
        let _ = fs::remove_dir_all(dir);
    }
}
