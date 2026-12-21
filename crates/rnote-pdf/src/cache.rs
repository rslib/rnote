use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use crate::{RenderedPage, TintMode};

pub const DEFAULT_CACHE_BYTES: usize = 24 * 1024 * 1024;

pub type PdfCacheKey = (PathBuf, i64, usize, u16, TintMode);

struct CacheEntry {
    stamp: u64,
    page: Arc<RenderedPage>,
}

/// Byte-counted LRU cache for rendered PDF pages.
pub struct PdfPageCache {
    max_bytes: usize,
    total_bytes: usize,
    tick: u64,
    entries: HashMap<PdfCacheKey, CacheEntry>,
    order: VecDeque<(PdfCacheKey, u64)>,
}

impl PdfPageCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            total_bytes: 0,
            tick: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    pub fn get(&mut self, key: &PdfCacheKey) -> Option<Arc<RenderedPage>> {
        let entry = self.entries.get_mut(key)?;
        self.tick += 1;
        entry.stamp = self.tick;
        let page = Arc::clone(&entry.page);
        self.order.push_back((key.clone(), self.tick));
        if self.order.len() > self.entries.len().saturating_mul(4).max(64) {
            self.compact_order();
        }
        Some(page)
    }

    pub fn insert(&mut self, key: PdfCacheKey, page: Arc<RenderedPage>) {
        let bytes = page.byte_len();
        if bytes > self.max_bytes {
            if let Some(old) = self.entries.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(old.page.byte_len());
            }
            return;
        }

        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.page.byte_len());
        }

        self.tick += 1;
        let stamp = self.tick;
        self.total_bytes += bytes;
        self.entries.insert(key.clone(), CacheEntry { stamp, page });
        self.order.push_back((key, stamp));

        while self.total_bytes > self.max_bytes {
            let Some((evict_key, evict_stamp)) = self.order.pop_front() else {
                break;
            };
            if self
                .entries
                .get(&evict_key)
                .is_some_and(|e| e.stamp == evict_stamp)
                && let Some(removed) = self.entries.remove(&evict_key)
            {
                self.total_bytes = self.total_bytes.saturating_sub(removed.page.byte_len());
            }
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
    }

    fn compact_order(&mut self) {
        let mut compacted = VecDeque::with_capacity(self.entries.len());
        while let Some((k, stamp)) = self.order.pop_front() {
            if self.entries.get(&k).is_some_and(|e| e.stamp == stamp) {
                compacted.push_back((k, stamp));
            }
        }
        self.order = compacted;
    }
}
