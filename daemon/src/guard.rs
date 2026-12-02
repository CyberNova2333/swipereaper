//! Hardcoded safety guards, dynamic launcher/IME/root-manager discovery, and multi-user third-party classification.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::config::{is_valid_package_name, Config, WorkMode};
use crate::events::extract_package_from_component;
use crate::sys::run_command_timeout;

const CORE_PROTECTED_EXACT: &[&str] = &[
    "android",
    "com.android.systemui",
    "com.android.phone",
    "com.android.settings",
    "com.google.android.gms",
    "com.android.shell",
    "com.android.nfc",
    "com.android.bluetooth",
    "com.android.se",
    "com.android.networkstack",
    "com.android.permissioncontroller",
    "com.google.android.permissioncontroller",
    "com.android.packageinstaller",
    "com.google.android.packageinstaller",
    // Root managers & module frameworks
    "com.topjohnwu.magisk",
    "io.github.vvb2060.magisk",
    "io.github.huskydg.magisk",
    "me.weishu.kernelsu",
    "com.rifsxd.ksunext",
    "com.sukisu.ultra",
    "com.resukisu.ultra",
    "me.bmax.apatch",
    "com.dergoogler.mmrl",
    "com.dergoogler.mmrl.wx",
    "io.github.a13e300.ksuwebui",
    "org.lsposed.manager",
];

const CORE_PROTECTED_PREFIXES: &[&str] = &[
    "com.android.providers.",
    "com.android.server.",
    "com.android.internal.",
    "com.google.android.providers.",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    CoreProtected,
    DefaultLauncher,
    ActiveIme,
    Whitelisted,
    NotBlacklisted,
    SystemAppProtected,
}

impl SkipReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            SkipReason::CoreProtected => "core-protected",
            SkipReason::DefaultLauncher => "default-launcher",
            SkipReason::ActiveIme => "active-ime",
            SkipReason::Whitelisted => "whitelisted",
            SkipReason::NotBlacklisted => "not-blacklisted",
            SkipReason::SystemAppProtected => "system-app-protected",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopDecision {
    Allow,
    Skip(SkipReason),
}

#[derive(Debug, Clone, Default)]
pub struct DynamicProtection {
    pub default_launcher: Option<String>,
    pub other_launchers: HashSet<String>,
    pub active_imes: HashSet<String>,
    pub protected_managers: HashSet<String>,
}

pub fn is_hardcoded_core_protected(pkg: &str) -> bool {
    if CORE_PROTECTED_EXACT.contains(&pkg) {
        return true;
    }
    CORE_PROTECTED_PREFIXES
        .iter()
        .any(|prefix| pkg.starts_with(prefix))
}

pub fn evaluate_stop_decision(
    pkg: &str,
    config: &Config,
    whitelist: &HashSet<String>,
    blacklist: &HashSet<String>,
    dynamic: &DynamicProtection,
    is_third_party: bool,
) -> StopDecision {
    if is_hardcoded_core_protected(pkg) || dynamic.protected_managers.contains(pkg) {
        return StopDecision::Skip(SkipReason::CoreProtected);
    }
    if dynamic.default_launcher.as_deref() == Some(pkg) || dynamic.other_launchers.contains(pkg) {
        return StopDecision::Skip(SkipReason::DefaultLauncher);
    }
    if dynamic.active_imes.contains(pkg) {
        return StopDecision::Skip(SkipReason::ActiveIme);
    }

    match config.mode {
        WorkMode::Whitelist => {
            if whitelist.contains(pkg) {
                return StopDecision::Skip(SkipReason::Whitelisted);
            }
            if is_third_party {
                StopDecision::Allow
            } else if config.allow_system_apps && blacklist.contains(pkg) {
                StopDecision::Allow
            } else {
                StopDecision::Skip(SkipReason::SystemAppProtected)
            }
        }
        WorkMode::Blacklist => {
            if !blacklist.contains(pkg) {
                return StopDecision::Skip(SkipReason::NotBlacklisted);
            }
            if is_third_party || config.allow_system_apps {
                StopDecision::Allow
            } else {
                StopDecision::Skip(SkipReason::SystemAppProtected)
            }
        }
    }
}

pub fn parse_resolved_launcher(output: &str) -> Option<String> {
    for raw_line in output.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || line.starts_with("priority=") || line.starts_with("No ") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("Launcher:") {
            line = rest.trim();
        }
        if let Some(rest) = line.strip_prefix("ComponentInfo{") {
            line = rest.trim_end_matches('}').trim();
        }
        if line.contains("ResolverActivity") || line.contains("FallbackHome") {
            continue;
        }
        if let Some(pkg) = extract_package_from_component(line) {
            if pkg == "android" || pkg == "com.android.settings" {
                continue;
            }
            return Some(pkg);
        }
    }
    None
}

pub fn parse_ime_packages(default_ime: &str, enabled_imes: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for raw in std::iter::once(default_ime).chain(enabled_imes.split(':')) {
        let comp = raw.split(';').next().unwrap_or("").trim();
        if comp.is_empty() || comp.eq_ignore_ascii_case("null") {
            continue;
        }
        if let Some(pkg) = extract_package_from_component(comp) {
            set.insert(pkg);
        }
    }
    set
}

pub fn parse_pm_list_packages(output: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let pkg = trimmed.strip_prefix("package:").unwrap_or(trimmed).trim();
        if is_valid_package_name(pkg) {
            set.insert(pkg.to_string());
        }
    }
    set
}

pub fn parse_pm_list_users(output: &str) -> Vec<i32> {
    let mut users = Vec::new();
    for line in output.lines() {
        if let Some(idx) = line.find("UserInfo{") {
            let rest = &line[idx + "UserInfo{".len()..];
            if let Some(id_str) = rest.split(':').next() {
                if let Ok(uid) = id_str.trim().parse::<i32>() {
                    if uid >= 0 && !users.contains(&uid) {
                        users.push(uid);
                    }
                }
            }
        }
    }
    if users.is_empty() {
        users.push(0);
    }
    users
}

pub fn parse_magisk_requester_output(output: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    for raw in output.lines() {
        let trimmed = raw.trim();
        let val = trimmed
            .strip_prefix("value=")
            .unwrap_or(trimmed)
            .trim()
            .trim_matches(|c| c == '\'' || c == '"');
        if is_valid_package_name(val) {
            set.insert(val.to_string());
        }
    }
    set
}

struct DynamicCacheInner {
    data: DynamicProtection,
    refreshed_at: Option<Instant>,
    last_attempt_at: Option<Instant>,
}

struct ThirdPartyCacheInner {
    by_user: HashMap<i32, HashSet<String>>,
    any_user: HashSet<String>,
    refreshed_at: Option<Instant>,
    negative_miss_at: HashMap<(i32, String), Instant>,
}

pub struct GuardState {
    dynamic: RwLock<DynamicCacheInner>,
    third_party: RwLock<ThirdPartyCacheInner>,
    refresh_lock: Mutex<()>,
}

impl GuardState {
    pub fn new() -> Self {
        Self {
            dynamic: RwLock::new(DynamicCacheInner {
                data: DynamicProtection::default(),
                refreshed_at: None,
                last_attempt_at: None,
            }),
            third_party: RwLock::new(ThirdPartyCacheInner {
                by_user: HashMap::new(),
                any_user: HashSet::new(),
                refreshed_at: None,
                negative_miss_at: HashMap::new(),
            }),
            refresh_lock: Mutex::new(()),
        }
    }

    #[cfg(test)]
    pub fn new_preloaded_for_test(third_party_pkgs: &[&str]) -> Self {
        let now = Instant::now();
        let mut set = HashSet::new();
        for &p in third_party_pkgs {
            set.insert(p.to_string());
        }
        let mut by_user = HashMap::new();
        by_user.insert(0, set.clone());
        by_user.insert(10, set.clone());
        Self {
            dynamic: RwLock::new(DynamicCacheInner {
                data: DynamicProtection::default(),
                refreshed_at: Some(now),
                last_attempt_at: Some(now),
            }),
            third_party: RwLock::new(ThirdPartyCacheInner {
                by_user,
                any_user: set,
                refreshed_at: Some(now),
                negative_miss_at: HashMap::new(),
            }),
            refresh_lock: Mutex::new(()),
        }
    }

    pub fn snapshot_dynamic(&self) -> DynamicProtection {
        self.dynamic
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .data
            .clone()
    }

    pub fn refresh_all_if_stale(&self, max_age: Duration) {
        self.refresh_dynamic_if_stale(max_age);
        self.refresh_third_party_if_stale(max_age);
    }

    fn dynamic_needs_refresh(inner: &DynamicCacheInner, max_age: Duration) -> bool {
        let retry_cooldown = Duration::from_secs(5);
        if let Some(last) = inner.last_attempt_at {
            if last.elapsed() < retry_cooldown {
                return false;
            }
        }
        inner
            .refreshed_at
            .map(|t| t.elapsed() >= max_age)
            .unwrap_or(true)
    }

    pub fn refresh_dynamic_if_stale(&self, max_age: Duration) {
        {
            let guard = self.dynamic.read().unwrap_or_else(|e| e.into_inner());
            if !Self::dynamic_needs_refresh(&guard, max_age) {
                return;
            }
        }
        let _lock = self.refresh_lock.lock().unwrap_or_else(|e| e.into_inner());
        {
            let guard = self.dynamic.read().unwrap_or_else(|e| e.into_inner());
            if !Self::dynamic_needs_refresh(&guard, max_age) {
                return;
            }
        }

        let users = query_user_ids();
        let (default_launcher, other_launchers) = query_launchers_for_users(&users);
        let imes = query_active_imes_for_users(&users);
        let managers = query_protected_managers();
        let now = Instant::now();

        let mut guard = self.dynamic.write().unwrap_or_else(|e| e.into_inner());
        guard.last_attempt_at = Some(now);
        if let Some(ref l) = default_launcher {
            guard.data.default_launcher = Some(l.clone());
        }
        if !other_launchers.is_empty() {
            guard.data.other_launchers = other_launchers;
        }
        if !imes.is_empty() {
            guard.data.active_imes = imes;
        }
        if !managers.is_empty() {
            guard.data.protected_managers = managers;
        }
        // Only mark fully refreshed when both primary launcher and IMEs resolved;
        // transient boot timeouts retry after 5s instead of poisoning cache for max_age.
        if default_launcher.is_some() && !guard.data.active_imes.is_empty() {
            guard.refreshed_at = Some(now);
        }
    }

    fn third_party_needs_refresh(inner: &ThirdPartyCacheInner, max_age: Duration) -> bool {
        inner
            .refreshed_at
            .map(|t| t.elapsed() >= max_age)
            .unwrap_or(true)
    }

    pub fn refresh_third_party_if_stale(&self, max_age: Duration) {
        {
            let guard = self.third_party.read().unwrap_or_else(|e| e.into_inner());
            if !Self::third_party_needs_refresh(&guard, max_age) {
                return;
            }
        }
        let _lock = self.refresh_lock.lock().unwrap_or_else(|e| e.into_inner());
        {
            let guard = self.third_party.read().unwrap_or_else(|e| e.into_inner());
            if !Self::third_party_needs_refresh(&guard, max_age) {
                return;
            }
        }
        if let Some((by_user, any_user)) = query_third_party_packages_multiuser() {
            let mut guard = self.third_party.write().unwrap_or_else(|e| e.into_inner());
            guard.by_user = by_user;
            guard.any_user = any_user;
            guard.refreshed_at = Some(Instant::now());
            guard.negative_miss_at.clear();
        }
    }

    #[allow(dead_code)]
    pub fn is_third_party(&self, pkg: &str) -> bool {
        self.is_third_party_for_user(pkg, -1)
    }

    pub fn is_third_party_for_user(&self, pkg: &str, user_id: i32) -> bool {
        // Expire positive hits periodically (120s) as well as refreshing misses.
        self.refresh_third_party_if_stale(Duration::from_secs(120));
        {
            let guard = self.third_party.read().unwrap_or_else(|e| e.into_inner());
            if user_id >= 0 {
                if guard
                    .by_user
                    .get(&user_id)
                    .map(|set| set.contains(pkg))
                    .unwrap_or(false)
                {
                    return true;
                }
            } else if guard.any_user.contains(pkg) {
                return true;
            }
            if let Some(miss_at) = guard.negative_miss_at.get(&(user_id, pkg.to_string())) {
                if miss_at.elapsed() < Duration::from_secs(5) {
                    return false;
                }
            }
        }

        self.refresh_third_party_if_stale(Duration::from_secs(30));
        {
            let guard = self.third_party.read().unwrap_or_else(|e| e.into_inner());
            if user_id >= 0 {
                if guard
                    .by_user
                    .get(&user_id)
                    .map(|set| set.contains(pkg))
                    .unwrap_or(false)
                {
                    return true;
                }
            } else if guard.any_user.contains(pkg) {
                return true;
            }
        }

        // Targeted single-package check handles newly installed apps within the 30s window.
        if is_valid_package_name(pkg) {
            if let Some(found) = query_single_package_third_party(pkg, user_id) {
                let mut guard = self.third_party.write().unwrap_or_else(|e| e.into_inner());
                if found {
                    guard.any_user.insert(pkg.to_string());
                    if user_id >= 0 {
                        guard
                            .by_user
                            .entry(user_id)
                            .or_default()
                            .insert(pkg.to_string());
                    }
                    guard.negative_miss_at.remove(&(user_id, pkg.to_string()));
                    return true;
                }
                if guard.negative_miss_at.len() >= 512 {
                    guard.negative_miss_at.clear();
                }
                guard
                    .negative_miss_at
                    .insert((user_id, pkg.to_string()), Instant::now());
            }
        }
        false
    }
}

fn query_user_ids() -> Vec<i32> {
    match run_command_timeout("/system/bin/pm", &["list", "users"], Duration::from_secs(2), 16 * 1024) {
        Ok(out) if out.exit_code == 0 || !out.stdout.trim().is_empty() => {
            parse_pm_list_users(&out.stdout)
        }
        _ => vec![0],
    }
}

fn query_default_launcher_for_user(user_id: i32) -> Option<String> {
    let user_str = user_id.to_string();
    let args: Vec<&str> = if user_id > 0 {
        vec![
            "package",
            "resolve-activity",
            "--brief",
            "--user",
            &user_str,
            "-c",
            "android.intent.category.HOME",
            "-a",
            "android.intent.action.MAIN",
        ]
    } else {
        vec![
            "package",
            "resolve-activity",
            "--brief",
            "-c",
            "android.intent.category.HOME",
            "-a",
            "android.intent.action.MAIN",
        ]
    };
    if let Ok(out) = run_command_timeout("/system/bin/cmd", &args, Duration::from_secs(3), 8192) {
        if let Some(pkg) = parse_resolved_launcher(&out.stdout) {
            return Some(pkg);
        }
    }
    if user_id == 0 {
        if let Ok(out) = run_command_timeout(
            "/system/bin/cmd",
            &["shortcut", "get-default-launcher"],
            Duration::from_secs(3),
            4096,
        ) {
            if let Some(pkg) = parse_resolved_launcher(&out.stdout) {
                return Some(pkg);
            }
        }
    }
    None
}

fn query_launchers_for_users(users: &[i32]) -> (Option<String>, HashSet<String>) {
    let mut primary = None;
    let mut others = HashSet::new();
    for &uid in users {
        if let Some(pkg) = query_default_launcher_for_user(uid) {
            if uid == 0 && primary.is_none() {
                primary = Some(pkg);
            } else {
                others.insert(pkg);
            }
        }
    }
    if primary.is_none() {
        primary = query_default_launcher_for_user(0);
    }
    (primary, others)
}

fn query_active_imes_for_users(users: &[i32]) -> HashSet<String> {
    let mut combined = HashSet::new();
    for &uid in users {
        let user_str = uid.to_string();
        let def_out = if uid > 0 {
            run_command_timeout(
                "/system/bin/settings",
                &["--user", &user_str, "get", "secure", "default_input_method"],
                Duration::from_secs(2),
                2048,
            )
        } else {
            run_command_timeout(
                "/system/bin/settings",
                &["get", "secure", "default_input_method"],
                Duration::from_secs(2),
                2048,
            )
        }
        .map(|o| o.stdout)
        .unwrap_or_default();

        let enabled_out = if uid > 0 {
            run_command_timeout(
                "/system/bin/settings",
                &["--user", &user_str, "get", "secure", "enabled_input_methods"],
                Duration::from_secs(2),
                4096,
            )
        } else {
            run_command_timeout(
                "/system/bin/settings",
                &["get", "secure", "enabled_input_methods"],
                Duration::from_secs(2),
                4096,
            )
        }
        .map(|o| o.stdout)
        .unwrap_or_default();

        combined.extend(parse_ime_packages(&def_out, &enabled_out));
    }
    combined
}

fn query_protected_managers() -> HashSet<String> {
    let mut managers = HashSet::new();
    let magisk_bins = [
        "/system/bin/magisk",
        "/sbin/magisk",
        "/debug_ramdisk/magisk",
        "/data/adb/magisk/magisk64",
        "/data/adb/magisk/magisk32",
    ];
    for bin in magisk_bins {
        if Path::new(bin).exists() {
            if let Ok(out) = run_command_timeout(
                bin,
                &["--sqlite", "SELECT value FROM strings WHERE key='requester'"],
                Duration::from_secs(2),
                4096,
            ) {
                managers.extend(parse_magisk_requester_output(&out.stdout));
            }
            break;
        }
    }
    managers
}

fn query_third_party_packages_multiuser() -> Option<(HashMap<i32, HashSet<String>>, HashSet<String>)> {
    let users = query_user_ids();
    let mut by_user: HashMap<i32, HashSet<String>> = HashMap::new();
    let mut any_user: HashSet<String> = HashSet::new();
    let mut any_ok = false;

    for uid in users {
        let user_str = uid.to_string();
        let res = run_command_timeout(
            "/system/bin/pm",
            &["list", "packages", "-3", "--user", &user_str],
            Duration::from_secs(6),
            1024 * 1024,
        );
        let out = match res {
            Ok(o) if o.exit_code == 0 || !o.stdout.trim().is_empty() => o,
            _ if uid == 0 => {
                match run_command_timeout(
                    "/system/bin/pm",
                    &["list", "packages", "-3"],
                    Duration::from_secs(6),
                    1024 * 1024,
                ) {
                    Ok(o) if o.exit_code == 0 || !o.stdout.trim().is_empty() => o,
                    _ => continue,
                }
            }
            _ => continue,
        };
        let pkgs = parse_pm_list_packages(&out.stdout);
        any_user.extend(pkgs.iter().cloned());
        by_user.insert(uid, pkgs);
        any_ok = true;
    }

    if any_ok {
        Some((by_user, any_user))
    } else {
        None
    }
}

fn query_single_package_third_party(pkg: &str, user_id: i32) -> Option<bool> {
    let user_str = user_id.to_string();
    let args: Vec<&str> = if user_id >= 0 {
        vec!["list", "packages", "-3", "--user", &user_str, pkg]
    } else {
        vec!["list", "packages", "-3", pkg]
    };
    let out = run_command_timeout("/system/bin/pm", &args, Duration::from_secs(2), 8192).ok()?;
    if out.exit_code != 0 && out.stdout.trim().is_empty() {
        return None;
    }
    let parsed = parse_pm_list_packages(&out.stdout);
    Some(parsed.contains(pkg))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardcoded_protection_blocks_core_providers_and_root_managers() {
        assert!(is_hardcoded_core_protected("android"));
        assert!(is_hardcoded_core_protected("com.android.systemui"));
        assert!(is_hardcoded_core_protected("com.android.providers.media"));
        assert!(is_hardcoded_core_protected("com.google.android.providers.gsf"));
        assert!(is_hardcoded_core_protected("me.weishu.kernelsu"));
        assert!(is_hardcoded_core_protected("com.topjohnwu.magisk"));
        assert!(is_hardcoded_core_protected("me.bmax.apatch"));
        assert!(is_hardcoded_core_protected("io.github.a13e300.ksuwebui"));
        assert!(is_hardcoded_core_protected("com.dergoogler.mmrl.wx"));
        assert!(is_hardcoded_core_protected("org.lsposed.manager"));
        assert!(!is_hardcoded_core_protected("com.tencent.mm"));
    }

    #[test]
    fn evaluate_stop_decision_respects_modes_and_system_app_rules() {
        let mut cfg = Config::default();
        let mut wl = HashSet::new();
        wl.insert("com.tencent.mm".to_string());
        let mut bl = HashSet::new();
        bl.insert("com.vendor.bloat".to_string());

        let mut dyn_prot = DynamicProtection::default();
        dyn_prot.default_launcher = Some("com.android.launcher3".to_string());
        dyn_prot
            .other_launchers
            .insert("com.work.launcher".to_string());
        dyn_prot
            .active_imes
            .insert("com.google.android.inputmethod.latin".to_string());
        dyn_prot
            .protected_managers
            .insert("com.random.hiddenmagisk".to_string());

        // Dynamic protection & hidden root manager always win even if added to blacklist
        bl.insert("com.android.launcher3".to_string());
        bl.insert("com.random.hiddenmagisk".to_string());
        assert_eq!(
            evaluate_stop_decision("com.random.hiddenmagisk", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Skip(SkipReason::CoreProtected)
        );
        assert_eq!(
            evaluate_stop_decision("com.android.launcher3", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Skip(SkipReason::DefaultLauncher)
        );
        assert_eq!(
            evaluate_stop_decision("com.work.launcher", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Skip(SkipReason::DefaultLauncher)
        );
        assert_eq!(
            evaluate_stop_decision(
                "com.google.android.inputmethod.latin",
                &cfg,
                &wl,
                &bl,
                &dyn_prot,
                true
            ),
            StopDecision::Skip(SkipReason::ActiveIme)
        );

        // Whitelist mode
        assert_eq!(
            evaluate_stop_decision("com.tencent.mm", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Skip(SkipReason::Whitelisted)
        );
        assert_eq!(
            evaluate_stop_decision("com.example.game", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Allow
        );
        assert_eq!(
            evaluate_stop_decision("com.vendor.bloat", &cfg, &wl, &bl, &dyn_prot, false),
            StopDecision::Skip(SkipReason::SystemAppProtected)
        );

        // Allow system apps explicitly in blacklist even under whitelist mode
        cfg.allow_system_apps = true;
        assert_eq!(
            evaluate_stop_decision("com.vendor.bloat", &cfg, &wl, &bl, &dyn_prot, false),
            StopDecision::Allow
        );
        assert_eq!(
            evaluate_stop_decision("com.other.system", &cfg, &wl, &bl, &dyn_prot, false),
            StopDecision::Skip(SkipReason::SystemAppProtected)
        );

        // Blacklist mode
        cfg.mode = WorkMode::Blacklist;
        cfg.allow_system_apps = false;
        assert_eq!(
            evaluate_stop_decision("com.example.game", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Skip(SkipReason::NotBlacklisted)
        );
        bl.insert("com.example.game".to_string());
        assert_eq!(
            evaluate_stop_decision("com.example.game", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Allow
        );
        assert_eq!(
            evaluate_stop_decision("com.vendor.bloat", &cfg, &wl, &bl, &dyn_prot, false),
            StopDecision::Skip(SkipReason::SystemAppProtected)
        );
        cfg.allow_system_apps = true;
        assert_eq!(
            evaluate_stop_decision("com.vendor.bloat", &cfg, &wl, &bl, &dyn_prot, false),
            StopDecision::Allow
        );
    }

    #[test]
    fn parses_launcher_imes_users_magisk_and_pm_list() {
        assert_eq!(
            parse_resolved_launcher("priority=0 preferredOrder=0\ncom.miui.home/.launcher.Launcher\n"),
            Some("com.miui.home".into())
        );
        assert_eq!(
            parse_resolved_launcher("Launcher: ComponentInfo{com.google.android.apps.nexuslauncher/.NexusLauncherActivity}\n"),
            Some("com.google.android.apps.nexuslauncher".into())
        );
        assert_eq!(
            parse_resolved_launcher("android/com.android.internal.app.ResolverActivity\n"),
            None
        );

        let imes = parse_ime_packages(
            "com.sohu.inputmethod.sogou/.SogouIME",
            "com.baidu.input/.ImeService;1234:com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME",
        );
        assert!(imes.contains("com.sohu.inputmethod.sogou"));
        assert!(imes.contains("com.baidu.input"));
        assert!(imes.contains("com.google.android.inputmethod.latin"));

        let pm = parse_pm_list_packages("package:com.tencent.mm\npackage:com.example.app\n");
        assert_eq!(pm.len(), 2);
        assert!(pm.contains("com.tencent.mm"));

        let users = parse_pm_list_users("Users:\n\tUserInfo{0:Owner:4c13} running\n\tUserInfo{10:Work profile:1030} running\n");
        assert_eq!(users, vec![0, 10]);

        let hidden = parse_magisk_requester_output("value=com.xyz.hidden_stub\n");
        assert!(hidden.contains("com.xyz.hidden_stub"));
    }
}
