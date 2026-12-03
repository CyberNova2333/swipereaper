//! Hardcoded safety guards, dynamic launcher/IME/root-manager discovery, and multi-user third-party classification.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::config::{is_valid_package_name, Config, WorkMode};
use crate::events::extract_package_from_component;
use crate::sys::run_command_complete;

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
    "com.resukisu.resukisu",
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
    ProtectionUnavailable,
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
            SkipReason::ProtectionUnavailable => "protection-unavailable",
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
    pub validated: bool,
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

    if !dynamic.validated {
        return StopDecision::Skip(SkipReason::ProtectionUnavailable);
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
    last_attempt_at: Option<Instant>,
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
                last_attempt_at: None,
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
                data: DynamicProtection { validated: true, ..DynamicProtection::default() },
                refreshed_at: Some(now),
                last_attempt_at: Some(now),
            }),
            third_party: RwLock::new(ThirdPartyCacheInner {
                last_attempt_at: Some(now),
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
        !inner.data.validated || inner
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

        let result = query_user_ids().and_then(|users| {
            let (default_launcher, other_launchers) = query_launchers_for_users(&users)?;
            let active_imes = query_active_imes_for_users(&users)?;
            let protected_managers = query_protected_managers()?;
            Ok(DynamicProtection {
                validated: true,
                default_launcher,
                other_launchers,
                active_imes,
                protected_managers,
            })
        });
        let mut guard = self.dynamic.write().unwrap_or_else(|e| e.into_inner());
        Self::apply_dynamic_refresh(&mut guard, result);
    }

    fn apply_dynamic_refresh(inner: &mut DynamicCacheInner, result: Result<DynamicProtection, String>) {
        let now = Instant::now();
        inner.last_attempt_at = Some(now);
        match result {
            Ok(data) => {
                inner.data = data;
                inner.refreshed_at = Some(now);
            }
            Err(_) => {
                // Keep all known protections on partial failure, and fail closed
                // for anything whose current launcher/IME status is unverified.
                inner.data.validated = false;
            }
        }
    }

    fn third_party_needs_refresh(inner: &ThirdPartyCacheInner, max_age: Duration) -> bool {
        if inner.last_attempt_at.map(|t| t.elapsed() < Duration::from_secs(5)).unwrap_or(false) {
            return false;
        }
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
        let result = query_third_party_packages_multiuser();
        let mut guard = self.third_party.write().unwrap_or_else(|e| e.into_inner());
        guard.last_attempt_at = Some(Instant::now());
        if let Some((by_user, any_user)) = result {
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
            let fresh = guard.refreshed_at.map(|t| t.elapsed() < Duration::from_secs(120)).unwrap_or(false);
            if user_id >= 0 {
                if fresh && guard
                    .by_user
                    .get(&user_id)
                    .map(|set| set.contains(pkg))
                    .unwrap_or(false)
                {
                    return true;
                }
            } else if fresh && guard.any_user.contains(pkg) {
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
            let fresh = guard.refreshed_at.map(|t| t.elapsed() < Duration::from_secs(120)).unwrap_or(false);
            if user_id >= 0 {
                if fresh && guard
                    .by_user
                    .get(&user_id)
                    .map(|set| set.contains(pkg))
                    .unwrap_or(false)
                {
                    return true;
                }
            } else if fresh && guard.any_user.contains(pkg) {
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

/// Recheck the target user's dynamic protections at the action boundary.
/// Cached data remains useful for other users, but cannot authorize an action
/// after a launcher/IME change that occurred within its refresh interval.
pub fn confirm_dynamic_protection_for_user(
    cached: &DynamicProtection,
    user_id: i32,
) -> Result<DynamicProtection, String> {
    confirm_dynamic_protection_with_queries(
        cached,
        user_id,
        query_default_launcher_for_user,
        |user| query_active_imes_for_users(&[user]),
        query_protected_managers,
    )
}

fn confirm_dynamic_protection_with_queries<L, I, M>(
    cached: &DynamicProtection,
    user_id: i32,
    launcher_query: L,
    ime_query: I,
    manager_query: M,
) -> Result<DynamicProtection, String>
where
    L: FnOnce(i32) -> Result<Option<String>, String>,
    I: FnOnce(i32) -> Result<HashSet<String>, String>,
    M: FnOnce() -> Result<HashSet<String>, String>,
{
    if user_id < 0 || !cached.validated {
        return Err("dynamic protection identity or cache is unverified".into());
    }
    let launcher = launcher_query(user_id)?;
    let imes = ime_query(user_id)?;
    let managers = manager_query()?;
    let mut confirmed = cached.clone();
    if let Some(launcher) = launcher {
        if user_id == 0 {
            if let Some(previous) = confirmed.default_launcher.replace(launcher) {
                confirmed.other_launchers.insert(previous);
            }
        } else {
            confirmed.other_launchers.insert(launcher);
        }
    }
    confirmed.active_imes.extend(imes);
    confirmed.protected_managers.extend(managers);
    Ok(confirmed)
}

fn query_user_ids() -> Result<Vec<i32>, String> {
    let out = run_command_complete("/system/bin/pm", &["list", "users"], Duration::from_secs(2), 16 * 1024)?;
    let users = parse_pm_list_users(&out.stdout);
    if users.is_empty() {
        Err("no Android users found in successful pm response".into())
    } else {
        Ok(users)
    }
}

fn parse_launcher_query(output: &str) -> Result<Option<String>, String> {
    if let Some(pkg) = parse_resolved_launcher(output) {
        return Ok(Some(pkg));
    }
    let trimmed = output.trim();
    if trimmed == "null" || trimmed.contains("No activity found")
        || trimmed.contains("No activities found") || trimmed.contains("ResolverActivity")
        || trimmed.contains("FallbackHome") {
        return Ok(None);
    }
    Err("unrecognized launcher query output".into())
}

fn query_default_launcher_for_user(user_id: i32) -> Result<Option<String>, String> {
    let user_str = user_id.to_string();
    let result = run_command_complete(
        "/system/bin/cmd",
        &["package", "resolve-activity", "--brief", "--user", &user_str,
          "-c", "android.intent.category.HOME", "-a", "android.intent.action.MAIN"],
        Duration::from_secs(3), 8192,
    ).and_then(|out| parse_launcher_query(&out.stdout));
    if result.is_ok() || user_id != 0 {
        return result;
    }
    let out = run_command_complete(
        "/system/bin/cmd", &["shortcut", "get-default-launcher", "--user", "0"],
        Duration::from_secs(3), 4096,
    )?;
    parse_launcher_query(&out.stdout)
}

fn query_launchers_for_users(users: &[i32]) -> Result<(Option<String>, HashSet<String>), String> {
    let mut primary = None;
    let mut others = HashSet::new();
    for &uid in users {
        if let Some(pkg) = query_default_launcher_for_user(uid)? {
            if uid == 0 {
                primary = Some(pkg);
            } else {
                others.insert(pkg);
            }
        }
    }
    Ok((primary, others))
}

fn query_active_imes_for_users(users: &[i32]) -> Result<HashSet<String>, String> {
    let mut combined = HashSet::new();
    for &uid in users {
        let user_str = uid.to_string();
        let default_ime = run_command_complete(
            "/system/bin/settings", &["--user", &user_str, "get", "secure", "default_input_method"],
            Duration::from_secs(2), 2048,
        )?;
        let enabled_imes = run_command_complete(
            "/system/bin/settings", &["--user", &user_str, "get", "secure", "enabled_input_methods"],
            Duration::from_secs(2), 4096,
        )?;
        combined.extend(parse_ime_packages(&default_ime.stdout, &enabled_imes.stdout));
    }
    Ok(combined)
}

fn query_protected_managers() -> Result<HashSet<String>, String> {
    let mut last_error = None;
    for bin in ["/system/bin/magisk", "/sbin/magisk", "/debug_ramdisk/magisk",
                "/data/adb/magisk/magisk64", "/data/adb/magisk/magisk32"] {
        if !Path::new(bin).exists() {
            continue;
        }
        match run_command_complete(
            bin, &["--sqlite", "SELECT value FROM strings WHERE key='requester'"],
            Duration::from_secs(2), 4096,
        ) {
            Ok(out) => return Ok(parse_magisk_requester_output(&out.stdout)),
            Err(err) => last_error = Some(err),
        }
    }
    match last_error {
        Some(err) => Err(err),
        // KernelSU/APatch legitimately do not install a Magisk executable.
        None => Ok(HashSet::new()),
    }
}

fn query_third_party_packages_multiuser() -> Option<(HashMap<i32, HashSet<String>>, HashSet<String>)> {
    let users = query_user_ids().ok()?;
    let mut by_user: HashMap<i32, HashSet<String>> = HashMap::new();
    let mut any_user: HashSet<String> = HashSet::new();

    for uid in users {
        let user_str = uid.to_string();
        let res = run_command_complete(
            "/system/bin/pm",
            &["list", "packages", "-3", "--user", &user_str],
            Duration::from_secs(6),
            1024 * 1024,
        );
        let out = res.ok()?;
        let pkgs = parse_pm_list_packages(&out.stdout);
        any_user.extend(pkgs.iter().cloned());
        by_user.insert(uid, pkgs);
    }

    Some((by_user, any_user))
}

fn query_single_package_third_party(pkg: &str, user_id: i32) -> Option<bool> {
    let user_str = user_id.to_string();
    let args: Vec<&str> = if user_id >= 0 {
        vec!["list", "packages", "-3", "--user", &user_str, pkg]
    } else {
        vec!["list", "packages", "-3", pkg]
    };
    let out = run_command_complete("/system/bin/pm", &args, Duration::from_secs(2), 8192).ok()?;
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
        assert!(is_hardcoded_core_protected("com.resukisu.resukisu"));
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

        let mut dyn_prot = DynamicProtection { validated: true, ..DynamicProtection::default() };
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
        bl.insert("com.resukisu.resukisu".to_string());
        assert_eq!(
            evaluate_stop_decision("com.resukisu.resukisu", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Skip(SkipReason::CoreProtected)
        );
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
            evaluate_stop_decision("com.resukisu.resukisu", &cfg, &wl, &bl, &dyn_prot, true),
            StopDecision::Skip(SkipReason::CoreProtected)
        );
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

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn protection_unknown_fails_closed_and_partial_failure_preserves_all_known_guards() {
        let now = Instant::now();
        let mut data = DynamicProtection { validated: true, ..DynamicProtection::default() };
        data.default_launcher = Some("com.owner.launcher".into());
        data.other_launchers.insert("com.work.launcher".into());
        data.active_imes.insert("com.work.keyboard".into());
        let mut inner = DynamicCacheInner { data, refreshed_at: Some(now), last_attempt_at: Some(now) };
        GuardState::apply_dynamic_refresh(&mut inner, Err("one user query failed".into()));
        assert!(!inner.data.validated);
        assert!(inner.data.other_launchers.contains("com.work.launcher"));
        assert!(inner.data.active_imes.contains("com.work.keyboard"));
        assert_eq!(evaluate_stop_decision("com.example.app", &Config::default(), &HashSet::new(), &HashSet::new(), &inner.data, true), StopDecision::Skip(SkipReason::ProtectionUnavailable));
        assert_eq!(evaluate_stop_decision("com.work.keyboard", &Config::default(), &HashSet::new(), &HashSet::new(), &inner.data, true), StopDecision::Skip(SkipReason::ActiveIme));
        GuardState::apply_dynamic_refresh(&mut inner, Ok(DynamicProtection { validated: true, ..DynamicProtection::default() }));
        assert!(inner.data.validated);
        assert!(inner.data.other_launchers.is_empty());
    }

    #[test]
    fn action_boundary_queries_protect_new_launcher_ime_and_manager_without_losing_old_guards() {
        let mut cached = DynamicProtection { validated: true, ..DynamicProtection::default() };
        cached.default_launcher = Some("com.old.launcher".into());
        cached.other_launchers.insert("com.other.user.launcher".into());
        cached.active_imes.insert("com.old.keyboard".into());
        let confirmed = confirm_dynamic_protection_with_queries(
            &cached, 0,
            |user| { assert_eq!(user, 0); Ok(Some("com.new.launcher".into())) },
            |user| { assert_eq!(user, 0); Ok(HashSet::from(["com.new.keyboard".into()])) },
            || Ok(HashSet::from(["com.new.manager".into()])),
        ).unwrap();
        assert_eq!(confirmed.default_launcher.as_deref(), Some("com.new.launcher"));
        assert!(confirmed.other_launchers.contains("com.old.launcher"));
        assert!(confirmed.other_launchers.contains("com.other.user.launcher"));
        assert!(confirmed.active_imes.contains("com.old.keyboard"));
        for pkg in ["com.new.launcher", "com.new.keyboard", "com.new.manager"] {
            assert_ne!(evaluate_stop_decision(pkg, &Config::default(), &HashSet::new(), &HashSet::new(), &confirmed, true), StopDecision::Allow);
        }
        let work_user = confirm_dynamic_protection_with_queries(
            &cached, 10,
            |user| { assert_eq!(user, 10); Ok(Some("com.new.work.launcher".into())) },
            |user| { assert_eq!(user, 10); Ok(HashSet::new()) },
            || Ok(HashSet::new()),
        ).unwrap();
        assert_eq!(work_user.default_launcher, cached.default_launcher);
        assert!(work_user.other_launchers.contains("com.new.work.launcher"));
    }

    #[test]
    fn action_boundary_partial_query_failure_cannot_confirm_protection() {
        let cached = DynamicProtection { validated: true, ..DynamicProtection::default() };
        assert!(confirm_dynamic_protection_with_queries(&cached, 10,
            |_| Err("launcher timeout".into()), |_| Ok(HashSet::new()), || Ok(HashSet::new())).is_err());
        assert!(confirm_dynamic_protection_with_queries(&cached, 10,
            |_| Ok(None), |_| Err("IME timeout".into()), || Ok(HashSet::new())).is_err());
        assert!(confirm_dynamic_protection_with_queries(&cached, 10,
            |_| Ok(None), |_| Ok(HashSet::new()), || Err("manager timeout".into())).is_err());
        assert!(confirm_dynamic_protection_with_queries(&cached, -1,
            |_| panic!("unknown user must not be queried"), |_| Ok(HashSet::new()), || Ok(HashSet::new())).is_err());
    }

    #[test]
    fn launcher_absence_is_distinct_from_failed_or_unrecognized_output() {
        assert_eq!(parse_launcher_query("No activity found\n").unwrap(), None);
        assert!(parse_launcher_query("Error: service not ready\n").is_err());
        assert!(parse_pm_list_users("Error: service unavailable").is_empty());
    }
}
