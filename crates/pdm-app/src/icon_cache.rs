use crate::file_icon::{FileIconService, IconRequest};
use cpui::Bitmap;
use pdm_core::types::{DownloadItem, DownloadStatus};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Async-friendly in-memory cache mapping download IDs directly to `Arc`-backed CPUI `Bitmap`s.
pub struct IconBitmapCache {
    by_key: HashMap<String, Bitmap>,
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
            by_key: HashMap::new(),
            by_id: HashMap::new(),
            in_flight: HashSet::new(),
            fallback: None,
        }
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

    pub fn insert_png(&mut self, id: u64, key: String, png_bytes: &[u8]) {
        self.in_flight.remove(&id);
        let bmp = if let Some(existing) = self.by_key.get(&key) {
            Some(existing.clone())
        } else if let Ok(bitmap) = Bitmap::from_png(png_bytes) {
            self.by_key.insert(key, bitmap.clone());
            Some(bitmap)
        } else {
            self.fallback_bitmap().cloned()
        };
        if let Some(bmp) = bmp {
            self.by_id.insert(id, bmp);
        }
    }

    fn fallback_bitmap(&mut self) -> Option<&Bitmap> {
        if self.fallback.is_none() {
            let png = crate::file_icon::generic_fallback_png();
            self.fallback = Bitmap::from_png(&png).ok();
        }
        self.fallback.as_ref()
    }

    pub fn insert_batch(&mut self, entries: Vec<(u64, String, Arc<Vec<u8>>)>) {
        for (id, key, png_bytes) in entries {
            self.insert_png(id, key, &png_bytes);
        }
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
}
