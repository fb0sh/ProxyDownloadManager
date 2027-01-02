use crate::types::{DownloadItem, DownloadPart, PartStatus, Phase};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// In-memory runtime state for active downloads.
/// Updates are cheap (no DB). Flushed to DB periodically by a background task.
pub struct DownloadManagerState {
    inner: Mutex<HashMap<u64, DownloadRuntime>>,
    /// Serializes DB progress flushes with `invalidate_for_restart` without
    /// ever holding `inner` across SQLite disk I/O.
    flush_gate: Mutex<()>,
}

#[derive(Clone, Debug)]
pub struct DownloadRuntime {
    pub downloaded: u64,
    /// Per-part downloaded bytes for Progress Map (aligned with DownloadItem.parts).
    pub part_downloaded: Vec<u64>,
    /// Value of `downloaded` at the time of the last DB flush.
    last_flushed: u64,
    /// Whether part progress needs to be written to DB.
    parts_dirty: bool,
    /// Whether the DB parts row was already restructured to a single cell
    /// (Concurrent → Single degrade happens at most once per engine run).
    single_reset: bool,
    /// Set when progress records were invalidated for a truncate-and-restart:
    /// progress events already queued before the restart are stale and must
    /// be dropped until the restart's own reset event arrives.
    restart_pending: bool,
    /// Cached known total size (0 = unknown), avoiding SQLite SELECT on every HLS segment.
    total_size: u64,
    /// Cached immutable part `(start, end)` ranges so 1s flushes avoid SQLite SELECT + JSON parse
    /// and share ranges via `Arc` without copying a `Vec` on every flush tick.
    part_ranges: Arc<[(u64, u64)]>,
    /// Cached last phase, avoiding SQLite SELECT/UPDATE on unchanged phases.
    last_phase: Option<Phase>,
    /// Generation bumped on `register` / `arm_restart` to guard async batch flushes.
    generation: u64,
}

/// Result of applying one progress event.
pub struct ApplyOutcome {
    /// False when the event was dropped (unregistered id or stale
    /// pre-restart event).
    pub applied: bool,
    /// True exactly once per engine run: the first reset-to-single event,
    /// which is when the DB parts row must be restructured.
    pub first_single_reset: bool,
}

/// Recover from a poisoned mutex by unwrapping the guard.
/// This is safe because our lock regions don't do I/O that could fail —
/// a panic inside a lock is a bug, and we'd rather propagate the panic
/// than silently lose all progress updates.
fn recover_lock<T>(result: Result<T, std::sync::PoisonError<T>>) -> T {
    result.unwrap_or_else(|e| e.into_inner())
}

impl DownloadManagerState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            flush_gate: Mutex::new(()),
        }
    }

    /// Acquire the flush serialization gate (used by `invalidate_for_restart`
    /// so an in-flight batch flush finishes before a DB reset).
    pub fn lock_flush_gate(&self) -> std::sync::MutexGuard<'_, ()> {
        recover_lock(self.flush_gate.lock())
    }

    /// Register a new active download (called when download starts).
    pub fn register(&self, id: u64) {
        self.register_with_meta(id, 0, Some(Phase::Downloading));
    }

    /// Register a new active download with cached metadata (`total_size` and initial phase).
    pub fn register_with_meta(&self, id: u64, total_size: u64, phase: Option<Phase>) {
        self.register_with_parts(id, total_size, phase, Vec::new());
    }

    /// Register a new active download with cached metadata and part ranges.
    pub fn register_with_parts(
        &self,
        id: u64,
        total_size: u64,
        phase: Option<Phase>,
        part_ranges: Vec<(u64, u64)>,
    ) {
        let mut map = recover_lock(self.inner.lock());
        let next_gen = map.get(&id).map(|rt| rt.generation + 1).unwrap_or(1);
        map.insert(
            id,
            DownloadRuntime {
                downloaded: 0,
                part_downloaded: vec![],
                last_flushed: 0,
                parts_dirty: false,
                single_reset: false,
                restart_pending: false,
                total_size,
                part_ranges: Arc::from(part_ranges),
                last_phase: phase,
                generation: next_gen,
            },
        );
    }

    pub fn is_registered(&self, id: u64) -> bool {
        let map = recover_lock(self.inner.lock());
        map.contains_key(&id)
    }

    /// Update cached `total_size` when unknown. Returns `true` when SQLite must
    /// be updated (either transitioned from 0 → `total`, or `id` is unregistered).
    pub fn check_and_set_total_if_unknown(&self, id: u64, total: u64) -> bool {
        if total == 0 {
            return false;
        }
        let mut map = recover_lock(self.inner.lock());
        match map.get_mut(&id) {
            Some(rt) => {
                if rt.total_size == 0 {
                    rt.total_size = total;
                    true
                } else {
                    false
                }
            }
            None => true,
        }
    }

    /// Update cached phase. Returns `true` when SQLite must be updated
    /// (actual state transition, or `id` is unregistered).
    pub fn check_and_set_phase(&self, id: u64, phase: Phase) -> bool {
        let mut map = recover_lock(self.inner.lock());
        match map.get_mut(&id) {
            Some(rt) => {
                if rt.last_phase == Some(phase) {
                    false
                } else {
                    rt.last_phase = Some(phase);
                    true
                }
            }
            None => true,
        }
    }

    /// Invalidate for a truncate-and-restart, atomically: zero the entry and
    /// arm the restart gate under ONE lock. Must run BEFORE the caller's DB
    /// reset (while holding `lock_flush_gate()`).
    pub fn arm_restart(&self, id: u64) {
        let mut map = recover_lock(self.inner.lock());
        if let Some(rt) = map.get_mut(&id) {
            rt.downloaded = 0;
            rt.part_downloaded.clear();
            rt.part_downloaded.push(0);
            rt.part_ranges = Arc::from([(0, rt.total_size)]);
            rt.parts_dirty = true;
            rt.single_reset = true;
            rt.restart_pending = true;
            rt.generation = rt.generation.wrapping_add(1);
        }
    }

    /// Apply one progress event atomically: the restart-gate check,
    /// single-reset bookkeeping and the value write happen under one lock, so
    /// an event can never land stale values after an invalidation armed the
    /// gate. Unregistered ids are inert (stale events after pause/complete).
    pub fn apply_progress(
        &self,
        id: u64,
        downloaded: u64,
        part_downloaded: Option<Vec<u64>>,
        is_reset_event: bool,
    ) -> ApplyOutcome {
        self.apply_progress_slice(id, downloaded, part_downloaded.as_deref(), is_reset_event)
    }

    /// Zero-allocation slice variant of [`apply_progress`]: copies into the
    /// existing `Vec` buffer and skips marking `parts_dirty` when unchanged.
    pub(crate) fn apply_progress_slice(
        &self,
        id: u64,
        downloaded: u64,
        part_downloaded: Option<&[u64]>,
        is_reset_event: bool,
    ) -> ApplyOutcome {
        let mut map = recover_lock(self.inner.lock());
        let Some(rt) = map.get_mut(&id) else {
            return ApplyOutcome {
                applied: false,
                first_single_reset: false,
            };
        };
        if rt.restart_pending {
            if !is_reset_event {
                // Stale pre-restart event — drop it.
                return ApplyOutcome {
                    applied: false,
                    first_single_reset: false,
                };
            }
            rt.restart_pending = false;
        }
        let first_single_reset = is_reset_event && !rt.single_reset;
        if is_reset_event {
            rt.single_reset = true;
            if first_single_reset {
                rt.part_ranges = Arc::from([(0, rt.total_size)]);
            }
        }
        rt.downloaded = downloaded;
        if let Some(parts) = part_downloaded {
            if rt.part_downloaded.as_slice() != parts {
                rt.part_downloaded.clear();
                rt.part_downloaded.extend_from_slice(parts);
                rt.parts_dirty = true;
            }
        }
        ApplyOutcome {
            applied: true,
            first_single_reset,
        }
    }

    /// Update progress in memory (no DB write).
    pub fn update_progress(&self, id: u64, downloaded: u64, part_downloaded: Option<Vec<u64>>) {
        let mut map = recover_lock(self.inner.lock());
        if let Some(rt) = map.get_mut(&id) {
            rt.downloaded = downloaded;
            if let Some(parts) = part_downloaded {
                rt.part_downloaded = parts;
                rt.parts_dirty = true;
            }
        }
    }

    /// Overlay live runtime progress onto all items under a single lock.
    /// Uses `[min_id, max_id]` range filtering and early exit so overlaying a
    /// handful of active downloads onto 5,000+ historical rows avoids hashing
    /// every inactive row ID.
    pub(crate) fn overlay_items(&self, items: &mut [DownloadItem]) {
        let map = recover_lock(self.inner.lock());
        if map.is_empty() {
            return;
        }
        let mut min_id = u64::MAX;
        let mut max_id = 0u64;
        for &id in map.keys() {
            if id < min_id {
                min_id = id;
            }
            if id > max_id {
                max_id = id;
            }
        }
        let mut remaining = map.len();
        for item in items.iter_mut() {
            if item.id < min_id || item.id > max_id {
                continue;
            }
            let Some(rt) = map.get(&item.id) else {
                continue;
            };
            item.downloaded = rt.downloaded;
            if !rt.part_downloaded.is_empty() {
                if item.parts.is_empty() {
                    item.parts = vec![DownloadPart {
                        index: 0,
                        start: 0,
                        end: item.total_size,
                        downloaded: rt.part_downloaded.first().copied().unwrap_or(0),
                        temp_path: String::new(),
                        status: PartStatus::Downloading,
                        retries: 0,
                    }];
                } else {
                    for (i, d) in rt.part_downloaded.iter().enumerate() {
                        if let Some(part) = item.parts.get_mut(i) {
                            part.downloaded = *d;
                        }
                    }
                }
            }
            remaining -= 1;
            if remaining == 0 {
                break;
            }
        }
    }

    /// Remove a download from runtime state (called on complete/error/cancel).
    pub fn remove(&self, id: u64) {
        let mut map = recover_lock(self.inner.lock());
        map.remove(&id);
    }

    /// Flush all dirty entries to the database in a single SQLite transaction
    /// without holding `inner` across disk I/O. Serialized with
    /// `invalidate_for_restart` via `flush_gate` and guarded by `generation`.
    pub fn flush_to_db(&self, db: &crate::state::db::Db) -> usize {
        let _gate = recover_lock(self.flush_gate.lock());

        #[allow(clippy::type_complexity)]
        let mut batch: Vec<(u64, u64, Option<Vec<u64>>, Option<Arc<[(u64, u64)]>>)> = Vec::new();
        let mut meta: Vec<(u64, u64, u64, bool)> = Vec::new();
        {
            let map = recover_lock(self.inner.lock());
            for (&id, rt) in map.iter() {
                if rt.restart_pending || (rt.downloaded == rt.last_flushed && !rt.parts_dirty) {
                    continue;
                }
                let parts = if rt.parts_dirty && !rt.part_downloaded.is_empty() {
                    Some(rt.part_downloaded.clone())
                } else {
                    None
                };
                let ranges = if parts
                    .as_ref()
                    .is_some_and(|p| !rt.part_ranges.is_empty() && rt.part_ranges.len() == p.len())
                {
                    Some(Arc::clone(&rt.part_ranges))
                } else {
                    None
                };
                meta.push((id, rt.generation, rt.downloaded, parts.is_some()));
                batch.push((id, rt.downloaded, parts, ranges));
            }
        }

        if batch.is_empty() {
            return 0;
        }

        let Ok(flushed) = db.flush_progress_batch_with_ranges(&batch) else {
            return 0;
        };

        let mut map = recover_lock(self.inner.lock());
        for (id, generation, downloaded, had_parts) in meta {
            if let Some(rt) = map.get_mut(&id) {
                if rt.generation == generation && !rt.restart_pending {
                    rt.last_flushed = downloaded;
                    if had_parts && rt.downloaded == downloaded {
                        rt.parts_dirty = false;
                    }
                }
            }
        }
        flushed
    }

    pub(crate) fn get_downloaded(&self, id: u64) -> Option<u64> {
        let map = recover_lock(self.inner.lock());
        map.get(&id).map(|rt| rt.downloaded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> DownloadManagerState {
        DownloadManagerState::new()
    }

    #[test]
    fn test_register_and_progress() {
        let state = test_state();
        state.register(1);
        assert_eq!(state.get_downloaded(1), Some(0));

        state.update_progress(1, 500, None);
        assert_eq!(state.get_downloaded(1), Some(500));
    }

    #[test]
    fn test_remove() {
        let state = test_state();
        state.register(1);
        state.update_progress(1, 100, Some(vec![100]));
        state.remove(1);
        assert_eq!(state.get_downloaded(1), None);
    }

    #[test]
    fn test_update_nonexistent_is_noop() {
        let state = test_state();
        state.update_progress(999, 500, None); // no panic, no error
        assert_eq!(state.get_downloaded(999), None);
    }

    #[test]
    fn test_flush_skips_armed_restart() {
        let state = test_state();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pdm_flush_arm_test_{}", ts));
        std::fs::create_dir_all(&dir).ok();
        let db = crate::state::db::Db::from_path(&dir.join("test.db")).unwrap();
        let item = crate::types::DownloadItem {
            id: 1,
            url: "https://example.com/file.zip".to_string(),
            file_name: "file.zip".to_string(),
            save_path: "/tmp/file.zip".to_string(),
            total_size: 1000,
            downloaded: 0,
            status: crate::types::DownloadStatus::Downloading,
            connections: 1,
            ..Default::default()
        };
        db.insert_download(&item).unwrap();

        state.register(1);
        state.update_progress(1, 500, Some(vec![500]));
        state.arm_restart(1);

        // Armed: the flush must not write pre-restart numbers over the reset.
        assert_eq!(state.flush_to_db(&db), 0);
        assert_eq!(db.get_by_id(1).unwrap().unwrap().downloaded, 0);

        // Stale pre-restart event is dropped…
        let stale = state.apply_progress(1, 600, Some(vec![600]), false);
        assert!(!stale.applied);
        // …the restart's own reset event clears the gate…
        let reset = state.apply_progress(1, 0, Some(vec![0]), true);
        assert!(reset.applied);
        assert!(
            !reset.first_single_reset,
            "arm_restart already did the DB reset"
        );
        // …and normal progress flushes again.
        state.apply_progress(1, 100, Some(vec![100]), true);
        assert_eq!(state.flush_to_db(&db), 1);
        assert_eq!(db.get_by_id(1).unwrap().unwrap().downloaded, 100);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_flush_to_db() {
        let state = test_state();
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("pdm_flush_test_{}", ts));
        std::fs::create_dir_all(&dir).ok();
        let db_path = dir.join("test.db");
        let db = crate::state::db::Db::from_path(&db_path).unwrap();

        // Insert a download item so flush_progress succeeds
        let item = crate::types::DownloadItem {
            id: 1,
            url: "https://example.com/file.zip".to_string(),
            file_name: "file.zip".to_string(),
            save_path: "/tmp/file.zip".to_string(),
            total_size: 1000,
            downloaded: 0,
            status: crate::types::DownloadStatus::Downloading,
            connections: 1,
            ..Default::default()
        };
        db.insert_download(&item).unwrap();

        state.register(1);
        state.update_progress(1, 500, Some(vec![500]));

        // First flush: should flush 1 entry
        let flushed = state.flush_to_db(&db);
        assert_eq!(flushed, 1);

        // Second flush: nothing dirty, should flush 0
        let flushed = state.flush_to_db(&db);
        assert_eq!(flushed, 0);

        // Update again and flush
        state.update_progress(1, 800, Some(vec![800]));
        let flushed = state.flush_to_db(&db);
        assert_eq!(flushed, 1);

        // Verify DB has the final value
        let item = db.get_by_id(1).unwrap().unwrap();
        assert_eq!(item.downloaded, 800);
    }

    #[test]
    fn apply_progress_slice_reuses_vec_and_skips_dirty_when_unchanged() {
        let state = test_state();
        state.register_with_parts(7, 400, Some(Phase::Downloading), vec![(0, 200), (200, 400)]);

        let first = state.apply_progress_slice(7, 150, Some(&[100, 50]), false);
        assert!(first.applied);
        let (ptr1, cap1) = {
            let map = state.inner.lock().unwrap();
            let rt = map.get(&7).unwrap();
            assert!(rt.parts_dirty);
            (rt.part_downloaded.as_ptr(), rt.part_downloaded.capacity())
        };

        // Mark clean to test whether identical parts avoid flipping dirty.
        {
            let mut map = state.inner.lock().unwrap();
            map.get_mut(&7).unwrap().parts_dirty = false;
        }
        state.apply_progress_slice(7, 150, Some(&[100, 50]), false);
        {
            let map = state.inner.lock().unwrap();
            let rt = map.get(&7).unwrap();
            assert!(!rt.parts_dirty, "unchanged parts must not mark parts_dirty");
        }

        // Next real update reuses the same backing buffer without reallocating.
        state.apply_progress_slice(7, 250, Some(&[150, 100]), false);
        {
            let map = state.inner.lock().unwrap();
            let rt = map.get(&7).unwrap();
            assert!(rt.parts_dirty);
            assert_eq!(rt.part_downloaded.as_ptr(), ptr1);
            assert_eq!(rt.part_downloaded.capacity(), cap1);
            assert_eq!(rt.part_downloaded, vec![150, 100]);
        }
    }

    #[test]
    fn overlay_items_updates_active_rows_across_large_history() {
        let state = test_state();
        state.register_with_parts(
            4998,
            1000,
            Some(Phase::Downloading),
            vec![(0, 500), (500, 1000)],
        );
        state.apply_progress_slice(4998, 700, Some(&[400, 300]), false);
        state.register(2);
        state.apply_progress_slice(2, 250, Some(&[250]), false);

        let mut items: Vec<DownloadItem> = (1..=5000)
            .map(|id| DownloadItem {
                id,
                total_size: 1000,
                downloaded: 0,
                parts: if id == 4998 {
                    vec![
                        DownloadPart {
                            index: 0,
                            start: 0,
                            end: 500,
                            downloaded: 0,
                            temp_path: String::new(),
                            status: PartStatus::Pending,
                            retries: 0,
                        },
                        DownloadPart {
                            index: 1,
                            start: 500,
                            end: 1000,
                            downloaded: 0,
                            temp_path: String::new(),
                            status: PartStatus::Pending,
                            retries: 0,
                        },
                    ]
                } else {
                    vec![]
                },
                ..Default::default()
            })
            .collect();

        state.overlay_items(&mut items);
        assert_eq!(items[1].downloaded, 250);
        assert_eq!(items[4997].downloaded, 700);
        assert_eq!(items[4997].parts[0].downloaded, 400);
        assert_eq!(items[4997].parts[1].downloaded, 300);
        assert_eq!(items[0].downloaded, 0);
        assert_eq!(items[4999].downloaded, 0);
    }
}
