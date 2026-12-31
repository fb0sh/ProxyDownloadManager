use crate::file_icon::{FileIconService, IconRequest};
use cpui::Bitmap;
use pdm_core::types::{DownloadItem, DownloadStatus};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Async-friendly in-memory cache mapping download IDs to decoded CPUI `Bitmap`s.
pub struct IconBitmapCache {
    by_key: HashMap<String, Bitmap>,
    id_to_key: HashMap<u64, String>,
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
            id_to_key: HashMap::new(),
            in_flight: HashSet::new(),
            fallback: None,
        }
    }

    pub fn get(&self, id: u64) -> Option<&Bitmap> {
        self.id_to_key
            .get(&id)
            .and_then(|k| self.by_key.get(k))
            .or(self.fallback.as_ref())
    }

    pub fn needs_fetch(&self, id: u64) -> bool {
        !self.id_to_key.contains_key(&id) && !self.in_flight.contains(&id)
    }

    pub fn mark_in_flight(&mut self, id: u64) {
        self.in_flight.insert(id);
    }

    pub fn invalidate(&mut self, id: u64) {
        self.id_to_key.remove(&id);
        self.in_flight.remove(&id);
    }

    pub fn insert_png(&mut self, id: u64, key: String, png_bytes: &[u8]) {
        self.in_flight.remove(&id);
        if !self.by_key.contains_key(&key) {
            if let Ok(bitmap) = Bitmap::from_png(png_bytes) {
                self.by_key.insert(key.clone(), bitmap);
            }
        }
        if self.by_key.contains_key(&key) {
            self.id_to_key.insert(id, key);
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
