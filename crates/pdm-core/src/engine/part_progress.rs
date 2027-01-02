//! Fixed-part progress tracking for the Progress Map.
//! Parts are planned once; writes are attributed by file offset into those ranges.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// One fixed byte range on the file (half-open: `[start, end)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartRange {
    pub start: u64,
    pub end: u64,
}

impl PartRange {
    pub fn len(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }
}

/// Cache-line padded atomic counter preventing cross-core false sharing when
/// up to 64 concurrent workers update adjacent parts simultaneously.
#[repr(align(64))]
struct CachePaddedAtomicU64(AtomicU64);

impl CachePaddedAtomicU64 {
    #[inline]
    const fn new(v: u64) -> Self {
        Self(AtomicU64::new(v))
    }
}

/// Thread-safe tracker: each write is attributed to fixed part ranges by offset.
pub struct PartProgressTracker {
    ranges: Vec<PartRange>,
    downloaded: Vec<CachePaddedAtomicU64>,
    version: CachePaddedAtomicU64,
    sorted: bool,
}

impl PartProgressTracker {
    pub fn new(ranges: Vec<PartRange>) -> Arc<Self> {
        let sorted = ranges.windows(2).all(|w| w[0].end <= w[1].start);
        let downloaded = ranges
            .iter()
            .map(|_| CachePaddedAtomicU64::new(0))
            .collect();
        Arc::new(Self {
            ranges,
            downloaded,
            version: CachePaddedAtomicU64::new(0),
            sorted,
        })
    }

    /// Seed each part's downloaded bytes (e.g. from DB after pause). Caps at part length.
    pub fn seed_from_parts(self: &Arc<Self>, part_downloaded: &[u64]) {
        let mut changed = false;
        for (i, range) in self.ranges.iter().enumerate() {
            let done = part_downloaded
                .get(i)
                .copied()
                .unwrap_or(0)
                .min(range.len());
            if self.downloaded[i].0.swap(done, Ordering::Relaxed) != done {
                changed = true;
            }
        }
        if changed {
            self.version.0.fetch_add(1, Ordering::Release);
        }
    }

    #[inline]
    fn add_capped(&self, idx: usize, add: u64, cap: u64) -> bool {
        let slot = &self.downloaded[idx].0;
        let mut cur = slot.load(Ordering::Relaxed);
        loop {
            if cur >= cap {
                return false;
            }
            let next = cur.saturating_add(add).min(cap);
            match slot.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Attribute `len` bytes written at absolute file `offset` into overlapping parts.
    /// Uses O(log N) binary search (`partition_point`) when ranges are sorted & disjoint.
    pub fn record_write(&self, offset: u64, len: u64) {
        if len == 0 || self.ranges.is_empty() {
            return;
        }
        let write_end = offset.saturating_add(len);
        let mut changed = false;
        if self.sorted {
            let start_idx = self.ranges.partition_point(|r| r.end <= offset);
            for i in start_idx..self.ranges.len() {
                let range = &self.ranges[i];
                if range.start >= write_end {
                    break;
                }
                let overlap_start = offset.max(range.start);
                let overlap_end = write_end.min(range.end);
                if overlap_end > overlap_start
                    && self.add_capped(i, overlap_end - overlap_start, range.len())
                {
                    changed = true;
                }
            }
        } else {
            for (i, range) in self.ranges.iter().enumerate() {
                let overlap_start = offset.max(range.start);
                let overlap_end = write_end.min(range.end);
                if overlap_end > overlap_start
                    && self.add_capped(i, overlap_end - overlap_start, range.len())
                {
                    changed = true;
                }
            }
        }
        if changed {
            self.version.0.fetch_add(1, Ordering::Release);
        }
    }

    /// Monotonic revision bumped whenever any part counter changes. Allows
    /// progress reporters to skip snapshot allocations while idle/stalled.
    #[inline]
    pub fn version(&self) -> u64 {
        self.version.0.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> Vec<u64> {
        let mut out = Vec::with_capacity(self.downloaded.len());
        self.snapshot_into(&mut out);
        out
    }

    pub fn snapshot_into(&self, out: &mut Vec<u64>) {
        out.clear();
        out.extend(self.downloaded.iter().map(|a| a.0.load(Ordering::Relaxed)));
    }

    pub fn ranges(&self) -> &[PartRange] {
        &self.ranges
    }
}

/// Pure helper: apply a write into a mutable downloaded slice (for tests / offline).
pub fn apply_write_to_parts(ranges: &[PartRange], downloaded: &mut [u64], offset: u64, len: u64) {
    assert_eq!(ranges.len(), downloaded.len());
    if len == 0 {
        return;
    }
    let write_end = offset.saturating_add(len);
    for (i, range) in ranges.iter().enumerate() {
        let overlap_start = offset.max(range.start);
        let overlap_end = write_end.min(range.end);
        if overlap_end > overlap_start {
            let add = overlap_end - overlap_start;
            downloaded[i] = downloaded[i].saturating_add(add).min(range.len());
        }
    }
}

/// Part fill percent 0–100 for Progress Map cells.
pub fn part_percent(downloaded: u64, start: u64, end: u64) -> u32 {
    let len = end.saturating_sub(start);
    if len == 0 {
        return 0;
    }
    let pct = (downloaded.min(len) as u128 * 100) / len as u128;
    pct.min(100) as u32
}

/// Rebuild remaining Range tasks from fixed parts (for resume when gob tasks missing).
/// Each incomplete part becomes `Task { offset: start + done, length: remaining }`.
pub fn remaining_tasks_from_parts(
    ranges: &[PartRange],
    part_downloaded: &[u64],
) -> Vec<crate::types::Task> {
    ranges
        .iter()
        .enumerate()
        .filter_map(|(i, range)| {
            let done = part_downloaded
                .get(i)
                .copied()
                .unwrap_or(0)
                .min(range.len());
            let left = range.len().saturating_sub(done);
            if left == 0 {
                None
            } else {
                Some(crate::types::Task {
                    offset: range.start + done,
                    length: left,
                })
            }
        })
        .collect()
}

/// Derive per-part downloaded bytes from remaining tasks: everything a task
/// doesn't cover is done. Inverse of [`remaining_tasks_from_parts`], used to
/// reconcile gob task lists with fixed part ranges.
pub fn parts_downloaded_from_tasks(ranges: &[PartRange], tasks: &[crate::types::Task]) -> Vec<u64> {
    ranges
        .iter()
        .map(|range| {
            let len = range.len();
            let remaining: u64 = tasks.iter().fold(0u64, |acc, t| {
                let t_end = t.offset.saturating_add(t.length);
                let s = t.offset.max(range.start);
                let e = t_end.min(range.end);
                acc.saturating_add(e.saturating_sub(s))
            });
            len.saturating_sub(remaining.min(len))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_write_splits_across_parts() {
        let ranges = vec![
            PartRange { start: 0, end: 100 },
            PartRange {
                start: 100,
                end: 200,
            },
        ];
        let mut dl = vec![0u64; 2];
        apply_write_to_parts(&ranges, &mut dl, 80, 40); // 80..120
        assert_eq!(dl, vec![20, 20]);
    }

    #[test]
    fn apply_write_caps_at_part_len() {
        let ranges = vec![PartRange { start: 0, end: 50 }];
        let mut dl = vec![40u64];
        apply_write_to_parts(&ranges, &mut dl, 0, 100);
        assert_eq!(dl[0], 50);
    }

    #[test]
    fn apply_write_outside_parts_is_noop() {
        let ranges = vec![PartRange { start: 0, end: 100 }];
        let mut dl = vec![10u64];
        apply_write_to_parts(&ranges, &mut dl, 500, 10);
        assert_eq!(dl[0], 10);
    }

    #[test]
    fn tracker_record_write_and_snapshot() {
        let t = PartProgressTracker::new(vec![
            PartRange { start: 0, end: 100 },
            PartRange {
                start: 100,
                end: 300,
            },
        ]);
        t.record_write(50, 100); // 50..150 → 50 in p0, 50 in p1
        assert_eq!(t.snapshot(), vec![50, 50]);
    }

    #[test]
    fn parts_from_tasks_inverse_of_remaining() {
        let ranges = vec![
            PartRange { start: 0, end: 500 },
            PartRange {
                start: 500,
                end: 1000,
            },
        ];
        // 50 bytes remain mid-part-0, 300 remain at the tail of part 1
        let tasks = vec![
            crate::types::Task {
                offset: 450,
                length: 50,
            },
            crate::types::Task {
                offset: 700,
                length: 300,
            },
        ];
        assert_eq!(parts_downloaded_from_tasks(&ranges, &tasks), vec![450, 200]);
        // no tasks → everything done
        assert_eq!(parts_downloaded_from_tasks(&ranges, &[]), vec![500, 500]);
        // tasks covering everything → nothing done
        let full = remaining_tasks_from_parts(&ranges, &[0, 0]);
        assert_eq!(parts_downloaded_from_tasks(&ranges, &full), vec![0, 0]);
    }

    #[test]
    fn seed_from_parts_respects_saved_progress() {
        let t = PartProgressTracker::new(vec![
            PartRange { start: 0, end: 100 },
            PartRange {
                start: 100,
                end: 200,
            },
        ]);
        t.seed_from_parts(&[100, 30]);
        assert_eq!(t.snapshot(), vec![100, 30]);
    }

    #[test]
    fn remaining_tasks_skips_complete_parts() {
        let ranges = vec![
            PartRange { start: 0, end: 100 },
            PartRange {
                start: 100,
                end: 300,
            },
            PartRange {
                start: 300,
                end: 400,
            },
        ];
        let tasks = remaining_tasks_from_parts(&ranges, &[100, 50, 0]);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].offset, 150);
        assert_eq!(tasks[0].length, 150);
        assert_eq!(tasks[1].offset, 300);
        assert_eq!(tasks[1].length, 100);
    }

    #[test]
    fn part_percent_basic() {
        assert_eq!(part_percent(0, 0, 100), 0);
        assert_eq!(part_percent(50, 0, 100), 50);
        assert_eq!(part_percent(100, 0, 100), 100);
        assert_eq!(part_percent(200, 0, 100), 100);
        assert_eq!(part_percent(0, 0, 0), 0);
    }

    #[test]
    fn tracker_binary_search_across_64_parts_matches_linear() {
        let ranges: Vec<PartRange> = (0..64)
            .map(|i| PartRange {
                start: i * 1000,
                end: (i + 1) * 1000,
            })
            .collect();
        let tracker = PartProgressTracker::new(ranges.clone());
        let mut expected = vec![0u64; 64];

        for (offset, len) in [
            (0, 500),
            (950, 150),
            (31_900, 2200),
            (63_500, 1000),
            (70_000, 500),
        ] {
            tracker.record_write(offset, len);
            apply_write_to_parts(&ranges, &mut expected, offset, len);
        }
        assert_eq!(tracker.snapshot(), expected);
    }

    #[test]
    fn tracker_version_advances_only_on_real_progress_and_snapshot_into_reuses_vec() {
        let tracker = PartProgressTracker::new(vec![
            PartRange { start: 0, end: 100 },
            PartRange {
                start: 100,
                end: 200,
            },
        ]);
        assert_eq!(tracker.version(), 0);
        // Zero-length write and out-of-range write must not bump version.
        tracker.record_write(0, 0);
        tracker.record_write(500, 50);
        assert_eq!(tracker.version(), 0);

        tracker.record_write(0, 100);
        let v1 = tracker.version();
        assert!(v1 > 0);
        // Writing again into an already-saturated part must not bump version.
        tracker.record_write(0, 100);
        assert_eq!(tracker.version(), v1);

        let mut buf = Vec::with_capacity(8);
        let ptr = buf.as_ptr();
        tracker.snapshot_into(&mut buf);
        assert_eq!(buf, vec![100, 0]);
        assert_eq!(buf.as_ptr(), ptr);
    }
}
