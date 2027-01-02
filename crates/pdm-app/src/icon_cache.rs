use crate::file_icon::{FileIconService, IconRequest};
use cpui::Bitmap;
use pdm_core::types::{DownloadItem, DownloadStatus};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

// Compile-time guarantee that `cpui::Bitmap` can be decoded on background worker threads
// and sent directly to the UI thread with zero UI-thread PNG decoding.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Bitmap>();
};

const DECODED_CACHE_CAP: usize = 512;

/// A file icon already decoded into a CPUI `Bitmap` on a background worker thread.
#[derive(Debug, Clone)]
pub struct DecodedIcon {
    pub id: u64,
    pub key: String,
    pub bitmap: Bitmap,
}

struct DecodedCacheEntry {
    seq: u64,
    bitmap: Bitmap,
}

struct DecodedCacheInner {
    by_key: HashMap<String, DecodedCacheEntry>,
    next_seq: u64,
}

/// Thread-safe cache of already-decoded `cpui::Bitmap`s keyed by icon cache key.
///
/// Sharing a single `Bitmap` clone per key both avoids repeated PNG decoding on background
/// workers AND preserves CPUI's internal `Bitmap` key so downsampled mipmaps (17×17 / 44×44)
/// are computed once per file type instead of once per download row.
#[derive(Clone)]
pub struct DecodedIconCache {
    inner: Arc<Mutex<DecodedCacheInner>>,
    fallback: Arc<OnceLock<Option<Bitmap>>>,
}

impl Default for DecodedIconCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DecodedIconCache {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(DecodedCacheInner {
                by_key: HashMap::new(),
                next_seq: 1,
            })),
            fallback: Arc::new(OnceLock::new()),
        }
    }

    pub fn get_by_key(&self, key: &str) -> Option<Bitmap> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let seq = inner.next_seq;
        inner.next_seq = inner.next_seq.wrapping_add(1);
        let entry = inner.by_key.get_mut(key)?;
        entry.seq = seq;
        Some(entry.bitmap.clone())
    }

    fn remember(&self, key: String, bitmap: Bitmap) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.by_key.len() >= DECODED_CACHE_CAP && !inner.by_key.contains_key(&key) {
            if let Some(oldest) = inner
                .by_key
                .iter()
                .min_by_key(|(_, e)| e.seq)
                .map(|(k, _)| k.clone())
            {
                inner.by_key.remove(&oldest);
            }
        }
        let seq = inner.next_seq;
        inner.next_seq = inner.next_seq.wrapping_add(1);
        inner.by_key.insert(key, DecodedCacheEntry { seq, bitmap });
    }

    pub fn fallback_bitmap(&self) -> Option<Bitmap> {
        self.fallback
            .get_or_init(|| {
                let png = crate::file_icon::generic_fallback_png();
                Bitmap::from_png(&png).ok()
            })
            .clone()
    }

    /// Decode PNG bytes into a shared `Bitmap` (reusing an existing decoded `Bitmap` if `key`
    /// is already cached, or falling back cleanly on corrupt PNGs). Intended to run on a
    /// background worker thread so the UI thread never runs PNG decoding.
    pub fn decode_png(&self, id: u64, key: String, png_bytes: &[u8]) -> Option<DecodedIcon> {
        if let Some(existing) = self.get_by_key(&key) {
            return Some(DecodedIcon {
                id,
                key,
                bitmap: existing,
            });
        }
        let bitmap = match Bitmap::from_png(png_bytes) {
            Ok(bmp) => {
                self.remember(key.clone(), bmp.clone());
                bmp
            }
            Err(_) => self.fallback_bitmap()?,
        };
        Some(DecodedIcon { id, key, bitmap })
    }

    /// Blocking worker entry point: resolves the icon PNG via `FileIconService` and decodes it
    /// to a CPUI `Bitmap` off the UI thread.
    pub fn load_bitmap_blocking(
        &self,
        svc: &FileIconService,
        req: &IconRequest,
    ) -> Option<DecodedIcon> {
        let (key, bytes) = svc.get_png(req);
        self.decode_png(req.id, key, &bytes)
    }
}

/// Async-friendly in-memory cache mapping download IDs directly to `Arc`-backed CPUI `Bitmap`s.
pub struct IconBitmapCache {
    decoded: DecodedIconCache,
    by_id: HashMap<u64, Bitmap>,
    in_flight: HashSet<u64>,
    fallback: Option<Bitmap>,
}

impl Default for IconBitmapCache {
    fn default() -> Self {
        Self::new()
    }
}

impl IconBitmapCache {
    pub fn new() -> Self {
        Self {
            decoded: DecodedIconCache::new(),
            by_id: HashMap::new(),
            in_flight: HashSet::new(),
            fallback: None,
        }
    }

    pub fn shared_decoder(&self) -> DecodedIconCache {
        self.decoded.clone()
    }

    pub fn get(&self, id: u64) -> Option<&Bitmap> {
        self.by_id.get(&id).or(self.fallback.as_ref())
    }

    pub fn needs_fetch(&self, id: u64) -> bool {
        !self.by_id.contains_key(&id) && !self.in_flight.contains(&id)
    }

    pub fn mark_in_flight(&mut self, id: u64) {
        self.in_flight.insert(id);
    }

    pub fn invalidate(&mut self, id: u64) {
        self.by_id.remove(&id);
        self.in_flight.remove(&id);
    }

    /// Fast O(1) insertion of a `Bitmap` already decoded on a background worker thread.
    pub fn insert_decoded(&mut self, entry: DecodedIcon) {
        self.in_flight.remove(&entry.id);
        self.by_id.insert(entry.id, entry.bitmap);
    }

    pub fn insert_decoded_batch(&mut self, entries: Vec<DecodedIcon>) {
        for entry in entries {
            self.insert_decoded(entry);
        }
    }

    pub fn insert_png(&mut self, id: u64, key: String, png_bytes: &[u8]) {
        self.in_flight.remove(&id);
        if let Some(entry) = self.decoded.decode_png(id, key, png_bytes) {
            self.by_id.insert(id, entry.bitmap);
        } else if let Some(fb) = self.fallback_bitmap().cloned() {
            self.by_id.insert(id, fb);
        }
    }

    fn fallback_bitmap(&mut self) -> Option<&Bitmap> {
        if self.fallback.is_none() {
            self.fallback = self.decoded.fallback_bitmap();
        }
        self.fallback.as_ref()
    }

    pub fn make_request(item: &DownloadItem) -> IconRequest {
        IconRequest {
            id: item.id,
            file_name: item.file_name.clone(),
            path: item.save_path.clone(),
            mime_type: item.content_type.clone(),
            completed: matches!(item.status, DownloadStatus::Completed),
        }
    }

    pub fn load_png_blocking(
        svc: &Arc<FileIconService>,
        req: &IconRequest,
    ) -> (u64, String, Arc<Vec<u8>>) {
        let (key, bytes) = svc.get_png(req);
        (req.id, key, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_png_falls_back_and_stops_refetch_loop() {
        let mut cache = IconBitmapCache::new();
        assert!(cache.needs_fetch(7));
        cache.mark_in_flight(7);
        assert!(!cache.needs_fetch(7));

        cache.insert_png(7, "type:broken".into(), b"not-a-valid-png");
        assert!(
            !cache.needs_fetch(7),
            "corrupt PNG must populate fallback so item does not re-fetch forever"
        );
        assert!(cache.get(7).is_some());
    }

    #[test]
    fn background_thread_decodes_and_shares_bitmap_across_same_key() {
        let mut cache = IconBitmapCache::new();
        let decoder = cache.shared_decoder();
        let png = crate::file_icon::generic_fallback_png();

        let (entry1, entry2) = std::thread::spawn(move || {
            let e1 = decoder
                .decode_png(1, "type:test:.zip".into(), &png)
                .expect("decoded entry 1");
            let e2 = decoder
                .decode_png(2, "type:test:.zip".into(), b"ignored-on-cache-hit")
                .expect("cache hit entry 2");
            (e1, e2)
        })
        .join()
        .expect("worker thread joined");

        assert_eq!(entry1.bitmap, entry2.bitmap);
        cache.mark_in_flight(1);
        cache.mark_in_flight(2);
        cache.insert_decoded_batch(vec![entry1, entry2]);
        assert!(!cache.needs_fetch(1));
        assert!(!cache.needs_fetch(2));
        assert_eq!(cache.get(1), cache.get(2));
    }
}
