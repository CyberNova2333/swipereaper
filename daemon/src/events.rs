//! Parsers for Android `logcat -b events`, `dumpsys activity recents`,
//! `dumpsys activity activities`, and audio/media playback state.

use std::collections::HashSet;

use crate::config::is_valid_package_name;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidEvent {
    TaskCreated {
        task_id: i32,
        package: Option<String>,
        user_id: i32,
    },
    ActivityBound {
        task_id: i32,
        package: String,
        component: String,
        user_id: i32,
    },
    TaskToFront {
        task_id: i32,
        user_id: i32,
    },
    ActivityResumed {
        task_id: Option<i32>,
        package: String,
        component: String,
        user_id: i32,
    },
    TaskRemoved {
        task_id: i32,
        user_id: Option<i32>,
        reason: String,
        has_reason: bool,
        is_legacy: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentTaskEntry {
    pub task_id: i32,
    pub user_id: i32,
    pub package: String,
    pub component: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedEventMeta {
    pub trusted_system_uid: bool,
    pub timestamp: Option<(u32, u32, u32, u32, u32)>,
}

/// Extracts a clean package name from strings like `com.foo/.Main`, `10234:com.foo/.Main`,
/// `com.foo/com.foo.Act`, or `10234:com.foo`.
pub fn extract_package_from_component(raw: &str) -> Option<String> {
    let mut s = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '{' || c == '}');
    if s.is_empty() || s.eq_ignore_ascii_case("null") {
        return None;
    }
    if let Some((left, right)) = s.split_once(':') {
        if !left.is_empty() && left.chars().all(|c| c.is_ascii_digit()) {
            s = right;
        }
    }
    let pkg = s.split('/').next().unwrap_or("").trim();
    if is_valid_package_name(pkg) {
        Some(pkg.to_string())
    } else {
        None
    }
}

/// Extracts a package name from `A=` / `affinity=` values, tolerating `:process` suffixes.
fn extract_package_from_affinity(raw: &str) -> Option<String> {
    let mut s = raw
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '{' || c == '}');
    if s.is_empty() || s.eq_ignore_ascii_case("null") {
        return None;
    }
    if let Some((left, right)) = s.split_once(':') {
        if !left.is_empty() && left.chars().all(|c| c.is_ascii_digit()) {
            s = right;
        }
    }
    let before_slash = s.split('/').next().unwrap_or("").trim();
    let pkg = before_slash.split(':').next().unwrap_or("").trim();
    if is_valid_package_name(pkg) {
        Some(pkg.to_string())
    } else {
        None
    }
}

fn is_watched_tag(tag: &str) -> bool {
    matches!(
        tag,
        "wm_task_created"
            | "am_create_task"
            | "wm_create_activity"
            | "am_create_activity"
            | "wm_restart_activity"
            | "am_restart_activity"
            | "wm_new_intent"
            | "am_new_intent"
            | "wm_task_to_front"
            | "am_task_to_front"
            | "wm_resumed"
            | "wm_resume_activity"
            | "wm_set_resumed_activity"
            | "am_resume_activity"
            | "wm_task_removed"
            | "am_remove_task"
    )
}

fn split_event_payload(payload: &str) -> Vec<&str> {
    let trimmed = payload.trim();
    let inner = if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    if inner.is_empty() {
        return Vec::new();
    }
    inner.split(',').map(|part| part.trim()).collect()
}

fn is_system_uid_token(tok: &str) -> bool {
    let clean = tok.strip_prefix("uid=").unwrap_or(tok);
    clean == "1000" || clean == "system"
}

fn parse_header_timestamp(date_tok: &str, time_tok: &str) -> Option<(u32, u32, u32, u32, u32)> {
    // Handle `MM-DD` or `YYYY-MM-DD`
    let mut dp = date_tok.split('-');
    let first = dp.next()?;
    let second = dp.next()?;
    let (m_str, d_str) = if let Some(third) = dp.next() {
        (second, third)
    } else {
        (first, second)
    };
    let mon = m_str.parse::<u32>().ok()?;
    let day = d_str.parse::<u32>().ok()?;
    let hms_main = time_tok.split('.').next().unwrap_or(time_tok);
    let mut tp = hms_main.split(':');
    let hh = tp.next()?.parse::<u32>().ok()?;
    let mm = tp.next()?.parse::<u32>().ok()?;
    let ss = tp.next()?.parse::<u32>().ok()?;
    if (1..=12).contains(&mon) && (1..=31).contains(&day) && hh < 24 && mm < 60 && ss < 60 {
        Some((mon, day, hh, mm, ss))
    } else {
        None
    }
}

fn parse_tag_and_payload(line: &str) -> Option<(&str, &str, ParsedEventMeta)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("---------") {
        return None;
    }
    let tag_colon = find_event_colon(trimmed)?;
    let header = trimmed[..tag_colon].trim_end();
    let payload = trimmed[tag_colon + 1..].trim();
    let raw_tag = header.split_whitespace().last().unwrap_or("");
    let clean_tag = raw_tag
        .strip_prefix("I/")
        .or_else(|| raw_tag.strip_prefix("D/"))
        .or_else(|| raw_tag.strip_prefix("W/"))
        .or_else(|| raw_tag.strip_prefix("E/"))
        .unwrap_or(raw_tag);
    let clean_tag = clean_tag.split('(').next().unwrap_or(clean_tag).trim();
    if !is_watched_tag(clean_tag) {
        return None;
    }

    let mut hdr_tokens: [&str; 8] = [""; 8];
    let mut count = 0usize;
    for tok in header.split_whitespace() {
        if count < hdr_tokens.len() {
            hdr_tokens[count] = tok;
        }
        count += 1;
    }

    let timestamp = if count >= 2 {
        parse_header_timestamp(hdr_tokens[0], hdr_tokens[1])
    } else {
        None
    };

    // `-v threadtime,uid`: [MM-DD, HH:MM:SS.mmm, UID, PID, TID, PRIO, TAG] (7+ tokens)
    let trusted_system_uid = count >= 7
        && hdr_tokens[3].bytes().all(|b| b.is_ascii_digit())
        && hdr_tokens[4].bytes().all(|b| b.is_ascii_digit())
        && matches!(hdr_tokens[5], "V" | "D" | "I" | "W" | "E" | "F" | "S")
        && is_system_uid_token(hdr_tokens[2]);

    Some((
        clean_tag,
        payload,
        ParsedEventMeta {
            trusted_system_uid,
            timestamp,
        },
    ))
}

fn find_event_colon(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b != b':' {
            continue;
        }
        // Skip time HH:MM:SS colons (preceded by 2 digits and followed by 2 digits)
        if idx >= 2 && idx + 2 < bytes.len() {
            let prev2 = bytes[idx - 2].is_ascii_digit() && bytes[idx - 1].is_ascii_digit();
            let next2 = bytes[idx + 1].is_ascii_digit() && bytes[idx + 2].is_ascii_digit();
            if prev2 && next2 {
                continue;
            }
        }
        return Some(idx);
    }
    None
}

pub fn parse_event_line_with_meta(line: &str) -> Option<(AndroidEvent, ParsedEventMeta)> {
    let (tag, payload, meta) = parse_tag_and_payload(line)?;
    let args = split_event_payload(payload);
    if args.is_empty() {
        return None;
    }

    let ev = match tag {
        "wm_task_created" => {
            let task_id = args.first()?.parse::<i32>().ok()?;
            let package = args.iter().skip(1).find_map(|a| extract_package_from_component(a));
            Some(AndroidEvent::TaskCreated {
                task_id,
                package,
                user_id: -1,
            })
        }
        "am_create_task" => {
            if args.len() >= 2 {
                let user_id = args[0]
                    .parse::<i32>()
                    .ok()
                    .filter(|&u| (0..100_000).contains(&u))
                    .unwrap_or(-1);
                let task_id = args[1].parse::<i32>().ok()?;
                let package = args.iter().skip(2).find_map(|a| extract_package_from_component(a));
                Some(AndroidEvent::TaskCreated {
                    task_id,
                    package,
                    user_id,
                })
            } else {
                let task_id = args[0].parse::<i32>().ok()?;
                Some(AndroidEvent::TaskCreated {
                    task_id,
                    package: None,
                    user_id: -1,
                })
            }
        }
        "wm_create_activity"
        | "am_create_activity"
        | "wm_restart_activity"
        | "am_restart_activity"
        | "wm_new_intent"
        | "am_new_intent" => {
            // Standard: [userId, token, taskId, componentName, ...]
            let (comp_idx, component) = args
                .iter()
                .enumerate()
                .find(|(_, a)| a.contains('/') && extract_package_from_component(a).is_some())?;
            let package = extract_package_from_component(component)?;
            let task_id = if comp_idx >= 1 {
                args[comp_idx - 1].parse::<i32>().ok()?
            } else {
                return None;
            };
            let user_id = args
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .filter(|&u| (0..100_000).contains(&u))
                .unwrap_or(-1);
            Some(AndroidEvent::ActivityBound {
                task_id,
                package,
                component: component.to_string(),
                user_id,
            })
        }
        "wm_task_to_front" | "am_task_to_front" => {
            if args.len() >= 2 {
                let user_id = args[0]
                    .parse::<i32>()
                    .ok()
                    .filter(|&u| (0..100_000).contains(&u))
                    .unwrap_or(-1);
                let task_id = args[1].parse::<i32>().ok()?;
                Some(AndroidEvent::TaskToFront { task_id, user_id })
            } else {
                let task_id = args[0].parse::<i32>().ok()?;
                Some(AndroidEvent::TaskToFront {
                    task_id,
                    user_id: -1,
                })
            }
        }
        "wm_resumed"
        | "wm_resume_activity"
        | "wm_set_resumed_activity"
        | "am_resume_activity" => {
            let (comp_idx, component) = args
                .iter()
                .enumerate()
                .find(|(_, a)| a.contains('/') && extract_package_from_component(a).is_some())?;
            let package = extract_package_from_component(component)?;
            let user_id = args
                .first()
                .and_then(|s| s.parse::<i32>().ok())
                .filter(|&u| (0..100_000).contains(&u))
                .unwrap_or(-1);
            let task_id = if comp_idx >= 2 {
                args[comp_idx - 1]
                    .parse::<i32>()
                    .ok()
                    .filter(|&id| id > 0 && id < 1_000_000)
            } else {
                None
            };
            Some(AndroidEvent::ActivityResumed {
                task_id,
                package,
                component: component.to_string(),
                user_id,
            })
        }
        "wm_task_removed" => {
            let task_id = args.first()?.parse::<i32>().ok()?;
            let reason_start = args
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, a)| !a.is_empty() && !a.bytes().all(|b| b.is_ascii_digit()))
                .map(|(idx, _)| idx);

            // Only parse args[2] as user_id in 4+ field format [taskId, hash/root, userId, reason...]
            // so 3-arg [taskId, rootTaskId, reason] does not misinterpret rootTaskId as user_id.
            let user_id = if args.len() >= 4 && reason_start.map(|i| i >= 3).unwrap_or(true) {
                args[2]
                    .parse::<i32>()
                    .ok()
                    .filter(|&u| (0..100_000).contains(&u))
            } else {
                None
            };

            let (reason, has_reason) = if let Some(idx) = reason_start {
                (args[idx..].join(","), true)
            } else {
                (String::new(), false)
            };

            Some(AndroidEvent::TaskRemoved {
                task_id,
                user_id,
                reason,
                has_reason,
                is_legacy: false,
            })
        }
        "am_remove_task" => {
            let task_id = args.first()?.parse::<i32>().ok()?;
            let reason_start = args
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, a)| !a.is_empty() && !a.bytes().all(|b| b.is_ascii_digit()))
                .map(|(idx, _)| idx);
            let (reason, has_reason) = if let Some(idx) = reason_start {
                (args[idx..].join(","), true)
            } else {
                (String::new(), false)
            };
            Some(AndroidEvent::TaskRemoved {
                task_id,
                user_id: None,
                reason,
                has_reason,
                is_legacy: true,
            })
        }
        _ => None,
    }?;

    Some((ev, meta))
}

#[cfg(test)]
pub fn parse_event_line(line: &str) -> Option<AndroidEvent> {
    parse_event_line_with_meta(line).map(|(ev, _)| ev)
}

pub fn parse_trusted_event_line(line: &str) -> Option<(AndroidEvent, ParsedEventMeta)> {
    let (ev, meta) = parse_event_line_with_meta(line)?;
    if meta.trusted_system_uid {
        Some((ev, meta))
    } else {
        None
    }
}

/// Identifies whether a task removal reason corresponds to user-initiated Recents swipe/clear.
pub fn is_user_task_removal_reason(reason: &str, has_reason: bool, is_legacy: bool) -> bool {
    if !has_reason {
        // Legacy am_remove_task logs [taskId, stackId] without a string reason.
        return is_legacy;
    }

    const REJECT: &[&str] = &[
        "removechild",
        "reparent",
        "destroyactivity",
        "finishactivity",
        "removefromparent",
        "pip",
        "appdied",
        "destroydisplay",
        "taskfragment",
    ];
    const ACCEPT: &[&str] = &[
        "removetask",
        "recenttask",
        "clearrecents",
        "clearalltasks",
        "cleanrecent",
        "removerecent",
        "swiped",
        "swipe",
        "dismiss",
        "killtask",
    ];

    let normalize = |s: &str| -> String {
        s.chars()
            .filter(|c| *c != '-' && *c != '_' && !c.is_ascii_whitespace())
            .flat_map(|c| c.to_lowercase())
            .collect()
    };

    let full_norm = normalize(reason);
    if full_norm.is_empty() {
        return is_legacy;
    }
    if full_norm.contains("removetask") {
        return true;
    }

    let mut sub_tokens = reason
        .split(':')
        .map(normalize)
        .filter(|t| !t.is_empty())
        .peekable();

    if let Some(first) = sub_tokens.peek() {
        // If primary colon sub-token explicitly matches ACCEPT without REJECT (e.g. "swipe:finishActivity",
        // "dismiss:pip"), accept it even if secondary metadata mentions an internal transition.
        if ACCEPT.iter().any(|pat| first.contains(pat))
            && !REJECT.iter().any(|pat| first.contains(pat))
        {
            return true;
        }
        if REJECT.iter().any(|pat| first.contains(pat)) {
            return false;
        }
    }

    let tokens: Vec<String> = sub_tokens.collect();
    if tokens.iter().any(|t| REJECT.iter().any(|pat| t.contains(pat))) {
        return false;
    }
    tokens.iter().any(|t| ACCEPT.iter().any(|pat| t.contains(pat)))
}

/// Parses `dumpsys activity recents` output into initial (taskId -> package) entries.
pub fn parse_dumpsys_recents(output: &str) -> Vec<RecentTaskEntry> {
    let mut results = Vec::new();
    let mut cur_task_id: Option<i32> = None;
    let mut cur_user_id: i32 = 0;
    let mut cur_real_comp: Option<String> = None;
    let mut cur_orig_comp: Option<String> = None;
    let mut cur_cmp_comp: Option<String> = None;
    let mut cur_affinity_pkg: Option<String> = None;

    let flush = |results: &mut Vec<RecentTaskEntry>,
                 task_id: &mut Option<i32>,
                 user_id: &mut i32,
                 real_c: &mut Option<String>,
                 orig_c: &mut Option<String>,
                 cmp_c: &mut Option<String>,
                 aff_p: &mut Option<String>| {
        if let Some(tid) = task_id.take() {
            let comp_opt = real_c
                .take()
                .or_else(|| orig_c.take())
                .or_else(|| cmp_c.take());
            let pkg = comp_opt
                .as_deref()
                .and_then(extract_package_from_component)
                .or_else(|| aff_p.take());
            if let Some(package) = pkg {
                results.push(RecentTaskEntry {
                    task_id: tid,
                    user_id: *user_id,
                    component: comp_opt.unwrap_or_else(|| package.clone()),
                    package,
                });
            }
        }
        *user_id = 0;
        *real_c = None;
        *orig_c = None;
        *cmp_c = None;
        *aff_p = None;
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.starts_with("* Recent #") || line.starts_with("Recent #") {
            flush(
                &mut results,
                &mut cur_task_id,
                &mut cur_user_id,
                &mut cur_real_comp,
                &mut cur_orig_comp,
                &mut cur_cmp_comp,
                &mut cur_affinity_pkg,
            );
            cur_task_id = extract_task_id_from_header(line);
            if let Some(u) = extract_token_i32(line, "U=") {
                cur_user_id = u;
            }
            if let Some(aff) = extract_token_str(line, "A=") {
                cur_affinity_pkg = extract_package_from_affinity(aff);
            }
            continue;
        }

        if cur_task_id.is_none() {
            if let Some(id) = extract_token_i32(line, "id=") {
                if line.contains("Task{") || line.contains("TaskRecord{") {
                    cur_task_id = Some(id);
                }
            }
        }

        if cur_task_id.is_some() {
            if let Some(u) = extract_token_i32(line, "userId=") {
                cur_user_id = u;
            }
            if cur_real_comp.is_none() {
                if let Some(val) = extract_token_str(line, "realActivity=") {
                    if extract_package_from_component(val).is_some() {
                        cur_real_comp = Some(val.to_string());
                    }
                }
            }
            if cur_orig_comp.is_none() {
                if let Some(val) = extract_token_str(line, "origActivity=") {
                    if extract_package_from_component(val).is_some() {
                        cur_orig_comp = Some(val.to_string());
                    }
                }
            }
            if cur_cmp_comp.is_none() {
                if let Some(val) = extract_token_str(line, "cmp=") {
                    let clean = val.trim_end_matches('}');
                    if extract_package_from_component(clean).is_some() {
                        cur_cmp_comp = Some(clean.to_string());
                    }
                }
            }
            if cur_affinity_pkg.is_none() {
                if let Some(val) = extract_token_str(line, "affinity=") {
                    cur_affinity_pkg = extract_package_from_affinity(val);
                }
            }
        }
    }

    flush(
        &mut results,
        &mut cur_task_id,
        &mut cur_user_id,
        &mut cur_real_comp,
        &mut cur_orig_comp,
        &mut cur_cmp_comp,
        &mut cur_affinity_pkg,
    );

    results
}

fn extract_task_id_from_header(line: &str) -> Option<i32> {
    let after_brace = line.split('{').nth(1).unwrap_or(line);
    for token in after_brace.split_whitespace() {
        if let Some(num) = token.strip_prefix('#') {
            if let Ok(id) = num.trim_end_matches('}').parse::<i32>() {
                return Some(id);
            }
        }
        if let Some(num) = token.strip_prefix("id=") {
            if let Ok(id) = num.trim_end_matches('}').parse::<i32>() {
                return Some(id);
            }
        }
    }
    None
}

fn extract_token_str<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let mut start = 0usize;
    while let Some(rel) = line[start..].find(prefix) {
        let pos = start + rel;
        let boundary_ok = pos == 0 || {
            let prev = line.as_bytes()[pos - 1];
            !(prev.is_ascii_alphanumeric() || prev == b'_')
        };
        if boundary_ok {
            let rest = &line[pos + prefix.len()..];
            return rest.split_whitespace().next();
        }
        start = pos + 1;
    }
    None
}

fn extract_token_i32(line: &str, prefix: &str) -> Option<i32> {
    let val = extract_token_str(line, prefix)?;
    val.trim_end_matches('}').parse::<i32>().ok()
}

/// Parses `dumpsys activity activities` into `(Option<user_id>, package)` foreground targets.
pub fn parse_foreground_targets(dumpsys_output: &str) -> HashSet<(Option<i32>, String)> {
    let mut targets = HashSet::new();
    for raw_line in dumpsys_output.lines() {
        let line = raw_line.trim();
        let is_fg_line = line.contains("topResumedActivity=")
            || line.contains("mResumedActivity:")
            || line.contains("ResumedActivity:")
            || line.contains("mFocusedApp=")
            || line.contains("mCurrentFocus=");
        if !is_fg_line {
            continue;
        }
        let mut line_user: Option<i32> = None;
        for tok in line.split(|c: char| c.is_whitespace() || c == '{' || c == '}' || c == ',') {
            if let Some(rest) = tok.strip_prefix('u') {
                if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(uid) = rest.parse::<i32>() {
                        line_user = Some(uid);
                    }
                }
            }
            if tok.contains('/') {
                if let Some(pkg) = extract_package_from_component(tok) {
                    targets.insert((line_user, pkg));
                }
            }
        }
    }
    targets
}

/// Parses `dumpsys activity activities` to extract resumed / focused foreground packages.
#[cfg(test)]
pub fn parse_foreground_packages(dumpsys_output: &str) -> HashSet<String> {
    parse_foreground_targets(dumpsys_output)
        .into_iter()
        .map(|(_, pkg)| pkg)
        .collect()
}

fn contains_exact_pkg_token(line: &str, pkg: &str) -> bool {
    if pkg.is_empty() {
        return false;
    }
    let mut start = 0;
    while let Some(pos) = line[start..].find(pkg) {
        let abs = start + pos;
        let before_ok = abs == 0
            || !matches!(
                line.as_bytes()[abs - 1],
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.'
            );
        let after_idx = abs + pkg.len();
        let after_ok = after_idx >= line.len()
            || !matches!(
                line.as_bytes()[after_idx],
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.'
            );
        if before_ok && after_ok {
            return true;
        }
        start = abs + pkg.len();
    }
    false
}

fn extract_uid_pid_from_audio_line(line: &str) -> Option<(u32, u32)> {
    let tok = extract_token_str(line, "u/pid:")?;
    let (u_str, p_str) = tok.split_once('/')?;
    let uid = u_str.parse::<u32>().ok()?;
    let pid_digits: String = p_str
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    let pid = pid_digits.parse::<u32>().ok()?;
    Some((uid, pid))
}

fn contains_playing_state(line: &str) -> bool {
    if line.contains("state=PLAYING") || line.contains("PLAYING(3)") {
        return true;
    }
    let mut start = 0;
    while let Some(pos) = line[start..].find("state=3") {
        let after = start + pos + "state=3".len();
        if after >= line.len() || !line.as_bytes()[after].is_ascii_digit() {
            return true;
        }
        start = after;
    }
    false
}

/// Checks `dumpsys audio` and `dumpsys media_session` for active audio playback by `pkg`.
#[cfg(test)]
pub fn is_package_playing_audio(pkg: &str, dumpsys_audio: &str, dumpsys_media: &str) -> bool {
    is_package_playing_audio_for_user(pkg, -1, dumpsys_audio, dumpsys_media, &|_, _| None)
}

pub fn is_package_playing_audio_for_user(
    pkg: &str,
    user_id: i32,
    dumpsys_audio: &str,
    dumpsys_media: &str,
    uid_pid_resolver: &dyn Fn(u32, u32) -> Option<String>,
) -> bool {
    // 1. `dumpsys audio`: started AudioPlaybackConfiguration lines (with `pkg:` on Android 13+ or `u/pid:` on Android 10-12)
    for line in dumpsys_audio.lines() {
        let lower = line.to_ascii_lowercase();
        if !(lower.contains("state:started") || lower.contains("state=started")) {
            continue;
        }
        let upid = extract_uid_pid_from_audio_line(line);
        let user_ok = match (user_id, upid) {
            (u, Some((uid, _))) if u >= 0 => (uid / 100_000) as i32 == u,
            _ => true,
        };
        if !user_ok {
            continue;
        }
        if contains_exact_pkg_token(line, pkg) {
            return true;
        }
        if let Some((uid, pid)) = upid {
            if uid_pid_resolver(uid, pid).as_deref() == Some(pkg) {
                return true;
            }
        }
    }

    // 2. `dumpsys media_session`: per-session block matching `package=`, optional `userId=`, `active=true` (when present), and playing state.
    let mut in_pkg_session = false;
    let mut block_user_ok = true;
    let mut saw_active = false;
    let mut is_active = false;
    let mut is_playing = false;

    let session_matches = |in_pkg: bool, user_ok: bool, saw_act: bool, act: bool, playing: bool| {
        in_pkg && user_ok && playing && (!saw_act || act)
    };

    for raw_line in dumpsys_media.lines() {
        let line = raw_line.trim();
        let is_boundary = line.starts_with("Sessions Stack")
            || line.starts_with("User Records")
            || line.starts_with("Media button session")
            || line.starts_with("Volume key")
            || line.starts_with("AudioPlaybackMonitor")
            || line.contains("SessionImpl")
            || line.contains("(userId=");
        if is_boundary {
            if session_matches(in_pkg_session, block_user_ok, saw_active, is_active, is_playing) {
                return true;
            }
            in_pkg_session = false;
            block_user_ok = true;
            saw_active = false;
            is_active = false;
            is_playing = false;
        }

        if user_id >= 0 {
            if let Some(u) = extract_token_i32(line, "userId=").or_else(|| {
                line.find("userId=")
                    .and_then(|p| line[p + 7..].split(')').next())
                    .and_then(|s| s.trim().parse::<i32>().ok())
            }) {
                block_user_ok = u == user_id;
            }
        }

        if line.contains("package=") {
            if session_matches(in_pkg_session, block_user_ok, saw_active, is_active, is_playing) {
                return true;
            }
            in_pkg_session = contains_exact_pkg_token(line, pkg);
            saw_active = false;
            is_active = false;
            is_playing = false;
        }

        if in_pkg_session {
            if line.contains("active=true") {
                saw_active = true;
                is_active = true;
            } else if line.contains("active=false") {
                saw_active = true;
                is_active = false;
            }
            if contains_playing_state(line) {
                is_playing = true;
            }
        }
    }

    session_matches(in_pkg_session, block_user_ok, saw_active, is_active, is_playing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_android_14_and_12_wm_task_removed() {
        let a14 = "12-02 18:30:01.123  1234  5678 I wm_task_removed: [142,98765432,0,removeTask]";
        assert_eq!(
            parse_event_line(a14),
            Some(AndroidEvent::TaskRemoved {
                task_id: 142,
                user_id: Some(0),
                reason: "removeTask".into(),
                has_reason: true,
                is_legacy: false,
            })
        );

        let a12 = "12-02 18:30:01.123  1234  5678 I wm_task_removed: [88,removeTask:by-recents]";
        assert_eq!(
            parse_event_line(a12),
            Some(AndroidEvent::TaskRemoved {
                task_id: 88,
                user_id: None,
                reason: "removeTask:by-recents".into(),
                has_reason: true,
                is_legacy: false,
            })
        );

        // Comma inside reason and 3-arg rootTaskId must not misparse user_id or drop prefix.
        let comma = "12-02 18:30:01.123  1000  1234  5678 I wm_task_removed: [142,98765432,10,removeTask,caller=ui]";
        assert_eq!(
            parse_trusted_event_line(comma).map(|(e, _)| e),
            Some(AndroidEvent::TaskRemoved {
                task_id: 142,
                user_id: Some(10),
                reason: "removeTask,caller=ui".into(),
                has_reason: true,
                is_legacy: false,
            })
        );
        let root_task = "12-02 18:30:01.123  1000  1234  5678 I wm_task_removed: [142,15,removeTask]";
        assert_eq!(
            parse_trusted_event_line(root_task).map(|(e, _)| e),
            Some(AndroidEvent::TaskRemoved {
                task_id: 142,
                user_id: None,
                reason: "removeTask".into(),
                has_reason: true,
                is_legacy: false,
            })
        );

        let legacy = "12-02 18:30:01.123  1234  5678 I am_remove_task: [77,3]";
        assert_eq!(
            parse_event_line(legacy),
            Some(AndroidEvent::TaskRemoved {
                task_id: 77,
                user_id: None,
                reason: String::new(),
                has_reason: false,
                is_legacy: true,
            })
        );
    }

    #[test]
    fn trusted_event_parser_rejects_untrusted_uid_and_on_resume_called() {
        let spoofed = "12-02 18:30:01.123 10234  5555  5556 I wm_task_removed: [142,98765432,0,removeTask]";
        assert!(parse_trusted_event_line(spoofed).is_none());

        let system_name = "12-02 18:30:01.123 system  1234  5678 I wm_resume_activity: [10,1122,142,com.tencent.mm/.ui.LauncherUI]";
        let (ev, meta) = parse_trusted_event_line(system_name).unwrap();
        assert!(meta.trusted_system_uid);
        assert_eq!(
            ev,
            AndroidEvent::ActivityResumed {
                task_id: Some(142),
                package: "com.tencent.mm".into(),
                component: "com.tencent.mm/.ui.LauncherUI".into(),
                user_id: 10,
            }
        );

        let app_resume = "12-02 18:30:01.123  1000  1234  5678 I wm_on_resume_called: [0,com.tencent.mm.ui.LauncherUI,performResume]";
        assert!(parse_event_line(app_resume).is_none());
    }

    #[test]
    fn parses_task_creation_activity_bound_and_resumed() {
        let c1 = "12-02 18:30:00.001  1000  1000 I wm_task_created: 142";
        assert_eq!(
            parse_event_line(c1),
            Some(AndroidEvent::TaskCreated {
                task_id: 142,
                package: None,
                user_id: -1,
            })
        );

        let act = "12-02 18:30:00.010  1000  1000 I wm_create_activity: [0,11223344,142,com.tencent.mm/.ui.LauncherUI,android.intent.action.MAIN,NULL,NULL,270532608]";
        assert_eq!(
            parse_event_line(act),
            Some(AndroidEvent::ActivityBound {
                task_id: 142,
                package: "com.tencent.mm".into(),
                component: "com.tencent.mm/.ui.LauncherUI".into(),
                user_id: 0,
            })
        );

        let res = "12-02 18:30:00.020  1000  1000 I wm_set_resumed_activity: [0,com.tencent.mm/.ui.LauncherUI,resumeTopActivity]";
        assert_eq!(
            parse_event_line(res),
            Some(AndroidEvent::ActivityResumed {
                task_id: None,
                package: "com.tencent.mm".into(),
                component: "com.tencent.mm/.ui.LauncherUI".into(),
                user_id: 0,
            })
        );
    }

    #[test]
    fn removal_reason_accepts_oem_variants_and_rejects_internal_reasons() {
        assert!(is_user_task_removal_reason("removeTask", true, false));
        assert!(is_user_task_removal_reason("remove-task", true, false));
        assert!(is_user_task_removal_reason("removeTask:by-recents", true, false));
        assert!(is_user_task_removal_reason("swipe:finishActivity", true, false));
        assert!(is_user_task_removal_reason("dismiss:pip", true, false));
        assert!(is_user_task_removal_reason("clearAllTasks", true, false));
        assert!(is_user_task_removal_reason("cleanRecentTask", true, false));
        assert!(is_user_task_removal_reason("", false, true));

        assert!(!is_user_task_removal_reason("removeChild", true, false));
        assert!(!is_user_task_removal_reason("reparent", true, false));
        assert!(!is_user_task_removal_reason("destroyActivity", true, false));
        assert!(!is_user_task_removal_reason("pip-dismiss-internal", true, false));
        assert!(!is_user_task_removal_reason("pip:dismiss", true, false));
        assert!(!is_user_task_removal_reason("", false, false));
    }

    #[test]
    fn parses_dumpsys_recents_and_foreground_and_audio() {
        let recents = r#"
ACTIVITY MANAGER RECENT TASKS (dumpsys activity recents)
  * Recent #0: Task{a1b2c3 #142 type=standard A=10234:com.tencent.mm U=0}
    userId=0 effectiveUid=u0a234
    realActivity=com.tencent.mm/.ui.LauncherUI
    intent={act=android.intent.action.MAIN cmp=com.tencent.mm/.ui.LauncherUI}
  * Recent #1: Task{d4e5f6 other_id=999 id=143 type=standard A=10300:com.example.app:remote}
    userId=10
    affinity=10300:com.example.app:remote
"#;
        let parsed = parse_dumpsys_recents(recents);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].task_id, 142);
        assert_eq!(parsed[0].package, "com.tencent.mm");
        assert_eq!(parsed[1].task_id, 143);
        assert_eq!(parsed[1].user_id, 10);
        assert_eq!(parsed[1].package, "com.example.app");

        let activities = r#"
  topResumedActivity=ActivityRecord{123 u0 com.android.launcher3/.Launcher t1}
  mResumedActivity: ActivityRecord{456 u10 com.example.fg/.MainActivity t150}
"#;
        let fg = parse_foreground_packages(activities);
        assert!(fg.contains("com.android.launcher3"));
        assert!(fg.contains("com.example.fg"));
        let fg_targets = parse_foreground_targets(activities);
        assert!(fg_targets.contains(&(Some(10), "com.example.fg".into())));

        let audio = "  AudioPlaybackConfiguration piid:12 type:AAudio u/pid:10200/555 state:started attr:USAGE_MEDIA pkg:com.netease.cloudmusic\n";
        assert!(is_package_playing_audio("com.netease.cloudmusic", audio, ""));
        assert!(!is_package_playing_audio("com.netease.cloud", audio, ""));

        // Android 10-12 dumpsys audio without pkg: falls back to u/pid resolution.
        let audio_a11 = "  AudioPlaybackConfiguration piid:14 type:AudioTrack u/pid:1010200/777 state:started attr:USAGE_GAME\n";
        assert!(is_package_playing_audio_for_user(
            "com.game.audio",
            10,
            audio_a11,
            "",
            &|uid, pid| if uid == 1010200 && pid == 777 { Some("com.game.audio".into()) } else { None }
        ));
        assert!(!is_package_playing_audio_for_user(
            "com.game.audio",
            0,
            audio_a11,
            "",
            &|_, _| Some("com.game.audio".into())
        ));

        let media = "  com.spotify.music (userId=0)\n    package=com.spotify.music\n    active=false\n    state=PlaybackState {state=3, position=1200}\n  User Records:\n    state=30\n";
        assert!(!is_package_playing_audio_for_user("com.spotify.music", 0, "", media, &|_, _| None));

        let media_active = "  com.spotify.music (userId=0)\n    package=com.spotify.music\n    active=true\n    state=PlaybackState {state=3, position=1200}\n";
        assert!(is_package_playing_audio_for_user("com.spotify.music", 0, "", media_active, &|_, _| None));
        assert!(!is_package_playing_audio_for_user("com.spotify.music", 10, "", media_active, &|_, _| None));
    }
}
