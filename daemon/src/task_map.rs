//! Bounded in-memory TaskID -> Package mapping with O(1) amortized LRU eviction.

use std::collections::{HashMap, VecDeque};

use crate::events::RecentTaskEntry;

pub const DEFAULT_MAX_TASKS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskEntry {
    pub task_id: i32,
    pub package: String,
    pub component: String,
    pub user_id: i32,
    last_seen_seq: u64,
}

pub struct TaskMap {
    capacity: usize,
    seq: u64,
    entries: HashMap<i32, TaskEntry>,
    lru_queue: VecDeque<(i32, u64)>,
}

impl TaskMap {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(32),
            seq: 0,
            entries: HashMap::new(),
            lru_queue: VecDeque::new(),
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
        if let Some(existing) = self.entries.get_mut(&task_id) {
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
                user_id: user_id.max(0),
                last_seen_seq: seq,
            },
        );
        self.record_lru(task_id, seq);
    }

    pub fn touch(&mut self, task_id: i32, user_id: i32) {
        self.seq = self.seq.saturating_add(1);
        let seq = self.seq;
        if let Some(existing) = self.entries.get_mut(&task_id) {
            existing.last_seen_seq = seq;
            if user_id >= 0 {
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
        self.entries.remove(&task_id)
    }

    pub fn seed_from_entries(&mut self, entries: Vec<RecentTaskEntry>) {
        for item in entries {
            self.upsert(item.task_id, item.package, item.component, item.user_id);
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
                self.entries.remove(&tid);
                return;
            }
        }
        if let Some((&oldest_id, _)) = self
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.last_seen_seq)
        {
            self.entries.remove(&oldest_id);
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
