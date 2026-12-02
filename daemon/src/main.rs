//! SwipeReaper native root daemon entrypoint (`swipereaperd`).

mod config;
mod events;
mod guard;
mod logcat;
mod logger;
mod scheduler;
mod sys;
mod task_map;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use config::{parse_config_str, ConfigStore};
use guard::GuardState;
use logcat::{run_event_loop, seed_task_map, LogcatController};
use logger::{write_state_json, Logger, RuntimeSnapshot};
use scheduler::{make_scheduler_arc, AndroidExecutor, StopCounters};
use sys::InotifyWatcher;
use task_map::{TaskMap, DEFAULT_MAX_TASKS};

const VERSION: &str = match option_env!("SWIPEREAPER_BUILD_VERSION") {
    Some(version) => version,
    None => concat!("v", env!("CARGO_PKG_VERSION")),
};
const DEFAULT_CONFIG_DIR: &str = "/data/adb/swipereaper";
const WATCHED_CONFIG_FILES: &[&str] = &["config.conf", "whitelist.txt", "blacklist.txt", "paused", ".lists.pending"];

fn print_usage() {
    println!(
        "swipereaperd {VERSION}\nUsage: swipereaperd [--config-dir <path>] [--check-config] [--version]"
    );
}

fn build_snapshot(
    running: bool,
    started_at: u64,
    config_store: &ConfigStore,
    guard_state: &GuardState,
    counters: &StopCounters,
    task_map: &Arc<Mutex<TaskMap>>,
) -> RuntimeSnapshot {
    let cfg = config_store.snapshot();
    let dyn_prot = guard_state.snapshot_dynamic();
    let mut imes: Vec<String> = dyn_prot.active_imes.into_iter().collect();
    imes.sort();
    let task_count = task_map.lock().map(|m| m.len()).unwrap_or(0);

    RuntimeSnapshot {
        running,
        pid: if running { sys::current_pid() } else { 0 },
        version: VERSION,
        paused: cfg.paused,
        mode: cfg.config.mode.as_str().to_string(),
        started_at,
        stop_count: counters.stop_count.load(Ordering::Acquire),
        skipped_count: counters.skipped_count.load(Ordering::Acquire),
        task_count,
        active_fg: counters.active_fg_snapshot(),
        last_event_at: counters.last_event_at.load(Ordering::Acquire),
        last_stopped_pkg: counters
            .last_stopped_pkg
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        last_error: counters
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        protected_launcher: dyn_prot.default_launcher.unwrap_or_default(),
        protected_imes: imes,
    }
}

fn sync_paused_file(config_dir: &Path, paused: bool) -> io::Result<()> {
    let paused_path = config_dir.join("paused");
    if paused {
        sys::atomic_write(&paused_path, b"1\n", 0o600)
    } else {
        match fs::remove_file(&paused_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

fn main() {
    let mut config_dir = PathBuf::from(DEFAULT_CONFIG_DIR);
    let mut check_config = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-V" => {
                println!("swipereaperd {VERSION}");
                return;
            }
            "--help" | "-h" => {
                print_usage();
                return;
            }
            "--check-config" => {
                check_config = true;
            }
            "--config-dir" => {
                let Some(val) = args.next() else {
                    eprintln!("--config-dir requires a path");
                    std::process::exit(2);
                };
                config_dir = PathBuf::from(val);
            }
            other => {
                eprintln!("Unknown argument: {other}");
                print_usage();
                std::process::exit(2);
            }
        }
    }

    if check_config {
        let conf_path = config_dir.join("config.conf");
        match fs::read_to_string(&conf_path) {
            Ok(content) => {
                let cfg = parse_config_str(&content);
                println!(
                    "OK mode={} delay_ms={} skip_audio={} allow_system={} log_level={}",
                    cfg.mode.as_str(),
                    cfg.delay_ms,
                    cfg.skip_active_audio,
                    cfg.allow_system_apps,
                    cfg.log_level.as_str()
                );
                return;
            }
            Err(err) => {
                eprintln!("Failed to read {}: {err}", conf_path.display());
                std::process::exit(1);
            }
        }
    }

    if let Err(err) = sys::ensure_private_dir(&config_dir) {
        eprintln!("Failed to prepare config dir {}: {err}", config_dir.display());
        std::process::exit(1);
    }

    let lock_path = config_dir.join("daemon.lock");
    let _lock_guard = match sys::acquire_lock_file(&lock_path) {
        Ok(f) => f,
        Err(err) => {
            eprintln!("SwipeReaper daemon already running or lock failed: {err}");
            std::process::exit(1);
        }
    };

    let pid_path = config_dir.join("swipereaper.pid");
    let _ = sys::atomic_write(&pid_path, format!("{}\n", sys::current_pid()).as_bytes(), 0o600);

    let wake_pipe = match sys::install_signal_handlers() {
        Ok(p) => Arc::new(p),
        Err(err) => {
            eprintln!("Failed to install signal handlers: {err}");
            std::process::exit(1);
        }
    };

    let config_store = Arc::new(ConfigStore::load_from_dir(&config_dir));
    let initial_cfg = config_store.snapshot();
    let logger = Arc::new(Logger::new(&config_dir, initial_cfg.config.log_level));
    logger.info(&format!(
        "SwipeReaper {VERSION} starting (pid={}, mode={}, delay_ms={}, skip_audio={}, allow_system={}, paused={})",
        sys::current_pid(),
        initial_cfg.config.mode.as_str(),
        initial_cfg.config.delay_ms,
        initial_cfg.config.skip_active_audio,
        initial_cfg.config.allow_system_apps,
        initial_cfg.paused
    ));

    let guard_state = Arc::new(GuardState::new());
    guard_state.refresh_all_if_stale(Duration::from_secs(300));

    let task_map = Arc::new(Mutex::new(TaskMap::new(DEFAULT_MAX_TASKS)));
    seed_task_map(&task_map, &logger);

    let counters = Arc::new(StopCounters::new());
    let scheduler = make_scheduler_arc();
    let logcat_ctrl = Arc::new(LogcatController::new());
    let started_at = sys::unix_epoch_secs();
    let state_write_lock = Arc::new(Mutex::new(()));

    let flush_state = {
        let config_dir = config_dir.clone();
        let config_store = Arc::clone(&config_store);
        let guard_state = Arc::clone(&guard_state);
        let counters = Arc::clone(&counters);
        let task_map = Arc::clone(&task_map);
        let state_write_lock = Arc::clone(&state_write_lock);
        move || {
            let _lock = state_write_lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = counters.take_state_dirty();
            let snap = build_snapshot(
                true,
                started_at,
                &config_store,
                &guard_state,
                &counters,
                &task_map,
            );
            write_state_json(&config_dir, &snap);
        }
    };

    flush_state();

    // Thread 1: Zero-polling inotify + signal watcher thread
    let control_thread = {
        let config_dir = config_dir.clone();
        let config_store = Arc::clone(&config_store);
        let logger = Arc::clone(&logger);
        let scheduler = Arc::clone(&scheduler);
        let logcat_ctrl = Arc::clone(&logcat_ctrl);
        let wake_pipe = Arc::clone(&wake_pipe);
        let flush_state = flush_state.clone();
        thread::spawn(move || {
            let mut watcher = match InotifyWatcher::watch_dir(&config_dir) {
                Ok(w) => Some(w),
                Err(err) => {
                    logger.warn(&format!(
                        "inotify init failed ({err}); falling back to signal-driven reload"
                    ));
                    None
                }
            };

            loop {
                if sys::is_shutdown_requested() {
                    logcat_ctrl.terminate_child();
                    scheduler.wake_all();
                    break;
                }

                let (inotify_hit, needs_rewatch) = if let Some(ref w) = watcher {
                    match w.wait_event_filtered(&wake_pipe, -1, WATCHED_CONFIG_FILES) {
                        Ok(res) => (res.inotify_hit, res.needs_rewatch),
                        Err(err) => {
                            logger.warn(&format!("inotify poll failed: {err}"));
                            thread::sleep(Duration::from_secs(2));
                            (false, true)
                        }
                    }
                } else {
                    if let Err(err) = wake_pipe.wait_forever() {
                        logger.warn(&format!("signal pipe wait failed: {err}"));
                        thread::sleep(Duration::from_secs(2));
                    }
                    (false, false)
                };

                if sys::is_shutdown_requested() {
                    logcat_ctrl.terminate_child();
                    scheduler.wake_all();
                    break;
                }

                if needs_rewatch {
                    let _ = sys::ensure_private_dir(&config_dir);
                    watcher = match InotifyWatcher::watch_dir(&config_dir) {
                        Ok(w) => Some(w),
                        Err(err) => {
                            logger.warn(&format!("inotify rewatch failed: {err}"));
                            None
                        }
                    };
                }

                let mut changed = false;
                let sig_reload = sys::take_reload_requested();
                if (inotify_hit || sig_reload || needs_rewatch)
                    && config_store.reload_with_logger(
                        &config_dir,
                        sig_reload || needs_rewatch,
                        Some(&logger),
                    )
                {
                    changed = true;
                }

                if sys::take_toggle_pause_requested() {
                    match config_store.toggle_pause_with_disk(&config_dir, sync_paused_file) {
                        Ok(next_paused) => {
                            logger.info(if next_paused {
                                "Daemon paused via SIGUSR1"
                            } else {
                                "Daemon resumed via SIGUSR1"
                            });
                            changed = true;
                        }
                        Err(err) => {
                            logger.warn(&format!("Failed to sync paused file on SIGUSR1: {err}"));
                        }
                    }
                }

                if changed {
                    flush_state();
                }
            }
        })
    };

    // Thread 2: Zero-polling Condvar delayed force-stop executor
    let worker_thread = {
        let config_dir = config_dir.clone();
        let config_store = Arc::clone(&config_store);
        let guard_state = Arc::clone(&guard_state);
        let counters = Arc::clone(&counters);
        let logger = Arc::clone(&logger);
        let scheduler = Arc::clone(&scheduler);
        let flush_state = flush_state.clone();
        thread::spawn(move || {
            let backend = AndroidExecutor::new();
            scheduler.run_worker(
                &config_dir,
                &config_store,
                &guard_state,
                &counters,
                &logger,
                &backend,
                &flush_state,
            );
        })
    };

    // Main thread: Blocking `logcat -b events -v threadtime,uid -s ...` reader
    run_event_loop(
        &logcat_ctrl,
        &task_map,
        &config_store,
        &scheduler,
        &counters,
        &logger,
        &flush_state,
    );

    sys::request_shutdown();
    logcat_ctrl.terminate_child();
    scheduler.wake_all();

    let _ = control_thread.join();
    let _ = worker_thread.join();

    // Restore default signal dispositions before WakePipe drops and closes its fds.
    sys::uninstall_signal_handlers();
    drop(wake_pipe);

    {
        let _lock = state_write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let final_snap = build_snapshot(
            false,
            started_at,
            &config_store,
            &guard_state,
            &counters,
            &task_map,
        );
        write_state_json(&config_dir, &final_snap);
    }
    let _ = fs::remove_file(&pid_path);
    logger.info("SwipeReaper daemon stopped cleanly");
}
