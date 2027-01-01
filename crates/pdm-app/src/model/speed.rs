use crate::model::format::{format_bytes, is_active_status};
use pdm_core::types::DownloadItem;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

const WINDOW_SIZE: usize = 12;
const MIN_DT_SEC: f64 = 0.3;
const SAMPLE_MIN_INTERVAL_MS: u128 = 400;

#[derive(Debug, Clone)]
struct Sample {
    downloaded: u64,
    time_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeedInfo {
    pub bps: u64,
}

impl SpeedInfo {
    pub fn display(&self, per_sec_suffix: &str) -> String {
        format!("{}{}", format_bytes(self.bps), per_sec_suffix)
    }
}

#[derive(Debug)]
pub struct SpeedTracker {
    epoch: Instant,
    samples: HashMap<u64, VecDeque<Sample>>,
    prev_bps: HashMap<u64, u64>,
}

impl Default for SpeedTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeedTracker {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            samples: HashMap::new(),
            prev_bps: HashMap::new(),
        }
    }

    pub fn update(&mut self, items: &[DownloadItem]) {
        let now_ms = self.epoch.elapsed().as_millis();
        self.update_at(items, now_ms);
    }

    /// O(1) incremental update for a single download progress/phase tick (avoids scanning all N items).
    pub fn update_one(&mut self, item: &DownloadItem) {
        let now_ms = self.epoch.elapsed().as_millis();
        self.update_one_at(item, now_ms);
    }

    pub fn update_one_at(&mut self, item: &DownloadItem, now_ms: u128) {
        if !is_active_status(&item.status) {
            self.samples.remove(&item.id);
            self.prev_bps.remove(&item.id);
            return;
        }
        let q = self.samples.entry(item.id).or_default();
        let should_push = match q.back() {
            None => true,
            Some(last) => {
                item.downloaded != last.downloaded
                    || now_ms.saturating_sub(last.time_ms) >= SAMPLE_MIN_INTERVAL_MS
            }
        };
        if should_push {
            q.push_back(Sample {
                downloaded: item.downloaded,
                time_ms: now_ms,
            });
            while q.len() > WINDOW_SIZE {
                q.pop_front();
            }
        }
        let prev = self.prev_bps.get(&item.id).copied();
        if let Some(bps) = compute_bps(q, prev) {
            if bps > 0 {
                self.prev_bps.insert(item.id, bps);
            } else {
                self.prev_bps.remove(&item.id);
            }
        } else {
            self.prev_bps.remove(&item.id);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.samples.remove(&id);
        self.prev_bps.remove(&id);
    }

    pub fn update_at(&mut self, items: &[DownloadItem], now_ms: u128) {
        let mut live_ids = HashSet::new();
        for item in items {
            if is_active_status(&item.status) {
                live_ids.insert(item.id);
            }
            self.update_one_at(item, now_ms);
        }
        self.samples.retain(|id, _| live_ids.contains(id));
        self.prev_bps.retain(|id, _| live_ids.contains(id));
    }

    pub fn tick_decay(&mut self) {
        let now_ms = self.epoch.elapsed().as_millis();
        self.tick_decay_at(now_ms);
    }

    pub fn tick_decay_at(&mut self, now_ms: u128) {
        let ids: Vec<u64> = self.samples.keys().copied().collect();
        for id in ids {
            let Some(q) = self.samples.get_mut(&id) else {
                continue;
            };
            if let Some(last) = q.back().cloned() {
                if now_ms.saturating_sub(last.time_ms) >= SAMPLE_MIN_INTERVAL_MS {
                    q.push_back(Sample {
                        downloaded: last.downloaded,
                        time_ms: now_ms,
                    });
                    while q.len() > WINDOW_SIZE {
                        q.pop_front();
                    }
                }
            }
            let prev = self.prev_bps.get(&id).copied();
            let stalled = q
                .back()
                .zip(q.front())
                .is_none_or(|(last, first)| last.downloaded == first.downloaded);
            let next_bps = if stalled {
                prev.map(|p| (p as f64 * 0.85).round() as u64)
            } else {
                compute_bps(q, prev)
            };
            match next_bps {
                Some(bps) if bps > 1024 => {
                    self.prev_bps.insert(id, bps);
                }
                _ => {
                    self.prev_bps.remove(&id);
                }
            }
        }
    }

    pub fn speed(&self, id: u64) -> Option<SpeedInfo> {
        self.prev_bps
            .get(&id)
            .copied()
            .filter(|&bps| bps > 0)
            .map(|bps| SpeedInfo { bps })
    }
}

fn compute_bps(samples: &VecDeque<Sample>, prev_bps: Option<u64>) -> Option<u64> {
    if samples.len() < 2 {
        return None;
    }
    let first = samples.front()?;
    let last = samples.back()?;
    let dt = (last.time_ms.saturating_sub(first.time_ms) as f64) / 1000.0;
    let d_bytes = last.downloaded.saturating_sub(first.downloaded);
    if dt < MIN_DT_SEC || d_bytes == 0 {
        return prev_bps
            .filter(|&p| p > 0)
            .map(|p| (p as f64 * 0.92).round() as u64);
    }
    let raw = (d_bytes as f64 / dt).round() as u64;
    Some(match prev_bps {
        Some(p) if p > 0 => ((p as f64 * 0.5) + (raw as f64 * 0.5)).round() as u64,
        _ => raw,
    })
}

pub fn format_eta(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "—".to_string();
    }
    if seconds < 60.0 {
        format!("{}s", seconds.round() as u64)
    } else if seconds < 3600.0 {
        let m = (seconds / 60.0).floor() as u64;
        let s = (seconds % 60.0).round() as u64;
        format!("{m}m {s}s")
    } else if seconds < 86_400.0 {
        let h = (seconds / 3600.0).floor() as u64;
        let m = ((seconds % 3600.0) / 60.0).floor() as u64;
        format!("{h}h {m}m")
    } else {
        let d = (seconds / 86_400.0).floor() as u64;
        let h = ((seconds % 86_400.0) / 3600.0).floor() as u64;
        format!("{d}d {h}h")
    }
}

pub fn compute_eta(item: &DownloadItem, bps: u64) -> String {
    if bps == 0 || item.total_size == 0 || item.downloaded >= item.total_size {
        return "—".to_string();
    }
    let remaining = item.total_size - item.downloaded;
    format_eta(remaining as f64 / bps as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdm_core::types::DownloadStatus;

    #[test]
    fn speed_tracker_computes_ema_and_eta() {
        let mut tracker = SpeedTracker::new();
        let mut item = DownloadItem {
            id: 1,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        tracker.update_at(&[item.clone()], 0);
        assert!(tracker.speed(1).is_none());

        item.downloaded = 1024 * 1024;
        tracker.update_at(&[item.clone()], 1000);
        let s = tracker.speed(1).expect("expected speed");
        assert_eq!(s.bps, 1024 * 1024);
        assert_eq!(compute_eta(&item, s.bps), "9s");

        item.status = DownloadStatus::Paused;
        tracker.update_at(&[item], 2000);
        assert!(tracker.speed(1).is_none());
    }

    #[test]
    fn format_eta_buckets() {
        assert_eq!(format_eta(0.0), "—");
        assert_eq!(format_eta(45.0), "45s");
        assert_eq!(format_eta(125.0), "2m 5s");
        assert_eq!(format_eta(3665.0), "1h 1m");
        assert_eq!(format_eta(90_000.0), "1d 1h");
    }

    #[test]
    fn stalled_download_decays_to_none_over_ticks() {
        let mut tracker = SpeedTracker::new();
        let mut item = DownloadItem {
            id: 1,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        tracker.update_at(&[item.clone()], 0);
        item.downloaded = 200 * 1024;
        tracker.update_at(&[item], 1000);
        let initial = tracker.speed(1).expect("initial speed").bps;
        assert!(initial > 0);

        // Advance time with no new progress events
        for step in 2..=80u128 {
            tracker.tick_decay_at(step * 1000);
        }
        assert!(
            tracker.speed(1).is_none(),
            "stalled download speed should decay to None, got {:?}",
            tracker.speed(1)
        );
    }

    #[test]
    fn update_one_tracks_item_without_touching_peers() {
        let mut tracker = SpeedTracker::new();
        let mut item1 = DownloadItem {
            id: 1,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        let mut item2 = DownloadItem {
            id: 2,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        tracker.update_one_at(&item1, 0);
        tracker.update_one_at(&item2, 0);

        item1.downloaded = 2 * 1024 * 1024;
        tracker.update_one_at(&item1, 1000);
        assert_eq!(tracker.speed(1).unwrap().bps, 2 * 1024 * 1024);
        assert!(tracker.speed(2).is_none());

        item2.downloaded = 512 * 1024;
        tracker.update_one_at(&item2, 1000);
        assert_eq!(tracker.speed(1).unwrap().bps, 2 * 1024 * 1024);
        assert_eq!(tracker.speed(2).unwrap().bps, 512 * 1024);

        // Pausing item1 removes only item1; item2 remains intact
        item1.status = DownloadStatus::Paused;
        tracker.update_one_at(&item1, 1500);
        assert!(tracker.speed(1).is_none());
        assert_eq!(tracker.speed(2).unwrap().bps, 512 * 1024);

        tracker.remove(2);
        assert!(tracker.speed(2).is_none());
    }
}
