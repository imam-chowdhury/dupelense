//! Byte-bounded LRU cache for decoded thumbnails.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

pub struct ThumbCache {
    budget: usize,
    used: usize,
    map: HashMap<(PathBuf, i64, u32), Thumb>,
    order: VecDeque<(PathBuf, i64, u32)>,
}

impl ThumbCache {
    pub fn new(budget_bytes: usize) -> Self {
        Self { budget: budget_bytes, used: 0, map: HashMap::new(), order: VecDeque::new() }
    }

    pub fn used_bytes(&self) -> usize {
        self.used
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Key includes mtime so an edited file is never served from a stale thumbnail.
    pub fn get(&mut self, path: &PathBuf, mtime_ns: i64, side: u32) -> Option<Thumb> {
        let key = (path.clone(), mtime_ns, side);
        let hit = self.map.get(&key).cloned();
        if hit.is_some() {
            self.order.retain(|k| *k != key);
            self.order.push_back(key);
        }
        hit
    }

    pub fn put(&mut self, path: PathBuf, mtime_ns: i64, side: u32, t: Thumb) {
        let key = (path, mtime_ns, side);
        let sz = t.rgba.len();
        if sz > self.budget {
            return;
        }
        if let Some(old) = self.map.remove(&key) {
            self.used -= old.rgba.len();
            self.order.retain(|k| *k != key);
        }
        while self.used + sz > self.budget {
            match self.order.pop_front() {
                Some(k) => {
                    if let Some(o) = self.map.remove(&k) {
                        self.used -= o.rgba.len();
                    }
                }
                None => break,
            }
        }
        self.used += sz;
        self.order.push_back(key.clone());
        self.map.insert(key, t);
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.used = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(n: usize) -> Thumb {
        Thumb { width: 1, height: 1, rgba: Arc::new(vec![0; n]) }
    }

    #[test]
    fn evicts_oldest_within_budget() {
        let mut c = ThumbCache::new(1000);
        for i in 0..10 {
            c.put(PathBuf::from(format!("f{i}")), 0, 64, t(300));
        }
        assert!(c.used_bytes() <= 1000);
        assert!(c.get(&PathBuf::from("f0"), 0, 64).is_none());
        assert!(c.get(&PathBuf::from("f9"), 0, 64).is_some());
    }

    #[test]
    fn stale_mtime_misses() {
        let mut c = ThumbCache::new(1000);
        c.put(PathBuf::from("a"), 1, 64, t(10));
        assert!(c.get(&PathBuf::from("a"), 2, 64).is_none());
    }
}
