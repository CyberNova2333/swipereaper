//! Minimal ABI-safe POSIX FFI, signal handling, inotify config watch, and timeout command runner.

#[cfg(not(all(
    any(target_os = "linux", target_os = "android"),
    any(target_arch = "aarch64", target_arch = "x86_64")
)))]
compile_error!("sys.rs POSIX/Bionic/glibc ABI constants require 64-bit x86_64 or aarch64 Linux/Android");

use std::ffi::{c_void, CString};
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

// Verified against glibc x86_64 and Android NDK r27 aarch64-linux-android26 headers.
const O_NONBLOCK_FLAG: i32 = 0x800;
const O_CLOEXEC_FLAG: i32 = 0x80000;
#[cfg(target_arch = "aarch64")]
pub const O_NOFOLLOW_FLAG: i32 = 0o100000; // 0x8000 on ARM64 (0x10000 is O_DIRECT!)
#[cfg(target_arch = "x86_64")]
pub const O_NOFOLLOW_FLAG: i32 = 0o400000; // 0x20000 on x86_64

const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;

const IN_NONBLOCK: i32 = 0x800;
const IN_CLOEXEC: i32 = 0x80000;
const IN_ATTRIB: u32 = 0x4;
const IN_CLOSE_WRITE: u32 = 0x8;
const IN_MOVED_FROM: u32 = 0x40;
const IN_MOVED_TO: u32 = 0x80;
const IN_CREATE: u32 = 0x100;
const IN_DELETE: u32 = 0x200;
const IN_DELETE_SELF: u32 = 0x400;
const IN_MOVE_SELF: u32 = 0x800;
const IN_Q_OVERFLOW: u32 = 0x4000;
const IN_IGNORED: u32 = 0x8000;

const POLLIN: i16 = 0x1;
const POLLERR: i16 = 0x8;
const POLLHUP: i16 = 0x10;
const POLLNVAL: i16 = 0x20;

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;

pub const SIG_DFL: usize = 0;
pub const SIG_IGN: usize = 1;
const SIG_ERR: usize = usize::MAX;
const SA_RESTART: i32 = 0x1000_0000;

pub const SIGHUP: i32 = 1;
pub const SIGINT: i32 = 2;
pub const SIGKILL: i32 = 9;
pub const SIGUSR1: i32 = 10;
pub const SIGPIPE: i32 = 13;
pub const SIGTERM: i32 = 15;

const EINTR: i32 = 4;
const EAGAIN: i32 = 11;

static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static RELOAD_REQUESTED: AtomicBool = AtomicBool::new(false);
static TOGGLE_PAUSE_REQUESTED: AtomicBool = AtomicBool::new(false);
static WAKE_PIPE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[repr(C)]
#[derive(Clone, Copy)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InotifyEvent {
    wd: i32,
    mask: u32,
    cookie: u32,
    len: u32,
}

#[cfg(target_os = "android")]
#[repr(C)]
#[derive(Clone, Copy)]
struct SigAction {
    sa_flags: i32,
    sa_handler: usize,
    sa_mask: u64,
    sa_restorer: usize,
}

#[cfg(not(target_os = "android"))]
#[repr(C)]
#[derive(Clone, Copy)]
struct SigAction {
    sa_handler: usize,
    sa_mask: [u64; 16],
    sa_flags: i32,
    sa_restorer: usize,
}

extern "C" {
    fn getpid() -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
    fn flock(fd: i32, operation: i32) -> i32;
    fn sigaction(sig: i32, act: *const SigAction, oldact: *mut SigAction) -> i32;
    fn pipe2(fds: *mut i32, flags: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn inotify_init1(flags: i32) -> i32;
    fn inotify_add_watch(fd: i32, pathname: *const u8, mask: u32) -> i32;
    fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    fn time(tloc: *mut i64) -> i64;
    fn localtime_r(timep: *const i64, result: *mut u64) -> *mut u64;
    fn strftime(s: *mut u8, max: usize, format: *const u8, tm: *const u64) -> usize;
    #[cfg(target_os = "android")]
    fn __errno() -> *mut i32;
    #[cfg(not(target_os = "android"))]
    fn __errno_location() -> *mut i32;
}

#[inline]
unsafe fn errno_ptr() -> *mut i32 {
    #[cfg(target_os = "android")]
    {
        __errno()
    }
    #[cfg(not(target_os = "android"))]
    {
        __errno_location()
    }
}

extern "C" fn handle_signal(sig: i32) {
    // Preserve thread-local errno across async signal execution.
    let saved_errno = unsafe { *errno_ptr() };
    match sig {
        SIGTERM | SIGINT => SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst),
        SIGHUP => RELOAD_REQUESTED.store(true, Ordering::SeqCst),
        SIGUSR1 => TOGGLE_PAUSE_REQUESTED.store(true, Ordering::SeqCst),
        _ => {}
    }
    let wfd = WAKE_PIPE_WRITE_FD.load(Ordering::Acquire);
    if wfd >= 0 {
        let byte: u8 = 1;
        // POSIX async-signal-safe write on nonblocking self-pipe.
        unsafe {
            let _ = write(wfd, (&byte as *const u8).cast::<c_void>(), 1);
        }
    }
    unsafe {
        *errno_ptr() = saved_errno;
    }
}

pub fn current_pid() -> i32 {
    unsafe { getpid() }
}

pub fn send_signal(pid: i32, sig: i32) -> io::Result<()> {
    if pid <= 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid pid"));
    }
    let rc = unsafe { kill(pid, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn is_pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    let rc = unsafe { kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    // EPERM (1) means process exists even if signaling is denied.
    io::Error::last_os_error().raw_os_error() == Some(1)
}

pub fn flock_exclusive_nonblocking(fd: RawFd) -> io::Result<()> {
    let rc = unsafe { flock(fd, LOCK_EX | LOCK_NB) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn flock_exclusive_blocking(fd: RawFd) -> io::Result<()> {
    loop {
        let rc = unsafe { flock(fd, LOCK_EX) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(EINTR) {
            continue;
        }
        return Err(err);
    }
}

pub fn request_shutdown() {
    SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
    notify_wake_pipe();
}

pub fn is_shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::Acquire)
}

pub fn take_reload_requested() -> bool {
    RELOAD_REQUESTED.swap(false, Ordering::AcqRel)
}

pub fn take_toggle_pause_requested() -> bool {
    TOGGLE_PAUSE_REQUESTED.swap(false, Ordering::AcqRel)
}

pub fn notify_wake_pipe() {
    let wfd = WAKE_PIPE_WRITE_FD.load(Ordering::Acquire);
    if wfd >= 0 {
        let byte: u8 = 1;
        unsafe {
            let _ = write(wfd, (&byte as *const u8).cast::<c_void>(), 1);
        }
    }
}

pub struct WakePipe {
    read_fd: RawFd,
    write_fd: RawFd,
}

impl WakePipe {
    pub fn as_raw_fd(&self) -> RawFd {
        self.read_fd
    }

    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            let n = unsafe { read(self.read_fd, buf.as_mut_ptr().cast::<c_void>(), buf.len()) };
            if n > 0 {
                continue;
            }
            if n < 0 && io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                continue;
            }
            break;
        }
    }

    /// Blocks until signaled via wake pipe without spinning.
    pub fn wait_forever(&self) -> io::Result<()> {
        let mut pfd = PollFd {
            fd: self.read_fd,
            events: POLLIN,
            revents: 0,
        };
        let rc = unsafe { poll(&mut pfd, 1, -1) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(EINTR) {
                return Ok(());
            }
            return Err(err);
        }
        if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0 && (pfd.revents & POLLIN) == 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("wake pipe poll error revents={:#x}", pfd.revents),
            ));
        }
        if (pfd.revents & POLLIN) != 0 {
            self.drain();
        }
        Ok(())
    }
}

impl Drop for WakePipe {
    fn drop(&mut self) {
        WAKE_PIPE_WRITE_FD.store(-1, Ordering::Release);
        unsafe {
            close(self.read_fd);
            close(self.write_fd);
        }
    }
}

fn set_fd_nonblock(fd: RawFd) -> io::Result<()> {
    unsafe {
        let fl_flags = fcntl(fd, F_GETFL);
        if fl_flags < 0 || fcntl(fd, F_SETFL, fl_flags | O_NONBLOCK_FLAG) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn make_sigaction(handler: usize, flags: i32) -> SigAction {
    #[cfg(target_os = "android")]
    {
        SigAction {
            sa_flags: flags,
            sa_handler: handler,
            sa_mask: 0,
            sa_restorer: 0,
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        SigAction {
            sa_handler: handler,
            sa_mask: [0u64; 16],
            sa_flags: flags,
            sa_restorer: 0,
        }
    }
}

fn install_sigaction(sig: i32, handler: usize, flags: i32) -> io::Result<()> {
    if handler == SIG_ERR {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid signal handler"));
    }
    let act = make_sigaction(handler, flags);
    let rc = unsafe { sigaction(sig, &act as *const SigAction, std::ptr::null_mut()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn install_signal_handlers() -> io::Result<WakePipe> {
    let mut fds = [-1i32; 2];
    if unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK_FLAG | O_CLOEXEC_FLAG) } != 0 {
        return Err(io::Error::last_os_error());
    }

    WAKE_PIPE_WRITE_FD.store(fds[1], Ordering::Release);
    let handler_addr = handle_signal as *const () as usize;
    let res = install_sigaction(SIGPIPE, SIG_IGN, 0)
        .and_then(|_| install_sigaction(SIGTERM, handler_addr, SA_RESTART))
        .and_then(|_| install_sigaction(SIGINT, handler_addr, SA_RESTART))
        .and_then(|_| install_sigaction(SIGHUP, handler_addr, SA_RESTART))
        .and_then(|_| install_sigaction(SIGUSR1, handler_addr, SA_RESTART));

    if let Err(err) = res {
        WAKE_PIPE_WRITE_FD.store(-1, Ordering::Release);
        unsafe {
            close(fds[0]);
            close(fds[1]);
        }
        return Err(err);
    }

    Ok(WakePipe {
        read_fd: fds[0],
        write_fd: fds[1],
    })
}

pub fn uninstall_signal_handlers() {
    WAKE_PIPE_WRITE_FD.store(-1, Ordering::Release);
    let _ = install_sigaction(SIGTERM, SIG_DFL, 0);
    let _ = install_sigaction(SIGINT, SIG_DFL, 0);
    let _ = install_sigaction(SIGHUP, SIG_DFL, 0);
    let _ = install_sigaction(SIGUSR1, SIG_DFL, 0);
}

pub struct InotifyWatcher {
    fd: RawFd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchPollResult {
    pub inotify_hit: bool,
    pub wake_hit: bool,
    pub needs_rewatch: bool,
}

impl InotifyWatcher {
    pub fn watch_dir(path: &Path) -> io::Result<Self> {
        let c_path = CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let fd = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mask = IN_CLOSE_WRITE
            | IN_MOVED_FROM
            | IN_MOVED_TO
            | IN_CREATE
            | IN_DELETE
            | IN_ATTRIB
            | IN_DELETE_SELF
            | IN_MOVE_SELF;
        let wd = unsafe { inotify_add_watch(fd, c_path.as_ptr() as *const u8, mask) };
        if wd < 0 {
            let err = io::Error::last_os_error();
            unsafe {
                close(fd);
            }
            return Err(err);
        }
        Ok(Self { fd })
    }

    pub fn wait_event_filtered(
        &self,
        wake_pipe: &WakePipe,
        timeout_ms: i32,
        watched_names: &[&str],
    ) -> io::Result<WatchPollResult> {
        let mut pfds = [
            PollFd {
                fd: self.fd,
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: wake_pipe.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            },
        ];
        let rc = unsafe { poll(pfds.as_mut_ptr(), pfds.len(), timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(EINTR) {
                return Ok(WatchPollResult {
                    inotify_hit: false,
                    wake_hit: true,
                    needs_rewatch: false,
                });
            }
            return Err(err);
        }
        if rc == 0 {
            return Ok(WatchPollResult {
                inotify_hit: false,
                wake_hit: false,
                needs_rewatch: false,
            });
        }
        if (pfds[0].revents & (POLLERR | POLLHUP | POLLNVAL)) != 0 && (pfds[0].revents & POLLIN) == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("inotify poll error revents={:#x}", pfds[0].revents),
            ));
        }
        if (pfds[1].revents & (POLLERR | POLLHUP | POLLNVAL)) != 0 && (pfds[1].revents & POLLIN) == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("wake pipe poll error revents={:#x}", pfds[1].revents),
            ));
        }
        let inotify_ready = (pfds[0].revents & POLLIN) != 0;
        let wake_ready = (pfds[1].revents & POLLIN) != 0;
        let (inotify_hit, needs_rewatch) = if inotify_ready {
            self.drain_matching(watched_names)
        } else {
            (false, false)
        };
        if wake_ready {
            wake_pipe.drain();
        }
        Ok(WatchPollResult {
            inotify_hit,
            wake_hit: wake_ready,
            needs_rewatch,
        })
    }

    fn drain_matching(&self, watched_names: &[&str]) -> (bool, bool) {
        let mut aligned_buf = [0u64; 512];
        let buf_ptr = aligned_buf.as_mut_ptr().cast::<u8>();
        let buf_len = aligned_buf.len() * std::mem::size_of::<u64>();
        let mut matched = false;
        let mut needs_rewatch = false;

        loop {
            let n = unsafe { read(self.fd, buf_ptr.cast::<c_void>(), buf_len) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(EINTR) {
                    continue;
                }
                break;
            }
            if n == 0 {
                break;
            }
            let total = n as usize;
            let bytes = unsafe { std::slice::from_raw_parts(buf_ptr, total) };
            let ev_size = std::mem::size_of::<InotifyEvent>();
            let mut offset = 0usize;
            while offset + ev_size <= total {
                let ev = unsafe {
                    std::ptr::read_unaligned(bytes.as_ptr().add(offset).cast::<InotifyEvent>())
                };
                let name_start = offset + ev_size;
                let name_end = name_start.saturating_add(ev.len as usize).min(total);
                if (ev.mask & (IN_IGNORED | IN_DELETE_SELF | IN_MOVE_SELF)) != 0 {
                    needs_rewatch = true;
                    matched = true;
                } else if (ev.mask & IN_Q_OVERFLOW) != 0 || ev.len == 0 {
                    matched = true;
                } else if name_end > name_start {
                    let raw_name = &bytes[name_start..name_end];
                    let nul = raw_name
                        .iter()
                        .position(|&b| b == 0)
                        .unwrap_or(raw_name.len());
                    if let Ok(name) = std::str::from_utf8(&raw_name[..nul]) {
                        if watched_names.contains(&name) {
                            matched = true;
                        }
                    }
                }
                offset = name_end;
            }
        }

        (matched, needs_rewatch)
    }
}

impl Drop for InotifyWatcher {
    fn drop(&mut self) {
        unsafe {
            close(self.fd);
        }
    }
}

pub fn unix_epoch_secs() -> u64 {
    let t = unsafe { time(std::ptr::null_mut()) };
    if t > 0 {
        t as u64
    } else {
        0
    }
}

pub fn format_local_timestamp() -> String {
    let now = unsafe { time(std::ptr::null_mut()) };
    // Opaque 128-byte aligned buffer avoids struct tm ABI assumptions across libcs.
    let mut tm_buf = [0u64; 16];
    let mut out = [0u8; 32];
    let fmt = b"%Y-%m-%d %H:%M:%S\0";
    unsafe {
        if localtime_r(&now, tm_buf.as_mut_ptr()).is_null() {
            return format!("{now}");
        }
        let len = strftime(out.as_mut_ptr(), out.len(), fmt.as_ptr(), tm_buf.as_ptr());
        if len == 0 {
            return format!("{now}");
        }
        String::from_utf8_lossy(&out[..len]).into_owned()
    }
}

/// Returns current local wall-clock seconds within year and (month, day) via POSIX localtime_r/strftime.
pub fn current_local_mmdd_hhmmss() -> Option<(u32, u32, u32, u32, u32)> {
    let now = unsafe { time(std::ptr::null_mut()) };
    let mut tm_buf = [0u64; 16];
    let mut out = [0u8; 24];
    let fmt = b"%m-%d %H:%M:%S\0";
    let s = unsafe {
        if localtime_r(&now, tm_buf.as_mut_ptr()).is_null() {
            return None;
        }
        let len = strftime(out.as_mut_ptr(), out.len(), fmt.as_ptr(), tm_buf.as_ptr());
        if len < 14 {
            return None;
        }
        std::str::from_utf8(&out[..len]).ok()?
    };
    parse_mmdd_hhmmss(s)
}

pub fn parse_mmdd_hhmmss(s: &str) -> Option<(u32, u32, u32, u32, u32)> {
    let (md, hms) = s.trim().split_once(' ')?;
    let (m_str, d_str) = md.split_once('-')?;
    let hms_main = hms.split('.').next().unwrap_or(hms);
    let mut parts = hms_main.split(':');
    let hh = parts.next()?.parse::<u32>().ok()?;
    let mm = parts.next()?.parse::<u32>().ok()?;
    let ss = parts.next()?.parse::<u32>().ok()?;
    let mon = m_str.parse::<u32>().ok()?;
    let day = d_str.parse::<u32>().ok()?;
    if (1..=12).contains(&mon) && (1..=31).contains(&day) && hh < 24 && mm < 60 && ss < 60 {
        Some((mon, day, hh, mm, ss))
    } else {
        None
    }
}

pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing symlink config dir: {}", path.display()),
            ));
        }
    }
    fs::create_dir_all(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o700))?;
    Ok(())
}

pub fn open_append_nofollow(path: &Path, mode: u32) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(mode)
        .custom_flags(O_NOFOLLOW_FLAG)
        .open(path)?;
    Ok(file)
}

pub fn atomic_write(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    atomic_write_opt(path, content, mode, true)
}

pub fn atomic_write_nosync(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    atomic_write_opt(path, content, mode, false)
}

fn atomic_write_opt(path: &Path, content: &[u8], mode: u32, sync: bool) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("tmp");
    let pid = current_pid();

    let mut tmp_path = None;
    let mut file = None;
    for _ in 0..16 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let cand = parent.join(format!(".{name}.tmp.{pid}.{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(O_NOFOLLOW_FLAG)
            .open(&cand)
        {
            Ok(f) => {
                tmp_path = Some(cand);
                file = Some(f);
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }

    let tmp_path = tmp_path.ok_or_else(|| {
        io::Error::new(io::ErrorKind::AlreadyExists, "failed to create unique temp file")
    })?;
    let mut file = file.unwrap();

    let write_res = (|| -> io::Result<()> {
        file.set_permissions(Permissions::from_mode(mode))?;
        file.write_all(content)?;
        if sync {
            file.sync_all()?;
        }
        Ok(())
    })();

    if let Err(err) = write_res {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

pub struct CmdOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
}

fn read_nonblocking_append(
    fd: RawFd,
    buf: &mut Vec<u8>,
    max_bytes: usize,
    deadline: Instant,
    truncated: &mut bool,
) -> io::Result<bool> {
    let mut chunk = [0u8; 4096];
    let mut iterations = 0usize;
    loop {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "command output exceeded timeout",
            ));
        }
        let n = unsafe { read(fd, chunk.as_mut_ptr().cast::<c_void>(), chunk.len()) };
        if n > 0 {
            let take = max_bytes.saturating_sub(buf.len()).min(n as usize);
            if take < n as usize {
                *truncated = true;
            }
            if take > 0 {
                buf.extend_from_slice(&chunk[..take]);
            }
            iterations += 1;
            if iterations >= 32 {
                // Yield back to outer poll loop so both pipes and deadline stay responsive.
                return Ok(false);
            }
        } else if n == 0 {
            return Ok(true);
        } else {
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(EAGAIN) => return Ok(false),
                Some(EINTR) => continue,
                _ => return Err(err),
            }
        }
    }
}

fn terminate_command_tree(child: &mut std::process::Child) {
    // Each bounded command leads its own process group, including shell wrappers.
    // Kill the group before reaping its leader so late descendants cannot act.
    unsafe { let _ = kill(-(child.id() as i32), SIGKILL); }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn run_command_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<CmdOutput, String> {
    let mut child = Command::new(program)
        .process_group(0)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn {program} failed: {e}"))?;

    let stdout_pipe = match child.stdout.take() {
        Some(p) => p,
        None => {
            terminate_command_tree(&mut child);
            return Err(format!("{program}: missing stdout pipe"));
        }
    };
    let stderr_pipe = match child.stderr.take() {
        Some(p) => p,
        None => {
            terminate_command_tree(&mut child);
            return Err(format!("{program}: missing stderr pipe"));
        }
    };

    let out_fd = stdout_pipe.as_raw_fd();
    let err_fd = stderr_pipe.as_raw_fd();
    if let Err(e) = set_fd_nonblock(out_fd).and_then(|_| set_fd_nonblock(err_fd)) {
        terminate_command_tree(&mut child);
        return Err(format!("{program}: failed to set O_NONBLOCK: {e}"));
    }

    let mut out_buf = Vec::new();
    let mut err_buf = Vec::new();
    let mut out_eof = false;
    let mut err_eof = false;
    let mut stdout_truncated = false;
    let mut stderr_truncated = false;
    let deadline = Instant::now() + timeout;

    while !out_eof || !err_eof {
        let now = Instant::now();
        if now >= deadline {
            terminate_command_tree(&mut child);
            return Err(format!("{program} timed out after {}ms", timeout.as_millis()));
        }
        let rem_ms = deadline
            .saturating_duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as i32;

        let mut pfds = [
            PollFd {
                fd: if out_eof { -1 } else { out_fd },
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: if err_eof { -1 } else { err_fd },
                events: POLLIN,
                revents: 0,
            },
        ];

        let rc = unsafe { poll(pfds.as_mut_ptr(), pfds.len(), rem_ms.max(1)) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(EINTR) {
                continue;
            }
            terminate_command_tree(&mut child);
            return Err(format!("{program} poll error: {err}"));
        }
        if rc == 0 {
            continue;
        }

        if !out_eof && pfds[0].revents != 0 {
            match read_nonblocking_append(out_fd, &mut out_buf, max_stdout_bytes, deadline, &mut stdout_truncated) {
                Ok(eof) => out_eof = eof,
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    terminate_command_tree(&mut child);
                    return Err(format!("{program} timed out after {}ms", timeout.as_millis()));
                }
                Err(err) => {
                    terminate_command_tree(&mut child);
                    return Err(format!("{program} stdout read failed: {err}"));
                }
            }
        }
        if !err_eof && pfds[1].revents != 0 {
            match read_nonblocking_append(err_fd, &mut err_buf, 8192, deadline, &mut stderr_truncated) {
                Ok(eof) => err_eof = eof,
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    terminate_command_tree(&mut child);
                    return Err(format!("{program} timed out after {}ms", timeout.as_millis()));
                }
                Err(err) => {
                    terminate_command_tree(&mut child);
                    return Err(format!("{program} stderr read failed: {err}"));
                }
            }
        }
    }

    drop(stdout_pipe);
    drop(stderr_pipe);

    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    terminate_command_tree(&mut child);
                    return Err(format!("{program} wait timed out after {}ms", timeout.as_millis()));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                terminate_command_tree(&mut child);
                return Err(format!("{program} wait failed: {e}"));
            }
        }
    };

    Ok(CmdOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out_buf).into_owned(),
        stderr: String::from_utf8_lossy(&err_buf).into_owned(),
        stdout_truncated,
    })
}

/// Only complete, successful command output may authorize a destructive action.
pub fn run_command_complete(
    program: &str,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<CmdOutput, String> {
    let output = run_command_timeout(program, args, timeout, max_stdout_bytes)?;
    if output.exit_code != 0 {
        return Err(format!("{program} exit={}: {}", output.exit_code, output.stderr.trim()));
    }
    if output.stdout_truncated {
        return Err(format!("{program} output exceeded {max_stdout_bytes} bytes"));
    }
    Ok(output)
}

/// Opens and retains the daemon singleton flock handle until process exit.
pub fn acquire_lock_file(path: &Path) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW_FLAG)
        .open(path)?;
    file.set_permissions(Permissions::from_mode(0o600))?;
    flock_exclusive_nonblocking(file.as_raw_fd())?;
    let mut existing = String::new();
    let _ = file.read_to_string(&mut existing);
    file.set_len(0)?;
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    writeln!(file, "{}", current_pid())?;
    file.flush()?;
    Ok(file)
}

/// Acquires an exclusive advisory flock (blocking with EINTR retry) on `path`.
pub fn acquire_advisory_flock_blocking(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW_FLAG)
        .open(path)?;
    let _ = file.set_permissions(Permissions::from_mode(0o600));
    flock_exclusive_blocking(file.as_raw_fd())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::Mutex;

    // Avoid fork() before execve() inheriting an O_CLOEXEC flock fd from a sibling test thread.
    static TEST_PROC_GUARD: Mutex<()> = Mutex::new(());

    #[test]
    fn format_timestamp_has_expected_shape() {
        let ts = format_local_timestamp();
        assert_eq!(ts.len(), 19, "unexpected timestamp: {ts}");
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[7..8], "-");
        assert_eq!(&ts[10..11], " ");
        assert_eq!(&ts[13..14], ":");
        assert_eq!(&ts[16..17], ":");
        assert!(current_local_mmdd_hhmmss().is_some());
    }

    #[test]
    fn run_command_timeout_captures_output_and_enforces_timeout() {
        let _g = TEST_PROC_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let ok = run_command_timeout("/bin/sh", &["-c", "echo hello; echo err >&2"], Duration::from_secs(2), 4096)
            .expect("command should succeed");
        assert_eq!(ok.exit_code, 0);
        assert_eq!(ok.stdout.trim(), "hello");
        assert_eq!(ok.stderr.trim(), "err");

        let timed_out = run_command_timeout("/bin/sh", &["-c", "sleep 2"], Duration::from_millis(80), 4096);
        assert!(timed_out.is_err());

        // Continuous high-throughput output must still trip deadline instead of looping forever in read().
        let flood = run_command_timeout(
            "/bin/sh",
            &["-c", "yes 0123456789abcdef 2>/dev/null || true"],
            Duration::from_millis(80),
            4096,
        );
        assert!(flood.is_err(), "expected flood command to time out");
    }

    #[test]
    fn command_timeout_terminates_descendants_too() {
        let _g = TEST_PROC_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let pid_file = std::env::temp_dir().join(format!("sr_descendant_{}.pid", current_pid()));
        let result = run_command_timeout(
            "/bin/sh", &["-c", "sleep 30 & printf '%s' \"$!\" > \"$1\"; wait", "sh", pid_file.to_str().unwrap()],
            Duration::from_millis(100), 4096,
        );
        assert!(result.is_err());
        let pid = fs::read_to_string(&pid_file).unwrap().parse::<i32>().unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let running = fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok().is_some_and(|s| s.rsplit_once(") ").is_some_and(|(_, rest)| !rest.starts_with('Z')));
        // Always clean up the baseline's leaked test child before asserting.
        if running { let _ = send_signal(pid, SIGKILL); }
        let _ = fs::remove_file(pid_file);
        assert!(!running, "a timed-out command must not leave its child running");
    }

    #[test]
    fn protection_queries_reject_failure_and_incomplete_output() {
        let _g = TEST_PROC_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let failed = run_command_complete("/bin/sh", &["-c", "printf partial; exit 1"], Duration::from_secs(2), 32);
        assert!(failed.is_err());
        let clipped = run_command_complete("/bin/sh", &["-c", "printf 123456789"], Duration::from_secs(2), 8);
        assert!(clipped.is_err());
        let exact = run_command_complete("/bin/sh", &["-c", "printf 12345678"], Duration::from_secs(2), 8).unwrap();
        assert_eq!(exact.stdout, "12345678");
        assert!(!exact.stdout_truncated);
    }

    #[test]
    fn atomic_write_replaces_target_cleanly() {
        let dir = std::env::temp_dir().join(format!("sr_sys_test_{}", current_pid()));
        let _ = fs::remove_dir_all(&dir);
        ensure_private_dir(&dir).unwrap();
        let target = dir.join("state.json");
        atomic_write(&target, b"{\"v\":1}\n", 0o600).unwrap();
        atomic_write_nosync(&target, b"{\"v\":2}\n", 0o600).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"v\":2}\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_file_prevents_concurrent_lock_and_rejects_symlink() {
        let _g = TEST_PROC_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("sr_lock_test_{}", current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let lock_path = dir.join("daemon.lock");
        let _held = acquire_lock_file(&lock_path).unwrap();
        let second = acquire_lock_file(&lock_path);
        assert!(second.is_err());
        drop(_held);
        let reacquired = acquire_lock_file(&lock_path);
        assert!(reacquired.is_ok(), "reacquire failed: {:?}", reacquired.err());
        drop(reacquired);

        let victim = dir.join("victim.txt");
        fs::write(&victim, "untouched").unwrap();
        let sym_lock = dir.join("sym.lock");
        symlink(&victim, &sym_lock).unwrap();
        assert!(acquire_lock_file(&sym_lock).is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "untouched");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inotify_filters_unrelated_files_and_detects_watched() {
        let dir = std::env::temp_dir().join(format!("sr_ino_test_{}", current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let watcher = InotifyWatcher::watch_dir(&dir).unwrap();
        let mut fds = [-1i32; 2];
        assert_eq!(unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK_FLAG | O_CLOEXEC_FLAG) }, 0);
        let wake = WakePipe { read_fd: fds[0], write_fd: fds[1] };

        fs::write(dir.join("state.json"), "{}").unwrap();
        let res1 = watcher
            .wait_event_filtered(&wake, 50, &["config.conf", "paused"])
            .unwrap();
        assert!(!res1.inotify_hit, "state.json should not trigger reload");

        fs::write(dir.join("config.conf"), "MODE=blacklist\n").unwrap();
        let res2 = watcher
            .wait_event_filtered(&wake, 100, &["config.conf", "paused"])
            .unwrap();
        assert!(res2.inotify_hit, "config.conf should trigger reload");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inotify_observes_pending_directory_move_out_commit() {
        let dir = std::env::temp_dir().join(format!("sr_ino_list_commit_{}", current_pid()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".lists.pending")).unwrap();
        let watcher = InotifyWatcher::watch_dir(&dir).unwrap();
        let mut fds = [-1i32; 2];
        assert_eq!(unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK_FLAG | O_CLOEXEC_FLAG) }, 0);
        let wake = WakePipe { read_fd: fds[0], write_fd: fds[1] };
        fs::rename(dir.join(".lists.pending"), dir.join(".lists.stage.done")).unwrap();
        let event = watcher.wait_event_filtered(&wake, 100, &[".lists.pending"]).unwrap();
        assert!(event.inotify_hit, "atomic pending move-out must trigger a reload without HUP");
        assert!(!event.needs_rewatch);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_private_dir_sets_0700_and_rejects_symlink() {
        let base = std::env::temp_dir().join(format!("sr_dir_test_{}", current_pid()));
        let _ = fs::remove_dir_all(&base);
        let real_dir = base.join("real");
        ensure_private_dir(&real_dir).unwrap();
        let mode = fs::metadata(&real_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);

        let sym_dir = base.join("sym");
        symlink(&real_dir, &sym_dir).unwrap();
        assert!(ensure_private_dir(&sym_dir).is_err());

        let io_lock = real_dir.join("io.lock");
        let f = acquire_advisory_flock_blocking(&io_lock).unwrap();
        drop(f);
        let _ = fs::remove_dir_all(&base);
    }
}
