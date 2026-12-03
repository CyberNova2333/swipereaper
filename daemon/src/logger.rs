//! Thread-safe logger with strict 512 KB log rotation, O_APPEND history.tsv ledger,
//! shared advisory io.lock coordination, and state.json writer.

use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;

use crate::config::LogLevel;
use crate::sys;

pub const MAX_LOG_BYTES: usize = 512 * 1024;
const KEEP_LOG_BYTES_ON_TRIM: usize = 128 * 1024;
const MAX_HISTORY_LINES: usize = 200;
const COMPACT_HISTORY_LINES: usize = 400;
const COMPACT_CHECK_BYTES: u64 = 16 * 1024;
const COMPACT_HARD_BYTES: u64 = 64 * 1024;

static HISTORY_LOCK: Mutex<()> = Mutex::new(());

pub struct Logger {
    log_path: PathBuf,
    io_lock_path: PathBuf,
    level: AtomicU8,
    lock: Mutex<()>,
}

impl Logger {
    pub fn new(config_dir: &Path, initial_level: LogLevel) -> Self {
        Self {
            log_path: config_dir.join("swipereaper.log"),
            io_lock_path: config_dir.join("io.lock"),
            level: AtomicU8::new(initial_level as u8),
            lock: Mutex::new(()),
        }
    }

    pub fn set_level(&self, level: LogLevel) {
        self.level.store(level as u8, Ordering::Release);
    }

    pub fn warn(&self, msg: &str) {
        self.write_line(LogLevel::Warn, "WARN", msg);
    }

    pub fn info(&self, msg: &str) {
        self.write_line(LogLevel::Info, "INFO", msg);
    }

    pub fn debug(&self, msg: &str) {
        self.write_line(LogLevel::Debug, "DEBUG", msg);
    }

    fn write_line(&self, lvl: LogLevel, tag: &str, msg: &str) {
        let cur = self.level.load(Ordering::Acquire);
        if (lvl as u8) > cur {
            return;
        }
        let ts = sys::format_local_timestamp();
        let clean = sanitize_single_line(msg);
        let formatted = format!("[{ts}] [{tag}] {clean}\n");

        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(_io_flock) = sys::acquire_advisory_flock_blocking(&self.io_lock_path) else {
            return;
        };
        let _ = rotate_log_if_needed(&self.log_path, MAX_LOG_BYTES, KEEP_LOG_BYTES_ON_TRIM);
        if let Ok(mut file) = sys::open_append_nofollow(&self.log_path, 0o600) {
            let _ = file.write_all(formatted.as_bytes());
        }
    }
}

pub fn sanitize_single_line(s: &str) -> String {
    s.chars()
        .map(|c| {
            if (c as u32) < 0x20 || c == '\x7f' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

pub fn rotate_log_if_needed(path: &Path, max_bytes: usize, keep_bytes: usize) -> std::io::Result<()> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) if !m.file_type().is_symlink() => m,
        _ => return Ok(()),
    };
    if (meta.len() as usize) < max_bytes {
        return Ok(());
    }
    let before_ino = meta.ino();
    let before_len = meta.len();
    let data = fs::read(path)?;
    if data.len() < max_bytes {
        return Ok(());
    }
    let start_approx = data.len().saturating_sub(keep_bytes);
    let start = match data[start_approx..].iter().position(|&b| b == b'\n') {
        Some(idx) => start_approx + idx + 1,
        None => start_approx,
    };
    let tail = &data[start.min(data.len())..];

    // Guard against concurrent clear-logs truncation if an external caller lacked flock.
    match fs::symlink_metadata(path) {
        Ok(cur) if !cur.file_type().is_symlink() && cur.ino() == before_ino && cur.len() >= before_len => {}
        _ => return Ok(()),
    }
    sys::atomic_write_nosync(path, tail, 0o600)
}

pub fn append_history(
    config_dir: &Path,
    epoch_sec: u64,
    pkg: &str,
    reason: &str,
    outcome: &str,
    detail: &str,
) {
    let hist_path = config_dir.join("history.tsv");
    let io_lock_path = config_dir.join("io.lock");
    let ts = sys::format_local_timestamp();
    let row = format!(
        "{}\t{}\t{}\t{}\t{}\t{}\n",
        epoch_sec,
        sanitize_single_line(&ts),
        sanitize_single_line(pkg),
        sanitize_single_line(reason),
        sanitize_single_line(outcome),
        sanitize_single_line(detail)
    );

    let _guard = HISTORY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(_io_flock) = sys::acquire_advisory_flock_blocking(&io_lock_path) else {
        return;
    };

    let meta_opt = fs::symlink_metadata(&hist_path).ok();
    let cur_len = meta_opt.as_ref().map(|m| m.len()).unwrap_or(0);
    if cur_len >= COMPACT_CHECK_BYTES {
        if let Some(meta) = meta_opt {
            if !meta.file_type().is_symlink() {
                let before_ino = meta.ino();
                let before_len = meta.len();
                if let Ok(bytes) = fs::read(&hist_path) {
                    // A partially written UTF-8 record must not permanently
                    // disable retention. Preserve valid text and replace only
                    // damaged sequences while compacting the existing ledger.
                    let content = String::from_utf8_lossy(&bytes);
                    let mut lines: Vec<String> = content
                        .lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(|l| l.to_string())
                        .collect();
                    if lines.len() >= COMPACT_HISTORY_LINES || before_len >= COMPACT_HARD_BYTES {
                        lines.push(row.trim_end_matches('\n').to_string());
                        if lines.len() > MAX_HISTORY_LINES {
                            let drop_n = lines.len() - MAX_HISTORY_LINES;
                            lines.drain(..drop_n);
                        }
                        let mut payload = lines.join("\n");
                        payload.push('\n');

                        // Re-verify file was not cleared externally before replacing.
                        if let Ok(cur) = fs::symlink_metadata(&hist_path) {
                            if !cur.file_type().is_symlink()
                                && cur.ino() == before_ino
                                && cur.len() >= before_len
                            {
                                let _ = sys::atomic_write(&hist_path, payload.as_bytes(), 0o600);
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(mut file) = sys::open_append_nofollow(&hist_path, 0o600) {
        let _ = file.write_all(row.as_bytes());
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeSnapshot {
    pub running: bool,
    pub pid: i32,
    pub version: &'static str,
    pub paused: bool,
    pub mode: String,
    pub started_at: u64,
    pub stop_count: u64,
    pub skipped_count: u64,
    pub task_count: usize,
    pub active_fg: String,
    pub last_event_at: u64,
    pub last_stopped_pkg: String,
    pub last_error: String,
    pub protected_launcher: String,
    pub protected_imes: Vec<String>,
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn write_state_json(config_dir: &Path, snap: &RuntimeSnapshot) {
    let imes_json: Vec<String> = snap.protected_imes.iter().map(|s| json_escape(s)).collect();
    let body = format!(
        concat!(
            "{{\n",
            "  \"running\": {},\n",
            "  \"pid\": {},\n",
            "  \"version\": {},\n",
            "  \"paused\": {},\n",
            "  \"mode\": {},\n",
            "  \"startedAt\": {},\n",
            "  \"stopCount\": {},\n",
            "  \"skippedCount\": {},\n",
            "  \"taskCount\": {},\n",
            "  \"activeFg\": {},\n",
            "  \"lastEventAt\": {},\n",
            "  \"lastStoppedPkg\": {},\n",
            "  \"lastError\": {},\n",
            "  \"protectedLauncher\": {},\n",
            "  \"protectedImes\": [{}]\n",
            "}}\n"
        ),
        snap.running,
        snap.pid,
        json_escape(snap.version),
        snap.paused,
        json_escape(&snap.mode),
        snap.started_at,
        snap.stop_count,
        snap.skipped_count,
        snap.task_count,
        json_escape(&snap.active_fg),
        snap.last_event_at,
        json_escape(&snap.last_stopped_pkg),
        json_escape(&snap.last_error),
        json_escape(&snap.protected_launcher),
        imes_json.join(",")
    );
    let _ = sys::atomic_write_nosync(&config_dir.join("state.json"), body.as_bytes(), 0o600);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_all_ascii_control_chars() {
        let dirty = "a\x00b\x08c\x1b[31md\x7fe\nf\rg\th";
        let clean = sanitize_single_line(dirty);
        assert!(!clean.chars().any(|c| (c as u32) < 0x20 || c == '\x7f'));
        assert_eq!(clean, "a b c [31md e f g h");
    }

    #[test]
    fn log_rotation_truncates_preserving_newline_boundary() {
        let dir = std::env::temp_dir().join(format!("sr_log_test_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("swipereaper.log");

        let mut big = String::new();
        for i in 0..1000 {
            big.push_str(&format!("[2026-12-02 18:00:00] [INFO] line {i:04}\n"));
        }
        fs::write(&log_path, &big).unwrap();
        rotate_log_if_needed(&log_path, 4096, 1024).unwrap();
        let after = fs::read_to_string(&log_path).unwrap();
        assert!(after.len() <= 1024);
        assert!(after.starts_with("[2026-12-02"));
        assert!(after.contains("line 0999"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_shared_lock_never_writes_logs_or_history() {
        let dir = std::env::temp_dir().join(format!("sr_log_lock_failure_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(dir.join("io.lock")).unwrap();
        fs::write(dir.join("swipereaper.log"), "keep log\n").unwrap();
        fs::write(dir.join("history.tsv"), "keep history\n").unwrap();
        Logger::new(&dir, LogLevel::Info).info("must not write without lock");
        append_history(&dir, 1, "com.example.target", "removeTask", "stopped", "ok");
        assert_eq!(fs::read_to_string(dir.join("swipereaper.log")).unwrap(), "keep log\n");
        assert_eq!(fs::read_to_string(dir.join("history.tsv")).unwrap(), "keep history\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn damaged_history_is_compacted_without_losing_recent_valid_rows() {
        let dir = std::env::temp_dir().join(format!("sr_hist_damaged_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Seed the threshold in one write; the single normal append below must
        // recover retention even when the damaged record is among the newest.
        let mut existing = Vec::new();
        for i in 0..COMPACT_HISTORY_LINES {
            let row = format!("{}\t2026-01-01 00:00:00\tcom.eg.app\tremoveTask\tstopped\tok\n", 1700000000 + i);
            existing.extend_from_slice(row.as_bytes());
        }
        existing.extend_from_slice(b"1700000400\t2026-01-01 00:00:00\tcom.eg.app\tremoveTask\tstopped\tbad\xff\n");
        fs::write(dir.join("history.tsv"), existing).unwrap();
        append_history(&dir, 1700000401, "com.eg.latest", "removeTask", "stopped", "ok");

        let history = fs::read_to_string(dir.join("history.tsv")).unwrap();
        let lines: Vec<_> = history.lines().collect();
        assert_eq!(lines.len(), MAX_HISTORY_LINES);
        assert_eq!(lines[0], "1700000202\t2026-01-01 00:00:00\tcom.eg.app\tremoveTask\tstopped\tok");
        assert!(lines[198].ends_with("\tbad\u{fffd}"));
        assert!(lines[199].starts_with("1700000401\t"));
        assert!(lines[199].contains("\tcom.eg.latest\t"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn history_and_state_json_write_cleanly() {
        let dir = std::env::temp_dir().join(format!("sr_hist_test_{}", sys::current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        for i in 0..401 {
            append_history(&dir, 1700000000 + i, "com.eg.app", "removeTask", "stopped", "ok");
        }
        let hist = fs::read_to_string(dir.join("history.tsv")).unwrap();
        let lines: Vec<_> = hist.lines().collect();
        assert_eq!(lines.len(), 200);
        assert!(lines[0].starts_with("1700000201\t"));

        let snap = RuntimeSnapshot {
            running: true,
            pid: 42,
            version: "v1.0.0",
            paused: false,
            mode: "whitelist".into(),
            started_at: 1700000000,
            stop_count: 3,
            skipped_count: 1,
            task_count: 8,
            active_fg: "com.android.launcher3".into(),
            last_event_at: 1700000010,
            last_stopped_pkg: "com.eg.app".into(),
            last_error: "".into(),
            protected_launcher: "com.android.launcher3".into(),
            protected_imes: vec!["com.google.android.inputmethod.latin".into()],
        };
        write_state_json(&dir, &snap);
        let state = fs::read_to_string(dir.join("state.json")).unwrap();
        assert!(state.contains("\"stopCount\": 3"));
        assert!(state.contains("\"protectedLauncher\": \"com.android.launcher3\""));

        // Logger::write_line creates swipereaper.log with 0o600 and rejects symlinks.
        let log = Logger::new(&dir, LogLevel::Info);
        log.info("hello\x1bworld");
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.join("swipereaper.log"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }
}
