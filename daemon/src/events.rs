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
    TaskRemovalRequested {
        task_id: i32,
        user_id: i32,
        reason: String,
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

fn is_watched_tag(tag: &str) -> bool {
    matches!(
        tag,
        "wm_task_created"
            | "wm_create_task"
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
            | "wm_finish_activity"
            | "am_finish_activity"
            | "wm_destroy_activity"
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
    let trusted_system_uid = count == 7
        && timestamp.is_some()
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
        "wm_create_task" | "am_create_task" => {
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
            // Only the verified four-field resume layout identifies a task.
            // A shortened record's preceding token must not be mistaken for it.
            let task_id = if matches!(tag, "wm_resume_activity" | "am_resume_activity")
                && args.len() == 4 && comp_idx == 3
            {
                args[2]
                    .parse::<i32>()
                    .ok()
                    .filter(|&id| id >= 0)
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
        "wm_finish_activity" | "am_finish_activity" | "wm_destroy_activity" => {
            // AOSP: [userId, token, taskId, componentName, reason]. Only these
            // exact reasons identify the Recents remove-task request before
            // later activity/task destruction loses the original reason.
            if args.len() != 5 {
                return None;
            }
            let expected_reason = if tag == "wm_destroy_activity" {
                "finish-imm:remove-task"
            } else {
                "remove-task"
            };
            if args[4] != expected_reason {
                return None;
            }
            let user_id = args[0].parse::<i32>().ok()
                .filter(|&user| (0..100_000).contains(&user))?;
            let _token = args[1].parse::<i32>().ok()?;
            let task_id = args[2].parse::<i32>().ok().filter(|&task| task >= 0)?;
            let (package, activity) = args[3].split_once('/')?;
            if !is_valid_package_name(package)
                || activity.trim_start_matches('.').is_empty()
                || !activity.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '$'))
            {
                return None;
            }
            // The component validates the event structure, never the task owner.
            Some(AndroidEvent::TaskRemovalRequested {
                task_id,
                user_id,
                reason: expected_reason.to_string(),
            })
        }
        "wm_task_removed" => {
            let task_id = args.first()?.parse::<i32>().ok()?;
            let reason_start = args
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, a)| !a.is_empty() && a.parse::<i32>().is_err())
                .map(|(idx, _)| idx);

            // AOSP uses [taskId, rootTaskId, displayId, reason]. A display is not
            // an Android user. Only the separately tracked task owner establishes
            // the user for removal; never infer it from numeric removal metadata.
            let user_id = None;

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
                .find(|(_, a)| !a.is_empty() && a.parse::<i32>().is_err())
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

/// Accepts only the verified AOSP Recents removal reason and its diagnostic wrappers.
/// A system event identifies a removal path, not the physical gesture that caused it.
pub fn is_user_task_removal_reason(reason: &str, has_reason: bool, _is_legacy: bool) -> bool {
    if !has_reason {
        // Legacy am_remove_task also covers moving tasks between stacks. Without
        // a reason it cannot distinguish a Recents removal from lifecycle work.
        return false;
    }

    let reason = reason.trim();
    if reason == "remove-task" {
        return true;
    }

    // Older Task.removeChild writes one wrapper around the original reason.
    // Match that complete prefix; never search subsequent metadata for permission.
    if let Some(details) = reason.strip_prefix("removeChild:remove-task last r=") {
        return !details.is_empty();
    }

    // Newer Task.removeChild appends this diagnostic suffix to the original
    // reason. split_event_payload removes the space after a comma when joining.
    reason.strip_prefix("remove-task,")
        .and_then(|suffix| suffix.strip_prefix(" last child = ")
            .or_else(|| suffix.strip_prefix("last child = ")))
        .map(|details| !details.is_empty())
        .unwrap_or(false)
}

/// Parses only top-level Task.dump identity fields. Intent and description
/// strings are not task identity, even when they contain field-looking words.
pub fn parse_dumpsys_recents(output: &str) -> Vec<RecentTaskEntry> {
    struct Draft {
        task_id: i32,
        indent: usize,
        user_id: i32,
        saw_user: bool,
        real: Option<String>,
        orig: Option<String>,
        closed: bool,
        ambiguous: bool,
    }
    impl Draft {
        fn finish(self) -> Option<RecentTaskEntry> {
            if self.ambiguous { return None; }
            let component = self.real.or(self.orig)?;
            let package = extract_package_from_component(&component)?;
            Some(RecentTaskEntry {
                task_id: self.task_id, user_id: self.user_id, package, component,
            })
        }
    }
    let mut results = Vec::new();
    let mut current: Option<Draft> = None;
    for raw_line in output.lines() {
        let line = raw_line.trim();
        let indent = raw_line.len() - raw_line.trim_start().len();
        if line.starts_with("* Recent #") || line.starts_with("Recent #") {
            if let Some(entry) = current.take().and_then(Draft::finish) { results.push(entry); }
            current = extract_task_id_from_header(line).map(|task_id| Draft {
                task_id, indent: indent + 2, user_id: -1, saw_user: false,
                real: None, orig: None, closed: false, ambiguous: false,
            });
            continue;
        }
        let Some(task) = current.as_mut() else { continue; };
        if line.is_empty() { continue; }
        if indent != task.indent {
            // Nested Activity dumps do not describe the task owner.
            if indent < task.indent && !task.closed { task.ambiguous = true; }
            continue;
        }
        if raw_line.chars().any(|c| c.is_control()) {
            task.ambiguous = true;
            continue;
        }
        if let Some(value) = line.strip_prefix("userId=") {
            if task.closed || task.saw_user { task.ambiguous = true; }
            task.saw_user = true;
            match value.split_whitespace().next().and_then(|v| v.parse::<i32>().ok()) {
                Some(user) if user >= 0 => task.user_id = user,
                _ => task.ambiguous = true,
            }
        } else if let Some(value) = line.strip_prefix("realActivity=")
            .or_else(|| line.strip_prefix("mActivityComponent="))
        {
            if task.closed || task.real.is_some() { task.ambiguous = true; }
            task.real = parse_dump_component(value);
            if task.real.is_none() { task.ambiguous = true; }
        } else if let Some(value) = line.strip_prefix("origActivity=") {
            if task.closed || task.orig.is_some() { task.ambiguous = true; }
            task.orig = parse_dump_component(value);
            if task.orig.is_none() { task.ambiguous = true; }
        } else if line.starts_with("Activities=") || line.starts_with("lastDescription=") {
            task.closed = true;
        } else if (line.starts_with("intent={") || line.starts_with("affinityIntent={"))
            && !line.ends_with('}')
        {
            // Do not interpret continuations of an incomplete free-form intent.
            task.ambiguous = true;
        }
    }
    if let Some(entry) = current.and_then(Draft::finish) { results.push(entry); }
    results
}

fn parse_dump_component(value: &str) -> Option<String> {
    let (package, class) = value.split_once('/')?;
    if !is_valid_package_name(package) || class.is_empty()
        || !class.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '$'))
    { return None; }
    Some(value.to_owned())
}

fn extract_task_id_from_header(line: &str) -> Option<i32> {
    let recent = line.strip_prefix("* Recent #").or_else(|| line.strip_prefix("Recent #"))?;
    let (index, task) = recent.split_once(": ")?;
    index.parse::<u32>().ok()?;
    let fields = task.strip_prefix("Task{").or_else(|| task.strip_prefix("TaskRecord{"))?
        .strip_suffix('}')?;
    let mut fields = fields.split_whitespace();
    let identity = fields.next()?;
    if identity.is_empty() || !identity.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    let id = fields.next()?.strip_prefix('#')?.parse::<i32>().ok()?;
    (id >= 0).then_some(id)
}

/// Parses `dumpsys activity activities` into `(Option<user_id>, package)` foreground targets.
pub fn parse_foreground_targets(dumpsys_output: &str) -> HashSet<(Option<i32>, String)> {
    let mut targets = HashSet::new();
    for raw_line in dumpsys_output.lines() {
        let line = raw_line.trim();
        let is_fg_line = line.starts_with("topResumedActivity=")
            || line.starts_with("mResumedActivity:")
            || line.starts_with("ResumedActivity:")
            || line.starts_with("mFocusedApp=")
            || line.starts_with("mCurrentFocus=");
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

// AudioAttributes may contain app-supplied tags. Call this only on the
// structural prefix before `attr:`; require whole field names and values.
fn audio_field<'a>(line: &'a str, names: &[&str]) -> Option<&'a str> {
    let mut tokens = line.split_whitespace();
    while let Some(token) = tokens.next() {
        for name in names {
            if let Some(value) = token.strip_prefix(name) {
                return if value.is_empty() { tokens.next() } else { Some(value) };
            }
        }
    }
    None
}

fn extract_uid_pid_from_audio_line(line: &str) -> Option<(u32, u32)> {
    let tok = audio_field(line, &["u/pid:"])?;
    let (u_str, p_str) = tok.split_once('/')?;
    Some((u_str.parse::<u32>().ok()?, p_str.parse::<u32>().ok()?))
}

fn contains_playing_state(line: &str) -> bool {
    let Some(mut value) = line.trim().strip_prefix("state=") else {
        return false;
    };
    value = value.trim_start();
    if let Some(state) = value.strip_prefix("PlaybackState") {
        let state = state.trim_start();
        let Some(fields) = state.strip_prefix('{').or_else(|| state.strip_prefix('(')) else {
            return false;
        };
        let Some(state) = fields.trim_start().strip_prefix("state=") else {
            return false;
        };
        value = state.trim_start();
    }

    // Only the initial state value is structural. Error messages and custom
    // actions later in PlaybackState.toString() are supplied by the app.
    ["3", "PLAYING", "PLAYING(3)"].iter().any(|playing| {
        value.strip_prefix(playing).is_some_and(|rest| {
            let rest = rest.trim_start();
            rest.is_empty() || rest.starts_with([',', '}', ')'])
        })
    })
}

fn media_owner_user(line: &str) -> Option<i32> {
    let mut fields = line.split(", ");
    fields.next()?.strip_prefix("ownerPid=")?.parse::<u32>().ok()?;
    fields.next()?.strip_prefix("ownerUid=")?.parse::<u32>().ok()?;
    let user = fields.next()?.strip_prefix("userId=")?.parse::<i32>().ok()?;
    if fields.next().is_some() || user < 0 { return None; }
    Some(user)
}

fn media_session_header_user(line: &str) -> Option<i32> {
    let (identity, user) = line.strip_suffix(')')?.rsplit_once(" (userId=")?;
    // A field line is never a boundary because a title mentions userId.
    if ["state=", "metadata:", "queueTitle=", "audioAttrs="].iter().any(|field| identity.starts_with(field))
        || !identity.split_whitespace().any(|token| {
            is_valid_package_name(token.split('/').next().unwrap_or(""))
        })
    { return None; }
    let user = user.parse::<i32>().ok()?;
    (user >= 0).then_some(user)
}

pub fn is_package_playing_audio_for_user(
    pkg: &str,
    user_id: i32,
    dumpsys_audio: &str,
    dumpsys_media: &str,
    uid_pid_resolver: &dyn Fn(u32, u32) -> Option<String>,
) -> bool {
    // 1. AudioPlaybackConfiguration's UID/PID and state precede `attr:`.
    // Package names or state-like text in AudioAttributes are not identities.
    // All supported AOSP formats include u/pid; bind it to PackageManager data.
    for line in dumpsys_audio.lines() {
        let structural = line.split("attr:").next().unwrap_or("");
        let structural = structural.split("attr=").next().unwrap_or("");
        if !audio_field(structural, &["state:", "state="])
            .is_some_and(|state| state.eq_ignore_ascii_case("started"))
        {
            continue;
        }
        let Some((uid, pid)) = extract_uid_pid_from_audio_line(structural) else {
            continue;
        };
        if user_id >= 0 && (uid / 100_000) as i32 != user_id {
            continue;
        }
        if uid_pid_resolver(uid, pid).as_deref() == Some(pkg) {
            return true;
        }
    }

    // 2. MediaSessionRecord.dump emits a complete owner tuple immediately
    // followed by package. Never infer user or boundaries from arbitrary text.
    let mut record_user: Option<i32> = None;
    let mut record_indent = 0;
    let mut stage = 0u8;
    let mut matching = false;
    let mut active = false;
    let mut may_start_owner = true;
    let mut header_user: Option<i32> = None;
    for raw_line in dumpsys_media.lines() {
        let line = raw_line.trim();
        let indent = raw_line.len() - raw_line.trim_start().len();
        if let Some(user) = media_session_header_user(line) {
            if record_user.is_none() || indent < record_indent {
                record_user = None;
                header_user = Some(user);
                stage = 0;
                may_start_owner = true;
                continue;
            }
        }
        if may_start_owner {
            if let Some(user) = media_owner_user(line) {
                record_user = Some(user);
                record_indent = indent;
                stage = if header_user.is_some_and(|expected| expected != user) { 9 } else { 1 };
                matching = false;
                active = false;
                may_start_owner = false;
            }
            continue;
        }
        if stage == 9 || record_user.is_none() {
            continue; // Following app-controlled text cannot change this record.
        }
        if indent != record_indent || line.is_empty() {
            stage = 9;
            continue;
        }
        if stage == 1 {
            matching = line.strip_prefix("package=") == Some(pkg)
                && (user_id < 0 || record_user == Some(user_id));
            if !line.strip_prefix("package=").is_some_and(is_valid_package_name) {
                stage = 9;
            } else {
                stage = 2;
            }
            continue;
        }
        let rank = if line.starts_with("launchIntent=") { 3 }
            else if line.starts_with("mediaButtonReceiver=") { 4 }
            else if line == "active=true" || line == "active=false" { 5 }
            else if line.strip_prefix("flags=").is_some_and(|v| v.parse::<u64>().is_ok()) { 6 }
            else if line.strip_prefix("rating type=").is_some_and(|v| v.parse::<u32>().is_ok()) { 7 }
            else if line.strip_prefix("controllers:").is_some_and(|v| v.trim().parse::<u32>().is_ok()) { 8 }
            else if line.starts_with("state=") { 9 }
            else { 0 };
        if rank == 0 || rank <= stage {
            stage = 9; // Unknown continuations, duplicates, or reordered fields are ambiguous.
            continue;
        }
        stage = rank;
        if rank == 5 {
            active = line == "active=true";
        } else if rank == 9 && matching && active && contains_playing_state(line) {
            return true;
        }
    }
    false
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
                user_id: None,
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

        // Neither displayId nor rootTaskId identifies a user; preserve the reason.
        let comma = "12-02 18:30:01.123  1000  1234  5678 I wm_task_removed: [142,98765432,10,removeTask,caller=ui]";
        assert_eq!(
            parse_trusted_event_line(comma).map(|(e, _)| e),
            Some(AndroidEvent::TaskRemoved {
                task_id: 142,
                user_id: None,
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
    fn removal_requests_require_exact_aosp_fields_and_reason() {
        for (tag, reason) in [
            ("wm_finish_activity", "remove-task"),
            ("am_finish_activity", "remove-task"),
            ("wm_destroy_activity", "finish-imm:remove-task"),
        ] {
            let line = format!("12-02 18:30:01.123 1000 1234 5678 I {tag}: [10,-2147483648,142,com.example.viewer/.Document,{reason}]");
            assert_eq!(parse_trusted_event_line(&line).map(|(event, _)| event),
                Some(AndroidEvent::TaskRemovalRequested {
                    task_id: 142,
                    user_id: 10,
                    reason: reason.into(),
                }));
        }
        for event in [
            "wm_finish_activity: [10,1122,142,com.example/.Main,app-request]",
            "am_finish_activity: [10,1122,142,com.example/.Main,finishActivity]",
            "wm_destroy_activity: [10,1122,142,com.example/.Main,remove-task]",
            "wm_destroy_activity: [10,1122,142,com.example/.Main,finish-imm:finish-imm:remove-task]",
            "wm_finish_activity: [10,1122,142,com.example/.Main,remove-task:other]",
            "wm_finish_activity: [10,1122,142,com.example/.Main,remove-task,extra]",
            "wm_finish_activity: [10,1122,142,com.example/.Main]",
            "wm_finish_activity: [-1,1122,142,com.example/.Main,remove-task]",
            "wm_finish_activity: [10,2147483648,142,com.example/.Main,remove-task]",
            "wm_finish_activity: [10,1122,-1,com.example/.Main,remove-task]",
            "wm_finish_activity: [10,1122,142,com.example,remove-task]",
            "wm_finish_activity: [10,1122,142,com.example/,remove-task]",
            "wm_finish_activity: [10,1122,142,com.example/.Main/Other,remove-task]",
        ] {
            assert!(parse_trusted_event_line(&format!("12-02 18:30:01.123 1000 1234 5678 I {event}")).is_none(), "{event}");
        }
        let spoof = "12-02 18:30:01.123 10200 1234 5678 I wm_finish_activity: [10,1122,142,com.example/.Main,remove-task]";
        assert!(parse_trusted_event_line(spoof).is_none());

        let detached = "12-02 18:30:01.123 1000 1234 5678 I wm_task_removed: [142,-1,-1,remove-task]";
        assert_eq!(parse_trusted_event_line(detached).map(|(event, _)| event),
            Some(AndroidEvent::TaskRemoved {
                task_id: 142,
                user_id: None,
                reason: "remove-task".into(),
                has_reason: true,
                is_legacy: false,
            }));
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

        let shortened = "12-02 18:30:00.020 1000 1234 5678 I wm_resume_activity: [10,142,com.example.viewer/.Document]";
        assert_eq!(parse_trusted_event_line(shortened).map(|(event, _)| event),
            Some(AndroidEvent::ActivityResumed {
                task_id: None,
                package: "com.example.viewer".into(),
                component: "com.example.viewer/.Document".into(),
                user_id: 10,
            }));
    }

    #[test]
    fn removal_reason_only_accepts_verified_recents_path() {
        for reason in [
            "remove-task",
            "removeChild:remove-task last r=ActivityRecord{123 u0 com.example/.Main} in t=Task{abc #142}",
            "remove-task, last child = ActivityRecord{123 u0 com.example/.Main} in Task{abc #142}",
            "remove-task,last child = ActivityRecord{123 u0 com.example/.Main} in Task{abc #142}",
        ] {
            assert!(is_user_task_removal_reason(reason, true, false), "{reason}");
        }
        for reason in [
            "",
            "removeTask",
            "removeTask:by-recents",
            "remove-task:by-recents",
            "remove-task:pip",
            "remove-task,caller=ui",
            "removeChild:remove-task",
            "removeChild:remove-task last r=",
            "remove-task, last child = ",
            "removeChild:removeTask last r=ActivityRecord{123 u0 com.example/.Main}",
            "removeChild:removeChild:remove-task last r=ActivityRecord{123 u0 com.example/.Main}",
            "reParentTask:remove-task",
            "pip:remove-task",
            "removeChild:pip:remove-task last r=ActivityRecord{123 u0 com.example/.Main}",
            "swipe:finishActivity",
            "dismiss:pip",
            "killTask",
            "clearAllTasks",
            "cleanRecentTask",
            "clear-recents",
            "recent-task-trimmed",
            "removeChild",
            "reparent",
            "destroyActivity",
            "pip-dismiss-internal",
            "pip:dismiss",
            "removeChild:finishActivity last r=ActivityRecord{123 u0 com.example.removetask/.Main}",
            "removeChild:finishActivity last r=ActivityRecord{123 u0 com.example/.removeTask}",
            "removeChild:reason com.example:remove-task",
        ] {
            assert!(!is_user_task_removal_reason(reason, true, false), "{reason}");
        }
        assert!(!is_user_task_removal_reason("", false, true));
        assert!(!is_user_task_removal_reason("", false, false));
        assert!(!is_user_task_removal_reason("remove-task", false, true));
    }

    #[test]
    fn parses_dumpsys_recents_and_foreground_and_audio() {
        let recents = r#"
ACTIVITY MANAGER RECENT TASKS (dumpsys activity recents)
  * Recent #0: Task{a1b2c3 #142 type=standard A=10234:com.tencent.mm U=0}
    userId=0 effectiveUid=u0a234
    realActivity=com.tencent.mm/.ui.LauncherUI
    intent={act=android.intent.action.MAIN cmp=com.tencent.mm/.ui.LauncherUI}
  * Recent #1: Task{d4e5f6 #143 type=standard A=10300:com.example.app:remote}
    userId=10
    affinity=10300:com.example.app:remote
    realActivity=com.example.app/.Main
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

        let audio = "  AudioPlaybackConfiguration piid:12 type:AAudio u/pid:10200/555 state:started attr:USAGE_MEDIA\n";
        let resolve = |uid, pid| if uid == 10200 && pid == 555 {
            Some("com.netease.cloudmusic".into())
        } else { None };
        assert!(is_package_playing_audio_for_user("com.netease.cloudmusic", 0, audio, "", &resolve));
        assert!(!is_package_playing_audio_for_user("com.netease.cloud", 0, audio, "", &resolve));

        // Audio identity comes from the UID/PID, also on older Android releases.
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

        let media = "  com.spotify.music (userId=0)\n    ownerPid=12, ownerUid=10200, userId=0\n    package=com.spotify.music\n    active=false\n    state=PlaybackState {state=3, position=1200}\n  User Records:\n    state=30\n";
        assert!(!is_package_playing_audio_for_user("com.spotify.music", 0, "", media, &|_, _| None));

        let media_active = "  com.spotify.music (userId=0)\n    ownerPid=12, ownerUid=10200, userId=0\n    package=com.spotify.music\n    active=true\n    state=PlaybackState {state=3, position=1200}\n";
        assert!(is_package_playing_audio_for_user("com.spotify.music", 0, "", media_active, &|_, _| None));
        assert!(!is_package_playing_audio_for_user("com.spotify.music", 10, "", media_active, &|_, _| None));
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn removal_display_is_never_an_android_user() {
        for display_id in [0, 2, 10] {
            let line = format!("12-02 21:01:00.000 1000 100 101 I wm_task_removed: [142,142,{display_id},removeTask]");
            assert!(matches!(parse_trusted_event_line(&line), Some((AndroidEvent::TaskRemoved { user_id: None, .. }, _))));
        }
    }

    #[test]
    fn recents_needs_component_identity_and_preserves_unknown_user() {
        let affinity_only = "* Recent #0: Task{a123 #142 type=standard A=10200:com.other.package U=0}\n  userId=0\n  affinity=10200:com.other.package\n";
        assert!(parse_dumpsys_recents(affinity_only).is_empty());
        let missing_user = "* Recent #0: Task{a123 #142 type=standard}\n  realActivity=com.example.app/.Main\n";
        assert_eq!(parse_dumpsys_recents(missing_user)[0].user_id, -1);
    }

    #[test]
    fn media_metadata_cannot_supply_playback_state() {
        let media = "com.example.music (userId=0)\n  ownerPid=10, ownerUid=10200, userId=0\n  package=com.example.music\n  active=true\n  state=PlaybackState {state=2, position=1200}\n  metadata: episode state=3\n  queueTitle=active=true state=PLAYING\n";
        assert!(!is_package_playing_audio_for_user("com.example.music", 0, "", media, &|_, _| None));
        let playing = media.replace("{state=2,", "{state=3,");
        assert!(is_package_playing_audio_for_user("com.example.music", 0, "", &playing, &|_, _| None));
    }

    #[test]
    fn media_state_reads_only_the_initial_structural_value() {
        for state in [
            "PlaybackState {state=2, position=0, error=diagnostic state=3}",
            "PlaybackState {state=PAUSED(2), custom actions=[name=PLAYING(3)]}",
            "PlaybackState(state=2, error=state=PLAYING)",
            "PlaybackState{state=30, error=state=3}",
            "PlaybackState{state=3extra, error=state=3}",
            "PlaybackState{state=PLAYING(30), error=state=3}",
            "PlaybackState{error=state=3}",
        ] {
            let media = format!("ownerPid=12, ownerUid=10200, userId=0\npackage=com.example.player\nactive=true\nstate={state}\n");
            assert!(!is_package_playing_audio_for_user(
                "com.example.player", 0, "", &media, &|_, _| None
            ), "accepted non-playing state: {state}");
        }
        for state in [
            "PlaybackState {state=3, position=0, error=state=2}",
            "PlaybackState {state=PLAYING(3), position=0, custom actions=[]}",
            "PlaybackState(state=3, position=0)",
            "PlaybackState{state=PLAYING, position=0}",
            "3",
        ] {
            let media = format!("ownerPid=12, ownerUid=10200, userId=0\npackage=com.example.player\nactive=true\nstate={state}\n");
            assert!(is_package_playing_audio_for_user(
                "com.example.player", 0, "", &media, &|_, _| None
            ), "missed playing state: {state}");
        }
    }

    #[test]
    fn audio_attributes_cannot_supply_state_or_identity() {
        let resolve_player = |_, _| Some("com.example.player".into());
        for audio in [
            "AudioPlaybackConfiguration piid:1 u/pid:10200/123 state:paused attr:AudioAttributes tags=state:started",
            "AudioPlaybackConfiguration piid:1 u/pid:10200/123 state:started-extra attr:AudioAttributes",
            "AudioPlaybackConfiguration piid:1 state:started attr:AudioAttributes tags=u/pid:10200/123 pkg:com.example.player",
            "AudioPlaybackConfiguration piid:1 u/pid:10200/123extra state:started attr:AudioAttributes",
            "AudioPlaybackConfiguration piid:1 u/pid:10200/123 state:paused state:started attr:AudioAttributes",
        ] {
            assert!(!is_package_playing_audio_for_user(
                "com.example.player", 0, audio, "", &resolve_player
            ), "accepted untrusted audio fields: {audio}");
        }
        let audio = "AudioPlaybackConfiguration piid:1 u/pid:10201/123 state:started attr:AudioAttributes tags=pkg:com.example.player u/pid:10200/123";
        assert!(!is_package_playing_audio_for_user(
            "com.example.player", 0, audio, "", &|_, _| Some("com.example.other".into())
        ));
        // Even a package-looking token outside attributes cannot override UID ownership.
        let audio = "AudioPlaybackConfiguration piid:1 u/pid:10201/123 pkg:com.example.player state:started attr:AudioAttributes";
        assert!(!is_package_playing_audio_for_user(
            "com.example.player", 0, audio, "", &|_, _| Some("com.example.other".into())
        ));
    }

    #[test]
    fn audio_structural_formats_preserve_uid_and_user_identity() {
        for audio in [
            "AudioPlaybackConfiguration piid:1 type:android.media.AudioTrack u/pid:1010200/123 state:started attr:AudioAttributes tags=state:paused pkg:com.example.other",
            "ID:1 -- type:android.media.AudioTrack -- u/pid:1010200/123 -- state:started -- attr:AudioAttributes tags=state:paused",
            "AudioPlaybackConfiguration piid:1 u/pid:1010200/123 state=started attr:AudioAttributes",
        ] {
            let resolve = |uid, pid| if uid == 1010200 && pid == 123 {
                Some("com.example.player".into())
            } else { None };
            assert!(is_package_playing_audio_for_user("com.example.player", 10, audio, "", &resolve));
            assert!(!is_package_playing_audio_for_user("com.example.player", 0, audio, "", &resolve));
        }
    }

    #[test]
    fn recents_uses_formal_identity_and_supports_latest_task_fields() {
        let recents = "  * Recent #0: Task{a123 #142 type=standard A=10200:com.example.app U=0}\n    userId=10 effectiveUid=u10a200\n    intent={act=android.intent.action.VIEW cmp=com.example.viewer/.Main}\n    origActivity=com.example.alias/.Entry\n    mActivityComponent=com.example.app/.Main\n    Activities=[ActivityRecord{ab u10 com.example.viewer/.Main}]\n      realActivity=com.example.viewer/.Main\n    lastDescription=activity details\n";
        let entries = parse_dumpsys_recents(recents);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].user_id, 10);
        assert_eq!(entries[0].package, "com.example.app");
        let intent_only = "* Recent #0: TaskRecord{a123 #142 A=com.example.viewer U=0}\n  userId=0\n  intent={cmp=com.example.viewer/.Main}\n";
        assert!(parse_dumpsys_recents(intent_only).is_empty());
        let original = "* Recent #0: TaskRecord{a123 #142 A=com.example.app U=0}\n  userId=0\n  origActivity=com.example.app/.Entry\n";
        assert_eq!(parse_dumpsys_recents(original)[0].package, "com.example.app");
    }

    #[test]
    fn recents_rejects_ambiguous_or_duplicate_identity_records() {
        for body in [
            "  userId=0\n  userId=10\n  realActivity=com.example.app/.Main\n",
            "  userId=0\n  realActivity=com.example.app/.Main\n  mActivityComponent=com.example.app/.Other\n",
            "  userId=0\n  intent={act=android.intent.action.VIEW\n    continued details}\n  realActivity=com.example.app/.Main\n",
            "  userId=0\n  realActivity=com.example.app/.Main\ncontinued details\n",
            "  userId=0\n  realActivity=com.example.app/.Main additional text\n",
        ] {
            let recents = format!("* Recent #0: Task{{a123 #142 type=standard}}\n{body}");
            assert!(parse_dumpsys_recents(&recents).is_empty());
        }
        let misplaced = "* Recent #0: Task{a123 #142 type=standard}\n  userId=0\n  intent={cmp=com.example.app/.Main realActivity=com.example.app/.Main userId=10}\n";
        assert!(parse_dumpsys_recents(misplaced).is_empty());
    }

    #[test]
    fn media_owner_fields_keep_session_user_stable() {
        let media = "Music com.example.player/Music (userId=10)\n  ownerPid=12, ownerUid=1010200, userId=10\n  package=com.example.player\n  launchIntent=null\n  mediaButtonReceiver=null\n  active=true\n  flags=3\n  rating type=0\n  controllers: 1\n  state=PlaybackState {state=PLAYING(3), position=0, error=userId=0}\n  metadata: SessionImpl userId=0\n  queueTitle=track, size=1\n";
        assert!(is_package_playing_audio_for_user("com.example.player", 10, "", media, &|_, _| None));
        assert!(!is_package_playing_audio_for_user("com.example.player", 0, "", media, &|_, _| None));
        let conflicting_header = media.replacen("(userId=10)", "(userId=0)", 1);
        assert!(!is_package_playing_audio_for_user("com.example.player", 10, "", &conflicting_header, &|_, _| None));
    }

    #[test]
    fn media_requires_complete_owner_and_one_ordered_state_record() {
        for media in [
            "package=com.example.player\nactive=true\nstate=PlaybackState {state=3}\n",
            "ownerPid=12, userId=0\npackage=com.example.player\nactive=true\nstate=PlaybackState {state=3}\n",
            "ownerPid=12, ownerUid=10200, userId=0\npackage=com.example.player\nactive=false\nactive=true\nstate=PlaybackState {state=3}\n",
            "ownerPid=12, ownerUid=10200, userId=0\npackage=com.example.player\nactive=true\nstate=PlaybackState {state=2}\nstate=PlaybackState {state=3}\n",
            "ownerPid=12, ownerUid=10200, userId=0\npackage=com.example.player\nlaunchIntent=null\ncontinued details\nactive=true\nstate=PlaybackState {state=3}\n",
        ] {
            assert!(!is_package_playing_audio_for_user("com.example.player", 0, "", media, &|_, _| None));
        }
        let sessions = "Music com.example.player/Music (userId=10)\n  ownerPid=12, ownerUid=1010200, userId=10\n  package=com.example.player\n  active=true\n  state=PlaybackState {state=3}\nMusic com.example.player/Music/2 (userId=0)\n  ownerPid=13, ownerUid=10200, userId=0\n  package=com.example.player\n  active=true\n  state=PlaybackState {state=3}\n";
        assert!(is_package_playing_audio_for_user("com.example.player", 0, "", sessions, &|_, _| None));
    }

    #[test]
    fn strict_system_header_requires_timestamp_and_exact_fields() {
        for line in [
            "bad-date bad-time 1000 100 101 I wm_task_removed: [142,142,0,removeTask]",
            "12-02 21:01:00.000 1000 100 101 I ignored wm_task_removed: [142,142,0,removeTask]",
        ] {
            assert!(parse_trusted_event_line(line).is_none());
        }
    }
    #[test]
    fn foreground_uses_only_formal_field_lines() {
        let descriptions = "intent={act=example mResumedActivity: com.example.notes/.Main}\nlastDescription=mFocusedApp=com.example.notes/.Main\n";
        assert!(parse_foreground_targets(descriptions).is_empty());
        let formal = "  topResumedActivity=ActivityRecord{ab u10 com.example.notes/.Main t12}\n";
        assert!(parse_foreground_targets(formal).contains(&(Some(10), "com.example.notes".into())));
    }
}
