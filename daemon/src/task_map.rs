//! Bounded in-memory TaskID -> Package mapping with O(1) amortized LRU eviction.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::events::RecentTaskEntry;

pub const DEFAULT_MAX_TASKS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskEntry {
    pub task_id: i32,
    pub package: String,
    pub component: String,
    pub user_id: i32,
    last_seen_seq: u64,
    removal_requested: bool,
}

pub struct TaskMap {
    capacity: usize,
    seq: u64,
    entries: HashMap<i32, TaskEntry>,
    lru_queue: VecDeque<(i32, u64)>,
    removal_requests: HashSet<i32>,
    removal_order: VecDeque<i32>,
}

impl TaskMap {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(32),
            seq: 0,
            entries: HashMap::new(),
            lru_queue: VecDeque::new(),
            removal_requests: HashSet::new(),
            removal_order: VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn record_lru(&mut self, task_id: i32, seq: u64) {
        self.lru_queue.push_back((task_id, seq));
        if self.lru_queue.len() > self.capacity.saturating_mul(4) {
            self.compact_lru();
        }
    }

    fn compact_lru(&mut self) {
        let entries = &self.entries;
        self.lru_queue.retain(|&(tid, qseq)| {
            entries
                .get(&tid)
                .map(|e| e.last_seen_seq == qseq)
                .unwrap_or(false)
        });
    }

    pub fn upsert(&mut self, task_id: i32, package: String, component: String, user_id: i32) {
        self.seq = self.seq.saturating_add(1);
        let seq = self.seq;
        let removal_requested = self.removal_requests.contains(&task_id);
        if let Some(existing) = self.entries.get_mut(&task_id) {
            existing.removal_requested |= removal_requested;
            if !package.is_empty() {
                existing.package = package;
            }
            if !component.is_empty() {
                existing.component = component;
            }
            if user_id >= 0 {
                existing.user_id = user_id;
            }
            existing.last_seen_seq = seq;
            self.record_lru(task_id, seq);
            return;
        }
        if self.entries.len() >= self.capacity {
            self.evict_oldest();
        }
        self.entries.insert(
            task_id,
            TaskEntry {
                task_id,
                package,
                component,
                user_id,
                last_seen_seq: seq,
                removal_requested,
            },
        );
        self.record_lru(task_id, seq);
    }

    pub fn begin_task(&mut self, task_id: i32, user_id: i32) {
        self.remove(task_id);
        self.removal_requests.remove(&task_id);
        // Remove the old queue slot too: it must not evict a reused ID's new claim.
        self.removal_order.retain(|&seen| seen != task_id);
        self.upsert(task_id, String::new(), String::new(), user_id);
    }

    pub fn removal_requested(&self, task_id: i32) -> bool {
        self.entries.get(&task_id).is_some_and(|entry| entry.removal_requested)
            || self.removal_requests.contains(&task_id)
    }

    /// Consume one removal request per observed task lifecycle. Active entries
    /// retain their flag even after the separate bounded tombstones rotate.
    pub fn mark_removal_requested(&mut self, task_id: i32) -> bool {
        let already_requested = self.removal_requested(task_id);
        if let Some(entry) = self.entries.get_mut(&task_id) {
            entry.removal_requested = true;
        }
        if already_requested {
            return false;
        }
        self.remember_removal(task_id);
        true
    }

    fn remember_removal(&mut self, task_id: i32) {
        if !self.removal_requests.insert(task_id) {
            self.removal_order.retain(|&seen| seen != task_id);
        }
        self.removal_order.push_back(task_id);
        while self.removal_order.len() > self.capacity {
            if let Some(oldest) = self.removal_order.pop_front() {
                self.removal_requests.remove(&oldest);
            }
        }
    }

    /// Bind only a newly observed task's first activity. Later activities may be
    /// supplied by another application and must not change the Recents owner.
    pub fn bind_activity(&mut self, task_id: i32, package: String, component: String, user_id: i32) {
        let Some(entry) = self.entries.get(&task_id) else { return };
        if entry.package.is_empty() {
            self.upsert(task_id, package, component, user_id);
        } else {
            self.touch(task_id, user_id);
        }
    }

    pub fn touch(&mut self, task_id: i32, user_id: i32) {
        self.seq = self.seq.saturating_add(1);
        let seq = self.seq;
        if let Some(existing) = self.entries.get_mut(&task_id) {
            existing.last_seen_seq = seq;
            if existing.user_id < 0 && user_id >= 0 {
                existing.user_id = user_id;
            }
            self.record_lru(task_id, seq);
        }
    }

    pub fn touch_package(&mut self, package: &str, user_id: i32) {
        let matching: Vec<i32> = self
            .entries
            .values()
            .filter(|e| e.package == package && (user_id < 0 || e.user_id == user_id))
            .map(|e| e.task_id)
            .collect();
        for tid in matching {
            self.touch(tid, user_id);
        }
    }

    pub fn get(&self, task_id: i32) -> Option<&TaskEntry> {
        self.entries.get(&task_id)
    }

    pub fn remove(&mut self, task_id: i32) -> Option<TaskEntry> {
        let entry = self.entries.remove(&task_id);
        if entry.as_ref().is_some_and(|entry| entry.removal_requested) {
            self.remember_removal(task_id);
        }
        entry
    }

    pub fn seed_from_entries(&mut self, entries: Vec<RecentTaskEntry>) {
        // Snapshot refresh is not a new lifecycle. Capture both sources before
        // removals/evictions can rotate the bounded tombstones.
        let consumed: HashSet<i32> = self.removal_requests.iter().copied()
            .chain(self.entries.iter().filter(|(_, entry)| entry.removal_requested).map(|(&id, _)| id))
            .collect();
        let previous = std::mem::take(&mut self.entries);
        for (task_id, entry) in previous {
            if entry.removal_requested {
                self.remember_removal(task_id);
            }
        }
        // dumpsys emits newest first; reverse insertion retains the newest tasks.
        self.lru_queue.clear();
        for item in entries.into_iter().rev() {
            let task_id = item.task_id;
            self.upsert(task_id, item.package, item.component, item.user_id);
            if consumed.contains(&task_id) {
                if let Some(entry) = self.entries.get_mut(&task_id) {
                    entry.removal_requested = true;
                }
            }
        }
    }

    fn evict_oldest(&mut self) {
        while let Some((tid, qseq)) = self.lru_queue.pop_front() {
            if self
                .entries
                .get(&tid)
                .map(|e| e.last_seen_seq == qseq)
                .unwrap_or(false)
            {
                self.remove(tid);
                return;
            }
        }
        if let Some((&oldest_id, _)) = self
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.last_seen_seq)
        {
            self.remove(oldest_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_map_evicts_oldest_when_capacity_exceeded() {
        let mut map = TaskMap::new(32);
        for i in 1..=32 {
            map.upsert(i, format!("com.pkg.a{i}"), format!("com.pkg.a{i}/.Main"), 0);
        }
        assert_eq!(map.len(), 32);
        // Touch task 1 so task 2 becomes the oldest.
        map.touch(1, 0);
        map.upsert(33, "com.pkg.a33".into(), "com.pkg.a33/.Main".into(), 0);
        assert_eq!(map.len(), 32);
        assert!(map.get(1).is_some());
        assert!(map.get(2).is_none());
        assert!(map.get(33).is_some());
    }

    #[test]
    fn task_map_touch_package_keeps_active_entry_and_preserves_non_zero_user() {
        let mut map = TaskMap::new(32);
        map.upsert(1, "com.keep.alive".into(), "com.keep.alive/.Main".into(), 10);
        // Unknown user (-1) must not clobber user 10.
        map.upsert(1, "com.keep.alive".into(), "".into(), -1);
        assert_eq!(map.get(1).unwrap().user_id, 10);

        for i in 2..=32 {
            map.upsert(i, format!("com.pkg.a{i}"), format!("com.pkg.a{i}/.Main"), 0);
        }
        map.touch_package("com.keep.alive", 10);
        map.upsert(33, "com.pkg.a33".into(), "com.pkg.a33/.Main".into(), 0);
        assert!(map.get(1).is_some(), "touched package entry should stay");
        assert!(map.get(2).is_none());
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn task_owner_survives_cross_package_activity_and_unknown_user() {
        let mut map = TaskMap::new(32);
        map.begin_task(142, -1);
        map.bind_activity(142, "com.example.owner".into(), "com.example.owner/.Main".into(), 10);
        map.bind_activity(142, "com.example.viewer".into(), "com.example.viewer/.Document".into(), 10);
        let entry = map.get(142).unwrap();
        assert_eq!(entry.package, "com.example.owner");
        assert_eq!(entry.user_id, 10);
        map.bind_activity(200, "com.example.viewer".into(), "com.example.viewer/.Document".into(), 0);
        assert!(map.get(200).is_none(), "an activity alone does not establish a missing task owner");
        map.begin_task(143, -1);
        assert_eq!(map.get(143).unwrap().user_id, -1);
    }

    #[test]
    fn active_removal_marker_survives_tombstone_rotation_refresh_and_eviction() {
        let mut map = TaskMap::new(32);
        map.begin_task(142, 10);
        map.bind_activity(142, "com.example.owner".into(), "com.example.owner/.Main".into(), 10);
        assert!(map.mark_removal_requested(142));
        for task in 1000..1034 {
            map.begin_task(task, 10);
            map.bind_activity(task, "com.example.other".into(), "com.example.other/.Main".into(), 10);
            map.mark_removal_requested(task);
            map.touch(142, 10);
        }
        assert!(map.get(142).is_some());
        assert!(!map.removal_requests.contains(&142), "exercise eviction of the global tombstone");
        assert!(map.removal_requested(142), "active entry retains its own consumed state");
        assert!(!map.mark_removal_requested(142));

        map.seed_from_entries(vec![RecentTaskEntry {
            task_id: 142, user_id: 10, package: "com.example.owner".into(), component: "com.example.owner/.Main".into(),
        }]);
        for task in 2000..2034 {
            map.mark_removal_requested(task);
        }
        assert!(!map.removal_requests.contains(&142));
        assert!(map.removal_requested(142), "snapshot preserves the active flag independently");

        map.remove(142);
        assert!(map.removal_requests.contains(&142), "actual removal restores a tombstone");
        map.upsert(142, "com.example.owner".into(), "com.example.owner/.Main".into(), 10);
        for task in 3000..3034 {
            map.mark_removal_requested(task);
        }
        assert!(!map.removal_requests.contains(&142));
        assert!(map.removal_requested(142), "upsert copies a tombstone into the active entry");
        for task in 4000..4032 {
            map.upsert(task, "com.example.other".into(), "com.example.other/.Main".into(), 10);
        }
        assert!(map.get(142).is_none(), "exercise LRU eviction of the consumed active entry");
        assert!(map.removal_requests.contains(&142), "LRU removal restores a tombstone");

        map.seed_from_entries(vec![RecentTaskEntry {
            task_id: 142, user_id: 10, package: "com.example.owner".into(), component: "com.example.owner/.Main".into(),
        }]);
        for task in 5000..5034 {
            map.mark_removal_requested(task);
        }
        assert!(!map.removal_requests.contains(&142));
        assert!(map.removal_requested(142), "snapshot copies a tombstone into the active entry");
        map.begin_task(142, 10);
        assert!(!map.removal_requested(142), "only observed recreation resets the lifecycle");
        assert!(map.removal_requests.len() <= 32);
        assert!(map.removal_order.len() <= 32);
        assert!(map.entries.len() <= 32);
    }

    #[test]
    fn removal_request_survives_removal_and_snapshot_until_task_recreation() {
        let mut map = TaskMap::new(32);
        map.begin_task(142, 10);
        map.bind_activity(142, "com.example.owner".into(), "com.example.owner/.Main".into(), 10);
        assert!(map.mark_removal_requested(142));
        assert!(!map.mark_removal_requested(142));
        map.remove(142);
        assert!(map.removal_requested(142));
        map.seed_from_entries(vec![RecentTaskEntry {
            task_id: 142, user_id: 10, package: "com.example.owner".into(), component: "com.example.owner/.Main".into(),
        }]);
        assert!(map.removal_requested(142));

        for task in 200..216 {
            assert!(map.mark_removal_requested(task));
        }
        map.begin_task(142, 10);
        assert!(!map.removal_requested(142));
        assert!(map.mark_removal_requested(142));
        for task in 216..232 {
            assert!(map.mark_removal_requested(task));
        }
        assert!(map.removal_requested(142), "old queue slot must not evict the new lifecycle");
        assert!(!map.removal_requested(200));
        assert_eq!(map.removal_requests.len(), 32);
        assert_eq!(map.removal_order.len(), 32);
    }

    #[test]
    fn recents_snapshot_discards_stale_and_retains_newest_tasks() {
        let mut map = TaskMap::new(32);
        map.upsert(999, "com.stale.app".into(), "com.stale.app/.Main".into(), 0);
        let entries = (0..40).map(|i| RecentTaskEntry {
            task_id: i, user_id: 10, package: format!("com.example.app{i}"), component: format!("com.example.app{i}/.Main")
        }).collect();
        map.seed_from_entries(entries);
        assert!(map.get(999).is_none());
        assert_eq!(map.len(), 32);
        assert!(map.get(0).is_some());
        assert!(map.get(31).is_some());
        assert!(map.get(39).is_none());
    }
}
